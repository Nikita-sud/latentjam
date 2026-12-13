// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, celt/pitch.c, celt/pitch.h (the parts the decoder's PLC uses),
// Copyright (c) 2007-2008 CSIRO, Copyright (c) 2007-2009 Xiph.Org Foundation,
// BSD 3-Clause (see COPYING.libopus).

//! Pitch analysis for packet loss concealment (float build, plain C kernels).

use super::lpc::{celt_autocorr, celt_lpc};
use super::mathops::{celt_inner_prod, max32};

/// `xcorr_kernel_c`
pub fn xcorr_kernel(x: &[f32], y: &[f32], sum: &mut [f32; 4], len: usize) {
    let mut xi = 0usize;
    let mut yi = 0usize;
    let mut y_3: f32;
    let mut y_0 = y[yi];
    yi += 1;
    let mut y_1 = y[yi];
    yi += 1;
    let mut y_2 = y[yi];
    yi += 1;
    let mut j = 0usize;
    while j + 3 < len {
        let mut tmp = x[xi];
        xi += 1;
        y_3 = y[yi];
        yi += 1;
        sum[0] += tmp * y_0;
        sum[1] += tmp * y_1;
        sum[2] += tmp * y_2;
        sum[3] += tmp * y_3;
        tmp = x[xi];
        xi += 1;
        y_0 = y[yi];
        yi += 1;
        sum[0] += tmp * y_1;
        sum[1] += tmp * y_2;
        sum[2] += tmp * y_3;
        sum[3] += tmp * y_0;
        tmp = x[xi];
        xi += 1;
        y_1 = y[yi];
        yi += 1;
        sum[0] += tmp * y_2;
        sum[1] += tmp * y_3;
        sum[2] += tmp * y_0;
        sum[3] += tmp * y_1;
        tmp = x[xi];
        xi += 1;
        y_2 = y[yi];
        yi += 1;
        sum[0] += tmp * y_3;
        sum[1] += tmp * y_0;
        sum[2] += tmp * y_1;
        sum[3] += tmp * y_2;
        j += 4;
    }
    let mut y_3 = 0.0f32;
    if j < len {
        j += 1;
        let tmp = x[xi];
        xi += 1;
        y_3 = y[yi];
        yi += 1;
        sum[0] += tmp * y_0;
        sum[1] += tmp * y_1;
        sum[2] += tmp * y_2;
        sum[3] += tmp * y_3;
    } else {
        j += 1;
    }
    if j < len {
        j += 1;
        let tmp = x[xi];
        xi += 1;
        y_0 = y[yi];
        yi += 1;
        sum[0] += tmp * y_1;
        sum[1] += tmp * y_2;
        sum[2] += tmp * y_3;
        sum[3] += tmp * y_0;
    } else {
        j += 1;
    }
    if j < len {
        let tmp = x[xi];
        y_1 = y[yi];
        sum[0] += tmp * y_2;
        sum[1] += tmp * y_3;
        sum[2] += tmp * y_0;
        sum[3] += tmp * y_1;
    }
}

/// `celt_pitch_xcorr_c` (unrolled version, float: no return value).
pub fn celt_pitch_xcorr(x: &[f32], y: &[f32], xcorr: &mut [f32], len: usize, max_pitch: usize) {
    let mut i = 0usize;
    while i + 3 < max_pitch {
        let mut sum = [0.0f32; 4];
        xcorr_kernel(x, &y[i..], &mut sum, len);
        xcorr[i] = sum[0];
        xcorr[i + 1] = sum[1];
        xcorr[i + 2] = sum[2];
        xcorr[i + 3] = sum[3];
        i += 4;
    }
    while i < max_pitch {
        xcorr[i] = celt_inner_prod(x, &y[i..], len);
        i += 1;
    }
}

fn find_best_pitch(
    xcorr: &[f32],
    y: &[f32],
    len: usize,
    max_pitch: usize,
    best_pitch: &mut [i32; 2],
) {
    let mut syy = 1.0f32;
    let mut best_num = [-1.0f32; 2];
    let mut best_den = [0.0f32; 2];
    best_pitch[0] = 0;
    best_pitch[1] = 1;
    for &v in &y[..len] {
        syy += v * v;
    }
    for i in 0..max_pitch {
        if xcorr[i] > 0.0 {
            let mut xcorr16 = xcorr[i];
            xcorr16 *= 1e-12f32;
            let num = xcorr16 * xcorr16;
            if num * best_den[1] > best_num[1] * syy {
                if num * best_den[0] > best_num[0] * syy {
                    best_num[1] = best_num[0];
                    best_den[1] = best_den[0];
                    best_pitch[1] = best_pitch[0];
                    best_num[0] = num;
                    best_den[0] = syy;
                    best_pitch[0] = i as i32;
                } else {
                    best_num[1] = num;
                    best_den[1] = syy;
                    best_pitch[1] = i as i32;
                }
            }
        }
        syy += y[i + len] * y[i + len] - y[i] * y[i];
        syy = max32(1.0, syy);
    }
}

fn celt_fir5(x: &mut [f32], num: &[f32; 5], n: usize) {
    let (num0, num1, num2, num3, num4) = (num[0], num[1], num[2], num[3], num[4]);
    let (mut mem0, mut mem1, mut mem2, mut mem3, mut mem4) =
        (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for v in x.iter_mut().take(n) {
        let mut sum = *v;
        sum += num0 * mem0;
        sum += num1 * mem1;
        sum += num2 * mem2;
        sum += num3 * mem3;
        sum += num4 * mem4;
        mem4 = mem3;
        mem3 = mem2;
        mem2 = mem1;
        mem1 = mem0;
        mem0 = *v;
        *v = sum;
    }
}

/// `pitch_downsample` (float build). `x` holds the channels' buffers (`len` samples each).
pub fn pitch_downsample(x: &[&[f32]], x_lp: &mut [f32], len: usize) {
    let c = x.len();
    let half = len >> 1;
    let x0 = x[0];
    for i in 1..half {
        x_lp[i] = 0.5f32 * (0.5f32 * (x0[2 * i - 1] + x0[2 * i + 1]) + x0[2 * i]);
    }
    x_lp[0] = 0.5f32 * (0.5f32 * x0[1] + x0[0]);
    if c == 2 {
        let x1 = x[1];
        for i in 1..half {
            x_lp[i] += 0.5f32 * (0.5f32 * (x1[2 * i - 1] + x1[2 * i + 1]) + x1[2 * i]);
        }
        x_lp[0] += 0.5f32 * (0.5f32 * x1[1] + x1[0]);
    }
    let mut ac = [0.0f32; 5];
    celt_autocorr(x_lp, &mut ac, None, 0, 4, half);
    ac[0] *= 1.0001f32;
    for (i, a) in ac.iter_mut().enumerate().skip(1) {
        let k = 0.008f32 * i as f32;
        *a -= *a * k * k;
    }
    let mut lpc = [0.0f32; 4];
    celt_lpc(&mut lpc, &ac, 4);
    let mut tmp = 1.0f32;
    for l in lpc.iter_mut() {
        tmp *= 0.9f32;
        *l *= tmp;
    }
    let c1 = 0.8f32;
    let lpc2 = [
        lpc[0] + 0.8f32,
        lpc[1] + c1 * lpc[0],
        lpc[2] + c1 * lpc[1],
        lpc[3] + c1 * lpc[2],
        c1 * lpc[3],
    ];
    celt_fir5(x_lp, &lpc2, half);
}

/// `pitch_search` (float build). Returns the pitch.
pub fn pitch_search(x_lp: &[f32], y: &[f32], len: usize, max_pitch: usize) -> i32 {
    let lag = len + max_pitch;
    let mut best_pitch = [0i32; 2];
    let mut x_lp4 = vec![0.0f32; len >> 2];
    let mut y_lp4 = vec![0.0f32; lag >> 2];
    let mut xcorr = vec![0.0f32; max_pitch >> 1];
    for j in 0..len >> 2 {
        x_lp4[j] = x_lp[2 * j];
    }
    for j in 0..lag >> 2 {
        y_lp4[j] = y[2 * j];
    }
    celt_pitch_xcorr(&x_lp4, &y_lp4, &mut xcorr, len >> 2, max_pitch >> 2);
    find_best_pitch(&xcorr, &y_lp4, len >> 2, max_pitch >> 2, &mut best_pitch);
    for i in 0..max_pitch >> 1 {
        xcorr[i] = 0.0;
        let ii = i as i32;
        if (ii - 2 * best_pitch[0]).abs() > 2 && (ii - 2 * best_pitch[1]).abs() > 2 {
            continue;
        }
        let sum = celt_inner_prod(x_lp, &y[i..], len >> 1);
        xcorr[i] = max32(-1.0, sum);
    }
    find_best_pitch(&xcorr, y, len >> 1, max_pitch >> 1, &mut best_pitch);
    let offset;
    if best_pitch[0] > 0 && best_pitch[0] < (max_pitch as i32 >> 1) - 1 {
        let bp = best_pitch[0] as usize;
        let a = xcorr[bp - 1];
        let b = xcorr[bp];
        let c = xcorr[bp + 1];
        if (c - a) > 0.7f32 * (b - a) {
            offset = 1;
        } else if (a - c) > 0.7f32 * (b - c) {
            offset = -1;
        } else {
            offset = 0;
        }
    } else {
        offset = 0;
    }
    2 * best_pitch[0] - offset
}
