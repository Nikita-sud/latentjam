// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, silk/stereo_decode_pred.c, silk/stereo_MS_to_LR.c,
// Copyright (c) 2006-2011 Skype Limited, BSD 3-Clause (see COPYING.libopus).

//! SILK stereo: prediction weights and mid/side to left/right.

use super::macros::*;
use super::tables::*;
use super::STEREO_INTERP_LEN_MS;
use crate::range::RangeDecoder;

/// `stereo_dec_state`
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct StereoDecState {
    pub pred_prev_q13: [i16; 2],
    pub s_mid: [i16; 2],
    pub s_side: [i16; 2],
}

/// `silk_stereo_decode_pred`
pub(crate) fn stereo_decode_pred(rd: &mut RangeDecoder, pred_q13: &mut [i32; 2]) {
    let mut ix = [[0i32; 3]; 2];
    let n = rd.icdf(&SILK_STEREO_PRED_JOINT_ICDF, 8);
    ix[0][2] = n / 5;
    ix[1][2] = n - 5 * ix[0][2];
    for row in ix.iter_mut() {
        row[0] = rd.icdf(&SILK_UNIFORM3_ICDF, 8);
        row[1] = rd.icdf(&SILK_UNIFORM5_ICDF, 8);
    }
    for n in 0..2 {
        ix[n][0] += 3 * ix[n][2];
        let low_q13 = SILK_STEREO_PRED_QUANT_Q13[ix[n][0] as usize] as i32;
        // SILK_FIX_CONST(0.5 / STEREO_QUANT_SUB_STEPS, 16) = 6554
        let step_q13 = smulwb(
            SILK_STEREO_PRED_QUANT_Q13[ix[n][0] as usize + 1] as i32 - low_q13,
            6554,
        );
        pred_q13[n] = smlabb(low_q13, step_q13, 2 * ix[n][1] + 1);
    }
    pred_q13[0] -= pred_q13[1];
}

/// `silk_stereo_decode_mid_only`
pub(crate) fn stereo_decode_mid_only(rd: &mut RangeDecoder) -> i32 {
    rd.icdf(&SILK_STEREO_ONLY_CODE_MID_ICDF, 8)
}

/// `silk_stereo_MS_to_LR`. `x1` and `x2` hold `frame_length + 2` samples each, starting two
/// samples before the frame.
pub(crate) fn stereo_ms_to_lr(
    state: &mut StereoDecState,
    x1: &mut [i16],
    x2: &mut [i16],
    pred_q13: &[i32; 2],
    fs_khz: i32,
    frame_length: usize,
) {
    x1[..2].copy_from_slice(&state.s_mid);
    x2[..2].copy_from_slice(&state.s_side);
    state
        .s_mid
        .copy_from_slice(&x1[frame_length..frame_length + 2]);
    state
        .s_side
        .copy_from_slice(&x2[frame_length..frame_length + 2]);
    let mut pred0_q13 = state.pred_prev_q13[0] as i32;
    let mut pred1_q13 = state.pred_prev_q13[1] as i32;
    let denom_q16 = (1i32 << 16) / (STEREO_INTERP_LEN_MS * fs_khz);
    let delta0_q13 = rshift_round(
        smulbb(pred_q13[0] - state.pred_prev_q13[0] as i32, denom_q16),
        16,
    );
    let delta1_q13 = rshift_round(
        smulbb(pred_q13[1] - state.pred_prev_q13[1] as i32, denom_q16),
        16,
    );
    let interp = (STEREO_INTERP_LEN_MS * fs_khz) as usize;
    let mut step = |n: usize, p0: i32, p1: i32| {
        let mut sum = lshift(
            (x1[n] as i32 + x1[n + 2] as i32).wrapping_add(lshift(x1[n + 1] as i32, 1)),
            9,
        );
        sum = smlawb(lshift(x2[n + 1] as i32, 8), sum, p0);
        sum = smlawb(sum, lshift(x1[n + 1] as i32, 11), p1);
        x2[n + 1] = sat16(rshift_round(sum, 8)) as i16;
    };
    for n in 0..interp.min(frame_length) {
        pred0_q13 += delta0_q13;
        pred1_q13 += delta1_q13;
        step(n, pred0_q13, pred1_q13);
    }
    for n in interp..frame_length {
        step(n, pred_q13[0], pred_q13[1]);
    }
    state.pred_prev_q13 = [pred_q13[0] as i16, pred_q13[1] as i16];
    for n in 0..frame_length {
        let sum = x1[n + 1] as i32 + x2[n + 1] as i32;
        let diff = x1[n + 1] as i32 - x2[n + 1] as i32;
        x1[n + 1] = sat16(sum) as i16;
        x2[n + 1] = sat16(diff) as i16;
    }
}
