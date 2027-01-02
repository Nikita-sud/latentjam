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
//!
//! All of it is written for a register of any width ([`Lanes`]). Where the four rows a stage
//! brings together are shorter than the register, two blocks, or two squares, are done at once.

use std::f64::consts::PI;

use crate::v4::V4;
use crate::wide::{widest, Lanes};

/// The values, or factors, of four neighbours.
type Four = [f32; 4];
/// Cosine and sine.
type Factor = (f32, f32);

/// Stages done together before the reordering, for each block of the first of them the factors:
/// of the first stage, of the two halves in the second, of the four quarters in the third.
enum Pass {
    Two(Vec<[Factor; 3]>),
    Three(Vec<[Factor; 7]>),
    /// Two stages of blocks whose quarters are one [`Four`] each. Of every two blocks, for the
    /// registers that hold a four of both: each of the three factors' cosine and sine.
    TwoShort(Vec<[Factor; 3]>, Vec<[[[Four; 2]; 2]; 3]>),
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
                let factors: Vec<[Factor; 3]> = (0..1 << s)
                    .map(|b| [block(s, b), block(s + 1, 2 * b), block(s + 1, 2 * b + 1)])
                    .collect();
                s += 2;
                middle.push(if s == bits - 2 {
                    let pairs = factors.as_chunks::<2>().0.iter();
                    let pairs = pairs.map(|[a, b]| {
                        std::array::from_fn(|i| {
                            [[[a[i].0; 4], [b[i].0; 4]], [[a[i].1; 4], [b[i].1; 4]]]
                        })
                    });
                    let pairs = pairs.collect();
                    Pass::TwoShort(factors, pairs)
                } else {
                    Pass::Two(factors)
                });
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
        transform(self, input, scale);
        self.dct.as_flattened()
    }

    /// The turn of the coefficients and the first two stages.
    #[inline(always)]
    fn first<V: Lanes>(&mut self, input: &[f32]) {
        // Two blocks of coefficients each: from the front their even ones count, from the back,
        // where they are taken in reverse, their odd ones.
        let (cos, sin) = (blocks::<V>(&self.cos), blocks::<V>(&self.sin));
        let size = cos.len();
        let n = size / 4;
        let input = &V::blocks(input).0.as_chunks::<2>().0[..size];
        let (cos, sin) = (&cos[..size], &sin[..size]);
        let (r0, r1, r2, r3) = quarters(blocks_mut::<V>(&mut self.early_re), n);
        let (i0, i1, i2, i3) = quarters(blocks_mut::<V>(&mut self.early_im), n);
        let zero = V::splat(0.0);
        let c = V::splat(self.second.0);
        for j in 0..n {
            let (x0, x1) = (
                turned::<V>(input, cos, sin, j),
                turned::<V>(input, cos, sin, j + n),
            );
            let (x2, x3) = (
                turned::<V>(input, cos, sin, j + 2 * n),
                turned::<V>(input, cos, sin, j + 3 * n),
            );
            // Butterflies with the factor (1, 0), then (1, 0) and (c, 1).
            let (x0, x2) = plain_butterfly(x0, x2, zero);
            let (x1, x3) = plain_butterfly(x1, x3, zero);
            let (x0, x1) = plain_butterfly(x0, x1, zero);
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
    #[inline(always)]
    // The constant is the width's, which no chunk can be typed by.
    #[allow(clippy::chunks_exact_to_as_chunks)]
    fn reorder<V: Lanes>(&mut self) {
        let n = self.last.len();
        let (e0, e1, e2, e3) = quarters(&mut self.early_re, n);
        let (g0, g1, g2, g3) = quarters(&mut self.early_im, n);
        let size = n / V::FOURS;
        let (r0, r1, r2, r3) = quarters(blocks_mut::<V>(&mut self.re), size);
        let (i0, i1, i2, i3) = quarters(blocks_mut::<V>(&mut self.im), size);
        let from = self.reverse.chunks_exact(V::FOURS);
        let last = self.last.chunks_exact(V::FOURS);
        for (j, (from, f)) in (0..size).zip(from.zip(last)) {
            let from = |i: usize| from[i] as usize;
            // Lanes and rows of the square change places, and both are in reversed order: 0, 2,
            // 1, 3.
            let r = V::transposed([
                V::gather(|i| &e0[from(i)]),
                V::gather(|i| &e2[from(i)]),
                V::gather(|i| &e1[from(i)]),
                V::gather(|i| &e3[from(i)]),
            ]);
            let i = V::transposed([
                V::gather(|i| &g0[from(i)]),
                V::gather(|i| &g2[from(i)]),
                V::gather(|i| &g1[from(i)]),
                V::gather(|i| &g3[from(i)]),
            ]);
            let f = [
                (V::gather(|i| &f[i][0][0]), V::gather(|i| &f[i][0][1])),
                (V::gather(|i| &f[i][1][0]), V::gather(|i| &f[i][1][1])),
                (V::gather(|i| &f[i][2][0]), V::gather(|i| &f[i][2][1])),
            ];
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
    #[inline(always)]
    fn after<V: Lanes>(&mut self, scale: f32) {
        let scale = V::splat(scale);
        let (re, im) = (blocks::<V>(&self.re), blocks::<V>(&self.im));
        let (cos, sin) = (blocks::<V>(&self.post_cos), blocks::<V>(&self.post_sin));
        let n = re.len();
        let (re, im, cos, sin) = (&re[..n], &im[..n], &cos[..n], &sin[..n]);
        let dct = blocks_mut::<V>(&mut self.dct).as_chunks_mut::<2>().0;
        let (front, back) = dct.split_at_mut(n / 2);
        for (k, (front, back)) in front.iter_mut().zip(back.iter_mut().rev()).enumerate() {
            let low = turned_back::<V>((re, im), (cos, sin), k, scale);
            let high = turned_back::<V>((re, im), (cos, sin), n - 1 - k, scale);
            let v = low.0.zip(high.1.reversed());
            v.0.store(&mut front[0]);
            v.1.store(&mut front[1]);
            let v = high.0.zip(low.1.reversed());
            v.0.store(&mut back[0]);
            v.1.store(&mut back[1]);
        }
    }

    /// The 2 * half samples for `half` coefficients.
    pub(crate) fn run(&mut self, input: &[f32], out: &mut [f32], scale: f32) {
        unfold(self.dct(input, scale), out);
    }
}

widest!(
    /// A window's samples from its transform, which is half as long: the others mirror it.
    fn unfold(d: &[f32], out: &mut [f32]) = unfold_in
);

#[inline(always)]
fn unfold_in<V: Lanes>(d: &[f32], out: &mut [f32]) {
    let d = V::blocks(d).0;
    let q = d.len() / 2;
    let (first, rest) = V::blocks_mut(out).0.split_at_mut(q);
    let (middle, last) = rest.split_at_mut(2 * q);
    first.copy_from_slice(&d[q..]);
    for (o, d) in middle.iter_mut().zip(d.iter().rev()) {
        V::load(d).neg().reversed().store(o);
    }
    for (o, d) in last.iter_mut().zip(d) {
        V::load(d).neg().store(o);
    }
}

widest!(fn transform(t: &mut Imdct, input: &[f32], scale: f32) = transform_in);

/// See [`Imdct::dct`], which has the result in `t.dct`.
#[inline(always)]
fn transform_in<V: Lanes>(t: &mut Imdct, input: &[f32], scale: f32) {
    t.first::<V>(input);
    let (re, im) = (&mut t.early_re[..], &mut t.early_im[..]);
    for pass in &t.middle {
        match pass {
            Pass::TwoShort(_, factors) if V::FOURS == 2 => {
                for ((re, im), f) in re
                    .as_chunks_mut::<8>()
                    .0
                    .iter_mut()
                    .zip(im.as_chunks_mut::<8>().0)
                    .zip(factors)
                {
                    two_short_stages::<V>(re, im, f);
                }
            }
            Pass::Two(factors) | Pass::TwoShort(factors, _) => {
                let n = re.len() / factors.len();
                let blocks = re.chunks_exact_mut(n).zip(im.chunks_exact_mut(n));
                for ((re, im), f) in blocks.zip(factors) {
                    two_stages::<V>(re, im, f);
                }
            }
            Pass::Three(factors) => {
                let n = re.len() / factors.len();
                let blocks = re.chunks_exact_mut(n).zip(im.chunks_exact_mut(n));
                for ((re, im), f) in blocks.zip(factors) {
                    if n < 8 * V::FOURS {
                        // Only in a transform of 256, which is none of AAC's.
                        three_stages::<V4>(re, im, f);
                    } else {
                        three_stages::<V>(re, im, f);
                    }
                }
            }
        }
    }
    t.reorder::<V>();
    t.after::<V>(scale);
}

#[inline(always)]
fn blocks<V: Lanes>(v: &[Four]) -> &[V::Block] {
    V::blocks(v.as_flattened()).0
}

#[inline(always)]
fn blocks_mut<V: Lanes>(v: &mut [Four]) -> &mut [V::Block] {
    V::blocks_mut(v.as_flattened_mut()).0
}

/// `v` in four parts of `n`.
#[inline(always)]
fn quarters<T>(v: &mut [T], n: usize) -> (&mut [T], &mut [T], &mut [T], &mut [T]) {
    let (ab, cd) = v[..4 * n].split_at_mut(2 * n);
    let (a, b) = ab.split_at_mut(n);
    let (c, d) = cd.split_at_mut(n);
    // Said once more, for the compiler: `n` each.
    (&mut a[..n], &mut b[..n], &mut c[..n], &mut d[..n])
}

// What handles registers is in functions that are always inlined, not in closures: one the compiler
// left as a function of its own would not be compiled for the wide ones.

/// Block `k` of the values before the first stage.
#[inline(always)]
fn turned<V: Lanes>(
    input: &[[V::Block; 2]],
    cos: &[V::Block],
    sin: &[V::Block],
    k: usize,
) -> (V, V) {
    let ([a, b], [d, e]) = (&input[k], &input[input.len() - 1 - k]);
    let a = V::load(a).unzip(V::load(b)).0;
    let b = V::load(d).unzip(V::load(e)).1.reversed();
    let (c, s) = (V::load(&cos[k]), V::load(&sin[k]));
    (a.mul(c).add(b.mul(s)), b.mul(c).sub(a.mul(s)))
}

/// Block `k` of the values after the last stage.
#[inline(always)]
fn turned_back<V: Lanes>(
    (re, im): (&[V::Block], &[V::Block]),
    (cos, sin): (&[V::Block], &[V::Block]),
    k: usize,
    scale: V,
) -> (V, V) {
    let (a, b) = (V::load(&re[k]), V::load(&im[k]));
    let (c, s) = (V::load(&cos[k]), V::load(&sin[k]));
    (
        a.mul(c).add(b.mul(s)).mul(scale),
        b.mul(c).sub(a.mul(s)).neg().mul(scale),
    )
}

/// A butterfly with the factor (1, 0): what is multiplied by 1 stays as it is, and what by 0
/// gives a zero with a sign that counts.
#[inline(always)]
fn plain_butterfly<V: Lanes>(a: (V, V), b: (V, V), zero: V) -> ((V, V), (V, V)) {
    let tr = b.0.add(b.1.mul(zero));
    let ti = b.1.sub(b.0.mul(zero));
    ((a.0.add(tr), a.1.add(ti)), (a.0.sub(tr), a.1.sub(ti)))
}

/// Two complex values (re, im) after one butterfly with the factor (cos, sin).
#[inline(always)]
fn butterfly<V: Lanes>(a: (V, V), b: (V, V), f: (V, V)) -> ((V, V), (V, V)) {
    let tr = b.0.mul(f.0).add(b.1.mul(f.1));
    let ti = b.1.mul(f.0).sub(b.0.mul(f.1));
    ((a.0.add(tr), a.1.add(ti)), (a.0.sub(tr), a.1.sub(ti)))
}

#[inline(always)]
fn splat<V: Lanes>(f: Factor) -> (V, V) {
    (V::splat(f.0), V::splat(f.1))
}

/// Two stages of one block before the reordering: quarters 0 and 2, 1 and 3 meet in the first, 0
/// and 1, 2 and 3 in the second.
#[inline(always)]
fn quarters_meet<V: Lanes>([a, b, c, d]: [(V, V); 4], f: [(V, V); 3]) -> [(V, V); 4] {
    let (a, c) = butterfly(a, c, f[0]);
    let (b, d) = butterfly(b, d, f[0]);
    let (a, b) = butterfly(a, b, f[1]);
    let (c, d) = butterfly(c, d, f[2]);
    [a, b, c, d]
}

/// See [`quarters_meet`].
#[inline(always)]
fn two_stages<V: Lanes>(re: &mut [Four], im: &mut [Four], f: &[Factor; 3]) {
    let (re, im) = (blocks_mut::<V>(re), blocks_mut::<V>(im));
    let n = re.len() / 4;
    let f = [splat(f[0]), splat(f[1]), splat(f[2])];
    let (r0, r1, r2, r3) = quarters(re, n);
    let (i0, i1, i2, i3) = quarters(im, n);
    for k in 0..n {
        let (a, b) = (load(r0, i0, k), load(r1, i1, k));
        let (c, d) = (load(r2, i2, k), load(r3, i3, k));
        let [a, b, c, d] = quarters_meet::<V>([a, b, c, d], f);
        store(a, r0, i0, k);
        store(b, r1, i1, k);
        store(c, r2, i2, k);
        store(d, r3, i3, k);
    }
}

/// [`two_stages`] of two blocks of four fours side by side.
#[inline(always)]
fn two_short_stages<V: Lanes>(re: &mut [Four; 8], im: &mut [Four; 8], f: &[[[Four; 2]; 2]; 3]) {
    #[inline(always)]
    fn both<V: Lanes>(re: &[Four; 8], im: &[Four; 8], q: usize) -> (V, V) {
        (V::gather(|i| &re[q + 4 * i]), V::gather(|i| &im[q + 4 * i]))
    }
    #[inline(always)]
    fn factor<V: Lanes>([c, s]: &[[Four; 2]; 2]) -> (V, V) {
        (V::gather(|i| &c[i]), V::gather(|i| &s[i]))
    }
    let x = [
        both(re, im, 0),
        both(re, im, 1),
        both(re, im, 2),
        both(re, im, 3),
    ];
    let y = quarters_meet::<V>(x, [factor(&f[0]), factor(&f[1]), factor(&f[2])]);
    let ((re, re_last), (im, im_last)) = (re.split_at_mut(4), im.split_at_mut(4));
    for (q, y) in y.into_iter().enumerate() {
        y.0.scatter(&mut re[q], &mut re_last[q]);
        y.1.scatter(&mut im[q], &mut im_last[q]);
    }
}

/// Three stages of one block before the reordering, by its eighths.
#[inline(always)]
fn three_stages<V: Lanes>(re: &mut [Four], im: &mut [Four], f: &[Factor; 7]) {
    let (re, im) = (blocks_mut::<V>(re), blocks_mut::<V>(im));
    let n = re.len() / 8;
    let (r, _) = re.split_at_mut(8 * n);
    let (i, _) = im.split_at_mut(8 * n);
    for k in 0..n {
        let x: [(V, V); 8] = [
            load(r, i, k),
            load(r, i, k + n),
            load(r, i, k + 2 * n),
            load(r, i, k + 3 * n),
            load(r, i, k + 4 * n),
            load(r, i, k + 5 * n),
            load(r, i, k + 6 * n),
            load(r, i, k + 7 * n),
        ];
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
fn load<V: Lanes>(re: &[V::Block], im: &[V::Block], k: usize) -> (V, V) {
    (V::load(&re[k]), V::load(&im[k]))
}

#[inline(always)]
fn store<V: Lanes>(v: (V, V), re: &mut [V::Block], im: &mut [V::Block], k: usize) {
    v.0.store(&mut re[k]);
    v.1.store(&mut im[k]);
}
