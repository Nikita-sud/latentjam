// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, celt/quant_bands.c (decoder side) and celt/laplace.c
// (ec_laplace_decode), Copyright (c) 2007-2008 CSIRO, Copyright (c) 2007-2009 Xiph.Org
// Foundation, BSD 3-Clause (see COPYING.libopus).

//! Band energy dequantisation: coarse (Laplace-coded, predicted), fine and final bits.

use super::mathops::max32;
use super::rate::MAX_FINE_BITS;
use super::tables::{BETA_COEF, BETA_INTRA, E_PROB_MODEL, PRED_COEF, SMALL_ENERGY_ICDF};
use super::NB_EBANDS;
use crate::range::RangeDecoder;

const LAPLACE_LOG_MINP: u32 = 0;
const LAPLACE_MINP: u32 = 1 << LAPLACE_LOG_MINP;
const LAPLACE_NMIN: u32 = 16;

fn ec_laplace_get_freq1(fs0: u32, decay: i32) -> u32 {
    let ft = (32768u32 - LAPLACE_MINP * (2 * LAPLACE_NMIN)).wrapping_sub(fs0);
    ft.wrapping_mul((16384 - decay) as u32) >> 15
}

/// `ec_laplace_decode`
pub fn ec_laplace_decode(dec: &mut RangeDecoder, fs0: u32, decay: i32) -> i32 {
    let mut val: i32 = 0;
    let mut fs = fs0;
    let fm = dec.decode_bin(15);
    let mut fl: u32 = 0;
    if fm >= fs {
        val += 1;
        fl = fs;
        fs = ec_laplace_get_freq1(fs, decay) + LAPLACE_MINP;
        while fs > LAPLACE_MINP && fm >= fl.wrapping_add(2u32.wrapping_mul(fs)) {
            fs = fs.wrapping_mul(2);
            fl = fl.wrapping_add(fs);
            fs = (fs.wrapping_sub(2 * LAPLACE_MINP)).wrapping_mul(decay as u32) >> 15;
            fs += LAPLACE_MINP;
            val += 1;
        }
        if fs <= LAPLACE_MINP {
            let di = (fm.wrapping_sub(fl)) >> (LAPLACE_LOG_MINP + 1);
            val = val.wrapping_add(di as i32);
            fl = fl.wrapping_add(2u32.wrapping_mul(di).wrapping_mul(LAPLACE_MINP));
        }
        if fm < fl.wrapping_add(fs) {
            val = -val;
        } else {
            fl = fl.wrapping_add(fs);
        }
    }
    let fh = fl.wrapping_add(fs).min(32768);
    // A damaged stream can break the invariants the reference asserts; keep the update in range.
    let fl = fl.min(fh);
    dec.update(fl, fh, 32768);
    val
}

/// `unquant_coarse_energy`
pub fn unquant_coarse_energy(
    start: usize,
    end: usize,
    old_ebands: &mut [f32],
    intra: bool,
    dec: &mut RangeDecoder,
    c: usize,
    lm: usize,
) {
    let prob_model = &E_PROB_MODEL[(lm * 2 + intra as usize) * 42..];
    let mut prev = [0.0f32; 2];
    let (coef, beta) = if intra {
        (0.0f32, BETA_INTRA)
    } else {
        (PRED_COEF[lm], BETA_COEF[lm])
    };
    let budget = dec.storage as i32 * 8;
    for i in start..end {
        for ch in 0..c {
            let tell = dec.tell();
            let qi: i32 = if budget - tell >= 15 {
                let pi = 2 * i.min(20);
                ec_laplace_decode(
                    dec,
                    (prob_model[pi] as u32) << 7,
                    (prob_model[pi + 1] as i32) << 6,
                )
            } else if budget - tell >= 2 {
                let q = dec.icdf(&SMALL_ENERGY_ICDF, 2);
                (q >> 1) ^ -(q & 1)
            } else if budget - tell >= 1 {
                -(dec.bit_logp(1) as i32)
            } else {
                -1
            };
            let q = qi as f32;
            let idx = i + ch * NB_EBANDS;
            old_ebands[idx] = max32(-9.0f32, old_ebands[idx]);
            let tmp = coef * old_ebands[idx] + prev[ch] + q;
            old_ebands[idx] = tmp;
            prev[ch] = prev[ch] + q - beta * q;
        }
    }
}

/// `unquant_fine_energy`
pub fn unquant_fine_energy(
    start: usize,
    end: usize,
    old_ebands: &mut [f32],
    fine_quant: &[i32],
    dec: &mut RangeDecoder,
    c: usize,
) {
    for i in start..end {
        if fine_quant[i] <= 0 {
            continue;
        }
        for ch in 0..c {
            let q2 = dec.bits(fine_quant[i] as u32);
            let offset =
                (q2 as f32 + 0.5f32) * ((1i32 << (14 - fine_quant[i])) as f32) * (1.0f32 / 16384.0)
                    - 0.5f32;
            old_ebands[i + ch * NB_EBANDS] += offset;
        }
    }
}

/// `unquant_energy_finalise`
#[allow(clippy::too_many_arguments)]
pub fn unquant_energy_finalise(
    start: usize,
    end: usize,
    old_ebands: &mut [f32],
    fine_quant: &[i32],
    fine_priority: &[i32],
    mut bits_left: i32,
    dec: &mut RangeDecoder,
    c: usize,
) {
    for prio in 0..2 {
        let mut i = start;
        while i < end && bits_left >= c as i32 {
            if fine_quant[i] >= MAX_FINE_BITS || fine_priority[i] != prio {
                i += 1;
                continue;
            }
            for ch in 0..c {
                let q2 = dec.bits(1);
                let offset = (q2 as f32 - 0.5f32)
                    * ((1i32 << (14 - fine_quant[i] - 1)) as f32)
                    * (1.0f32 / 16384.0);
                old_ebands[i + ch * NB_EBANDS] += offset;
                bits_left -= 1;
            }
            i += 1;
        }
    }
}
