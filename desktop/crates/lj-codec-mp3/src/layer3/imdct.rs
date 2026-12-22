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

use crate::pair::{zip, Lanes, Pair};

/// The outputs m of the long blocks' DCT-IV in the order [`long_block`] keeps them, so that both
/// halves of the windowed block come out of whole registers, forwards and backwards.
const ORDER: [usize; 18] = [9, 10, 11, 12, 13, 14, 15, 16, 8, 7, 6, 5, 4, 3, 2, 1, 17, 0];

struct Tables {
    /// cos(pi/18 (m + 1/2)(k + 1/2)) as `[k][i]` with m = `ORDER[i]`: what input k adds to each
    /// output.
    dct18: [[f64; 18]; 18],
    /// cos(pi/6 (m + 1/2)(k + 1/2)) as `[k][m]`.
    dct6: [[f64; 6]; 6],
    /// Long windows for block types 0, 1 and 3 (index 2 unused), for even and for odd subbands, with the signs of the DCT-IV's extension and of
    /// the frequency inversion in the factors: what [`long_block`] multiplies by.
    signed_win: [[[f64; 36]; 4]; 2],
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
        for (i, m) in ORDER.into_iter().enumerate() {
            for k in 0..18 {
                dct18[k][i] = (PI / 18.0 * (m as f64 + 0.5) * (k as f64 + 0.5)).cos();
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
        let signed_win = [0, 1].map(|odd| {
            long_win.map(|w| {
                std::array::from_fn(|i| {
                    let extended = i >= 9;
                    let inverted = odd == 1 && i % 2 == 1;
                    if extended != inverted {
                        -w[i]
                    } else {
                        w[i]
                    }
                })
            })
        });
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
            signed_win,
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
        let (below, above) = xr.split_at_mut(sb * 18);
        let below = &mut below[sb * 18 - 8..];
        for i in (0..8).step_by(2) {
            let (cs, ca) = (Pair::read(&t.cs[i..]), Pair::read(&t.ca[i..]));
            let lo = Pair::read(&below[6 - i..]).reversed();
            let hi = Pair::read(&above[i..]);
            let v = lo.mul(cs).sub(hi.mul(ca));
            v.reversed().write(&mut below[6 - i..]);
            hi.mul(cs).add(lo.mul(ca)).write(&mut above[i..]);
        }
    }
}

/// One subband of long blocks: the 36-point IMDCT of `x`, windowed; its first half plus the
/// overlap replaces `x`, its second half becomes the overlap.
///
/// The DCT-IV goes by its definition: every output is the sum of its products in the order of
/// the inputs, all outputs side by side, sixteen of them in registers of `L` and two in a pair.
#[inline(always)]
fn long_block<L: Lanes>(
    x: &mut [f64; 18],
    overlap: &mut [f64; 18],
    columns: &[[f64; 18]; 18],
    w: &[f64; 36],
) {
    // As many registers as sixteen lanes take: `half` of them for each half of the block.
    let mut y = [L::splat(0.0); 8];
    let half = 8 / L::N;
    let mut ends = Pair::splat(0.0);
    for (&v, column) in x.iter().zip(columns) {
        let lanes = L::splat(v);
        for i in 0..2 * half {
            y[i] = y[i].add(lanes.mul(L::read(&column[i * L::N..])));
        }
        ends = ends.add(Pair::splat(v).mul(Pair::read(&column[16..])));
    }
    let [last, first] = zip(ends, ends);
    let (rising, falling) = w.split_at(18);
    // y[9..=16], y[17] twice, y[16..=9]: the signs are in the window.
    for i in 0..half {
        let (a, b) = (i * L::N, 10 + i * L::N);
        let v = y[i].mul(L::read(&rising[a..]));
        v.add(L::read(&overlap[a..])).write(&mut x[a..]);
        let v = y[half - 1 - i].reversed().mul(L::read(&rising[b..]));
        v.add(L::read(&overlap[b..])).write(&mut x[b..]);
    }
    let v = last.mul(Pair::read(&rising[8..]));
    v.add(Pair::read(&overlap[8..])).write(&mut x[8..]);
    // y[8..=1], y[0] twice, y[1..=8].
    for i in 0..half {
        let (a, b) = (i * L::N, 10 + i * L::N);
        let v = y[half + i].mul(L::read(&falling[a..]));
        v.write(&mut overlap[a..]);
        let v = y[2 * half - 1 - i].reversed().mul(L::read(&falling[b..]));
        v.write(&mut overlap[b..]);
    }
    let v = first.mul(Pair::read(&falling[8..]));
    v.write(&mut overlap[8..]);
}

/// The 6-point DCT-IV by its definition, like the long blocks' one.
#[inline(always)]
fn dct6(x: &[f64; 6], columns: &[[f64; 6]; 6]) -> [f64; 6] {
    let mut y = [Pair::splat(0.0); 3];
    for (&v, column) in x.iter().zip(columns) {
        for i in 0..3 {
            y[i] = y[i].add(Pair::splat(v).mul(Pair::read(&column[2 * i..])));
        }
    }
    let mut out = [0f64; 6];
    for i in 0..3 {
        y[i].write(&mut out[2 * i..]);
    }
    out
}

/// Three 12-point IMDCTs of interleaved coefficients (`x[w * 6 + k]`), windowed and overlapped
/// into the 36-sample block layout of a short block.
fn imdct_short(x: &[f64; 18], out: &mut [f64; 36]) {
    let t = tables();
    *out = [0.0; 36];
    for (w, xw) in x.as_chunks::<6>().0.iter().enumerate() {
        let y = dct6(xw, &t.dct6);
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
/// frequency inversion (every other output of the odd subbands changes its sign). `xr` holds
/// long subbands in frequency order and short subbands reordered as `[sb * 18 + w * 6 + k]`.
/// Subbands below `long_sbs` use long transforms (`block_type` 2 means the normal window there);
/// `active` subbands may be nonzero, the rest only flush the overlap. The result replaces `xr`,
/// as `[sb * 18 + slot]`.
///
/// `overlap` is kept already inverted, so the inversion costs nothing: -(a + b) and (-a) + (-b)
/// are the same number. Only a zero may have the other sign than the plain formulas give it,
/// and the synthesis gives the same samples for either (see `synth::sums`).
pub(crate) fn hybrid(
    xr: &mut [f64; 576],
    overlap: &mut [f64; 576],
    block_type: u8,
    long_sbs: usize,
    active: usize,
) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: the processor has AVX2, which is all the function asks for.
        unsafe { hybrid_avx2(xr, overlap, block_type, long_sbs, active) };
        return;
    }
    hybrid_with::<Pair>(xr, overlap, block_type, long_sbs, active);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn hybrid_avx2(
    xr: &mut [f64; 576],
    overlap: &mut [f64; 576],
    block_type: u8,
    long_sbs: usize,
    active: usize,
) {
    hybrid_with::<crate::pair::Quad>(xr, overlap, block_type, long_sbs, active);
}

#[inline(always)]
fn hybrid_with<L: Lanes>(
    xr: &mut [f64; 576],
    overlap: &mut [f64; 576],
    block_type: u8,
    long_sbs: usize,
    active: usize,
) {
    let t = tables();
    let long_type = if block_type == 2 { 0 } else { block_type & 3 } as usize;
    let long_sbs = if block_type == 2 { long_sbs } else { 32 };
    let subbands = xr.as_chunks_mut::<18>().0.iter_mut();
    let overlaps = overlap.as_chunks_mut::<18>().0.iter_mut();
    for (sb, (x, ov)) in subbands.zip(overlaps).enumerate() {
        if sb >= active {
            // Zero input: the output is the stored overlap and the new overlap is zero.
            *x = *ov;
            *ov = [0.0; 18];
        } else if sb < long_sbs {
            long_block::<L>(x, ov, &t.dct18, &t.signed_win[sb % 2][long_type]);
        } else {
            let mut block = [0f64; 36];
            imdct_short(x, &mut block);
            if sb % 2 == 1 {
                for [_, odd] in block.as_chunks_mut::<2>().0 {
                    *odd = -*odd;
                }
            }
            for i in 0..18 {
                x[i] = block[i] + ov[i];
                ov[i] = block[18 + i];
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
        use super::super::{tables, ORDER};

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

        /// The window without the signs [`super::super::long_block`] wants in it.
        pub(crate) fn long_window(block_type: usize) -> [f64; 36] {
            tables().signed_win[0][block_type].map(f64::abs)
        }

        /// 36-point IMDCT of 18 coefficients, windowed for `block_type` (0, 1 or 3).
        fn imdct36(x: &[f64], block_type: usize, out: &mut [f64; 36]) {
            let t = tables();
            let mut y = [0f64; 18];
            for (m, ym) in y.iter_mut().enumerate() {
                let at = ORDER.iter().position(|&o| o == m).unwrap();
                let row = &t.dct18.map(|c| c[at]);
                let mut acc = 0.0;
                for k in 0..18 {
                    acc += x[k] * row[k];
                }
                *ym = acc;
            }
            let w = &long_window(block_type);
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
        let mut ov = [[0f64; 576]; 3];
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
            let [oa, oc, ob] = &mut ov;
            let mut c = a;
            hybrid(&mut a, oa, bt, long_sbs, active);
            // What `hybrid` falls back to where there is no AVX2.
            hybrid_with::<Pair>(&mut c, oc, bt, long_sbs, active);
            plain::hybrid(&mut b, ob, bt, long_sbs, active);
            // Adding +0 makes a -0 a +0 and changes nothing else.
            let bits = |v: &[f64; 576]| v.map(|v| (v + 0.0).to_bits());
            assert!(bits(&a) == bits(&b), "round {round}: output");
            assert!(bits(&c) == bits(&b), "round {round}: output without AVX2");
            let mut inverted = *ob;
            for sb in inverted.as_chunks_mut::<36>().0 {
                for [_, odd] in sb[18..].as_chunks_mut::<2>().0 {
                    *odd = -*odd;
                }
            }
            assert!(bits(oa) == bits(&inverted), "round {round}: overlap");
            assert!(
                bits(oc) == bits(&inverted),
                "round {round}: overlap without AVX2"
            );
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
            let (mut out, mut overlap) = (x, [0f64; 18]);
            long_block::<Pair>(&mut out, &mut overlap, &t.dct18, &t.signed_win[0][bt]);
            for (i, v) in out.iter().chain(&overlap).enumerate() {
                assert!(
                    (v - want[i] * plain::long_window(bt)[i]).abs() < 1e-12,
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
        let [normal, start, stop] = [0, 1, 3].map(plain::long_window);
        for i in 0..18 {
            let a = normal[i + 18];
            let b = normal[i];
            assert!((a * a + b * b - 1.0).abs() < 1e-12);
            // Start window's tail against a short window's head.
            let s = start[18 + i];
            let st = stop[i];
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
