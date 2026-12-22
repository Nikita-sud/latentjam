// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, celt/mdct.c, celt/mdct.h,
// Copyright (c) 2007-2008 CSIRO, Copyright (c) 2007-2008 Xiph.Org Foundation,
// BSD 3-Clause (see COPYING.libopus).

//! Inverse MDCT (`clt_mdct_backward_c`) with TDAC windowing, float build.

use super::kiss_fft::fft;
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
    let n2 = n >> 1;
    let n4 = n >> 2;
    let (cos, sin) = MDCT_TWIDDLES960[trig_off..trig_off + n2].split_at(n4);
    let ho = overlap >> 1;

    // The reference keeps (re, im) pairs in `out`; here the two parts lie apart. `x` and `y` are
    // the FFT's input, `re` and `im` its output.
    let (mut x, mut y) = ([0.0f32; MDCT_N / 4], [0.0f32; MDCT_N / 4]);
    let (mut re, mut im) = ([0.0f32; MDCT_N / 4], [0.0f32; MDCT_N / 4]);

    // Pre-rotate: coefficient 2i from the front with the 2i-th from the back.
    let (front, back) = (&mut re[..n4], &mut im[..n4]);
    if stride == 1 {
        for ((a, b), pair) in front
            .iter_mut()
            .zip(back.iter_mut().rev())
            .zip(input[..n2].as_chunks::<2>().0)
        {
            [*a, *b] = *pair;
        }
    } else {
        let input = &input[..stride * (n2 - 1) + 1];
        for ((a, b), pair) in front
            .iter_mut()
            .zip(back.iter_mut().rev())
            .zip(input.chunks(2 * stride))
        {
            (*a, *b) = (pair[0], pair[stride]);
        }
    }
    pre_rotate(&mut x[..n4], &mut y[..n4], front, back, cos, sin);

    fft(shift).run(&mut x, &mut y, &mut re, &mut im);

    // Post-rotate and de-shuffle: one half of the results from the front, one from the back.
    post_rotate(&mut re[..n4], &mut im[..n4], cos, sin);
    for ((pair, &a), &b) in out[ho..ho + n2]
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(&re[..n4])
        .zip(im[..n4].iter().rev())
    {
        *pair = [a, b];
    }

    // Mirror on both sides for TDAC.
    let (front, back) = out[..2 * ho].split_at_mut(ho);
    let (rising, falling) = (&window[..ho], &window[overlap - ho..overlap]);
    for (((a, b), &w1), &w2) in front
        .iter_mut()
        .zip(back.iter_mut().rev())
        .zip(rising)
        .zip(falling.iter().rev())
    {
        let (x1, x2) = (*b, *a);
        *a = w2 * x2 - w1 * x1;
        *b = w1 * x2 + w2 * x1;
    }
}

#[inline(never)]
fn pre_rotate(x: &mut [f32], y: &mut [f32], a: &[f32], b: &[f32], cos: &[f32], sin: &[f32]) {
    let n = x.len();
    let (y, a, b) = (&mut y[..n], &a[..n], &b[..n]);
    let (cos, sin) = (&cos[..n], &sin[..n]);
    for i in 0..n {
        y[i] = b[i] * cos[i] + a[i] * sin[i];
        x[i] = a[i] * cos[i] - b[i] * sin[i];
    }
}

#[inline(never)]
fn post_rotate(re: &mut [f32], im: &mut [f32], cos: &[f32], sin: &[f32]) {
    let n = re.len();
    let (im, cos, sin) = (&mut im[..n], &cos[..n], &sin[..n]);
    for i in 0..n {
        // The reference takes the parts the other way round ("we swap real and imag").
        let (a, b) = (im[i], re[i]);
        re[i] = a * cos[i] + b * sin[i];
        im[i] = a * sin[i] - b * cos[i];
    }
}
