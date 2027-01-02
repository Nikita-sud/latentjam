// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, silk/bwexpander.c, silk/bwexpander_32.c, silk/sum_sqr_shift.c,
// silk/lin2log.c, silk/log2lin.c, silk/sort.c, silk/LPC_analysis_filter.c,
// silk/LPC_inv_pred_gain.c, silk/LPC_fit.c, Copyright (c) 2006-2011 Skype Limited,
// BSD 3-Clause (see COPYING.libopus).

//! Small SILK signal-processing routines used by the decoder.

use super::macros::*;

/// `silk_bwexpander`: chirp (bandwidth-expand) an AR filter in Q12.
pub fn bwexpander(ar: &mut [i16], d: usize, mut chirp_q16: i32) {
    let chirp_minus_one_q16 = chirp_q16 - 65536;
    for a in ar.iter_mut().take(d - 1) {
        *a = rshift_round(chirp_q16.wrapping_mul(*a as i32), 16) as i16;
        chirp_q16 = chirp_q16.wrapping_add(rshift_round(
            chirp_q16.wrapping_mul(chirp_minus_one_q16),
            16,
        ));
    }
    ar[d - 1] = rshift_round(chirp_q16.wrapping_mul(ar[d - 1] as i32), 16) as i16;
}

/// `silk_bwexpander_32`
pub fn bwexpander_32(ar: &mut [i32], d: usize, mut chirp_q16: i32) {
    let chirp_minus_one_q16 = chirp_q16 - 65536;
    for a in ar.iter_mut().take(d - 1) {
        *a = smulww(chirp_q16, *a);
        chirp_q16 = chirp_q16.wrapping_add(rshift_round(
            chirp_q16.wrapping_mul(chirp_minus_one_q16),
            16,
        ));
    }
    ar[d - 1] = smulww(chirp_q16, ar[d - 1]);
}

/// `silk_sum_sqr_shift`: energy of `x` and the right shift that keeps it in 32 bits.
pub fn sum_sqr_shift(x: &[i16]) -> (i32, i32) {
    let len = x.len() as i32;
    let pass = |shft: i32, init: i32| -> i32 {
        let mut nrg = init;
        let mut i = 0usize;
        while (i as i32) < len - 1 {
            let mut t = smulbb(x[i] as i32, x[i] as i32) as u32;
            t = t.wrapping_add(smulbb(x[i + 1] as i32, x[i + 1] as i32) as u32);
            nrg = (nrg as u32).wrapping_add(t >> shft) as i32;
            i += 2;
        }
        if (i as i32) < len {
            let t = smulbb(x[i] as i32, x[i] as i32) as u32;
            nrg = (nrg as u32).wrapping_add(t >> shft) as i32;
        }
        nrg
    };
    let mut shft = 31 - clz32(len);
    let nrg = pass(shft, len);
    shft = (shft + 3 - clz32(nrg)).max(0);
    let nrg = pass(shft, 0);
    (nrg, shft)
}

/// `silk_lin2log`: approximately 128 * log2(in). Encoder-only in libopus; kept to test
/// [`log2lin`].
#[cfg(test)]
pub fn lin2log(in_lin: i32) -> i32 {
    let (lz, frac_q7) = clz_frac(in_lin);
    smlawb(frac_q7, frac_q7.wrapping_mul(128 - frac_q7), 179).wrapping_add(lshift(31 - lz, 7))
}

/// `silk_log2lin`: approximately 2^(in / 128).
pub fn log2lin(in_log_q7: i32) -> i32 {
    if in_log_q7 < 0 {
        return 0;
    } else if in_log_q7 >= 3967 {
        return i32::MAX;
    }
    let mut out = lshift(1, in_log_q7 >> 7);
    let frac_q7 = in_log_q7 & 0x7f;
    let p = smlawb(frac_q7, smulbb(frac_q7, 128 - frac_q7), -174);
    if in_log_q7 < 2048 {
        out = out.wrapping_add(out.wrapping_mul(p) >> 7);
    } else {
        out = mla(out, out >> 7, p);
    }
    out
}

/// `silk_insertion_sort_increasing_all_values_int16`
pub fn insertion_sort_increasing_all_values_i16(a: &mut [i16]) {
    for i in 1..a.len() {
        let value = a[i];
        let mut j = i as isize - 1;
        while j >= 0 && value < a[j as usize] {
            a[(j + 1) as usize] = a[j as usize];
            j -= 1;
        }
        a[(j + 1) as usize] = value;
    }
}

/// `silk_LPC_analysis_filter`: out[d..len] = in filtered by 1 - B(z); out[..d] = 0.
pub fn lpc_analysis_filter(out: &mut [i16], inp: &[i16], b: &[i16], len: usize, d: usize) {
    debug_assert!(d >= 6 && d.is_multiple_of(2) && d <= len);
    let mut oldest_first = [0i16; 16];
    let taps = &mut oldest_first[..d];
    for (to, &b) in taps.iter_mut().rev().zip(b) {
        *to = b;
    }
    for (out, line) in out[d..len].iter_mut().zip(inp[..len].windows(d + 1)) {
        let (before, now) = (&line[..d], line[d]);
        let predicted = before
            .iter()
            .zip(&*taps)
            .fold(0i32, |acc, (&x, &b)| acc.wrapping_add(x as i32 * b as i32));
        let left = lshift(now as i32, 12).wrapping_sub(predicted);
        *out = sat16(rshift_round(left, 12)) as i16;
    }
    for o in out.iter_mut().take(d) {
        *o = 0;
    }
}

const QA_INV: i32 = 24;
/// `SILK_FIX_CONST(0.99975, 24)`
const A_LIMIT: i32 = 16_773_022;
/// `SILK_FIX_CONST(1.0f / MAX_PREDICTION_POWER_GAIN, 30)`
const MIN_INV_GAIN_Q30: i32 = 107_374;

#[inline]
fn mul32_frac_q(a: i32, b: i32, q: i32) -> i32 {
    rshift_round64(a as i64 * b as i64, q) as i32
}

fn lpc_inverse_pred_gain_qa(a_qa: &mut [i32; 24], order: usize) -> i32 {
    let mut inv_gain_q30: i32 = 1 << 30;
    let mut k = order - 1;
    while k > 0 {
        if a_qa[k] > A_LIMIT || a_qa[k] < -A_LIMIT {
            return 0;
        }
        let rc_q31 = lshift(a_qa[k], 31 - QA_INV).wrapping_neg();
        let rc_mult1_q30 = (1i32 << 30).wrapping_sub(smmul(rc_q31, rc_q31));
        inv_gain_q30 = lshift(smmul(inv_gain_q30, rc_mult1_q30), 2);
        if inv_gain_q30 < MIN_INV_GAIN_Q30 {
            return 0;
        }
        let mult2q = 32 - clz32(abs(rc_mult1_q30));
        let rc_mult2 = inverse32_varq(rc_mult1_q30, mult2q + 30);
        for n in 0..(k + 1) >> 1 {
            let tmp1 = a_qa[n];
            let tmp2 = a_qa[k - n - 1];
            let t64 = rshift_round64(
                sub_sat32(tmp1, mul32_frac_q(tmp2, rc_q31, 31)) as i64 * rc_mult2 as i64,
                mult2q,
            );
            if t64 > i32::MAX as i64 || t64 < i32::MIN as i64 {
                return 0;
            }
            a_qa[n] = t64 as i32;
            let t64 = rshift_round64(
                sub_sat32(tmp2, mul32_frac_q(tmp1, rc_q31, 31)) as i64 * rc_mult2 as i64,
                mult2q,
            );
            if t64 > i32::MAX as i64 || t64 < i32::MIN as i64 {
                return 0;
            }
            a_qa[k - n - 1] = t64 as i32;
        }
        k -= 1;
    }
    if a_qa[k] > A_LIMIT || a_qa[k] < -A_LIMIT {
        return 0;
    }
    let rc_q31 = lshift(a_qa[0], 31 - QA_INV).wrapping_neg();
    let rc_mult1_q30 = (1i32 << 30).wrapping_sub(smmul(rc_q31, rc_q31));
    inv_gain_q30 = lshift(smmul(inv_gain_q30, rc_mult1_q30), 2);
    if inv_gain_q30 < MIN_INV_GAIN_Q30 {
        return 0;
    }
    inv_gain_q30
}

/// `silk_LPC_inverse_pred_gain`: inverse prediction gain in Q30, or 0 when unstable.
pub fn lpc_inverse_pred_gain(a_q12: &[i16], order: usize) -> i32 {
    let mut atmp = [0i32; 24];
    let mut dc_resp: i32 = 0;
    for k in 0..order {
        dc_resp = dc_resp.wrapping_add(a_q12[k] as i32);
        atmp[k] = lshift(a_q12[k] as i32, QA_INV - 12);
    }
    if dc_resp >= 4096 {
        return 0;
    }
    lpc_inverse_pred_gain_qa(&mut atmp, order)
}

/// `silk_LPC_fit`: converts `a_qin` (Q`qin`) to Q`qout` 16-bit coefficients, chirping until
/// they fit.
pub fn lpc_fit(a_qout: &mut [i16], a_qin: &mut [i32], qout: i32, qin: i32, d: usize) {
    let mut idx = 0usize;
    let mut i = 0;
    while i < 10 {
        let mut maxabs = 0i32;
        for (k, &a) in a_qin.iter().enumerate().take(d) {
            let absval = abs(a);
            if absval > maxabs {
                maxabs = absval;
                idx = k;
            }
        }
        maxabs = rshift_round(maxabs, qin - qout);
        if maxabs > i16::MAX as i32 {
            maxabs = maxabs.min(163_838);
            // SILK_FIX_CONST(0.999, 16) = 65470
            let chirp_q16 = 65470
                - lshift(maxabs - i16::MAX as i32, 14) / (maxabs.wrapping_mul(idx as i32 + 1) >> 2);
            bwexpander_32(a_qin, d, chirp_q16);
        } else {
            break;
        }
        i += 1;
    }
    if i == 10 {
        for k in 0..d {
            a_qout[k] = sat16(rshift_round(a_qin[k], qin - qout)) as i16;
            a_qin[k] = lshift(a_qout[k] as i32, qin - qout);
        }
    } else {
        for k in 0..d {
            a_qout[k] = rshift_round(a_qin[k], qin - qout) as i16;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_lin_roundtrip_is_close() {
        for v in [1, 2, 100, 1000, 65536, 1 << 20, 1 << 30] {
            let l = lin2log(v);
            let back = log2lin(l) as f64;
            assert!((back / v as f64 - 1.0).abs() < 0.02, "{v} {l} {back}");
        }
    }

    #[test]
    fn sort_works() {
        let mut a = [5i16, -3, 9, 0, 0, -32768, 32767];
        insertion_sort_increasing_all_values_i16(&mut a);
        assert_eq!(a, [-32768, -3, 0, 0, 5, 9, 32767]);
    }
}
