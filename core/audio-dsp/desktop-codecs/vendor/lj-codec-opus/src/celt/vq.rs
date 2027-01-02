// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, celt/vq.c (decoder side),
// Copyright (c) 2007-2008 CSIRO, Copyright (c) 2007-2009 Xiph.Org Foundation,
// BSD 3-Clause (see COPYING.libopus).

//! PVQ dequantisation: pulses to a unit-norm vector, spreading rotation, renormalisation.

use super::cwrs::decode_pulses;
use super::mathops::{celt_cos_norm, celt_inner_prod, celt_rsqrt, EPSILON};
use crate::range::RangeDecoder;

pub const SPREAD_NONE: i32 = 0;
pub const SPREAD_AGGRESSIVE: i32 = 3;

/// `exp_rotation1`: each value is turned with the one `stride` after it, going up, then going
/// down again. `len` values of `x` are used.
pub(crate) fn exp_rotation1(x: &mut [f32], len: usize, stride: usize, c: f32, s: f32) {
    let ms = -s;
    let x = &mut x[..len];
    if len <= stride {
        return;
    }
    if stride == 1 {
        // Every step takes the result of the one before: it stays in a register.
        let mut x1 = x[0];
        for i in 1..len {
            let x2 = x[i];
            x[i - 1] = c * x1 + ms * x2;
            x1 = c * x2 + s * x1;
        }
        x[len - 1] = x1;
        if len < 3 {
            return;
        }
        let mut x2 = x[len - 2];
        for i in (0..len - 2).rev() {
            let x1 = x[i];
            x[i + 1] = c * x2 + s * x1;
            x2 = c * x1 + ms * x2;
        }
        x[0] = x2;
        return;
    }
    // Steps less than `stride` apart do not meet: they go side by side.
    let mut at = 0;
    while at + stride < len {
        let count = stride.min(len - stride - at);
        let (a, b) = x[at..].split_at_mut(stride);
        turn(&mut a[..count], &mut b[..count], c, s, ms);
        at += stride;
    }
    let mut end = (len + 1).saturating_sub(2 * stride + 1);
    while end > 0 {
        let from = end.saturating_sub(stride);
        let (a, b) = x[from..].split_at_mut(stride);
        turn(&mut a[..end - from], &mut b[..end - from], c, s, ms);
        end = from;
    }
}

#[inline(always)]
fn turn(a: &mut [f32], b: &mut [f32], c: f32, s: f32, ms: f32) {
    for (a, b) in a.iter_mut().zip(b) {
        let (x1, x2) = (*a, *b);
        *b = c * x2 + s * x1;
        *a = c * x1 + ms * x2;
    }
}

/// `exp_rotation`
pub fn exp_rotation(x: &mut [f32], len0: usize, dir: i32, stride: usize, k: i32, spread: i32) {
    const SPREAD_FACTOR: [i32; 3] = [15, 10, 5];
    if 2 * k >= len0 as i32 || spread == SPREAD_NONE {
        return;
    }
    let factor = SPREAD_FACTOR[(spread - 1) as usize];
    let gain = (1.0f32 * len0 as f32) / ((len0 as i32 + factor * k) as f32);
    let theta = 0.5f32 * (gain * gain);
    let c = celt_cos_norm(theta);
    let s = celt_cos_norm(1.0f32 - theta);
    let mut stride2 = 0usize;
    if len0 >= 8 * stride {
        stride2 = 1;
        while (stride2 * stride2 + stride2) * stride + (stride >> 2) < len0 {
            stride2 += 1;
        }
    }
    let len = len0 / stride;
    for i in 0..stride {
        let xs = &mut x[i * len..];
        if dir < 0 {
            if stride2 != 0 {
                exp_rotation1(xs, len, stride2, s, c);
            }
            exp_rotation1(xs, len, 1, c, s);
        } else {
            exp_rotation1(xs, len, 1, c, -s);
            if stride2 != 0 {
                exp_rotation1(xs, len, stride2, s, -c);
            }
        }
    }
}

fn normalise_residual(iy: &[i32], x: &mut [f32], n: usize, ryy: f32, gain: f32) {
    let g = celt_rsqrt(ryy) * gain;
    for (x, &y) in x[..n].iter_mut().zip(&iy[..n]) {
        *x = g * y as f32;
    }
}

fn extract_collapse_mask(iy: &[i32], n: usize, b: usize) -> u32 {
    if b <= 1 {
        return 1;
    }
    let n0 = n / b;
    let mut mask = 0u32;
    for i in 0..b {
        let tmp = iy[i * n0..(i + 1) * n0].iter().fold(0, |all, y| all | y);
        mask |= ((tmp != 0) as u32) << i;
    }
    mask
}

/// `alg_unquant`. `iy` is room for the pulses.
pub fn alg_unquant(
    x: &mut [f32],
    n: usize,
    k: i32,
    spread: i32,
    b: usize,
    dec: &mut RangeDecoder,
    gain: f32,
    iy: &mut [i32; 176],
) -> u32 {
    let ryy = decode_pulses(&mut iy[..n], n as i32, k, dec);
    normalise_residual(iy, x, n, ryy, gain);
    exp_rotation(x, n, -1, b, k, spread);
    extract_collapse_mask(iy, n, b)
}

/// `renormalise_vector`
pub fn renormalise_vector(x: &mut [f32], n: usize, gain: f32) {
    let e = EPSILON + celt_inner_prod(x, x, n);
    let g = celt_rsqrt(e) * gain;
    for v in x.iter_mut().take(n) {
        *v *= g;
    }
}
