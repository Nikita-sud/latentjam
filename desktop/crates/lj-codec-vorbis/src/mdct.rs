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
    tw: Factors,
    fft: Fft,
    /// Spectral values from the front and from the back, then the FFT's output.
    re: Vec<f32>,
    im: Vec<f32>,
    /// The FFT's input.
    early_re: Vec<f32>,
    early_im: Vec<f32>,
    u: Vec<f32>,
}

/// Factors of neighbouring values: cosines and sines.
struct Factors {
    cos: Vec<f32>,
    sin: Vec<f32>,
}

impl Imdct {
    /// `n` is the block size: a power of two, at least 64.
    pub(crate) fn new(n: usize) -> Imdct {
        let m = n / 2;
        let k = n / 4;
        let pi = std::f64::consts::PI;
        let (cos, sin) = (0..k)
            .map(|r| {
                let a = pi * (r as f64 + 0.125) / m as f64;
                (a.cos() as f32, a.sin() as f32)
            })
            .unzip();
        Imdct {
            n,
            tw: Factors { cos, sin },
            fft: Fft::new(k),
            re: vec![0.0; k],
            im: vec![0.0; k],
            early_re: vec![0.0; k],
            early_im: vec![0.0; k],
            u: vec![0.0; m],
        }
    }

    /// `x` holds `N/2` spectral values; `y` receives `N` time samples.
    #[inline(never)]
    pub(crate) fn inverse(&mut self, x: &[f32], y: &mut [f32]) {
        let n = self.n;
        let m = n / 2;
        if x.len() < m || y.len() < n {
            return;
        }
        let (re, im) = (&mut self.re[..], &mut self.im[..]);
        let (cos, sin) = (&self.tw.cos[..], &self.tw.sin[..]);
        part(re, im, &x[..m]);
        pre_twiddle(&mut self.early_re, &mut self.early_im, re, im, cos, sin);
        self.fft.run(&mut self.early_re, &mut self.early_im, re, im);
        // Post-twiddle into the DCT-IV result.
        post_twiddle(re, im, cos, sin);
        join(&mut self.u, re, im);
        // Unfold: y[n] = u[n + M/2], using the extension of u past M.
        let h = m / 2;
        let u = &self.u;
        y[..h].copy_from_slice(&u[h..m]);
        negate_backwards(&mut y[h..h + m], u);
        negate(&mut y[h + m..n], &u[..h]);
    }
}

lj_codecs::widest! {
    /// The pairs of `x`: their first values in order, their second ones from the back.
    #[inline(never)]
    fn part(first: &mut [f32], second: &mut [f32], x: &[f32]) = part_any
}

#[inline(always)]
fn part_any(first: &mut [f32], second: &mut [f32], x: &[f32]) {
    let pairs = x.as_chunks::<2>().0;
    for ((a, b), pair) in first.iter_mut().zip(second.iter_mut().rev()).zip(pairs) {
        [*a, *b] = *pair;
    }
}

lj_codecs::widest! {
    /// What [`part`] took apart, together again.
    #[inline(never)]
    fn join(x: &mut [f32], first: &[f32], second: &[f32]) = join_any
}

#[inline(always)]
fn join_any(x: &mut [f32], first: &[f32], second: &[f32]) {
    let pairs = x.as_chunks_mut::<2>().0;
    for ((pair, &a), &b) in pairs.iter_mut().zip(first).zip(second.iter().rev()) {
        *pair = [a, b];
    }
}

lj_codecs::widest! {
    #[inline(never)]
    fn negate_backwards(to: &mut [f32], from: &[f32]) = negate_backwards_any
}

#[inline(always)]
fn negate_backwards_any(to: &mut [f32], from: &[f32]) {
    for (to, &from) in to.iter_mut().zip(from.iter().rev()) {
        *to = -from;
    }
}

lj_codecs::widest! {
    #[inline(never)]
    fn negate(to: &mut [f32], from: &[f32]) = negate_any
}

#[inline(always)]
fn negate_any(to: &mut [f32], from: &[f32]) {
    for (to, &from) in to.iter_mut().zip(from) {
        *to = -from;
    }
}

lj_codecs::widest! {
    /// `c_r` from `a = X[2r]` and `b = X[M-1-2r]`.
    #[inline(never)]
    fn pre_twiddle(re: &mut [f32], im: &mut [f32], a: &[f32], b: &[f32], cos: &[f32], sin: &[f32]) = pre_twiddle_any
}

#[inline(always)]
fn pre_twiddle_any(re: &mut [f32], im: &mut [f32], a: &[f32], b: &[f32], cos: &[f32], sin: &[f32]) {
    let n = re.len();
    let (im, a, b) = (&mut im[..n], &a[..n], &b[..n]);
    let (cos, sin) = (&cos[..n], &sin[..n]);
    for r in 0..n {
        re[r] = a[r] * cos[r] + b[r] * sin[r];
        im[r] = a[r] * sin[r] - b[r] * cos[r];
    }
}

lj_codecs::widest! {
    /// `W_p` in place of `C_p`.
    #[inline(never)]
    fn post_twiddle(re: &mut [f32], im: &mut [f32], cos: &[f32], sin: &[f32]) = post_twiddle_any
}

#[inline(always)]
fn post_twiddle_any(re: &mut [f32], im: &mut [f32], cos: &[f32], sin: &[f32]) {
    let n = re.len();
    let (im, cos, sin) = (&mut im[..n], &cos[..n], &sin[..n]);
    for p in 0..n {
        let (cr, ci) = (re[p], im[p]);
        re[p] = cr * cos[p] - ci * sin[p];
        im[p] = cr * sin[p] + ci * cos[p];
    }
}

/// Radix-2 decimation-in-time FFT with a positive exponent, unnormalised.
///
/// By the book the input is put in bit-reversed order, then stage after stage joins blocks of 1,
/// 2, 4 .. values. The first stages would have only a few neighbouring butterflies each; but in
/// the input's own order the butterflies of one factor lie side by side, half an array of them
/// in the first stage, a quarter in the second. So the early stages run before the reordering
/// and the late ones after it: the same butterflies on the same values, whose results do not
/// depend on their order, all in long runs. Stages go two at a time, which saves half the
/// loading and storing.
struct Fft {
    /// For each early pair of stages and each block in turn: the factor of its butterflies in
    /// the first stage, then those of its halves in the second.
    early: Vec<Vec<[(f32, f32); 3]>>,
    reverse: Vec<u16>,
    /// The later stages' factors: of the single stage that an odd number of them starts with,
    late_one: Option<Factors>,
    /// and of each two after it: the first stage's, then the second's for the first half of its
    /// butterflies and for the other half.
    late: Vec<[Factors; 3]>,
}

fn reverse_bits(i: usize, bits: usize) -> usize {
    (0..bits).fold(0, |r, b| r | ((i >> b) & 1) << (bits - 1 - b))
}

impl Fft {
    /// `size` is a power of two, 16 to 2048 for the block sizes there are.
    fn new(size: usize) -> Self {
        let bits = size.trailing_zeros() as usize;
        let turns: Vec<(f32, f32)> = (0..size / 2)
            .map(|j| {
                let a = 2.0 * std::f64::consts::PI * j as f64 / size as f64;
                (a.cos() as f32, a.sin() as f32)
            })
            .collect();
        // The factor of butterfly `j` of a block in stage `s`.
        let factor = |s: usize, j: usize| turns[j * (size >> (s + 1))];
        let factors = |s: usize, range: std::ops::Range<usize>| {
            let (cos, sin) = range.map(|j| factor(s, j)).unzip();
            Factors { cos, sin }
        };
        let early = if bits < 6 { 2 } else { 4 };
        let odd = (bits - early) % 2;
        Fft {
            early: (0..early)
                .step_by(2)
                .map(|s| {
                    (0..1usize << s)
                        .map(|block| {
                            [
                                factor(s, reverse_bits(block, s)),
                                factor(s + 1, reverse_bits(2 * block, s + 1)),
                                factor(s + 1, reverse_bits(2 * block + 1, s + 1)),
                            ]
                        })
                        .collect()
                })
                .collect(),
            reverse: (0..size).map(|i| reverse_bits(i, bits) as u16).collect(),
            late_one: (odd == 1).then(|| factors(early, 0..1 << early)),
            late: (early + odd..bits)
                .step_by(2)
                .map(|s| {
                    let n = 1 << s;
                    [
                        factors(s, 0..n),
                        factors(s + 1, 0..n),
                        factors(s + 1, n..2 * n),
                    ]
                })
                .collect(),
        }
    }

    /// Transforms `from_re`/`from_im`, which it uses up, into `re`/`im`.
    fn run(&self, from_re: &mut [f32], from_im: &mut [f32], re: &mut [f32], im: &mut [f32]) {
        for (i, factors) in self.early.iter().enumerate() {
            let block = from_re.len() >> (2 * i);
            for ((r, i), &f) in from_re
                .chunks_exact_mut(block)
                .zip(from_im.chunks_exact_mut(block))
                .zip(factors)
            {
                let ((ra, rb, rc, rd), (ia, ib, ic, id)) = (quarters(r), quarters(i));
                early_pair(ra, rb, rc, rd, ia, ib, ic, id, f);
            }
        }
        reorder(re, im, from_re, from_im, &self.reverse);
        if let Some(f) = &self.late_one {
            let span = f.cos.len();
            for (r, i) in re
                .chunks_exact_mut(2 * span)
                .zip(im.chunks_exact_mut(2 * span))
            {
                let ((ra, rb), (ia, ib)) = (r.split_at_mut(span), i.split_at_mut(span));
                late_single(ra, rb, ia, ib, f);
            }
        }
        for [f, f0, f1] in &self.late {
            let span = f.cos.len();
            for (r, i) in re
                .chunks_exact_mut(4 * span)
                .zip(im.chunks_exact_mut(4 * span))
            {
                let ((ra, rb, rc, rd), (ia, ib, ic, id)) = (quarters(r), quarters(i));
                late_pair(ra, rb, rc, rd, ia, ib, ic, id, [f, f0, f1]);
            }
        }
    }
}

type Quarters<'a> = (&'a mut [f32], &'a mut [f32], &'a mut [f32], &'a mut [f32]);

fn quarters(v: &mut [f32]) -> Quarters<'_> {
    let half = v.len() / 2;
    let (ab, cd) = v.split_at_mut(half);
    let (a, b) = ab.split_at_mut(half / 2);
    let (c, d) = cd.split_at_mut(half / 2);
    (a, b, c, d)
}

// The kernels are functions of their own, with every slice an argument of its own, so that the
// compiler knows the slices to be apart from each other; they cut them to one length first. With
// neither overlap nor bounds to check it makes vector loops of them.

lj_codecs::widest! {
    #[inline(never)]
    fn reorder(re: &mut [f32], im: &mut [f32], from_re: &[f32], from_im: &[f32], order: &[u16]) = reorder_any
}

#[inline(always)]
fn reorder_any(re: &mut [f32], im: &mut [f32], from_re: &[f32], from_im: &[f32], order: &[u16]) {
    let from_im = &from_im[..from_re.len()];
    for ((r, i), &from) in re.iter_mut().zip(im).zip(order) {
        *r = from_re[from as usize];
        *i = from_im[from as usize];
    }
}

lj_codecs::widest! {
    /// Two stages before the reordering: quarters 0 and 2, 1 and 3 meet in the first (factor `f`),
    /// 0 and 1 (`f0`), 2 and 3 (`f1`) in the second.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn early_pair(ra: &mut [f32], rb: &mut [f32], rc: &mut [f32], rd: &mut [f32], ia: &mut [f32], ib: &mut [f32], ic: &mut [f32], id: &mut [f32], f: [(f32, f32); 3]) = early_pair_any
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn early_pair_any(
    ra: &mut [f32],
    rb: &mut [f32],
    rc: &mut [f32],
    rd: &mut [f32],
    ia: &mut [f32],
    ib: &mut [f32],
    ic: &mut [f32],
    id: &mut [f32],
    f: [(f32, f32); 3],
) {
    let [f, f0, f1] = f;
    let n = ra.len();
    let (rb, rc, rd) = (&mut rb[..n], &mut rc[..n], &mut rd[..n]);
    let (ia, ib) = (&mut ia[..n], &mut ib[..n]);
    let (ic, id) = (&mut ic[..n], &mut id[..n]);
    for k in 0..n {
        let (ra0, rc0, ia0, ic0) = butterfly(ra[k], rc[k], ia[k], ic[k], f.0, f.1);
        let (rb0, rd0, ib0, id0) = butterfly(rb[k], rd[k], ib[k], id[k], f.0, f.1);
        (ra[k], rb[k], ia[k], ib[k]) = butterfly(ra0, rb0, ia0, ib0, f0.0, f0.1);
        (rc[k], rd[k], ic[k], id[k]) = butterfly(rc0, rd0, ic0, id0, f1.0, f1.1);
    }
}

lj_codecs::widest! {
    /// One stage after the reordering.
    #[inline(never)]
    fn late_single(ra: &mut [f32], rb: &mut [f32], ia: &mut [f32], ib: &mut [f32], f: &Factors) = late_single_any
}

#[inline(always)]
fn late_single_any(ra: &mut [f32], rb: &mut [f32], ia: &mut [f32], ib: &mut [f32], f: &Factors) {
    let n = ra.len();
    let (rb, ia, ib) = (&mut rb[..n], &mut ia[..n], &mut ib[..n]);
    let (cos, sin) = (&f.cos[..n], &f.sin[..n]);
    for k in 0..n {
        (ra[k], rb[k], ia[k], ib[k]) = butterfly(ra[k], rb[k], ia[k], ib[k], cos[k], sin[k]);
    }
}

lj_codecs::widest! {
    /// Two stages after the reordering: quarters 0 and 1, 2 and 3 meet in the first (factors `f`),
    /// 0 and 2 (`f0`), 1 and 3 (`f1`) in the second.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn late_pair(ra: &mut [f32], rb: &mut [f32], rc: &mut [f32], rd: &mut [f32], ia: &mut [f32], ib: &mut [f32], ic: &mut [f32], id: &mut [f32], f: [&Factors; 3]) = late_pair_any
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn late_pair_any(
    ra: &mut [f32],
    rb: &mut [f32],
    rc: &mut [f32],
    rd: &mut [f32],
    ia: &mut [f32],
    ib: &mut [f32],
    ic: &mut [f32],
    id: &mut [f32],
    f: [&Factors; 3],
) {
    let [f, f0, f1] = f;
    let n = ra.len();
    let (rb, rc, rd) = (&mut rb[..n], &mut rc[..n], &mut rd[..n]);
    let (ia, ib) = (&mut ia[..n], &mut ib[..n]);
    let (ic, id) = (&mut ic[..n], &mut id[..n]);
    let (c, s) = (&f.cos[..n], &f.sin[..n]);
    let (c0, s0) = (&f0.cos[..n], &f0.sin[..n]);
    let (c1, s1) = (&f1.cos[..n], &f1.sin[..n]);
    for k in 0..n {
        let (ra0, rb0, ia0, ib0) = butterfly(ra[k], rb[k], ia[k], ib[k], c[k], s[k]);
        let (rc0, rd0, ic0, id0) = butterfly(rc[k], rd[k], ic[k], id[k], c[k], s[k]);
        (ra[k], rc[k], ia[k], ic[k]) = butterfly(ra0, rc0, ia0, ic0, c0[k], s0[k]);
        (rb[k], rd[k], ib[k], id[k]) = butterfly(rb0, rd0, ib0, id0, c1[k], s1[k]);
    }
}

/// (re a, re b, im a, im b) after one butterfly.
#[inline(always)]
fn butterfly(ra: f32, rb: f32, ia: f32, ib: f32, c: f32, s: f32) -> (f32, f32, f32, f32) {
    let tr = rb * c - ib * s;
    let ti = rb * s + ib * c;
    (ra + tr, ra - tr, ia + ti, ia - ti)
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

    #[test]
    fn long_runs_keep_the_plain_transforms_bits() {
        let mut seed = 7u64;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            seed >> 33
        };
        for bits in 6..=13 {
            let n = 1usize << bits;
            let (mut fast, mut plain) = (Imdct::new(n), Plain::new(n));
            let (mut a, mut b) = (vec![0f32; n], vec![0f32; n]);
            for round in 0..30 {
                let x: Vec<f32> = (0..n / 2)
                    .map(|_| match (round, rnd() % 16) {
                        (0, _) | (_, 0) => 0.0,
                        (1, _) | (_, 1) => -0.0,
                        // The bounds the caller keeps, and values too small to be normal.
                        (_, 2) => 1.0e30,
                        (_, 3) => -1.0e30,
                        (_, 4) => f32::MIN_POSITIVE / 64.0,
                        _ => (rnd() as i32 as f32) * 2f32.powi((rnd() % 60) as i32 - 55),
                    })
                    .collect();
                fast.inverse(&x, &mut a);
                plain.inverse(&x, &mut b);
                for (i, (p, q)) in a.iter().zip(&b).enumerate() {
                    assert_eq!(p.to_bits(), q.to_bits(), "n {n} round {round} at {i}");
                }
            }
        }
    }

    /// The transform stage by stage, as it was first written.
    struct Plain {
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

    impl Plain {
        /// `n` is the block size: a power of two, at least 16.
        fn new(n: usize) -> Plain {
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
            Plain {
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
        fn inverse(&mut self, x: &[f32], y: &mut [f32]) {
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
}
