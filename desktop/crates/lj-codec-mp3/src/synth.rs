// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The polyphase synthesis filterbank all three layers end with (ISO/IEC 11172-3 Annex A,
//! figure A.2): 32 subband samples in, 32 PCM samples out, with a 1024-value history. The
//! matrixing step is a 32-point DCT-II computed with Lee's even/odd split, in `f64`.

use std::sync::OnceLock;

/// The synthesis window D[0..=256] of 11172-3 Table B.3, in units of 2^-16 (every entry of
/// the table is an integer multiple of 2^-16 given to nine decimals). The other half follows
/// from the window's symmetry, see [`window`]. Lines break where the sign pattern flips: the
/// prototype lowpass is D times (-1)^(i / 64), so a correct table is smooth across them once
/// that is undone (checked by `analysis_then_synthesis_reconstructs`).
const WINDOW_HALF: [i32; 257] = [
    0, -1, -1, -1, -1, -1, -1, -2, -2, -2, -2, -3, -3, -4, -4, -5, -5, -6, -7, -7, -8, -9, -10,
    -11, -13, -14, -16, -17, -19, -21, -24, -26, //
    -29, -31, -35, -38, -41, -45, -49, -53, -58, -63, -68, -73, -79, -85, -91, -97, -104, -111,
    -117, -125, -132, -139, -147, -154, -161, -169, -176, -183, -190, -196, -202, -208, //
    213, 218, 222, 225, 227, 228, 228, 227, 224, 221, 215, 208, 200, 189, 177, 163, 146, 127, 106,
    83, 57, 29, -2, -36, -72, -111, -153, -197, -244, -294, -347, -401, //
    -459, -519, -581, -645, -711, -779, -848, -919, -991, -1064, -1137, -1210, -1283, -1356, -1428,
    -1498, -1567, -1634, -1698, -1759, -1817, -1870, -1919, -1962, -2001, -2032, -2057, -2075,
    -2085, -2087, -2080, -2063, //
    2037, 2000, 1952, 1893, 1822, 1739, 1644, 1535, 1414, 1280, 1131, 970, 794, 605, 402, 185, -45,
    -288, -545, -814, -1095, -1388, -1692, -2006, -2330, -2663, -3004, -3351, -3705, -4063, -4425,
    -4788, //
    -5153, -5517, -5879, -6237, -6589, -6935, -7271, -7597, -7910, -8209, -8491, -8755, -8998,
    -9219, -9416, -9585, -9727, -9838, -9916, -9959, -9966, -9935, -9863, -9750, -9592, -9389,
    -9139, -8840, -8492, -8092, -7640, -7134, //
    6574, 5959, 5288, 4561, 3776, 2935, 2037, 1082, 70, -998, -2122, -3300, -4533, -5818, -7154,
    -8540, -9975, -11455, -12980, -14548, -16155, -17799, -19478, -21189, -22929, -24694, -26482,
    -28289, -30112, -31947, -33791, -35640, //
    -37489, -39336, -41176, -43006, -44821, -46617, -48390, -50137, -51853, -53534, -55178, -56778,
    -58333, -59838, -61289, -62684, -64019, -65290, -66494, -67629, -68692, -69679, -70590, -71420,
    -72169, -72835, -73415, -73908, -74313, -74630, -74856, -74992, 75038,
];

/// The full 512-entry window. The prototype filter is symmetric about entry 256; the table's
/// sign convention makes D[512 - i] = -D[i] except at multiples of 64, where the signs agree.
pub(crate) fn window() -> &'static [f64; 512] {
    static W: OnceLock<[f64; 512]> = OnceLock::new();
    W.get_or_init(|| {
        let mut d = [0f64; 512];
        for (i, &v) in WINDOW_HALF.iter().enumerate() {
            d[i] = v as f64 / 65536.0;
        }
        for i in 257..512 {
            let m = 512 - i;
            d[i] = if m % 64 == 0 { d[m] } else { -d[m] };
        }
        d
    })
}

/// Lee's factors 1 / (2 cos((2i + 1) pi / 2N)) for N = 32, 16, 8, 4, 2, stored back to back.
fn lee_factors() -> &'static [f64; 62] {
    static F: OnceLock<[f64; 62]> = OnceLock::new();
    F.get_or_init(|| {
        let mut f = [0f64; 62];
        let mut at = 0;
        let mut n = 32;
        while n >= 2 {
            for i in 0..n / 2 {
                let a = std::f64::consts::PI * (2 * i + 1) as f64 / (2 * n) as f64;
                f[at + i] = 0.5 / a.cos();
            }
            at += n / 2;
            n /= 2;
        }
        f
    })
}

/// Offset of size `n`'s factors in [`lee_factors`].
fn factor_offset(n: usize) -> usize {
    match n {
        32 => 0,
        16 => 16,
        8 => 24,
        4 => 28,
        _ => 30,
    }
}

/// DCT-II: `out[k] = sum x[i] cos(pi (2i + 1) k / 2N)`, N a power of two up to 32.
pub(crate) fn dct2(x: &[f64], out: &mut [f64]) {
    let n = x.len();
    if n == 1 {
        out[0] = x[0];
        return;
    }
    let h = n / 2;
    let f = &lee_factors()[factor_offset(n)..];
    let mut even = [0f64; 16];
    let mut odd = [0f64; 16];
    for i in 0..h {
        let a = x[i];
        let b = x[n - 1 - i];
        even[i] = a + b;
        odd[i] = (a - b) * f[i];
    }
    let mut ge = [0f64; 16];
    let mut go = [0f64; 16];
    dct2(&even[..h], &mut ge[..h]);
    dct2(&odd[..h], &mut go[..h]);
    for k in 0..h {
        out[2 * k] = ge[k];
        let next = if k + 1 < h { go[k + 1] } else { 0.0 };
        out[2 * k + 1] = go[k] + next;
    }
}

/// One channel's synthesis state.
#[derive(Clone)]
pub(crate) struct Synth {
    /// The V history twice over, so a 1024-value window never wraps.
    v: Vec<f64>,
    /// Where V[0] (the newest 64 values) sits.
    off: usize,
}

impl Default for Synth {
    fn default() -> Self {
        Synth {
            v: vec![0.0; 2048],
            off: 0,
        }
    }
}

impl Synth {
    pub(crate) fn reset(&mut self) {
        self.v.iter_mut().for_each(|x| *x = 0.0);
        self.off = 0;
    }

    /// Turns 32 subband samples into 32 PCM samples.
    pub(crate) fn run(&mut self, s: &[f64; 32], out: &mut [f64]) {
        let mut x = [0f64; 32];
        dct2(s, &mut x);
        self.off = (self.off + 1024 - 64) % 1024;
        let off = self.off;
        // V[i] = sum_k cos((16 + i)(2k + 1) pi / 64) s[k] = X[16 + i], extended past 31 with
        // X[32] = 0, X[64 - m] = -X[m] and X[m + 64] = -X[m].
        let mut nv = [0f64; 64];
        nv[..16].copy_from_slice(&x[16..32]);
        nv[16] = 0.0;
        for i in 17..49 {
            nv[i] = -x[48 - i];
        }
        for i in 49..64 {
            nv[i] = -x[i - 48];
        }
        self.v[off..off + 64].copy_from_slice(&nv);
        self.v[off + 1024..off + 1088].copy_from_slice(&nv);
        let d = window();
        let v = &self.v[off..off + 1024];
        for (j, o) in out.iter_mut().enumerate().take(32) {
            let mut acc = 0.0;
            for a in 0..8 {
                acc += v[128 * a + j] * d[64 * a + j];
                acc += v[128 * a + 96 + j] * d[64 * a + 32 + j];
            }
            *o = acc;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    #[test]
    fn fast_dct_matches_definition() {
        for n in [1usize, 2, 4, 8, 16, 32] {
            let x: Vec<f64> = (0..n).map(|i| ((i * 7 + 3) % 11) as f64 - 5.0).collect();
            let mut out = vec![0.0; n];
            dct2(&x, &mut out);
            for (k, &o) in out.iter().enumerate() {
                let want: f64 = (0..n)
                    .map(|i| x[i] * (PI * (2 * i + 1) as f64 * k as f64 / (2 * n) as f64).cos())
                    .sum();
                assert!((o - want).abs() < 1e-12, "n {n} k {k}: {o} vs {want}");
            }
        }
    }

    /// The synthesis written exactly as the standard's flow chart: shift V by 64, matrix with
    /// N[i][k], build U from V, window, sum.
    struct Direct {
        v: Vec<f64>,
    }
    impl Direct {
        fn run(&mut self, s: &[f64; 32]) -> [f64; 32] {
            self.v.copy_within(0..960, 64);
            for (i, v) in self.v.iter_mut().enumerate().take(64) {
                *v = (0..32)
                    .map(|k| ((16 + i) as f64 * (2 * k + 1) as f64 * PI / 64.0).cos() * s[k])
                    .sum();
            }
            let mut u = [0f64; 512];
            for i in 0..8 {
                for j in 0..32 {
                    u[i * 64 + j] = self.v[i * 128 + j];
                    u[i * 64 + 32 + j] = self.v[i * 128 + 96 + j];
                }
            }
            let d = window();
            let mut out = [0f64; 32];
            for (j, o) in out.iter_mut().enumerate() {
                *o = (0..16).map(|i| u[j + 32 * i] * d[j + 32 * i]).sum();
            }
            out
        }
    }

    #[test]
    fn matches_the_flow_chart() {
        let mut fast = Synth::default();
        let mut direct = Direct { v: vec![0.0; 1024] };
        let mut seed = 12345u64;
        for _ in 0..40 {
            let mut s = [0f64; 32];
            for v in s.iter_mut() {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                *v = ((seed >> 33) as f64 / (1u64 << 31) as f64) - 0.5;
            }
            let mut a = [0f64; 32];
            fast.run(&s, &mut a);
            let b = direct.run(&s);
            for j in 0..32 {
                assert!((a[j] - b[j]).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn window_shape() {
        let d = window();
        assert_eq!(d[0], 0.0);
        assert!((d[256] - 1.144989014).abs() < 5e-10);
        // The largest magnitude is the centre.
        let peak = d.iter().fold(0f64, |m, &x| m.max(x.abs()));
        assert_eq!(peak, d[256]);
        for i in 1..256 {
            assert_eq!(d[512 - i].abs(), d[i].abs());
        }
    }

    /// The analysis filterbank of 11172-3 Annex C (window C = D / 32) followed by this
    /// synthesis must give back the input, delayed by 481 samples, within the filterbank's
    /// design ripple. A wrong window entry or sign shows up here.
    #[test]
    fn analysis_then_synthesis_reconstructs() {
        let d = window();
        let mut x = vec![0f64; 512];
        let mut synth = Synth::default();
        let n = 32 * 400;
        let input: Vec<f64> = (0..n)
            .map(|t| {
                let t = t as f64;
                0.4 * (t * 0.031).sin() + 0.3 * (t * 0.91).sin() + 0.2 * (t * 2.7).cos()
            })
            .collect();
        let mut output = Vec::with_capacity(n);
        for block in input.chunks(32) {
            for i in (32..512).rev() {
                x[i] = x[i - 32];
            }
            for (i, &smp) in block.iter().enumerate() {
                x[31 - i] = smp;
            }
            let mut y = [0f64; 64];
            for (i, yv) in y.iter_mut().enumerate() {
                *yv = (0..8).map(|j| d[i + 64 * j] / 32.0 * x[i + 64 * j]).sum();
            }
            let mut s = [0f64; 32];
            for (k, sv) in s.iter_mut().enumerate() {
                *sv = (0..64)
                    .map(|i| ((2 * k + 1) as f64 * (i as f64 - 16.0) * PI / 64.0).cos() * y[i])
                    .sum();
            }
            let mut out = [0f64; 32];
            synth.run(&s, &mut out);
            output.extend_from_slice(&out);
        }
        let delay = 481;
        let mut worst = 0f64;
        for t in 2000..n - 1000 {
            worst = worst.max((output[t] - input[t - delay]).abs());
        }
        assert!(worst < 1e-4, "reconstruction error {worst}");
    }
}
