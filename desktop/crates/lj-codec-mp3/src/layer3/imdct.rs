// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Layer III hybrid filterbank: alias reduction butterflies, the 36- and 12-point IMDCT with
//! their four windows, overlap-add and frequency inversion (11172-3 2.4.3.4.8 to 2.4.3.4.10).
//!
//! The IMDCT is computed through a DCT-IV of half the size: with n = 36,
//! x[i] = sum_k X[k] cos(pi/72 (2i + 1 + 18)(2k + 1)) = Y[i + 9], where
//! Y[m] = sum_k X[k] cos(pi/18 (m + 1/2)(k + 1/2)), and Y extends past 17 by Y[35 - m] = -Y[m]
//! and Y[m + 36] = -Y[m]. The 12-point case is the same with a 6-point DCT-IV.

use std::f64::consts::PI;
use std::sync::OnceLock;

struct Tables {
    /// cos(pi/18 (m + 1/2)(k + 1/2)) as `[k][m]`: what input k adds to each output.
    dct18: [[f64; 18]; 18],
    /// cos(pi/6 (m + 1/2)(k + 1/2)) as `[k][m]`.
    dct6: [[f64; 6]; 6],
    /// Long windows for block types 0, 1 and 3 (index 2 unused).
    long_win: [[f64; 36]; 4],
    /// The short window.
    short_win: [f64; 12],
    /// Alias reduction coefficients.
    cs: [f64; 8],
    ca: [f64; 8],
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let mut dct18 = [[0f64; 18]; 18];
        for m in 0..18 {
            for k in 0..18 {
                dct18[k][m] = (PI / 18.0 * (m as f64 + 0.5) * (k as f64 + 0.5)).cos();
            }
        }
        let mut dct6 = [[0f64; 6]; 6];
        for m in 0..6 {
            for k in 0..6 {
                dct6[k][m] = (PI / 6.0 * (m as f64 + 0.5) * (k as f64 + 0.5)).cos();
            }
        }
        let s36 = |i: usize| (PI / 36.0 * (i as f64 + 0.5)).sin();
        let s12 = |i: usize| (PI / 12.0 * (i as f64 + 0.5)).sin();
        let mut long_win = [[0f64; 36]; 4];
        for i in 0..36 {
            long_win[0][i] = s36(i);
            long_win[1][i] = match i {
                0..=17 => s36(i),
                18..=23 => 1.0,
                24..=29 => s12(i - 18),
                _ => 0.0,
            };
            long_win[3][i] = match i {
                0..=5 => 0.0,
                6..=11 => s12(i - 6),
                12..=17 => 1.0,
                _ => s36(i),
            };
        }
        let mut short_win = [0f64; 12];
        for (i, w) in short_win.iter_mut().enumerate() {
            *w = s12(i);
        }
        let c: [f64; 8] = [
            -0.6, -0.535, -0.33, -0.185, -0.095, -0.041, -0.0142, -0.0037,
        ];
        let mut cs = [0f64; 8];
        let mut ca = [0f64; 8];
        for i in 0..8 {
            let d = (1.0 + c[i] * c[i]).sqrt();
            cs[i] = 1.0 / d;
            ca[i] = c[i] / d;
        }
        Tables {
            dct18,
            dct6,
            long_win,
            short_win,
            cs,
            ca,
        }
    })
}

/// Alias reduction across the subband boundaries below `bounds` (1..=31 butterflies groups).
/// The lines from `nonzero` on are zero: boundaries whose eight lines below are among them have
/// nothing to mix.
pub(crate) fn antialias(xr: &mut [f64; 576], bounds: usize, nonzero: usize) {
    let t = tables();
    let bounds = bounds.min(32).min((nonzero + 7) / 18 + 1);
    for sb in 1..bounds {
        let base = sb * 18;
        let Some(pair) = xr[base - 8..].first_chunk_mut::<16>() else {
            return;
        };
        let old = *pair;
        for i in 0..8 {
            let lo = old[7 - i];
            let hi = old[8 + i];
            pair[7 - i] = lo * t.cs[i] - hi * t.ca[i];
            pair[8 + i] = hi * t.cs[i] + lo * t.ca[i];
        }
    }
}

/// DCT-IV of `x` by its definition: every output is the sum of its products in the order of the
/// inputs, all outputs side by side. The zeros at the end of `x` are left out: they would add
/// zeros, and a sum that starts at +0 is the same with or without them (it is never -0).
#[inline(always)]
fn dct4<const N: usize>(x: &[f64; N], columns: &[[f64; N]; N]) -> [f64; N] {
    let used = x.iter().rposition(|&v| v != 0.0).map_or(0, |k| k + 1);
    let mut y = [0f64; N];
    for (&v, column) in x[..used].iter().zip(columns) {
        for m in 0..N {
            y[m] += v * column[m];
        }
    }
    y
}

/// 36-point IMDCT of 18 coefficients, windowed for `block_type` (0, 1 or 3).
#[inline]
fn imdct36(x: &[f64; 18], block_type: usize, out: &mut [f64; 36]) {
    let t = tables();
    let y = dct4(x, &t.dct18);
    let w = &t.long_win[block_type];
    for i in 0..9 {
        out[i] = y[i + 9] * w[i];
    }
    for i in 9..27 {
        out[i] = -y[26 - i] * w[i];
    }
    for i in 27..36 {
        out[i] = -y[i - 27] * w[i];
    }
}

/// Three 12-point IMDCTs of interleaved coefficients (`x[w * 6 + k]`), windowed and overlapped
/// into the 36-sample block layout of a short block.
fn imdct_short(x: &[f64; 18], out: &mut [f64; 36]) {
    let t = tables();
    *out = [0.0; 36];
    for (w, xw) in x.as_chunks::<6>().0.iter().enumerate() {
        let y = dct4(xw, &t.dct6);
        let mut z = [0f64; 12];
        z[..3].copy_from_slice(&y[3..6]);
        for i in 3..9 {
            z[i] = -y[8 - i];
        }
        for i in 9..12 {
            z[i] = -y[i - 9];
        }
        let base = 6 + 6 * w;
        for i in 0..12 {
            out[base + i] += z[i] * t.short_win[i];
        }
    }
}

/// Runs the IMDCT over all subbands of one granule, overlap-adds with `overlap` and applies
/// frequency inversion. `xr` holds long subbands in frequency order and short subbands
/// reordered as `[sb * 18 + w * 6 + k]`. Subbands below `long_sbs` use long transforms
/// (`block_type` 2 means the normal window there); `active` subbands may be nonzero, the rest
/// only flush the overlap. The result replaces `xr`, as `[sb * 18 + slot]`.
pub(crate) fn hybrid(
    xr: &mut [f64; 576],
    overlap: &mut [f64; 576],
    block_type: u8,
    long_sbs: usize,
    active: usize,
) {
    let mut buf = [0f64; 36];
    let subbands = xr.as_chunks_mut::<18>().0.iter_mut();
    let overlaps = overlap.as_chunks_mut::<18>().0.iter_mut();
    for (sb, (x, ov)) in subbands.zip(overlaps).enumerate() {
        if sb >= active {
            // Zero input: the output is the stored overlap and the new overlap is zero.
            *x = std::mem::replace(ov, [0.0; 18]);
        } else {
            if block_type == 2 && sb >= long_sbs {
                imdct_short(x, &mut buf);
            } else {
                let bt = if block_type == 2 {
                    0
                } else {
                    block_type as usize
                };
                imdct36(x, bt, &mut buf);
            }
            for i in 0..18 {
                x[i] = buf[i] + ov[i];
                ov[i] = buf[18 + i];
            }
        }
        if sb % 2 == 1 {
            for [_, odd] in x.as_chunks_mut::<2>().0 {
                *odd = -*odd;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The filterbank written plainly, one product after the other: what the code above must
    /// repeat bit for bit.
    mod plain {
        use super::super::tables;

        /// Alias reduction across the subband boundaries below `bounds` (1..=31 butterflies groups).
        pub(crate) fn antialias(xr: &mut [f64; 576], bounds: usize) {
            let t = tables();
            for sb in 1..bounds.min(32) {
                let base = sb * 18;
                for i in 0..8 {
                    let lo = xr[base - 1 - i];
                    let hi = xr[base + i];
                    xr[base - 1 - i] = lo * t.cs[i] - hi * t.ca[i];
                    xr[base + i] = hi * t.cs[i] + lo * t.ca[i];
                }
            }
        }

        /// 36-point IMDCT of 18 coefficients, windowed for `block_type` (0, 1 or 3).
        fn imdct36(x: &[f64], block_type: usize, out: &mut [f64; 36]) {
            let t = tables();
            let mut y = [0f64; 18];
            for (m, ym) in y.iter_mut().enumerate() {
                let row = &t.dct18.map(|c| c[m]);
                let mut acc = 0.0;
                for k in 0..18 {
                    acc += x[k] * row[k];
                }
                *ym = acc;
            }
            let w = &t.long_win[block_type];
            for i in 0..9 {
                out[i] = y[i + 9] * w[i];
            }
            for i in 9..27 {
                out[i] = -y[26 - i] * w[i];
            }
            for i in 27..36 {
                out[i] = -y[i - 27] * w[i];
            }
        }

        /// Three 12-point IMDCTs of interleaved coefficients (`x[w * 6 + k]`), windowed and overlapped
        /// into the 36-sample block layout of a short block.
        fn imdct_short(x: &[f64], out: &mut [f64; 36]) {
            let t = tables();
            out.iter_mut().for_each(|v| *v = 0.0);
            for w in 0..3 {
                let xw = &x[w * 6..w * 6 + 6];
                let mut y = [0f64; 6];
                for (m, ym) in y.iter_mut().enumerate() {
                    let row = &t.dct6.map(|c| c[m]);
                    *ym = (0..6).map(|k| xw[k] * row[k]).sum();
                }
                let mut z = [0f64; 12];
                z[..3].copy_from_slice(&y[3..6]);
                for i in 3..9 {
                    z[i] = -y[8 - i];
                }
                for i in 9..12 {
                    z[i] = -y[i - 9];
                }
                let base = 6 + 6 * w;
                for i in 0..12 {
                    out[base + i] += z[i] * t.short_win[i];
                }
            }
        }

        pub(crate) fn hybrid(
            xr: &mut [f64; 576],
            overlap: &mut [f64; 576],
            block_type: u8,
            long_sbs: usize,
            active: usize,
        ) {
            let mut buf = [0f64; 36];
            for sb in 0..32 {
                let base = sb * 18;
                if sb >= active {
                    // Zero input: the output is the stored overlap and the new overlap is zero.
                    for i in 0..18 {
                        xr[base + i] = overlap[base + i];
                        overlap[base + i] = 0.0;
                    }
                } else {
                    let x = &xr[base..base + 18];
                    if block_type == 2 && sb >= long_sbs {
                        imdct_short(x, &mut buf);
                    } else {
                        let bt = if block_type == 2 {
                            0
                        } else {
                            block_type as usize
                        };
                        imdct36(x, bt, &mut buf);
                    }
                    for i in 0..18 {
                        xr[base + i] = buf[i] + overlap[base + i];
                        overlap[base + i] = buf[18 + i];
                    }
                }
                if sb % 2 == 1 {
                    for i in (1..18).step_by(2) {
                        xr[base + i] = -xr[base + i];
                    }
                }
            }
        }
    }

    #[test]
    fn hybrid_gives_the_bits_of_the_plain_one() {
        let mut seed = 0x0BAD_5EEDu64;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut ov = [[0f64; 576]; 2];
        for round in 0..400usize {
            let used = match round % 5 {
                0 => 576,
                1 => 0,
                _ => (rnd() % 577) as usize,
            };
            let mut a = [0f64; 576];
            for v in a[..used].iter_mut() {
                let r = rnd();
                *v = match r % 8 {
                    0 => 0.0,
                    1 => -0.0,
                    2 => (r >> 40) as f64 * 1e290,
                    3 => (r >> 40) as f64 * -1e-315,
                    _ => ((r >> 11) as f64 / (1u64 << 53) as f64) - 0.5,
                };
            }
            let mut b = a;
            let bt = [0u8, 0, 1, 3, 2, 2][round % 6];
            let long_sbs = match bt {
                2 => [0, 2, 4][round % 3],
                _ => 32,
            };
            let used = if bt == 2 { 576 } else { used };
            let active = (used.div_ceil(18) + 1).min(32);
            antialias(&mut a, long_sbs, used);
            plain::antialias(&mut b, long_sbs);
            assert_eq!(a, b, "round {round}: alias reduction");
            let [oa, ob] = &mut ov;
            hybrid(&mut a, oa, bt, long_sbs, active);
            plain::hybrid(&mut b, ob, bt, long_sbs, active);
            let bits = |v: &[f64; 576]| v.map(f64::to_bits);
            assert!(bits(&a) == bits(&b), "round {round}: output");
            assert!(bits(oa) == bits(ob), "round {round}: overlap");
        }
    }

    fn imdct_direct(x: &[f64], n: usize) -> Vec<f64> {
        (0..n)
            .map(|i| {
                (0..n / 2)
                    .map(|k| {
                        x[k] * (PI / (2 * n) as f64
                            * (2 * i + 1 + n / 2) as f64
                            * (2 * k + 1) as f64)
                            .cos()
                    })
                    .sum()
            })
            .collect()
    }

    #[test]
    fn imdct36_matches_definition() {
        let x: [f64; 18] = std::array::from_fn(|k| ((k * 5 + 1) % 7) as f64 - 3.0);
        let want = imdct_direct(&x, 36);
        let t = tables();
        for bt in [0usize, 1, 3] {
            let mut out = [0f64; 36];
            imdct36(&x, bt, &mut out);
            for i in 0..36 {
                assert!(
                    (out[i] - want[i] * t.long_win[bt][i]).abs() < 1e-12,
                    "bt {bt} i {i}"
                );
            }
        }
    }

    #[test]
    fn imdct_short_matches_definition() {
        let x: [f64; 18] = std::array::from_fn(|k| ((k * 3 + 2) % 5) as f64 - 2.0);
        let mut out = [0f64; 36];
        imdct_short(&x, &mut out);
        let t = tables();
        let mut want = [0f64; 36];
        for w in 0..3 {
            let y = imdct_direct(&x[w * 6..w * 6 + 6], 12);
            for i in 0..12 {
                want[6 + 6 * w + i] += y[i] * t.short_win[i];
            }
        }
        for i in 0..36 {
            assert!((out[i] - want[i]).abs() < 1e-12, "i {i}");
        }
    }

    #[test]
    fn windows_are_power_complementary() {
        // Princen-Bradley: overlapping halves of consecutive windows sum to one in power, which
        // is what makes block switching transparent.
        let t = tables();
        for i in 0..18 {
            let a = t.long_win[0][i + 18];
            let b = t.long_win[0][i];
            assert!((a * a + b * b - 1.0).abs() < 1e-12);
            // Start window's tail against a short window's head.
            let s = t.long_win[1][18 + i];
            let st = t.long_win[3][i];
            assert!((s * s + st * st - 1.0).abs() < 1e-12);
        }
        for i in 0..6 {
            let a = t.short_win[i];
            let b = t.short_win[i + 6];
            assert!((a * a + b * b - 1.0).abs() < 1e-12);
        }
    }

    #[test]
    fn antialias_coefficients_are_rotations() {
        let t = tables();
        for i in 0..8 {
            assert!((t.cs[i] * t.cs[i] + t.ca[i] * t.ca[i] - 1.0).abs() < 1e-15);
        }
    }
}
