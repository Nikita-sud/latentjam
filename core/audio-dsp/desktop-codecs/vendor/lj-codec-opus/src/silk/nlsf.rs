// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, silk/NLSF_unpack.c, silk/NLSF_decode.c, silk/NLSF_stabilize.c,
// silk/NLSF2A.c, Copyright (c) 2006-2011 Skype Limited, BSD 3-Clause (see COPYING.libopus).

//! Normalised line spectral frequencies: dequantisation, stabilisation and conversion to LPC.

use super::macros::*;
use super::sigproc::{
    bwexpander_32, insertion_sort_increasing_all_values_i16, lpc_fit, lpc_inverse_pred_gain,
};
use super::tables::{NlsfCb, SILK_LSFCOSTAB_FIX_Q12};
use super::{MAX_LPC_ORDER, MAX_LPC_STABILIZE_ITERATIONS, NLSF_QUANT_MAX_AMPLITUDE};

/// `silk_NLSF_unpack`: entropy-table indices and predictor coefficients for a first-stage index.
pub fn nlsf_unpack(ec_ix: &mut [i16], pred_q8: &mut [u8], cb: &NlsfCb, cb1_index: usize) {
    let order = cb.order as usize;
    let sel = &cb.ec_sel[cb1_index * order / 2..];
    for (n, i) in (0..order).step_by(2).enumerate() {
        let entry = sel[n] as i32;
        ec_ix[i] = smulbb((entry >> 1) & 7, 2 * NLSF_QUANT_MAX_AMPLITUDE + 1) as i16;
        pred_q8[i] = cb.pred_q8[i + (entry & 1) as usize * (order - 1)];
        ec_ix[i + 1] = smulbb((entry >> 5) & 7, 2 * NLSF_QUANT_MAX_AMPLITUDE + 1) as i16;
        pred_q8[i + 1] = cb.pred_q8[i + ((entry >> 4) & 1) as usize * (order - 1) + 1];
    }
}

/// `silk_NLSF_residual_dequant`
fn nlsf_residual_dequant(
    x_q10: &mut [i16],
    indices: &[i8],
    pred_coef_q8: &[u8],
    quant_step_size_q16: i32,
    order: usize,
) {
    let mut out_q10: i32 = 0;
    for i in (0..order).rev() {
        let pred_q10 = smulbb(out_q10, pred_coef_q8[i] as i16 as i32) >> 8;
        out_q10 = lshift(indices[i] as i32, 10);
        // SILK_FIX_CONST(NLSF_QUANT_LEVEL_ADJ, 10) = 102
        if out_q10 > 0 {
            out_q10 -= 102;
        } else if out_q10 < 0 {
            out_q10 += 102;
        }
        out_q10 = smlawb(pred_q10, out_q10, quant_step_size_q16);
        x_q10[i] = out_q10 as i16;
    }
}

/// `silk_NLSF_decode`: NLSF vector (Q15) from the quantisation indices.
pub fn nlsf_decode(p_nlsf_q15: &mut [i16], nlsf_indices: &[i8], cb: &NlsfCb) {
    let order = cb.order as usize;
    let mut pred_q8 = [0u8; MAX_LPC_ORDER];
    let mut ec_ix = [0i16; MAX_LPC_ORDER];
    let mut res_q10 = [0i16; MAX_LPC_ORDER];
    let i0 = nlsf_indices[0] as usize;
    nlsf_unpack(&mut ec_ix, &mut pred_q8, cb, i0);
    nlsf_residual_dequant(
        &mut res_q10,
        &nlsf_indices[1..],
        &pred_q8,
        cb.quant_step_size_q16,
        order,
    );
    let el = &cb.cb1_nlsf_q8[i0 * order..];
    let wt = &cb.cb1_wght_q9[i0 * order..];
    for i in 0..order {
        let tmp = (lshift(res_q10[i] as i32, 14) / wt[i] as i32)
            .wrapping_add(lshift(el[i] as i16 as i32, 7));
        p_nlsf_q15[i] = limit(tmp, 0, 32767) as i16;
    }
    nlsf_stabilize(p_nlsf_q15, cb.delta_min_q15, order);
}

/// `silk_NLSF_stabilize`: enforces the minimum distances between NLSFs.
pub fn nlsf_stabilize(nlsf_q15: &mut [i16], ndelta_min_q15: &[i16], l: usize) {
    const MAX_LOOPS: usize = 20;
    let dm = |i: usize| ndelta_min_q15[i] as i32;
    let mut loops = 0;
    while loops < MAX_LOOPS {
        let mut min_diff_q15 = nlsf_q15[0] as i32 - dm(0);
        let mut ii = 0usize;
        for i in 1..l {
            let diff = nlsf_q15[i] as i32 - (nlsf_q15[i - 1] as i32 + dm(i));
            if diff < min_diff_q15 {
                min_diff_q15 = diff;
                ii = i;
            }
        }
        let diff = (1 << 15) - (nlsf_q15[l - 1] as i32 + dm(l));
        if diff < min_diff_q15 {
            min_diff_q15 = diff;
            ii = l;
        }
        if min_diff_q15 >= 0 {
            return;
        }
        if ii == 0 {
            nlsf_q15[0] = ndelta_min_q15[0];
        } else if ii == l {
            nlsf_q15[l - 1] = ((1 << 15) - dm(l)) as i16;
        } else {
            let mut min_center_q15: i32 = 0;
            for k in 0..ii {
                min_center_q15 += dm(k);
            }
            min_center_q15 += dm(ii) >> 1;
            let mut max_center_q15: i32 = 1 << 15;
            for k in (ii + 1..=l).rev() {
                max_center_q15 -= dm(k);
            }
            max_center_q15 -= dm(ii) >> 1;
            let center_freq_q15 = limit(
                rshift_round(nlsf_q15[ii - 1] as i32 + nlsf_q15[ii] as i32, 1),
                min_center_q15,
                max_center_q15,
            ) as i16;
            nlsf_q15[ii - 1] = (center_freq_q15 as i32 - (dm(ii) >> 1)) as i16;
            nlsf_q15[ii] = (nlsf_q15[ii - 1] as i32 + dm(ii)) as i16;
        }
        loops += 1;
    }
    // Fall-back method, rarely reached.
    insertion_sort_increasing_all_values_i16(&mut nlsf_q15[..l]);
    nlsf_q15[0] = (nlsf_q15[0] as i32).max(dm(0)) as i16;
    for i in 1..l {
        let s = sat16(nlsf_q15[i - 1] as i32 + dm(i));
        nlsf_q15[i] = (nlsf_q15[i] as i32).max(s) as i16;
    }
    nlsf_q15[l - 1] = (nlsf_q15[l - 1] as i32).min((1 << 15) - dm(l)) as i16;
    for i in (0..l - 1).rev() {
        nlsf_q15[i] = (nlsf_q15[i] as i32).min(nlsf_q15[i + 1] as i32 - dm(i + 1)) as i16;
    }
}

const QA: i32 = 16;

/// `silk_NLSF2A_find_poly`
fn nlsf2a_find_poly(out: &mut [i32], c_lsf: &[i32], off: usize, dd: usize) {
    out[0] = lshift(1, QA);
    out[1] = c_lsf[off].wrapping_neg();
    for k in 1..dd {
        let ftmp = c_lsf[off + 2 * k];
        out[k + 1] = lshift(out[k - 1], 1)
            .wrapping_sub(rshift_round64(ftmp as i64 * out[k] as i64, QA) as i32);
        let mut n = k;
        while n > 1 {
            out[n] = out[n].wrapping_add(
                out[n - 2].wrapping_sub(rshift_round64(ftmp as i64 * out[n - 1] as i64, QA) as i32),
            );
            n -= 1;
        }
        out[1] = out[1].wrapping_sub(ftmp);
    }
}

/// `silk_NLSF2A`: LPC coefficients (Q12) from NLSFs (Q15); `d` is 10 or 16.
pub fn nlsf2a(a_q12: &mut [i16], nlsf: &[i16], d: usize) {
    const ORDERING16: [u8; 16] = [0, 15, 8, 7, 4, 11, 12, 3, 2, 13, 10, 5, 6, 9, 14, 1];
    const ORDERING10: [u8; 10] = [0, 9, 6, 3, 4, 5, 8, 1, 2, 7];
    let ordering: &[u8] = if d == 16 { &ORDERING16 } else { &ORDERING10 };
    let mut cos_lsf_qa = [0i32; 24];
    let mut p = [0i32; 13];
    let mut q = [0i32; 13];
    let mut a32_qa1 = [0i32; 24];
    for k in 0..d {
        let f_int = (nlsf[k] as i32) >> (15 - 7);
        let f_frac = nlsf[k] as i32 - lshift(f_int, 15 - 7);
        let cos_val = SILK_LSFCOSTAB_FIX_Q12[f_int as usize] as i32;
        let delta = SILK_LSFCOSTAB_FIX_Q12[f_int as usize + 1] as i32 - cos_val;
        cos_lsf_qa[ordering[k] as usize] = rshift_round(
            lshift(cos_val, 8).wrapping_add(delta.wrapping_mul(f_frac)),
            20 - QA,
        );
    }
    let dd = d >> 1;
    nlsf2a_find_poly(&mut p, &cos_lsf_qa, 0, dd);
    nlsf2a_find_poly(&mut q, &cos_lsf_qa, 1, dd);
    for k in 0..dd {
        let ptmp = p[k + 1].wrapping_add(p[k]);
        let qtmp = q[k + 1].wrapping_sub(q[k]);
        a32_qa1[k] = qtmp.wrapping_neg().wrapping_sub(ptmp);
        a32_qa1[d - k - 1] = qtmp.wrapping_sub(ptmp);
    }
    lpc_fit(a_q12, &mut a32_qa1, 12, QA + 1, d);
    let mut i = 0;
    while lpc_inverse_pred_gain(a_q12, d) == 0 && i < MAX_LPC_STABILIZE_ITERATIONS {
        bwexpander_32(&mut a32_qa1, d, 65536 - lshift(2, i));
        for k in 0..d {
            a_q12[k] = rshift_round(a32_qa1[k], QA + 1 - 12) as i16;
        }
        i += 1;
    }
}
