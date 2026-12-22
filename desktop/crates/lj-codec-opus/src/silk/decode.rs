// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, silk/init_decoder.c, silk/decoder_set_fs.c, silk/decode_frame.c,
// silk/decode_indices.c, silk/decode_pulses.c, silk/shell_coder.c, silk/code_signs.c,
// silk/gain_quant.c, silk/decode_pitch.c, silk/decode_parameters.c, silk/decode_core.c,
// Copyright (c) 2006-2011 Skype Limited, BSD 3-Clause (see COPYING.libopus).

//! Decoding one SILK frame of one channel: side information, excitation, parameters and
//! synthesis.

use super::cng::{cng, cng_reset};
use super::macros::*;
use super::nlsf::{nlsf2a, nlsf_decode, nlsf_unpack};
use super::plc::{plc, plc_glue_frames, plc_reset};
use super::sigproc::{bwexpander, lpc_analysis_filter};
use super::tables::*;
use super::*;
use crate::range::RangeDecoder;

/// `silk_init_decoder`
pub(crate) fn init_decoder(d: &mut ChannelState) -> i32 {
    *d = ChannelState::default();
    d.first_frame_after_reset = 1;
    d.prev_gain_q16 = 65536;
    cng_reset(d);
    plc_reset(d);
    0
}

/// `silk_decoder_set_fs`
pub(crate) fn decoder_set_fs(d: &mut ChannelState, fs_khz: i32, fs_api_hz: i32) -> i32 {
    let mut ret = 0;
    debug_assert!(fs_khz == 8 || fs_khz == 12 || fs_khz == 16);
    d.subfr_length = smulbb(SUB_FRAME_LENGTH_MS, fs_khz);
    let frame_length = smulbb(d.nb_subfr, d.subfr_length);
    if d.fs_khz != fs_khz || d.fs_api_hz != fs_api_hz {
        ret += d.resampler_state.init(smulbb(fs_khz, 1000), fs_api_hz);
        d.fs_api_hz = fs_api_hz;
    }
    if d.fs_khz != fs_khz || frame_length != d.frame_length {
        d.pitch_contour = match (fs_khz == 8, d.nb_subfr == MAX_NB_SUBFR as i32) {
            (true, true) => ContourTable::Nb20,
            (true, false) => ContourTable::Nb10,
            (false, true) => ContourTable::Wb20,
            (false, false) => ContourTable::Wb10,
        };
        if d.fs_khz != fs_khz {
            d.ltp_mem_length = smulbb(LTP_MEM_LENGTH_MS, fs_khz);
            if fs_khz == 8 || fs_khz == 12 {
                d.lpc_order = MIN_LPC_ORDER as i32;
                d.nlsf_cb_wb = false;
            } else {
                d.lpc_order = MAX_LPC_ORDER as i32;
                d.nlsf_cb_wb = true;
            }
            d.pitch_lag_low_bits = match fs_khz {
                16 => 8,
                12 => 6,
                _ => 4,
            };
            d.first_frame_after_reset = 1;
            d.lag_prev = 100;
            d.last_gain_index = 10;
            d.prev_signal_type = TYPE_NO_VOICE_ACTIVITY;
            d.out_buf.fill(0);
            d.s_lpc_q14_buf.fill(0);
        }
        d.fs_khz = fs_khz;
        d.frame_length = frame_length;
    }
    ret
}

fn uniform_icdf(n: u8) -> &'static [u8] {
    match n {
        8 => &SILK_UNIFORM8_ICDF,
        6 => &SILK_UNIFORM6_ICDF,
        _ => &SILK_UNIFORM4_ICDF,
    }
}

fn contour_icdf(t: ContourTable) -> &'static [u8] {
    match t {
        ContourTable::Wb20 => &SILK_PITCH_CONTOUR_ICDF,
        ContourTable::Nb20 => &SILK_PITCH_CONTOUR_NB_ICDF,
        ContourTable::Wb10 => &SILK_PITCH_CONTOUR_10_MS_ICDF,
        ContourTable::Nb10 => &SILK_PITCH_CONTOUR_10_MS_NB_ICDF,
    }
}

/// `silk_decode_indices`
pub(crate) fn decode_indices(
    d: &mut ChannelState,
    rd: &mut RangeDecoder,
    frame_index: usize,
    decode_lbrr: bool,
    cond_coding: i32,
) {
    let mut ec_ix = [0i16; MAX_LPC_ORDER];
    let mut pred_q8 = [0u8; MAX_LPC_ORDER];
    let ix = if decode_lbrr || d.vad_flags[frame_index] != 0 {
        rd.icdf(&SILK_TYPE_OFFSET_VAD_ICDF, 8) + 2
    } else {
        rd.icdf(&SILK_TYPE_OFFSET_NO_VAD_ICDF, 8)
    };
    d.indices.signal_type = (ix >> 1) as i8;
    d.indices.quant_offset_type = (ix & 1) as i8;
    if cond_coding == CODE_CONDITIONALLY {
        d.indices.gains_indices[0] = rd.icdf(&SILK_DELTA_GAIN_ICDF, 8) as i8;
    } else {
        let st = d.indices.signal_type as usize;
        let g = lshift(rd.icdf(&SILK_GAIN_ICDF[st * 8..st * 8 + 8], 8), 3) as i8;
        d.indices.gains_indices[0] = g.wrapping_add(rd.icdf(&SILK_UNIFORM8_ICDF, 8) as i8);
    }
    for i in 1..d.nb_subfr as usize {
        d.indices.gains_indices[i] = rd.icdf(&SILK_DELTA_GAIN_ICDF, 8) as i8;
    }
    let cb = d.nlsf_cb();
    let off = (d.indices.signal_type as usize >> 1) * cb.n_vectors as usize;
    d.indices.nlsf_indices[0] = rd.icdf(&cb.cb1_icdf[off..], 8) as i8;
    nlsf_unpack(
        &mut ec_ix,
        &mut pred_q8,
        cb,
        d.indices.nlsf_indices[0] as usize,
    );
    debug_assert_eq!(cb.order, d.lpc_order);
    for i in 0..cb.order as usize {
        let mut ix = rd.icdf(&cb.ec_icdf[ec_ix[i] as usize..], 8);
        if ix == 0 {
            ix -= rd.icdf(&SILK_NLSF_EXT_ICDF, 8);
        } else if ix == 2 * NLSF_QUANT_MAX_AMPLITUDE {
            ix += rd.icdf(&SILK_NLSF_EXT_ICDF, 8);
        }
        d.indices.nlsf_indices[i + 1] = (ix - NLSF_QUANT_MAX_AMPLITUDE) as i8;
    }
    if d.nb_subfr == MAX_NB_SUBFR as i32 {
        d.indices.nlsf_interp_coef_q2 = rd.icdf(&SILK_NLSF_INTERPOLATION_FACTOR_ICDF, 8) as i8;
    } else {
        d.indices.nlsf_interp_coef_q2 = 4;
    }
    if d.indices.signal_type as i32 == TYPE_VOICED {
        let mut decode_absolute = true;
        if cond_coding == CODE_CONDITIONALLY && d.ec_prev_signal_type == TYPE_VOICED {
            let mut delta = rd.icdf(&SILK_PITCH_DELTA_ICDF, 8) as i16 as i32;
            if delta > 0 {
                delta -= 9;
                d.indices.lag_index = (d.ec_prev_lag_index as i32 + delta) as i16;
                decode_absolute = false;
            }
        }
        if decode_absolute {
            let hi = (rd.icdf(&SILK_PITCH_LAG_ICDF, 8) as i16 as i32) * (d.fs_khz >> 1);
            let lo = rd.icdf(uniform_icdf(d.pitch_lag_low_bits), 8) as i16;
            d.indices.lag_index = (hi as i16).wrapping_add(lo);
        }
        d.ec_prev_lag_index = d.indices.lag_index;
        d.indices.contour_index = rd.icdf(contour_icdf(d.pitch_contour), 8) as i8;
        d.indices.per_index = rd.icdf(&SILK_LTP_PER_INDEX_ICDF, 8) as i8;
        for k in 0..d.nb_subfr as usize {
            d.indices.ltp_index[k] =
                rd.icdf(SILK_LTP_GAIN_ICDF_PTRS[d.indices.per_index as usize], 8) as i8;
        }
        if cond_coding == CODE_INDEPENDENTLY {
            d.indices.ltp_scale_index = rd.icdf(&SILK_LTPSCALE_ICDF, 8) as i8;
        } else {
            d.indices.ltp_scale_index = 0;
        }
    }
    d.ec_prev_signal_type = d.indices.signal_type as i32;
    d.indices.seed = rd.icdf(&SILK_UNIFORM4_ICDF, 8) as i8;
}

/// `decode_split` from shell_coder.c
#[inline]
fn decode_split(rd: &mut RangeDecoder, p: i16, table: &[u8]) -> (i16, i16) {
    if p > 0 {
        let off = SILK_SHELL_CODE_TABLE_OFFSETS[p as usize] as usize;
        let c1 = rd.icdf(&table[off..], 8) as i16;
        (c1, p - c1)
    } else {
        (0, 0)
    }
}

/// `silk_shell_decoder`: splits `pulses4` pulses over 16 positions.
fn shell_decoder(p0: &mut [i16], rd: &mut RangeDecoder, pulses4: i16) {
    let t0: &[u8] = &SILK_SHELL_CODE_TABLE0;
    let t1: &[u8] = &SILK_SHELL_CODE_TABLE1;
    let t2: &[u8] = &SILK_SHELL_CODE_TABLE2;
    let t3: &[u8] = &SILK_SHELL_CODE_TABLE3;
    let mut p3 = [0i16; 2];
    let mut p2 = [0i16; 4];
    let mut p1 = [0i16; 8];
    (p3[0], p3[1]) = decode_split(rd, pulses4, t3);
    (p2[0], p2[1]) = decode_split(rd, p3[0], t2);
    (p1[0], p1[1]) = decode_split(rd, p2[0], t1);
    (p0[0], p0[1]) = decode_split(rd, p1[0], t0);
    (p0[2], p0[3]) = decode_split(rd, p1[1], t0);
    (p1[2], p1[3]) = decode_split(rd, p2[1], t1);
    (p0[4], p0[5]) = decode_split(rd, p1[2], t0);
    (p0[6], p0[7]) = decode_split(rd, p1[3], t0);
    (p2[2], p2[3]) = decode_split(rd, p3[1], t2);
    (p1[4], p1[5]) = decode_split(rd, p2[2], t1);
    (p0[8], p0[9]) = decode_split(rd, p1[4], t0);
    (p0[10], p0[11]) = decode_split(rd, p1[5], t0);
    (p1[6], p1[7]) = decode_split(rd, p2[3], t1);
    (p0[12], p0[13]) = decode_split(rd, p1[6], t0);
    (p0[14], p0[15]) = decode_split(rd, p1[7], t0);
}

/// `silk_decode_signs`
fn decode_signs(
    rd: &mut RangeDecoder,
    pulses: &mut [i16],
    length: i32,
    signal_type: i32,
    quant_offset_type: i32,
    sum_pulses: &[i32],
) {
    let mut icdf = [0u8, 0u8];
    let i0 = smulbb(7, quant_offset_type + (signal_type << 1)) as usize;
    let icdf_ptr = &SILK_SIGN_ICDF[i0..];
    let length = (length + SHELL_CODEC_FRAME_LENGTH as i32 / 2) >> LOG2_SHELL_CODEC_FRAME_LENGTH;
    for i in 0..length as usize {
        let p = sum_pulses[i];
        if p > 0 {
            icdf[0] = icdf_ptr[(p & 0x1f).min(6) as usize];
            let q = &mut pulses[i * SHELL_CODEC_FRAME_LENGTH..(i + 1) * SHELL_CODEC_FRAME_LENGTH];
            for v in q.iter_mut() {
                if *v > 0 {
                    // silk_dec_map(a) = (a << 1) - 1
                    let s = (rd.icdf(&icdf, 8) << 1) - 1;
                    *v = (*v as i32 * s) as i16;
                }
            }
        }
    }
}

/// `silk_decode_pulses`. `pulses` must hold the frame rounded up to whole shell blocks.
pub(crate) fn decode_pulses(
    rd: &mut RangeDecoder,
    pulses: &mut [i16],
    signal_type: i32,
    quant_offset_type: i32,
    frame_length: i32,
) {
    let mut sum_pulses = [0i32; MAX_NB_SHELL_BLOCKS];
    let mut n_lshifts = [0i32; MAX_NB_SHELL_BLOCKS];
    let rli = rd.icdf(
        &SILK_RATE_LEVELS_ICDF
            [(signal_type >> 1) as usize * 9..(signal_type >> 1) as usize * 9 + 9],
        8,
    ) as usize;
    let mut iter = (frame_length >> LOG2_SHELL_CODEC_FRAME_LENGTH) as usize;
    if iter * SHELL_CODEC_FRAME_LENGTH < frame_length as usize {
        iter += 1;
    }
    let row = |r: usize| &SILK_PULSES_PER_BLOCK_ICDF[r * 18..r * 18 + 18];
    for i in 0..iter {
        n_lshifts[i] = 0;
        sum_pulses[i] = rd.icdf(row(rli), 8);
        while sum_pulses[i] == SILK_MAX_PULSES + 1 {
            n_lshifts[i] += 1;
            let extra = (n_lshifts[i] == 10) as usize;
            sum_pulses[i] = rd.icdf(&row(N_RATE_LEVELS - 1)[extra..], 8);
        }
    }
    for i in 0..iter {
        let blk = &mut pulses[i * SHELL_CODEC_FRAME_LENGTH..(i + 1) * SHELL_CODEC_FRAME_LENGTH];
        if sum_pulses[i] > 0 {
            shell_decoder(blk, rd, sum_pulses[i] as i16);
        } else {
            blk.fill(0);
        }
    }
    for i in 0..iter {
        if n_lshifts[i] > 0 {
            let nls = n_lshifts[i];
            let blk = &mut pulses[i * SHELL_CODEC_FRAME_LENGTH..(i + 1) * SHELL_CODEC_FRAME_LENGTH];
            for v in blk.iter_mut() {
                let mut abs_q = *v as i32;
                for _ in 0..nls {
                    abs_q = lshift(abs_q, 1);
                    abs_q += rd.icdf(&SILK_LSB_ICDF, 8);
                }
                *v = abs_q as i16;
            }
            sum_pulses[i] |= nls << 5;
        }
    }
    decode_signs(
        rd,
        pulses,
        frame_length,
        signal_type,
        quant_offset_type,
        &sum_pulses,
    );
}

const GAIN_OFFSET: i32 = (MIN_QGAIN_DB * 128) / 6 + 16 * 128;
const INV_SCALE_Q16: i32 =
    (65536 * (((MAX_QGAIN_DB - MIN_QGAIN_DB) * 128) / 6)) / (N_LEVELS_QGAIN - 1);

/// `silk_gains_dequant`
pub(crate) fn gains_dequant(
    gain_q16: &mut [i32],
    ind: &[i8],
    prev_ind: &mut i8,
    conditional: bool,
    nb_subfr: usize,
) {
    for k in 0..nb_subfr {
        let mut p = *prev_ind as i32;
        if k == 0 && !conditional {
            p = (ind[k] as i32).max(p - 16);
        } else {
            let ind_tmp = ind[k] as i32 + MIN_DELTA_GAIN_QUANT;
            let thr = 2 * MAX_DELTA_GAIN_QUANT - N_LEVELS_QGAIN + p;
            if ind_tmp > thr {
                p += lshift(ind_tmp, 1) - thr;
            } else {
                p += ind_tmp;
            }
        }
        // `*prev_ind` is an opus_int8: the intermediate sum is truncated before the limit.
        p = limit(p as i8 as i32, 0, N_LEVELS_QGAIN - 1);
        *prev_ind = p as i8;
        gain_q16[k] = super::sigproc::log2lin((smulwb(INV_SCALE_Q16, p) + GAIN_OFFSET).min(3967));
    }
}

/// `silk_decode_pitch`
fn decode_pitch(
    lag_index: i16,
    contour_index: i8,
    pitch_lags: &mut [i32],
    fs_khz: i32,
    nb_subfr: usize,
) {
    let (cb, cbk_size): (&[i8], usize) = if fs_khz == 8 {
        if nb_subfr == PE_MAX_NB_SUBFR {
            (&SILK_CB_LAGS_STAGE2, PE_NB_CBKS_STAGE2_EXT)
        } else {
            (&SILK_CB_LAGS_STAGE2_10_MS, PE_NB_CBKS_STAGE2_10MS)
        }
    } else if nb_subfr == PE_MAX_NB_SUBFR {
        (&SILK_CB_LAGS_STAGE3, PE_NB_CBKS_STAGE3_MAX)
    } else {
        (&SILK_CB_LAGS_STAGE3_10_MS, PE_NB_CBKS_STAGE3_10MS)
    };
    let min_lag = smulbb(PE_MIN_LAG_MS, fs_khz);
    let max_lag = smulbb(PE_MAX_LAG_MS, fs_khz);
    let lag = min_lag + lag_index as i32;
    for (k, pl) in pitch_lags.iter_mut().enumerate().take(nb_subfr) {
        let v = lag + cb[k * cbk_size + contour_index as usize] as i32;
        *pl = limit(v, min_lag, max_lag);
    }
}

/// `silk_decode_parameters`
pub(crate) fn decode_parameters(d: &mut ChannelState, ctrl: &mut DecoderControl, cond_coding: i32) {
    let mut p_nlsf_q15 = [0i16; MAX_LPC_ORDER];
    let mut p_nlsf0_q15 = [0i16; MAX_LPC_ORDER];
    let nb = d.nb_subfr as usize;
    let order = d.lpc_order as usize;
    gains_dequant(
        &mut ctrl.gains_q16,
        &d.indices.gains_indices,
        &mut d.last_gain_index,
        cond_coding == CODE_CONDITIONALLY,
        nb,
    );
    nlsf_decode(&mut p_nlsf_q15, &d.indices.nlsf_indices, d.nlsf_cb());
    nlsf2a(&mut ctrl.pred_coef_q12[1], &p_nlsf_q15, order);
    if d.first_frame_after_reset == 1 {
        d.indices.nlsf_interp_coef_q2 = 4;
    }
    if d.indices.nlsf_interp_coef_q2 < 4 {
        for i in 0..order {
            p_nlsf0_q15[i] = (d.prev_nlsf_q15[i] as i32
                + ((d.indices.nlsf_interp_coef_q2 as i32)
                    .wrapping_mul(p_nlsf_q15[i] as i32 - d.prev_nlsf_q15[i] as i32)
                    >> 2)) as i16;
        }
        nlsf2a(&mut ctrl.pred_coef_q12[0], &p_nlsf0_q15, order);
    } else {
        let (a, b) = ctrl.pred_coef_q12.split_at_mut(1);
        a[0][..order].copy_from_slice(&b[0][..order]);
    }
    d.prev_nlsf_q15[..order].copy_from_slice(&p_nlsf_q15[..order]);
    if d.loss_cnt != 0 {
        bwexpander(&mut ctrl.pred_coef_q12[0], order, BWE_AFTER_LOSS_Q16);
        bwexpander(&mut ctrl.pred_coef_q12[1], order, BWE_AFTER_LOSS_Q16);
    }
    if d.indices.signal_type as i32 == TYPE_VOICED {
        decode_pitch(
            d.indices.lag_index,
            d.indices.contour_index,
            &mut ctrl.pitch_l,
            d.fs_khz,
            nb,
        );
        let cbk = SILK_LTP_VQ_PTRS_Q7[d.indices.per_index as usize];
        for k in 0..nb {
            let ix = d.indices.ltp_index[k] as usize;
            for i in 0..LTP_ORDER {
                ctrl.ltp_coef_q14[k * LTP_ORDER + i] =
                    lshift(cbk[ix * LTP_ORDER + i] as i32, 7) as i16;
            }
        }
        ctrl.ltp_scale_q14 = SILK_LTPSCALES_TABLE_Q14[d.indices.ltp_scale_index as usize] as i32;
    } else {
        ctrl.pitch_l[..nb].fill(0);
        ctrl.ltp_coef_q14[..LTP_ORDER * nb].fill(0);
        d.indices.per_index = 0;
        ctrl.ltp_scale_q14 = 0;
    }
}

/// The short-term prediction of a subframe: each value of `state`, after the
/// [`MAX_LPC_ORDER`] before it, is `res` plus the `ORDER` values before it weighted by `a_q12`
/// (nearest first). The products are whole numbers: their sum may be made in any order.
pub(crate) fn lpc_synthesis<const ORDER: usize>(
    state: &mut [i32],
    res: &[i32],
    a_q12: &[i16; MAX_LPC_ORDER],
    gain_q10: i32,
    xq: &mut [i16],
) {
    let mut oldest_first = [0i32; ORDER];
    for (to, &a) in oldest_first.iter_mut().rev().zip(a_q12) {
        *to = a as i32;
    }
    for (i, (xq, &res)) in xq.iter_mut().zip(res).enumerate() {
        let at = MAX_LPC_ORDER + i;
        let p = state[at - ORDER..at]
            .iter()
            .zip(&oldest_first)
            .fold((ORDER >> 1) as i32, |p, (&s, &a)| smlawb(p, s, a));
        let now = add_sat32(res, lshift_sat32(p, 4));
        state[at] = now;
        *xq = sat16(rshift_round(smulww(now, gain_q10), 8)) as i16;
    }
}

/// `silk_decode_core`: excitation, long- and short-term synthesis into `xq`.
pub(crate) fn decode_core(
    d: &mut ChannelState,
    ctrl: &mut DecoderControl,
    xq: &mut [i16],
    pulses: &[i16],
) {
    let ltp_mem = d.ltp_mem_length as usize;
    let frame_len = d.frame_length as usize;
    let subfr_len = d.subfr_length as usize;
    let order = d.lpc_order as usize;
    let mut s_ltp = vec![0i16; ltp_mem];
    let mut s_ltp_q15 = vec![0i32; ltp_mem + frame_len];
    let mut res_q14 = vec![0i32; subfr_len];
    let mut s_lpc_q14 = vec![0i32; subfr_len + MAX_LPC_ORDER];
    // The order is 10 or 16 (see `decoder_set_fs`); at 16 all of these are used.
    let mut a_q12_tmp = [0i16; MAX_LPC_ORDER];

    let offset_q10 = SILK_QUANTIZATION_OFFSETS_Q10[(d.indices.signal_type >> 1) as usize]
        [d.indices.quant_offset_type as usize];
    let nlsf_interpolation_flag = d.indices.nlsf_interp_coef_q2 < 1 << 2;

    let mut rand_seed = d.indices.seed as i32;
    for i in 0..frame_len {
        rand_seed = rand(rand_seed);
        let mut e = lshift(pulses[i] as i32, 14);
        if e > 0 {
            e -= QUANT_LEVEL_ADJUST_Q10 << 4;
        } else if e < 0 {
            e += QUANT_LEVEL_ADJUST_Q10 << 4;
        }
        e += offset_q10 << 4;
        if rand_seed < 0 {
            e = -e;
        }
        d.exc_q14[i] = e;
        rand_seed = rand_seed.wrapping_add(pulses[i] as i32);
    }

    s_lpc_q14[..MAX_LPC_ORDER].copy_from_slice(&d.s_lpc_q14_buf);
    let mut pexc = 0usize;
    let mut pxq = 0usize;
    let mut s_ltp_buf_idx = ltp_mem;
    let mut lag = 0i32;
    for k in 0..d.nb_subfr as usize {
        let a_q12 = ctrl.pred_coef_q12[k >> 1];
        a_q12_tmp[..order].copy_from_slice(&a_q12[..order]);
        let b_off = k * LTP_ORDER;
        let mut signal_type = d.indices.signal_type as i32;
        let gain_q10 = ctrl.gains_q16[k] >> 6;
        let mut inv_gain_q31 = inverse32_varq(ctrl.gains_q16[k], 47);
        let gain_adj_q16 = if ctrl.gains_q16[k] != d.prev_gain_q16 {
            let g = div32_varq(d.prev_gain_q16, ctrl.gains_q16[k], 16);
            for v in s_lpc_q14.iter_mut().take(MAX_LPC_ORDER) {
                *v = smulww(g, *v);
            }
            g
        } else {
            1 << 16
        };
        d.prev_gain_q16 = ctrl.gains_q16[k];

        if d.loss_cnt != 0
            && d.prev_signal_type == TYPE_VOICED
            && d.indices.signal_type as i32 != TYPE_VOICED
            && k < MAX_NB_SUBFR / 2
        {
            ctrl.ltp_coef_q14[b_off..b_off + LTP_ORDER].fill(0);
            ctrl.ltp_coef_q14[b_off + LTP_ORDER / 2] = 4096; // SILK_FIX_CONST(0.25, 14)
            signal_type = TYPE_VOICED;
            ctrl.pitch_l[k] = d.lag_prev;
        }

        if signal_type == TYPE_VOICED {
            lag = ctrl.pitch_l[k];
            if k == 0 || (k == 2 && nlsf_interpolation_flag) {
                let start_idx = ltp_mem as i32 - lag - order as i32 - LTP_ORDER as i32 / 2;
                debug_assert!(start_idx > 0);
                let start_idx = start_idx.max(0) as usize;
                if k == 2 {
                    d.out_buf[ltp_mem..ltp_mem + 2 * subfr_len]
                        .copy_from_slice(&xq[..2 * subfr_len]);
                }
                lpc_analysis_filter(
                    &mut s_ltp[start_idx..],
                    &d.out_buf[start_idx + k * subfr_len..],
                    &a_q12,
                    ltp_mem - start_idx,
                    order,
                );
                if k == 0 {
                    inv_gain_q31 = lshift(smulwb(inv_gain_q31, ctrl.ltp_scale_q14), 2);
                }
                for i in 0..(lag as usize + LTP_ORDER / 2) {
                    s_ltp_q15[s_ltp_buf_idx - i - 1] =
                        smulwb(inv_gain_q31, s_ltp[ltp_mem - i - 1] as i32);
                }
            } else if gain_adj_q16 != 1 << 16 {
                for i in 0..(lag as usize + LTP_ORDER / 2) {
                    let j = s_ltp_buf_idx - i - 1;
                    s_ltp_q15[j] = smulww(gain_adj_q16, s_ltp_q15[j]);
                }
            }
        }

        let voiced = signal_type == TYPE_VOICED;
        if voiced {
            let b = &ctrl.ltp_coef_q14[b_off..b_off + LTP_ORDER];
            let mut pl = s_ltp_buf_idx - lag as usize + LTP_ORDER / 2;
            for i in 0..subfr_len {
                let mut p = 2i32;
                p = smlawb(p, s_ltp_q15[pl], b[0] as i32);
                p = smlawb(p, s_ltp_q15[pl - 1], b[1] as i32);
                p = smlawb(p, s_ltp_q15[pl - 2], b[2] as i32);
                p = smlawb(p, s_ltp_q15[pl - 3], b[3] as i32);
                p = smlawb(p, s_ltp_q15[pl - 4], b[4] as i32);
                pl += 1;
                res_q14[i] = d.exc_q14[pexc + i].wrapping_add(lshift(p, 1));
                s_ltp_q15[s_ltp_buf_idx] = lshift(res_q14[i], 1);
                s_ltp_buf_idx += 1;
            }
        }
        let res = if voiced {
            &res_q14[..]
        } else {
            &d.exc_q14[pexc..pexc + subfr_len]
        };
        let xq = &mut xq[pxq..pxq + subfr_len];
        match order {
            10 => lpc_synthesis::<10>(&mut s_lpc_q14, res, &a_q12_tmp, gain_q10, xq),
            _ => lpc_synthesis::<MAX_LPC_ORDER>(&mut s_lpc_q14, res, &a_q12_tmp, gain_q10, xq),
        }
        s_lpc_q14.copy_within(subfr_len..subfr_len + MAX_LPC_ORDER, 0);
        pexc += subfr_len;
        pxq += subfr_len;
    }
    d.s_lpc_q14_buf.copy_from_slice(&s_lpc_q14[..MAX_LPC_ORDER]);
}

/// `silk_decode_frame`: decodes (or conceals) one frame into `p_out`; returns its length.
pub(crate) fn decode_frame(
    d: &mut ChannelState,
    rd: &mut RangeDecoder,
    p_out: &mut [i16],
    lost_flag: i32,
    cond_coding: i32,
) -> i32 {
    let mut ctrl = DecoderControl::default();
    let l = d.frame_length as usize;
    ctrl.ltp_scale_q14 = 0;
    if lost_flag == FLAG_DECODE_NORMAL
        || (lost_flag == FLAG_DECODE_LBRR && d.lbrr_flags[d.n_frames_decoded as usize] == 1)
    {
        let mut pulses =
            vec![0i16; (l + SHELL_CODEC_FRAME_LENGTH - 1) & !(SHELL_CODEC_FRAME_LENGTH - 1)];
        let nfd = d.n_frames_decoded as usize;
        decode_indices(d, rd, nfd, lost_flag != 0, cond_coding);
        decode_pulses(
            rd,
            &mut pulses,
            d.indices.signal_type as i32,
            d.indices.quant_offset_type as i32,
            d.frame_length,
        );
        decode_parameters(d, &mut ctrl, cond_coding);
        decode_core(d, &mut ctrl, p_out, &pulses);
        plc(d, &mut ctrl, p_out, false);
        d.loss_cnt = 0;
        d.prev_signal_type = d.indices.signal_type as i32;
        d.first_frame_after_reset = 0;
    } else {
        d.indices.signal_type = d.prev_signal_type as i8;
        plc(d, &mut ctrl, p_out, true);
    }
    let mv_len = (d.ltp_mem_length - d.frame_length) as usize;
    d.out_buf.copy_within(l..l + mv_len, 0);
    d.out_buf[mv_len..mv_len + l].copy_from_slice(&p_out[..l]);
    cng(d, &ctrl, p_out, l);
    plc_glue_frames(d, p_out, l);
    d.lag_prev = ctrl.pitch_l[d.nb_subfr as usize - 1];
    l as i32
}
