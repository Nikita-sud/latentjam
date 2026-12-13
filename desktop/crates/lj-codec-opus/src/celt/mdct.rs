// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, celt/mdct.c, celt/mdct.h,
// Copyright (c) 2007-2008 CSIRO, Copyright (c) 2007-2008 Xiph.Org Foundation,
// BSD 3-Clause (see COPYING.libopus).

//! Inverse MDCT (`clt_mdct_backward_c`) with TDAC windowing, float build.

use super::kiss_fft::{opus_fft_impl, FFT_STATES};
use super::tables::MDCT_TWIDDLES960;

/// Size of the largest MDCT of the static mode (`mdct.n`).
pub const MDCT_N: usize = 1920;

/// `clt_mdct_backward_c`. Reads `input[0], input[stride], ...` (N/2 coefficients) and writes
/// `out[0 .. overlap/2 + N/2 + ...]`, with the windowed overlap at the start of `out`.
pub fn clt_mdct_backward(
    input: &[f32],
    out: &mut [f32],
    window: &[f32],
    overlap: usize,
    shift: usize,
    stride: usize,
) {
    let mut n = MDCT_N;
    let mut trig_off = 0usize;
    for _ in 0..shift {
        n >>= 1;
        trig_off += n;
    }
    let trig = &MDCT_TWIDDLES960[trig_off..];
    let n2 = n >> 1;
    let n4 = n >> 2;
    let ho = overlap >> 1;

    // Pre-rotate, stored straight in bit-reversed order.
    {
        let bitrev = FFT_STATES[shift].bitrev;
        let yp = &mut out[ho..];
        let mut xp1 = 0usize;
        let mut xp2 = stride * (n2 - 1);
        for i in 0..n4 {
            let rev = bitrev[i] as usize;
            let yr = input[xp2] * trig[i] + input[xp1] * trig[n4 + i];
            let yi = input[xp1] * trig[i] - input[xp2] * trig[n4 + i];
            yp[2 * rev + 1] = yr;
            yp[2 * rev] = yi;
            xp1 += 2 * stride;
            xp2 = xp2.wrapping_sub(2 * stride);
        }
    }

    opus_fft_impl(&FFT_STATES[shift], &mut out[ho..ho + n2]);

    // Post-rotate and de-shuffle from both ends at once.
    {
        let y = &mut out[ho..];
        let mut p0 = 0usize;
        let mut p1 = n2 - 2;
        for i in 0..(n4 + 1) >> 1 {
            let re = y[p0 + 1];
            let im = y[p0];
            let t0 = trig[i];
            let t1 = trig[n4 + i];
            let yr = re * t0 + im * t1;
            let yi = re * t1 - im * t0;
            let re = y[p1 + 1];
            let im = y[p1];
            y[p0] = yr;
            y[p1 + 1] = yi;
            let t0 = trig[n4 - i - 1];
            let t1 = trig[n2 - i - 1];
            let yr = re * t0 + im * t1;
            let yi = re * t1 - im * t0;
            y[p1] = yr;
            y[p0 + 1] = yi;
            p0 += 2;
            p1 = p1.wrapping_sub(2);
        }
    }

    // Mirror on both sides for TDAC.
    {
        let mut xp1 = overlap.wrapping_sub(1);
        let mut yp1 = 0usize;
        let mut wp1 = 0usize;
        let mut wp2 = overlap.wrapping_sub(1);
        for _ in 0..overlap / 2 {
            let x1 = out[xp1];
            let x2 = out[yp1];
            out[yp1] = window[wp2] * x2 - window[wp1] * x1;
            out[xp1] = window[wp1] * x2 + window[wp2] * x1;
            yp1 += 1;
            xp1 = xp1.wrapping_sub(1);
            wp1 += 1;
            wp2 = wp2.wrapping_sub(1);
        }
    }
}
