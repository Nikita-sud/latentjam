// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The inverse MDCT in O(N log N): a DCT-IV of N/2 points computed with one complex FFT of
//! N/4 points, then unfolded to N outputs by the DCT-IV's symmetries.
//!
//! With `M = N/2` spectral values `X[k]`, the output is
//! `y[n] = sum_k X[k] cos(pi/M (n + 1/2 + M/2)(k + 1/2))`, `n = 0..N-1`, with no scale factor.
//!
//! Derivation (our own): let `u[m] = sum_k X[k] cos(pi/M (m + 1/2)(k + 1/2))` (DCT-IV). Then
//! `y[n] = u[n + M/2]`, and `u` extends by `u[2M-1-m] = -u[m]` and `u[m+2M] = -u[m]`. Pairing
//! `X[2r]` with `X[M-1-2r]` gives, with `K = M/2` and `t_r = exp(i pi (r + 1/8) / M)`:
//! `c_r = (X[2r] - i X[M-1-2r]) t_r`, `C = sum_r c_r exp(+2 pi i p r / K)`, `W_p = C_p t_p`,
//! and then `u[2p] = Re W_p`, `u[M-1-2p] = Im W_p`.

/// One transform size.
pub(crate) struct Imdct {
    n: usize,
    /// `t_r` for `r` in `0..N/4`.
    tw: Vec<(f32, f32)>,
    /// `exp(+2 pi i j / K)` for `j` in `0..K/2`.
    fft_tw: Vec<(f32, f32)>,
    bitrev: Vec<u32>,
    re: Vec<f32>,
    im: Vec<f32>,
    u: Vec<f32>,
}

impl Imdct {
    /// `n` is the block size: a power of two, at least 16.
    pub(crate) fn new(n: usize) -> Imdct {
        let m = n / 2;
        let k = n / 4;
        let pi = std::f64::consts::PI;
        let tw = (0..k)
            .map(|r| {
                let a = pi * (r as f64 + 0.125) / m as f64;
                (a.cos() as f32, a.sin() as f32)
            })
            .collect();
        let fft_tw = (0..k / 2)
            .map(|j| {
                let a = 2.0 * pi * j as f64 / k as f64;
                (a.cos() as f32, a.sin() as f32)
            })
            .collect();
        let bits = k.trailing_zeros();
        let bitrev = (0..k as u32)
            .map(|i| {
                if bits == 0 {
                    0
                } else {
                    i.reverse_bits() >> (32 - bits)
                }
            })
            .collect();
        Imdct {
            n,
            tw,
            fft_tw,
            bitrev,
            re: vec![0.0; k],
            im: vec![0.0; k],
            u: vec![0.0; m],
        }
    }

    /// `x` holds `N/2` spectral values; `y` receives `N` time samples.
    pub(crate) fn inverse(&mut self, x: &[f32], y: &mut [f32]) {
        let n = self.n;
        let m = n / 2;
        let k = n / 4;
        if x.len() < m || y.len() < n {
            return;
        }
        // Pre-twiddle straight into bit-reversed order.
        for r in 0..k {
            let a = x[2 * r];
            let b = x[m - 1 - 2 * r];
            let (tc, ts) = self.tw[r];
            let d = self.bitrev[r] as usize;
            self.re[d] = a * tc + b * ts;
            self.im[d] = a * ts - b * tc;
        }
        fft_inplace(&mut self.re, &mut self.im, &self.fft_tw);
        // Post-twiddle into the DCT-IV result.
        for p in 0..k {
            let (cr, ci) = (self.re[p], self.im[p]);
            let (tc, ts) = self.tw[p];
            self.u[2 * p] = cr * tc - ci * ts;
            self.u[m - 1 - 2 * p] = cr * ts + ci * tc;
        }
        // Unfold: y[n] = u[n + M/2], using the extension of u past M.
        let h = m / 2;
        let u = &self.u;
        y[..h].copy_from_slice(&u[h..m]);
        for (i, v) in y[h..h + m].iter_mut().enumerate() {
            *v = -u[m - 1 - i];
        }
        for (i, v) in y[h + m..n].iter_mut().enumerate() {
            *v = -u[i];
        }
    }
}

/// Radix-2 decimation-in-time FFT with a positive exponent, unnormalised; input already in
/// bit-reversed order.
fn fft_inplace(re: &mut [f32], im: &mut [f32], tw: &[(f32, f32)]) {
    let k = re.len();
    let mut size = 2;
    while size <= k {
        let half = size / 2;
        let step = k / size;
        for start in (0..k).step_by(size) {
            let (lo_re, hi_re) = re[start..start + size].split_at_mut(half);
            let (lo_im, hi_im) = im[start..start + size].split_at_mut(half);
            for j in 0..half {
                let (wc, ws) = tw[j * step];
                let (xr, xi) = (hi_re[j], hi_im[j]);
                let tr = xr * wc - xi * ws;
                let ti = xr * ws + xi * wc;
                hi_re[j] = lo_re[j] - tr;
                hi_im[j] = lo_im[j] - ti;
                lo_re[j] += tr;
                lo_im[j] += ti;
            }
        }
        size *= 2;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The O(N^2) definition, in f64.
    pub(crate) fn naive(x: &[f64], n: usize) -> Vec<f64> {
        let m = n / 2;
        let pi = std::f64::consts::PI;
        (0..n)
            .map(|i| {
                (0..m)
                    .map(|k| {
                        x[k] * (pi / m as f64
                            * (i as f64 + 0.5 + m as f64 / 2.0)
                            * (k as f64 + 0.5))
                            .cos()
                    })
                    .sum()
            })
            .collect()
    }

    #[test]
    fn matches_the_definition() {
        let mut seed = 99u64;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((seed >> 11) as f64 / (1u64 << 53) as f64) * 2.0 - 1.0
        };
        for bits in 6..=13 {
            let n = 1usize << bits;
            let x: Vec<f64> = (0..n / 2).map(|_| rnd()).collect();
            let xf: Vec<f32> = x.iter().map(|&v| v as f32).collect();
            let mut t = Imdct::new(n);
            let mut y = vec![0f32; n];
            t.inverse(&xf, &mut y);
            let want = naive(&xf.iter().map(|&v| v as f64).collect::<Vec<_>>(), n);
            let scale = (n as f64).sqrt();
            let worst = y
                .iter()
                .zip(&want)
                .map(|(&a, &b)| (a as f64 - b).abs())
                .fold(0.0, f64::max);
            // f32 rounding grows like sqrt(N) log N relative to the output's size.
            assert!(worst < 1e-5 * scale * bits as f64, "n {n}: worst {worst}");
        }
    }

    #[test]
    fn single_coefficient_is_a_cosine() {
        let n = 256;
        let mut x = vec![0f32; n / 2];
        x[3] = 1.0;
        let mut t = Imdct::new(n);
        let mut y = vec![0f32; n];
        t.inverse(&x, &mut y);
        for (i, &v) in y.iter().enumerate() {
            let w = (std::f64::consts::PI / 128.0 * (i as f64 + 0.5 + 64.0) * 3.5).cos();
            assert!((v as f64 - w).abs() < 1e-5, "{i}");
        }
    }
}
