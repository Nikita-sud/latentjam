// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The inverse MDCT, through a type-IV DCT and a complex FFT of half its size.
//!
//! The phone's FFT is the textbook one: reorder by bit reversal, then stages of butterflies whose
//! distance doubles from 1. Here the same butterflies (the same two inputs, the same factor, the
//! same operations: the same bits) are done in another arrangement. All stages but the last two
//! run before the reordering, where the pairs of a stage lie a power of two apart and a whole
//! block of them has one factor. The reordering itself is a transposition of squares of four by
//! four, and the four rows that come out of one are the ones the last two stages bring together.
//! Two or three stages are done at a time, so that the arrays are gone through few times, and the
//! first two take the coefficients as they come from their own turn.

use std::f64::consts::PI;

use crate::v4::V4;

/// The values, or factors, of four neighbours.
type Four = [f32; 4];
/// Cosine and sine.
type Factor = (f32, f32);

/// Stages done together before the reordering, for each block of the first of them the factors:
/// of the first stage, of the two halves in the second, of the four quarters in the third.
enum Pass {
    Two(Vec<[Factor; 3]>),
    Three(Vec<[Factor; 7]>),
}

/// The inverse MDCT of the standard for `half` coefficients: 2 * half samples,
/// x[n] = scale * sum X[k] cos(pi / half * (n + 1/2 + half/2) * (k + 1/2)).
pub(crate) struct Imdct {
    /// The turn before the transform.
    cos: Vec<Four>,
    sin: Vec<Four>,
    /// The factor of the first two stages' second block (the others are 1).
    second: Factor,
    middle: Vec<Pass>,
    /// Where each square of the last pass comes from.
    reverse: Vec<u16>,
    /// The factors of the last two stages: the first stage's, then the second's for the first
    /// half of its butterflies and for the other half.
    last: Vec<[[Four; 2]; 3]>,
    /// The turn after it.
    post_cos: Vec<Four>,
    post_sin: Vec<Four>,
    early_re: Vec<Four>,
    early_im: Vec<Four>,
    re: Vec<Four>,
    im: Vec<Four>,
    dct: Vec<Four>,
}

fn reverse_bits(i: usize, bits: usize) -> usize {
    (0..bits).fold(0, |r, b| r | ((i >> b) & 1) << (bits - 1 - b))
}

fn fours(n: usize, f: impl Fn(usize) -> f32) -> Vec<Four> {
    (0..n / 4)
        .map(|j| std::array::from_fn(|i| f(4 * j + i)))
        .collect()
}

impl Imdct {
    /// `half` is a power of two, at least 128.
    pub(crate) fn new(half: usize) -> Self {
        let size = half / 2;
        let bits = size.trailing_zeros() as usize;
        assert!(size.is_power_of_two() && bits >= 6);
        // The factor of butterfly `k` of a block in stage `s` after the reordering.
        let factor = |s: usize, k: usize| -> Factor {
            let angle = 2.0 * PI * (k * (size >> (s + 1))) as f64 / size as f64;
            (angle.cos() as f32, angle.sin() as f32)
        };
        // And that of all of block `b` before it.
        let block = |s: usize, b: usize| factor(s, reverse_bits(b, s));
        let mut middle = Vec::new();
        let mut s = 2;
        while s < bits - 2 {
            if (bits - 2 - s) % 2 == 1 {
                middle.push(Pass::Three(
                    (0..1 << s)
                        .map(|b| {
                            [
                                block(s, b),
                                block(s + 1, 2 * b),
                                block(s + 1, 2 * b + 1),
                                block(s + 2, 4 * b),
                                block(s + 2, 4 * b + 1),
                                block(s + 2, 4 * b + 2),
                                block(s + 2, 4 * b + 3),
                            ]
                        })
                        .collect(),
                ));
                s += 3;
            } else {
                middle.push(Pass::Two(
                    (0..1 << s)
                        .map(|b| [block(s, b), block(s + 1, 2 * b), block(s + 1, 2 * b + 1)])
                        .collect(),
                ));
                s += 2;
            }
        }
        let squares = size / 16;
        let last = (0..squares)
            .map(|j| {
                [
                    (bits - 2, 4 * j),
                    (bits - 1, 4 * j),
                    (bits - 1, size / 4 + 4 * j),
                ]
                .map(|(s, k)| {
                    [
                        std::array::from_fn(|i| factor(s, k + i).0),
                        std::array::from_fn(|i| factor(s, k + i).1),
                    ]
                })
            })
            .collect();
        let before = |k: usize| PI * (4 * k + 1) as f64 / (4.0 * half as f64);
        let after = |k: usize| PI * k as f64 / half as f64;
        let none = || vec![[0.0; 4]; size / 4];
        Imdct {
            cos: fours(size, |k| before(k).cos() as f32),
            sin: fours(size, |k| before(k).sin() as f32),
            second: block(1, 1),
            middle,
            reverse: (0..squares)
                .map(|j| reverse_bits(j, bits - 4) as u16)
                .collect(),
            last,
            post_cos: fours(size, |k| after(k).cos() as f32),
            post_sin: fours(size, |k| after(k).sin() as f32),
            early_re: none(),
            early_im: none(),
            re: none(),
            im: none(),
            dct: vec![[0.0; 4]; half / 4],
        }
    }

    /// The type-IV DCT behind the transform, scaled: d[n], of which the 2 * half samples are
    /// d[half/2..], then all of -d backwards, then -d[..half/2].
    pub(crate) fn dct(&mut self, input: &[f32], scale: f32) -> &[f32] {
        self.first(input);
        for pass in &self.middle {
            match pass {
                Pass::Two(factors) => {
                    let n = self.early_re.len() / factors.len();
                    for ((re, im), f) in self
                        .early_re
                        .chunks_exact_mut(n)
                        .zip(self.early_im.chunks_exact_mut(n))
                        .zip(factors)
                    {
                        two_stages(re, im, f);
                    }
                }
                Pass::Three(factors) => {
                    let n = self.early_re.len() / factors.len();
                    for ((re, im), f) in self
                        .early_re
                        .chunks_exact_mut(n)
                        .zip(self.early_im.chunks_exact_mut(n))
                        .zip(factors)
                    {
                        three_stages(re, im, f);
                    }
                }
            }
        }
        self.reorder();
        self.after(scale);
        self.dct.as_flattened()
    }

    /// The turn of the coefficients and the first two stages.
    fn first(&mut self, input: &[f32]) {
        let size = self.re.len();
        let n = size / 4;
        // Eight coefficients each: from the front their even ones count, from the back, where
        // they are taken in reverse, their odd ones.
        let input = &input.as_chunks::<8>().0[..size];
        let (cos, sin) = (&self.cos[..size], &self.sin[..size]);
        let (r0, r1, r2, r3) = quarters(&mut self.early_re);
        let (i0, i1, i2, i3) = quarters(&mut self.early_im);
        let zero = V4::splat(0.0);
        let c = V4::splat(self.second.0);
        for j in 0..n {
            let turned = |k: usize| {
                let (front, back) = (halves(&input[k]), halves(&input[size - 1 - k]));
                let a = front.0.unzip(front.1).0;
                let b = back.0.unzip(back.1).1.reversed();
                let (c, s) = (V4::load(&cos[k]), V4::load(&sin[k]));
                (a.mul(c).add(b.mul(s)), b.mul(c).sub(a.mul(s)))
            };
            let (x0, x1) = (turned(j), turned(j + n));
            let (x2, x3) = (turned(j + 2 * n), turned(j + 3 * n));
            // Butterflies with the factor (1, 0), then (1, 0) and (c, 1): what is multiplied by
            // 1 stays as it is, and what by 0 gives a zero with a sign that counts.
            let one = |a: (V4, V4), b: (V4, V4)| {
                let tr = b.0.add(b.1.mul(zero));
                let ti = b.1.sub(b.0.mul(zero));
                ((a.0.add(tr), a.1.add(ti)), (a.0.sub(tr), a.1.sub(ti)))
            };
            let (x0, x2) = one(x0, x2);
            let (x1, x3) = one(x1, x3);
            let (x0, x1) = one(x0, x1);
            let tr = x3.0.mul(c).add(x3.1);
            let ti = x3.1.mul(c).sub(x3.0);
            x0.0.store(&mut r0[j]);
            x0.1.store(&mut i0[j]);
            x1.0.store(&mut r1[j]);
            x1.1.store(&mut i1[j]);
            x2.0.add(tr).store(&mut r2[j]);
            x2.1.add(ti).store(&mut i2[j]);
            x2.0.sub(tr).store(&mut r3[j]);
            x2.1.sub(ti).store(&mut i3[j]);
        }
    }

    /// The reordering and the last two stages.
    fn reorder(&mut self) {
        let n = self.last.len();
        let (r0, r1, r2, r3) = quarters(&mut self.re);
        let (i0, i1, i2, i3) = quarters(&mut self.im);
        let (r0, r1, r2, r3) = (&mut r0[..n], &mut r1[..n], &mut r2[..n], &mut r3[..n]);
        let (i0, i1, i2, i3) = (&mut i0[..n], &mut i1[..n], &mut i2[..n], &mut i3[..n]);
        let (early_re, early_im) = (&self.early_re[..4 * n], &self.early_im[..4 * n]);
        for (j, (&from, f)) in self.reverse.iter().zip(&self.last).enumerate() {
            let from = from as usize;
            // Lanes and rows of the square change places, and both are in reversed order: 0, 2,
            // 1, 3.
            let square = |v: &[Four]| {
                V4::transposed([
                    V4::load(&v[from]),
                    V4::load(&v[from + 2 * n]),
                    V4::load(&v[from + n]),
                    V4::load(&v[from + 3 * n]),
                ])
            };
            let (r, i) = (square(early_re), square(early_im));
            let f = f.each_ref().map(|[c, s]| (V4::load(c), V4::load(s)));
            let (a, b) = butterfly((r[0], i[0]), (r[2], i[2]), f[0]);
            let (c, d) = butterfly((r[1], i[1]), (r[3], i[3]), f[0]);
            let (a, c) = butterfly(a, c, f[1]);
            let (b, d) = butterfly(b, d, f[2]);
            a.0.store(&mut r0[j]);
            a.1.store(&mut i0[j]);
            b.0.store(&mut r1[j]);
            b.1.store(&mut i1[j]);
            c.0.store(&mut r2[j]);
            c.1.store(&mut i2[j]);
            d.0.store(&mut r3[j]);
            d.1.store(&mut i3[j]);
        }
    }

    /// The turn after the transform: d[2k] is the real part of value k, d[half - 1 - 2k] its
    /// imaginary part.
    fn after(&mut self, scale: f32) {
        let scale = V4::splat(scale);
        let n = self.re.len();
        let (re, im) = (&self.re[..n], &self.im[..n]);
        let (cos, sin) = (&self.post_cos[..n], &self.post_sin[..n]);
        let turned = |k: usize| {
            let (a, b) = (V4::load(&re[k]), V4::load(&im[k]));
            let (c, s) = (V4::load(&cos[k]), V4::load(&sin[k]));
            (
                a.mul(c).add(b.mul(s)).mul(scale),
                b.mul(c).sub(a.mul(s)).neg().mul(scale),
            )
        };
        let (front, back) = self.dct.as_chunks_mut::<2>().0.split_at_mut(n / 2);
        for (k, (front, back)) in front.iter_mut().zip(back.iter_mut().rev()).enumerate() {
            let (low, high) = (turned(k), turned(n - 1 - k));
            store_two(low.0.zip(high.1.reversed()), front);
            store_two(high.0.zip(low.1.reversed()), back);
        }
    }

    /// The 2 * half samples for `half` coefficients.
    pub(crate) fn run(&mut self, input: &[f32], out: &mut [f32], scale: f32) {
        let d = self.dct(input, scale);
        let q = d.len() / 2;
        let (first, rest) = out.split_at_mut(q);
        let (middle, last) = rest.split_at_mut(2 * q);
        first.copy_from_slice(&d[q..]);
        for (o, &d) in middle.iter_mut().zip(d.iter().rev()) {
            *o = -d;
        }
        for (o, &d) in last.iter_mut().zip(d) {
            *o = -d;
        }
    }
}

type Quarters<'a> = (
    &'a mut [Four],
    &'a mut [Four],
    &'a mut [Four],
    &'a mut [Four],
);

fn quarters(v: &mut [Four]) -> Quarters<'_> {
    let half = v.len() / 2;
    let (ab, cd) = v.split_at_mut(half);
    let (a, b) = ab.split_at_mut(half / 2);
    let (c, d) = cd.split_at_mut(half / 2);
    (a, b, c, d)
}

#[inline(always)]
fn halves(v: &[f32; 8]) -> (V4, V4) {
    let (v, _) = v.as_chunks::<4>();
    (V4::load(&v[0]), V4::load(&v[1]))
}

#[inline(always)]
fn store_two(v: (V4, V4), to: &mut [Four; 2]) {
    v.0.store(&mut to[0]);
    v.1.store(&mut to[1]);
}

/// Two complex values (re, im) after one butterfly with the factor (cos, sin).
#[inline(always)]
fn butterfly(a: (V4, V4), b: (V4, V4), f: (V4, V4)) -> ((V4, V4), (V4, V4)) {
    let tr = b.0.mul(f.0).add(b.1.mul(f.1));
    let ti = b.1.mul(f.0).sub(b.0.mul(f.1));
    ((a.0.add(tr), a.1.add(ti)), (a.0.sub(tr), a.1.sub(ti)))
}

#[inline(always)]
fn splat(f: Factor) -> (V4, V4) {
    (V4::splat(f.0), V4::splat(f.1))
}

/// Two stages of one block before the reordering: quarters 0 and 2, 1 and 3 meet in the first, 0
/// and 1, 2 and 3 in the second.
fn two_stages(re: &mut [Four], im: &mut [Four], f: &[Factor; 3]) {
    let n = re.len() / 4;
    let f = f.map(splat);
    let (r0, r1, r2, r3) = quarters(re);
    let (i0, i1, i2, i3) = quarters(im);
    let (r0, r1, r2, r3) = (&mut r0[..n], &mut r1[..n], &mut r2[..n], &mut r3[..n]);
    let (i0, i1, i2, i3) = (&mut i0[..n], &mut i1[..n], &mut i2[..n], &mut i3[..n]);
    for k in 0..n {
        let (a, b) = (load(r0, i0, k), load(r1, i1, k));
        let (c, d) = (load(r2, i2, k), load(r3, i3, k));
        let (a, c) = butterfly(a, c, f[0]);
        let (b, d) = butterfly(b, d, f[0]);
        let (a, b) = butterfly(a, b, f[1]);
        let (c, d) = butterfly(c, d, f[2]);
        store(a, r0, i0, k);
        store(b, r1, i1, k);
        store(c, r2, i2, k);
        store(d, r3, i3, k);
    }
}

/// Three stages of one block before the reordering, by its eighths.
fn three_stages(re: &mut [Four], im: &mut [Four], f: &[Factor; 7]) {
    let n = re.len() / 8;
    let (r, _) = re.split_at_mut(8 * n);
    let (i, _) = im.split_at_mut(8 * n);
    for k in 0..n {
        let x: [_; 8] = std::array::from_fn(|e| load(r, i, k + e * n));
        let g = splat(f[0]);
        let (a, e) = butterfly(x[0], x[4], g);
        let (b, f_) = butterfly(x[1], x[5], g);
        let (c, g_) = butterfly(x[2], x[6], g);
        let (d, h) = butterfly(x[3], x[7], g);
        let g = splat(f[1]);
        let (a, c) = butterfly(a, c, g);
        let (b, d) = butterfly(b, d, g);
        let g = splat(f[2]);
        let (e, g_) = butterfly(e, g_, g);
        let (f_, h) = butterfly(f_, h, g);
        let (a, b) = butterfly(a, b, splat(f[3]));
        let (c, d) = butterfly(c, d, splat(f[4]));
        let (e, f_) = butterfly(e, f_, splat(f[5]));
        let (g_, h) = butterfly(g_, h, splat(f[6]));
        for (e, v) in [a, b, c, d, e, f_, g_, h].into_iter().enumerate() {
            store(v, r, i, k + e * n);
        }
    }
}

#[inline(always)]
fn load(re: &[Four], im: &[Four], k: usize) -> (V4, V4) {
    (V4::load(&re[k]), V4::load(&im[k]))
}

#[inline(always)]
fn store(v: (V4, V4), re: &mut [Four], im: &mut [Four], k: usize) {
    v.0.store(&mut re[k]);
    v.1.store(&mut im[k]);
}
