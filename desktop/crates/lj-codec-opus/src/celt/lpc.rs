// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, celt/celt_lpc.c (float build, non-SMALL_FOOTPRINT `celt_iir`),
// Copyright (c) 2009-2010 Xiph.Org Foundation, BSD 3-Clause (see COPYING.libopus).

//! LPC analysis and filters used by the CELT packet loss concealment.

use super::pitch::{celt_pitch_xcorr, xcorr_kernel};

/// `_celt_lpc`
pub fn celt_lpc(lpc: &mut [f32], ac: &[f32], p: usize) {
    let mut error = ac[0];
    for v in lpc.iter_mut().take(p) {
        *v = 0.0;
    }
    if ac[0] != 0.0 {
        for i in 0..p {
            let mut rr = 0.0f32;
            for j in 0..i {
                rr += lpc[j] * ac[i - j];
            }
            rr += ac[i + 1];
            let r = -(rr / error);
            lpc[i] = r;
            for j in 0..(i + 1) >> 1 {
                let tmp1 = lpc[j];
                let tmp2 = lpc[i - 1 - j];
                lpc[j] = tmp1 + r * tmp2;
                lpc[i - 1 - j] = tmp2 + r * tmp1;
            }
            error = error - r * r * error;
            if error < 0.001f32 * ac[0] {
                break;
            }
        }
    }
}

/// `celt_fir_c`: `y[i] = x[i] + sum(num[j] * x[i-j-1])`. `x` is read at `x_off - ord ..
/// x_off + n` (the history comes first).
pub fn celt_fir(x: &[f32], x_off: usize, num: &[f32], y: &mut [f32], n: usize, ord: usize) {
    let mut rnum = [0.0f32; 24];
    for i in 0..ord {
        rnum[i] = num[ord - i - 1];
    }
    let mut i = 0usize;
    while i + 3 < n {
        let mut sum = [
            x[x_off + i],
            x[x_off + i + 1],
            x[x_off + i + 2],
            x[x_off + i + 3],
        ];
        xcorr_kernel(&rnum[..ord], &x[x_off + i - ord..], &mut sum, ord);
        y[i] = sum[0];
        y[i + 1] = sum[1];
        y[i + 2] = sum[2];
        y[i + 3] = sum[3];
        i += 4;
    }
    while i < n {
        let mut sum = x[x_off + i];
        for j in 0..ord {
            sum += rnum[j] * x[x_off + i + j - ord];
        }
        y[i] = sum;
        i += 1;
    }
}

/// `celt_iir` (unrolled version). Filters `xy[0..n]` in place; `mem` holds the last outputs.
pub fn celt_iir(xy: &mut [f32], den: &[f32], n: usize, ord: usize, mem: &mut [f32]) {
    let mut rden = [0.0f32; 24];
    let mut y = vec![0.0f32; n + ord];
    for i in 0..ord {
        rden[i] = den[ord - i - 1];
    }
    for i in 0..ord {
        y[i] = -mem[ord - i - 1];
    }
    let mut i = 0usize;
    while i + 3 < n {
        let mut sum = [xy[i], xy[i + 1], xy[i + 2], xy[i + 3]];
        xcorr_kernel(&rden[..ord], &y[i..], &mut sum, ord);
        y[i + ord] = -sum[0];
        xy[i] = sum[0];
        sum[1] += y[i + ord] * den[0];
        y[i + ord + 1] = -sum[1];
        xy[i + 1] = sum[1];
        sum[2] += y[i + ord + 1] * den[0];
        sum[2] += y[i + ord] * den[1];
        y[i + ord + 2] = -sum[2];
        xy[i + 2] = sum[2];
        sum[3] += y[i + ord + 2] * den[0];
        sum[3] += y[i + ord + 1] * den[1];
        sum[3] += y[i + ord] * den[2];
        y[i + ord + 3] = -sum[3];
        xy[i + 3] = sum[3];
        i += 4;
    }
    while i < n {
        let mut sum = xy[i];
        for j in 0..ord {
            sum -= rden[j] * y[i + j];
        }
        y[i + ord] = sum;
        xy[i] = sum;
        i += 1;
    }
    for i in 0..ord {
        mem[i] = xy[n - i - 1];
    }
}

/// `_celt_autocorr` (float build: no scaling). Returns the shift (always 0).
pub fn celt_autocorr(
    x: &[f32],
    ac: &mut [f32],
    window: Option<&[f32]>,
    overlap: usize,
    lag: usize,
    n: usize,
) -> i32 {
    let fast_n = n - lag;
    let mut xx_store;
    let xptr: &[f32] = match window {
        Some(w) if overlap > 0 => {
            xx_store = x[..n].to_vec();
            for i in 0..overlap {
                xx_store[i] = x[i] * w[i];
                xx_store[n - i - 1] = x[n - i - 1] * w[i];
            }
            &xx_store
        }
        _ => x,
    };
    celt_pitch_xcorr(xptr, xptr, ac, fast_n, lag + 1);
    for k in 0..=lag {
        let mut d = 0.0f32;
        for i in k + fast_n..n {
            d += xptr[i] * xptr[i - k];
        }
        ac[k] += d;
    }
    0
}
