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
    /// cos(pi/18 (m + 1/2)(k + 1/2)), m-major.
    dct18: [f64; 324],
    /// cos(pi/6 (m + 1/2)(k + 1/2)).
    dct6: [f64; 36],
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
        let mut dct18 = [0f64; 324];
        for m in 0..18 {
            for k in 0..18 {
                dct18[m * 18 + k] = (PI / 18.0 * (m as f64 + 0.5) * (k as f64 + 0.5)).cos();
            }
        }
        let mut dct6 = [0f64; 36];
        for m in 0..6 {
            for k in 0..6 {
                dct6[m * 6 + k] = (PI / 6.0 * (m as f64 + 0.5) * (k as f64 + 0.5)).cos();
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
        let row = &t.dct18[m * 18..m * 18 + 18];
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
            let row = &t.dct6[m * 6..m * 6 + 6];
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

#[cfg(test)]
mod tests {
    use super::*;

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
        let x: Vec<f64> = (0..18).map(|k| ((k * 5 + 1) % 7) as f64 - 3.0).collect();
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
        let x: Vec<f64> = (0..18).map(|k| ((k * 3 + 2) % 5) as f64 - 2.0).collect();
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
