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

fn exp_rotation1(x: &mut [f32], len: usize, stride: usize, c: f32, s: f32) {
    let ms = -s;
    if len > stride {
        for i in 0..len - stride {
            let x1 = x[i];
            let x2 = x[i + stride];
            x[i + stride] = c * x2 + s * x1;
            x[i] = c * x1 + ms * x2;
        }
    }
    let start = len as isize - 2 * stride as isize - 1;
    let mut i = start;
    while i >= 0 {
        let iu = i as usize;
        let x1 = x[iu];
        let x2 = x[iu + stride];
        x[iu + stride] = c * x2 + s * x1;
        x[iu] = c * x1 + ms * x2;
        i -= 1;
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
    for i in 0..n {
        x[i] = g * iy[i] as f32;
    }
}

fn extract_collapse_mask(iy: &[i32], n: usize, b: usize) -> u32 {
    if b <= 1 {
        return 1;
    }
    let n0 = n / b;
    let mut mask = 0u32;
    for i in 0..b {
        let mut tmp = 0i32;
        for j in 0..n0 {
            tmp |= iy[i * n0 + j];
        }
        mask |= ((tmp != 0) as u32) << i;
    }
    mask
}

/// `alg_unquant`
pub fn alg_unquant(
    x: &mut [f32],
    n: usize,
    k: i32,
    spread: i32,
    b: usize,
    dec: &mut RangeDecoder,
    gain: f32,
) -> u32 {
    let mut iy = [0i32; 176];
    let ryy = decode_pulses(&mut iy[..n], n as i32, k, dec);
    normalise_residual(&iy, x, n, ryy, gain);
    exp_rotation(x, n, -1, b, k, spread);
    extract_collapse_mask(&iy, n, b)
}

/// `renormalise_vector`
pub fn renormalise_vector(x: &mut [f32], n: usize, gain: f32) {
    let e = EPSILON + celt_inner_prod(x, x, n);
    let g = celt_rsqrt(e) * gain;
    for v in x.iter_mut().take(n) {
        *v *= g;
    }
}
