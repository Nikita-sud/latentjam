// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, silk/CNG.c, Copyright (c) 2006-2011 Skype Limited,
// BSD 3-Clause (see COPYING.libopus).

//! SILK comfort noise generation during packet loss.

use super::macros::*;
use super::nlsf::nlsf2a;
use super::*;

/// `silk_CNG_exc`
fn cng_exc(exc_q14: &mut [i32], exc_buf_q14: &[i32], length: usize, rand_seed: &mut i32) {
    let mut exc_mask = CNG_BUF_MASK_MAX;
    while exc_mask > length as i32 {
        exc_mask >>= 1;
    }
    let mut seed = *rand_seed;
    for e in exc_q14.iter_mut().take(length) {
        seed = rand(seed);
        let idx = ((seed >> 24) & exc_mask) as usize;
        *e = exc_buf_q14[idx];
    }
    *rand_seed = seed;
}

/// `silk_CNG_Reset`
pub(crate) fn cng_reset(d: &mut ChannelState) {
    let step = i16::MAX as i32 / (d.lpc_order + 1);
    let mut acc = 0i32;
    for i in 0..d.lpc_order as usize {
        acc += step;
        d.s_cng.smth_nlsf_q15[i] = acc as i16;
    }
    d.s_cng.smth_gain_q16 = 0;
    d.s_cng.rand_seed = 3_176_576;
}

/// `silk_CNG`: updates the noise model from good frames and adds comfort noise to lost ones.
pub(crate) fn cng(d: &mut ChannelState, ctrl: &DecoderControl, frame: &mut [i16], length: usize) {
    if d.fs_khz != d.s_cng.fs_khz {
        cng_reset(d);
        d.s_cng.fs_khz = d.fs_khz;
    }
    let order = d.lpc_order as usize;
    let subfr = d.subfr_length as usize;
    let nb = d.nb_subfr as usize;
    if d.loss_cnt == 0 && d.prev_signal_type == TYPE_NO_VOICE_ACTIVITY {
        for i in 0..order {
            let diff = d.prev_nlsf_q15[i] as i32 - d.s_cng.smth_nlsf_q15[i] as i32;
            d.s_cng.smth_nlsf_q15[i] =
                (d.s_cng.smth_nlsf_q15[i] as i32 + smulwb(diff, CNG_NLSF_SMTH_Q16)) as i16;
        }
        let mut max_gain_q16 = 0;
        let mut sf = 0usize;
        for i in 0..nb {
            if ctrl.gains_q16[i] > max_gain_q16 {
                max_gain_q16 = ctrl.gains_q16[i];
                sf = i;
            }
        }
        d.s_cng.exc_buf_q14.copy_within(0..(nb - 1) * subfr, subfr);
        d.s_cng.exc_buf_q14[..subfr].copy_from_slice(&d.exc_q14[sf * subfr..(sf + 1) * subfr]);
        for i in 0..nb {
            d.s_cng.smth_gain_q16 = d.s_cng.smth_gain_q16.wrapping_add(smulwb(
                ctrl.gains_q16[i].wrapping_sub(d.s_cng.smth_gain_q16),
                CNG_GAIN_SMTH_Q16,
            ));
        }
    }
    if d.loss_cnt != 0 {
        let mut sig = vec![0i32; length + MAX_LPC_ORDER];
        let mut a_q12 = [0i16; MAX_LPC_ORDER];
        let mut gain_q16 = smulww(d.s_plc.rand_scale_q14 as i32, d.s_plc.prev_gain_q16[1]);
        if gain_q16 >= (1 << 21) || d.s_cng.smth_gain_q16 > (1 << 23) {
            gain_q16 = smultt(gain_q16, gain_q16);
            gain_q16 = smultt(d.s_cng.smth_gain_q16, d.s_cng.smth_gain_q16)
                .wrapping_sub(lshift(gain_q16, 5));
            gain_q16 = lshift(sqrt_approx(gain_q16), 16);
        } else {
            gain_q16 = smulww(gain_q16, gain_q16);
            gain_q16 = smulww(d.s_cng.smth_gain_q16, d.s_cng.smth_gain_q16)
                .wrapping_sub(lshift(gain_q16, 5));
            gain_q16 = lshift(sqrt_approx(gain_q16), 8);
        }
        let gain_q10 = gain_q16 >> 6;
        cng_exc(
            &mut sig[MAX_LPC_ORDER..],
            &d.s_cng.exc_buf_q14,
            length,
            &mut d.s_cng.rand_seed,
        );
        nlsf2a(&mut a_q12, &d.s_cng.smth_nlsf_q15, order);
        sig[..MAX_LPC_ORDER].copy_from_slice(&d.s_cng.synth_state);
        for i in 0..length {
            let mut p = (order >> 1) as i32;
            for j in 0..order {
                p = smlawb(p, sig[MAX_LPC_ORDER + i - j - 1], a_q12[j] as i32);
            }
            sig[MAX_LPC_ORDER + i] = add_sat32(sig[MAX_LPC_ORDER + i], lshift_sat32(p, 4));
            let add = sat16(rshift_round(smulww(sig[MAX_LPC_ORDER + i], gain_q10), 8));
            frame[i] = sat16(frame[i] as i32 + add) as i16;
        }
        d.s_cng
            .synth_state
            .copy_from_slice(&sig[length..length + MAX_LPC_ORDER]);
    } else {
        d.s_cng.synth_state[..order].fill(0);
    }
}
