// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The predictor's loop for all coefficients side by side, on aarch64. It computes what
//! `predictor::lpc_steady` does; the compiler does not find it by itself (it takes the sums apart
//! into scalars), and it takes nearly a third off the time of decoding.
//!
//! Why the `unsafe` is sound: the intrinsics need NEON, which every aarch64 target of Rust has,
//! and all but the load work on values; the load reads the four numbers of a borrowed array.

#![allow(unsafe_code)]

use std::arch::aarch64::*;

use crate::predictor::{denhalf, Source};

type V = int32x4_t;

#[inline(always)]
fn load(v: &[i32; 4]) -> V {
    // SAFETY: `v` is four readable numbers.
    unsafe { vld1q_s32(v.as_ptr()) }
}

#[inline(always)]
fn all(v: i32) -> V {
    // SAFETY: see the module; so for the functions below.
    unsafe { vdupq_n_s32(v) }
}

/// The four lanes' sum, wrapping.
#[inline(always)]
fn total(v: V) -> i32 {
    // SAFETY: see the module.
    unsafe { vaddvq_s32(v) }
}

/// For every lane the sum of the lanes before it.
#[inline(always)]
fn sums_before(v: V) -> V {
    // SAFETY: see the module.
    unsafe {
        let zero = vdupq_n_s32(0);
        let one = vextq_s32::<3>(zero, v);
        let two = vaddq_s32(one, vextq_s32::<3>(zero, one));
        vaddq_s32(two, vextq_s32::<2>(zero, two))
    }
}

/// What one residual asks of the coefficients.
struct Step {
    /// `-denshift`: NEON shifts right by shifting left by less than nothing.
    down: V,
    /// For a negative residual all ones and `2^denshift - 1`, otherwise zeros.
    negative: V,
    round: V,
    /// The residual's magnitude.
    left: uint32x4_t,
}

impl Step {
    /// The coefficients `c` moved by one towards the residual's sign where the sum before them
    /// (`carry` and the lanes before, updated) has not used the residual up.
    #[inline(always)]
    fn adapt(&self, c: V, d: V, weight: V, carry: &mut V) -> V {
        // SAFETY: see the module.
        unsafe {
            let term = vshlq_s32(vaddq_s32(vabsq_s32(d), self.round), self.down);
            let term = vmulq_s32(term, weight);
            let before = vaddq_s32(sums_before(term), *carry);
            *carry = vaddq_s32(*carry, vdupq_n_s32(vaddvq_s32(term)));
            let moves = vcltq_u32(vreinterpretq_u32_s32(before), self.left);
            // -1, 0 or 1: comparisons give -1 for true.
            let sign = vreinterpretq_s32_u32(vsubq_u32(vcltzq_s32(d), vcgtzq_s32(d)));
            let step = vsubq_s32(veorq_s32(sign, self.negative), self.negative);
            vaddq_s32(c, vandq_s32(step, vreinterpretq_s32_u32(moves)))
        }
    }
}

/// Samples [`lpc_steady`] needs done before it starts.
pub(crate) const fn start(w: usize) -> usize {
    4 * w + 2
}

/// `predictor::lpc_steady` for up to `4 * W + 1` coefficients, after the first [`start`] samples.
///
/// The newest sample and its coefficient stay in registers of their own, and the vectors hold
/// only what is before it: what is just stored cannot be loaded as part of a vector for a while,
/// and every sample would wait for that. Places for coefficients the order does not have come
/// first; their differences are held at zero, which leaves every sum as it is.
pub(crate) fn lpc_steady<const W: usize>(
    source: &mut impl Source,
    out: &mut [i32],
    coefs: &mut [i16],
    chanbits: u32,
    denshift: u32,
) {
    let mut residuals = *source;
    let places = 4 * W;
    let n = coefs.len();
    let Some((newest_coef, older_coefs)) = coefs.split_first_mut() else {
        return;
    };
    let half = denhalf(denshift);
    let mirror = (1i32 << denshift) - 1;
    let cut = 32 - chanbits;
    let down = all(-(denshift as i32));
    // Oldest first, as the samples lie.
    let first = places - older_coefs.len();
    let mut lanes = [[[0i32; 4]; W]; 3];
    for (k, &coef) in older_coefs.iter().rev().enumerate() {
        let (i, lane) = ((first + k) / 4, (first + k) % 4);
        lanes[0][i][lane] = coef as i32;
        lanes[1][i][lane] = k as i32 + 1;
        lanes[2][i][lane] = -1;
    }
    let [mut c, weight, exists] = lanes.map(|l| l.map(|v| load(&v)));
    let mut c_newest = *newest_coef as i32;
    let mut newest = out.get(places + 1).copied().unwrap_or(0);
    for j in start(W)..out.len() {
        let Some(window) = out.get_mut(j - start(W)..=j) else {
            return;
        };
        // The base of the differences, one before the order's first sample.
        let top = window[places + 1 - n];
        let mut d = [all(0); W];
        let mut sum = all(0);
        for i in 0..W {
            // SAFETY: see the module.
            unsafe {
                let past = load(&window[1..].as_chunks::<4>().0[i]);
                d[i] = vandq_s32(vsubq_s32(past, all(top)), exists[i]);
                sum = vmlaq_s32(sum, c[i], d[i]);
            }
        }
        let d_newest = newest.wrapping_sub(top);
        let sum = total(sum).wrapping_add(c_newest.wrapping_mul(d_newest));
        let residual = residuals.next();
        let v = residual
            .wrapping_add(top)
            .wrapping_add(sum.wrapping_add(half) >> denshift);
        newest = v << cut >> cut;
        window[places + 2] = newest;

        let negative = residual >> 31;
        let step = Step {
            down,
            negative: all(negative),
            round: all(mirror & negative),
            // SAFETY: see the module.
            left: unsafe { vdupq_n_u32(residual.unsigned_abs()) },
        };
        let mut carry = all(0);
        for i in 0..W {
            c[i] = step.adapt(c[i], d[i], weight[i], &mut carry);
        }
        // SAFETY: see the module.
        let before = unsafe { vgetq_lane_s32::<0>(carry) } as u32;
        if before < residual.unsigned_abs() {
            c_newest += (d_newest.signum() ^ negative) - negative;
        }
    }
    *newest_coef = c_newest as i16;
    for (k, coef) in older_coefs.iter_mut().rev().enumerate() {
        let (i, lane) = ((first + k) / 4, (first + k) % 4);
        // SAFETY: see the module; `V` is four `i32` and nothing else.
        let lanes: [i32; 4] = unsafe { std::mem::transmute(c[i]) };
        *coef = lanes[lane] as i16;
    }
    *source = residuals;
}
