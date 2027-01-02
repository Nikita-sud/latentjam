// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, silk/PLC.c, silk/PLC.h, Copyright (c) 2006-2011 Skype Limited,
// BSD 3-Clause (see COPYING.libopus).

//! SILK packet loss concealment.

use super::macros::*;
use super::sigproc::{bwexpander, lpc_analysis_filter, lpc_inverse_pred_gain, sum_sqr_shift};
use super::*;

const NB_ATT: usize = 2;
const HARM_ATT_Q15: [i32; NB_ATT] = [32440, 31130];
const PLC_RAND_ATTENUATE_V_Q15: [i32; NB_ATT] = [31130, 26214];
const PLC_RAND_ATTENUATE_UV_Q15: [i32; NB_ATT] = [32440, 29491];
/// `SILK_FIX_CONST(BWE_COEF, 16)` with BWE_COEF = 0.99.
const BWE_COEF_Q16: i32 = 64881;
const V_PITCH_GAIN_START_MIN_Q14: i32 = 11469;
const V_PITCH_GAIN_START_MAX_Q14: i32 = 15565;
const MAX_PITCH_LAG_MS: i32 = 18;
const RAND_BUF_SIZE: i32 = 128;
const RAND_BUF_MASK: i32 = RAND_BUF_SIZE - 1;
const LOG2_INV_LPC_GAIN_HIGH_THRES: i32 = 3;
const LOG2_INV_LPC_GAIN_LOW_THRES: i32 = 8;
const PITCH_DRIFT_FAC_Q16: i32 = 655;

/// `silk_PLC_Reset`
pub(crate) fn plc_reset(d: &mut ChannelState) {
    d.s_plc.pitch_l_q8 = lshift(d.frame_length, 8 - 1);
    d.s_plc.prev_gain_q16 = [1 << 16, 1 << 16];
    d.s_plc.subfr_length = 20;
    d.s_plc.nb_subfr = 2;
}

/// `silk_PLC`: updates the concealment state from a good frame, or conceals a lost one.
pub(crate) fn plc(d: &mut ChannelState, ctrl: &mut DecoderControl, frame: &mut [i16], lost: bool) {
    if d.fs_khz != d.s_plc.fs_khz {
        plc_reset(d);
        d.s_plc.fs_khz = d.fs_khz;
    }
    if lost {
        plc_conceal(d, ctrl, frame);
        d.loss_cnt += 1;
    } else {
        plc_update(d, ctrl);
    }
}

fn plc_update(d: &mut ChannelState, ctrl: &DecoderControl) {
    let nb = d.nb_subfr as usize;
    d.prev_signal_type = d.indices.signal_type as i32;
    let mut ltp_gain_q14: i32 = 0;
    let psplc = &mut d.s_plc;
    if d.indices.signal_type as i32 == TYPE_VOICED {
        let mut j = 0usize;
        while (j as i32) * d.subfr_length < ctrl.pitch_l[nb - 1] {
            if j == nb {
                break;
            }
            let mut temp: i32 = 0;
            for i in 0..LTP_ORDER {
                temp += ctrl.ltp_coef_q14[(nb - 1 - j) * LTP_ORDER + i] as i32;
            }
            if temp > ltp_gain_q14 {
                ltp_gain_q14 = temp;
                let o = smulbb((nb - 1 - j) as i32, LTP_ORDER as i32) as usize;
                psplc
                    .ltp_coef_q14
                    .copy_from_slice(&ctrl.ltp_coef_q14[o..o + LTP_ORDER]);
                psplc.pitch_l_q8 = lshift(ctrl.pitch_l[nb - 1 - j], 8);
            }
            j += 1;
        }
        psplc.ltp_coef_q14 = [0; LTP_ORDER];
        psplc.ltp_coef_q14[LTP_ORDER / 2] = ltp_gain_q14 as i16;
        if ltp_gain_q14 < V_PITCH_GAIN_START_MIN_Q14 {
            let tmp = lshift(V_PITCH_GAIN_START_MIN_Q14, 10);
            let scale_q10 = tmp / ltp_gain_q14.max(1);
            for c in psplc.ltp_coef_q14.iter_mut() {
                *c = (smulbb(*c as i32, scale_q10) >> 10) as i16;
            }
        } else if ltp_gain_q14 > V_PITCH_GAIN_START_MAX_Q14 {
            let tmp = lshift(V_PITCH_GAIN_START_MAX_Q14, 14);
            let scale_q14 = tmp / ltp_gain_q14.max(1);
            for c in psplc.ltp_coef_q14.iter_mut() {
                *c = (smulbb(*c as i32, scale_q14) >> 14) as i16;
            }
        }
    } else {
        psplc.pitch_l_q8 = lshift(smulbb(d.fs_khz, 18), 8);
        psplc.ltp_coef_q14 = [0; LTP_ORDER];
    }
    let order = d.lpc_order as usize;
    psplc.prev_lpc_q12[..order].copy_from_slice(&ctrl.pred_coef_q12[1][..order]);
    psplc.prev_ltp_scale_q14 = ctrl.ltp_scale_q14 as i16;
    psplc
        .prev_gain_q16
        .copy_from_slice(&ctrl.gains_q16[nb - 2..nb]);
    psplc.subfr_length = d.subfr_length;
    psplc.nb_subfr = d.nb_subfr;
}

fn plc_energy(
    exc_q14: &[i32],
    prev_gain_q10: &[i32; 2],
    subfr_length: usize,
    nb_subfr: usize,
) -> (i32, i32, i32, i32) {
    let mut exc_buf = vec![0i16; 2 * subfr_length];
    for k in 0..2 {
        for i in 0..subfr_length {
            exc_buf[k * subfr_length + i] = sat16(
                smulww(
                    exc_q14[i + (k + nb_subfr - 2) * subfr_length],
                    prev_gain_q10[k],
                ) >> 8,
            ) as i16;
        }
    }
    let (e1, s1) = sum_sqr_shift(&exc_buf[..subfr_length]);
    let (e2, s2) = sum_sqr_shift(&exc_buf[subfr_length..]);
    (e1, s1, e2, s2)
}

fn plc_conceal(d: &mut ChannelState, ctrl: &mut DecoderControl, frame: &mut [i16]) {
    let ltp_mem = d.ltp_mem_length as usize;
    let frame_len = d.frame_length as usize;
    let order = d.lpc_order as usize;
    let mut a_q12 = [0i16; MAX_LPC_ORDER];
    let mut s_ltp_q14 = vec![0i32; ltp_mem + frame_len];
    let mut s_ltp = vec![0i16; ltp_mem];

    let prev_gain_q10 = [d.s_plc.prev_gain_q16[0] >> 6, d.s_plc.prev_gain_q16[1] >> 6];
    if d.first_frame_after_reset != 0 {
        d.s_plc.prev_lpc_q12 = [0; MAX_LPC_ORDER];
    }
    let (energy1, shift1, energy2, shift2) = plc_energy(
        &d.exc_q14,
        &prev_gain_q10,
        d.subfr_length as usize,
        d.nb_subfr as usize,
    );
    let rand_off = if (energy1 >> shift2) < (energy2 >> shift1) {
        ((d.s_plc.nb_subfr - 1) * d.s_plc.subfr_length - RAND_BUF_SIZE).max(0)
    } else {
        (d.s_plc.nb_subfr * d.s_plc.subfr_length - RAND_BUF_SIZE).max(0)
    } as usize;

    let mut b_q14 = d.s_plc.ltp_coef_q14;
    let mut rand_scale_q14 = d.s_plc.rand_scale_q14;
    let att = (d.loss_cnt as usize).min(NB_ATT - 1);
    let harm_gain_q15 = HARM_ATT_Q15[att];
    let mut rand_gain_q15 = if d.prev_signal_type == TYPE_VOICED {
        PLC_RAND_ATTENUATE_V_Q15[att]
    } else {
        PLC_RAND_ATTENUATE_UV_Q15[att]
    };

    bwexpander(&mut d.s_plc.prev_lpc_q12, order, BWE_COEF_Q16);
    a_q12[..order].copy_from_slice(&d.s_plc.prev_lpc_q12[..order]);

    if d.loss_cnt == 0 {
        rand_scale_q14 = 1 << 14;
        if d.prev_signal_type == TYPE_VOICED {
            for &b in b_q14.iter() {
                rand_scale_q14 = (rand_scale_q14 as i32 - b as i32) as i16;
            }
            rand_scale_q14 = rand_scale_q14.max(3277);
            rand_scale_q14 =
                (smulbb(rand_scale_q14 as i32, d.s_plc.prev_ltp_scale_q14 as i32) >> 14) as i16;
        } else {
            let inv_gain_q30 = lpc_inverse_pred_gain(&d.s_plc.prev_lpc_q12, order);
            let mut down_scale_q30 =
                ((1i32 << 30) >> LOG2_INV_LPC_GAIN_HIGH_THRES).min(inv_gain_q30);
            down_scale_q30 = ((1i32 << 30) >> LOG2_INV_LPC_GAIN_LOW_THRES).max(down_scale_q30);
            down_scale_q30 = lshift(down_scale_q30, LOG2_INV_LPC_GAIN_HIGH_THRES);
            rand_gain_q15 = smulwb(down_scale_q30, rand_gain_q15) >> 14;
        }
    }

    let mut rand_seed = d.s_plc.rand_seed;
    let mut lag = rshift_round(d.s_plc.pitch_l_q8, 8);
    let mut s_ltp_buf_idx = ltp_mem;

    let idx = ltp_mem as i32 - lag - order as i32 - LTP_ORDER as i32 / 2;
    debug_assert!(idx > 0);
    let idx = idx.max(0) as usize;
    lpc_analysis_filter(
        &mut s_ltp[idx..],
        &d.out_buf[idx..],
        &a_q12,
        ltp_mem - idx,
        order,
    );
    let mut inv_gain_q30 = inverse32_varq(d.s_plc.prev_gain_q16[1], 46);
    inv_gain_q30 = inv_gain_q30.min(i32::MAX >> 1);
    for i in idx + order..ltp_mem {
        s_ltp_q14[i] = smulwb(inv_gain_q30, s_ltp[i] as i32);
    }

    for _k in 0..d.nb_subfr {
        let mut pl = s_ltp_buf_idx - lag as usize + LTP_ORDER / 2;
        for _ in 0..d.subfr_length {
            let mut p = 2i32;
            p = smlawb(p, s_ltp_q14[pl], b_q14[0] as i32);
            p = smlawb(p, s_ltp_q14[pl - 1], b_q14[1] as i32);
            p = smlawb(p, s_ltp_q14[pl - 2], b_q14[2] as i32);
            p = smlawb(p, s_ltp_q14[pl - 3], b_q14[3] as i32);
            p = smlawb(p, s_ltp_q14[pl - 4], b_q14[4] as i32);
            pl += 1;
            rand_seed = rand(rand_seed);
            let ridx = ((rand_seed >> 25) & RAND_BUF_MASK) as usize;
            s_ltp_q14[s_ltp_buf_idx] = lshift(
                smlawb(p, d.exc_q14[rand_off + ridx], rand_scale_q14 as i32),
                2,
            );
            s_ltp_buf_idx += 1;
        }
        for b in b_q14.iter_mut() {
            *b = (smulbb(harm_gain_q15, *b as i32) >> 15) as i16;
        }
        if d.indices.signal_type as i32 != TYPE_NO_VOICE_ACTIVITY {
            rand_scale_q14 = (smulbb(rand_scale_q14 as i32, rand_gain_q15) >> 15) as i16;
        }
        d.s_plc.pitch_l_q8 = smlawb(d.s_plc.pitch_l_q8, d.s_plc.pitch_l_q8, PITCH_DRIFT_FAC_Q16);
        d.s_plc.pitch_l_q8 = d
            .s_plc
            .pitch_l_q8
            .min(lshift(smulbb(MAX_PITCH_LAG_MS, d.fs_khz), 8));
        lag = rshift_round(d.s_plc.pitch_l_q8, 8);
    }

    // LPC synthesis over sLTP_Q14[ltp_mem - MAX_LPC_ORDER ..].
    let base = ltp_mem - MAX_LPC_ORDER;
    s_ltp_q14[base..base + MAX_LPC_ORDER].copy_from_slice(&d.s_lpc_q14_buf);
    for i in 0..frame_len {
        let mut p = (order >> 1) as i32;
        for j in 0..order {
            p = smlawb(
                p,
                s_ltp_q14[base + MAX_LPC_ORDER + i - j - 1],
                a_q12[j] as i32,
            );
        }
        let v = add_sat32(s_ltp_q14[base + MAX_LPC_ORDER + i], lshift_sat32(p, 4));
        s_ltp_q14[base + MAX_LPC_ORDER + i] = v;
        frame[i] = sat16(sat16(rshift_round(smulww(v, prev_gain_q10[1]), 8))) as i16;
    }
    d.s_lpc_q14_buf
        .copy_from_slice(&s_ltp_q14[base + frame_len..base + frame_len + MAX_LPC_ORDER]);
    d.s_plc.rand_seed = rand_seed;
    d.s_plc.rand_scale_q14 = rand_scale_q14;
    d.s_plc.ltp_coef_q14 = b_q14;
    ctrl.pitch_l = [lag; MAX_NB_SUBFR];
}

/// `silk_PLC_glue_frames`: smooths the step from concealed to decoded audio.
pub(crate) fn plc_glue_frames(d: &mut ChannelState, frame: &mut [i16], length: usize) {
    let psplc = &mut d.s_plc;
    if d.loss_cnt != 0 {
        let (e, s) = sum_sqr_shift(&frame[..length]);
        psplc.conc_energy = e;
        psplc.conc_energy_shift = s;
        psplc.last_frame_lost = 1;
    } else {
        if psplc.last_frame_lost != 0 {
            let (mut energy, energy_shift) = sum_sqr_shift(&frame[..length]);
            if energy_shift > psplc.conc_energy_shift {
                psplc.conc_energy >>= energy_shift - psplc.conc_energy_shift;
            } else if energy_shift < psplc.conc_energy_shift {
                energy >>= psplc.conc_energy_shift - energy_shift;
            }
            if energy > psplc.conc_energy {
                let lz = clz32(psplc.conc_energy) - 1;
                psplc.conc_energy = lshift(psplc.conc_energy, lz);
                energy >>= (24 - lz).max(0);
                let frac_q24 = psplc.conc_energy / energy.max(1);
                let mut gain_q16 = lshift(sqrt_approx(frac_q24), 4);
                let mut slope_q16 = ((1i32 << 16) - gain_q16) / length as i32;
                slope_q16 = lshift(slope_q16, 2);
                for f in frame.iter_mut().take(length) {
                    *f = smulwb(gain_q16, *f as i32) as i16;
                    gain_q16 = gain_q16.wrapping_add(slope_q16);
                    if gain_q16 > 1 << 16 {
                        break;
                    }
                }
            }
        }
        psplc.last_frame_lost = 0;
    }
}
