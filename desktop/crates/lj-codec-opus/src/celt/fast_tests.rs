// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The fast forms of the reference's loops against the loops themselves (`plain`): equal bit for
//! bit, over every size in use, odd lengths and extreme values.

use super::cwrs::{cwrsi, pvq_v};
use super::decoder::comb_filter;
use super::mathops::isqrt32;
use super::mdct::clt_mdct_backward;
use super::plain;
use super::tables::WINDOW120;
use super::vq::exp_rotation1;

/// xorshift64*
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 8
    }
    fn below(&mut self, n: usize) -> usize {
        self.next() as usize % n
    }
    /// Values of every size, zeros of both signs and denormals among them.
    fn float(&mut self) -> f32 {
        match self.below(16) {
            0 => 0.0,
            1 => -0.0,
            2 => f32::MIN_POSITIVE / 8.0,
            3 => -1.0e30,
            _ => (self.next() as i32 as f32) * 2.0f32.powi(self.below(60) as i32 - 50),
        }
    }
    fn floats(&mut self, n: usize) -> Vec<f32> {
        (0..n).map(|_| self.float()).collect()
    }
}

fn same(a: &[f32], b: &[f32]) {
    assert_eq!(a.len(), b.len());
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        assert_eq!(x.to_bits(), y.to_bits(), "at {i}: {x} {y}");
    }
}

#[test]
fn the_inverse_mdct_keeps_the_references_bits() {
    let mut r = Rng(1);
    for shift in 0..4 {
        let n2 = 960 >> shift;
        for stride in [1, 2, 4, 8] {
            for round in 0..40 {
                let mut input = r.floats(stride * n2);
                match round {
                    0 => input.fill(0.0),
                    1 => input.fill(-0.0),
                    2..6 => {
                        input.fill(0.0);
                        let at = r.below(n2);
                        input[at * stride] = 1.0;
                    }
                    _ => {}
                }
                let mut a = r.floats(n2 + 120);
                let mut b = a.clone();
                clt_mdct_backward(&input, &mut a, &WINDOW120, 120, shift, stride);
                plain::clt_mdct_backward(&input, &mut b, &WINDOW120, 120, shift, stride);
                same(&a, &b);
            }
        }
    }
}

#[test]
fn the_rotation_keeps_the_references_bits() {
    let mut r = Rng(2);
    for len in 1..=176 {
        for stride in 1..=14 {
            let mut a = r.floats(len + 3);
            let mut b = a.clone();
            let angle = r.below(1000) as f32 / 1000.0;
            let (c, s) = (
                angle.cos(),
                if r.below(2) == 0 { 1.0 } else { -1.0 } * angle.sin(),
            );
            exp_rotation1(&mut a, len, stride, c, s);
            plain::exp_rotation1(&mut b, len, stride, c, s);
            same(&a, &b);
        }
    }
}

#[test]
fn a_codeword_gives_the_references_pulses() {
    let mut r = Rng(3);
    for n in 2..=176i32 {
        for k in 1..=128i32 {
            // The pairs whose codewords fit 32 bits, which are the ones the pulse cache allows.
            let bits: f64 = (1..=n.min(k))
                .map(|j| ((n + k - j) as f64 * 2.0 / j as f64).log2())
                .sum();
            if (n.min(k) > 13 && bits > 31.0) || (n.min(k) > 14) {
                continue;
            }
            let count = pvq_v(n, k);
            if count < 2 {
                continue;
            }
            let every = count <= 600;
            for i in 0..if every { count } else { 200 } {
                let i = match i {
                    _ if every => i,
                    0 => 0,
                    1 => count - 1,
                    _ => r.next() as u32 % count,
                };
                let (mut a, mut b) = ([0i32; 176], [0i32; 176]);
                let x = cwrsi(n, k, i, &mut a[..n as usize]);
                let y = plain::cwrsi(n, k, i, &mut b[..n as usize]);
                assert_eq!(x.to_bits(), y.to_bits(), "{n} {k} {i}");
                assert_eq!(a, b, "{n} {k} {i}");
            }
        }
    }
}

#[test]
fn the_comb_filter_keeps_the_references_bits() {
    let mut r = Rng(4);
    for round in 0..3000 {
        let period = |r: &mut Rng| {
            let top = [20, 80, 1022][r.below(3)];
            r.below(top) as i32
        };
        let (t0, t1) = (period(&mut r), period(&mut r));
        let t1 = if round % 5 == 0 { t0 } else { t1 };
        let gain = |r: &mut Rng| r.below(9) as f32 * 0.09375;
        let (g0, g1) = (gain(&mut r), gain(&mut r));
        let g1 = if round % 5 == 0 { g0 } else { g1 };
        let (s0, s1) = (r.below(3) as i32, r.below(3) as i32);
        let n = [120, 121, 240, 840, 7][r.below(5)];
        let overlap = if n < 120 { 0 } else { [0, 120][r.below(2)] };
        let x = 1030;
        // In place, or well apart as in concealment.
        let y = if round % 3 == 0 { x + n + 8 } else { x };
        let mut a = r.floats(y + n + 8);
        let mut b = a.clone();
        let w = &WINDOW120;
        comb_filter(&mut a, y, x, t0, t1, n, g0, g1, s0, s1, w, overlap);
        plain::comb_filter(&mut b, y, x, t0, t1, n, g0, g1, s0, s1, w, overlap);
        same(&a, &b);
    }
}

#[test]
fn the_whole_square_root_is_the_references() {
    let mut r = Rng(5);
    for g in 0..=65535u32 {
        for v in [g * g, (g * g).wrapping_sub(1), g * g + 2 * g] {
            assert_eq!(isqrt32(v), plain::isqrt32(v), "{v}");
        }
    }
    for _ in 0..200_000 {
        let v = r.next() as u32;
        assert_eq!(isqrt32(v), plain::isqrt32(v), "{v}");
    }
}
