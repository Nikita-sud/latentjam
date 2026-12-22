// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, celt/rate.c, celt/rate.h (decoder side),
// Copyright (c) 2007-2008 CSIRO, Copyright (c) 2007-2009 Xiph.Org Foundation,
// BSD 3-Clause (see COPYING.libopus).

//! Bit allocation (`clt_compute_allocation`) and the pulse-cache lookups.

use super::mathops::celt_udiv;
use super::tables::{
    BAND_ALLOCATION, CACHE_BITS50, CACHE_INDEX50, EBAND5MS, LOG2_FRAC_TABLE, LOGN400,
};
use super::NB_EBANDS;
use crate::range::{RangeDecoder, BITRES};

pub const LOG_MAX_PSEUDO: usize = 6;
pub const MAX_FINE_BITS: i32 = 8;
pub const FINE_OFFSET: i32 = 21;
pub const QTHETA_OFFSET: i32 = 4;
pub const QTHETA_OFFSET_TWOPHASE: i32 = 16;
const ALLOC_STEPS: i32 = 6;
const NB_ALLOC_VECTORS: i32 = 11;

/// `get_pulses`
#[inline]
pub fn get_pulses(i: i32) -> i32 {
    if i < 8 {
        i
    } else {
        (8 + (i & 7)) << ((i >> 3) - 1)
    }
}

/// The pulse cache row for `band` at `lm` (`m->cache.bits + m->cache.index[(LM+1)*nbEBands+band]`).
#[inline]
pub fn cache_row(band: usize, lm: i32) -> &'static [u8] {
    let idx = CACHE_INDEX50[((lm + 1) as usize) * NB_EBANDS + band];
    &CACHE_BITS50[idx.max(0) as usize..]
}

/// How many different rows the pulse cache has.
const ROWS: usize = {
    let (mut rows, mut i) = (0, 0);
    while i < CACHE_INDEX50.len() {
        if first_with_row(i) == i {
            rows += 1;
        }
        i += 1;
    }
    rows
};

/// The first place of `CACHE_INDEX50` with the row that place `i` has.
const fn first_with_row(i: usize) -> usize {
    let mut j = 0;
    while row_start(j) != row_start(i) {
        j += 1;
    }
    j
}

const fn row_start(i: usize) -> usize {
    let start = CACHE_INDEX50[i];
    if start < 0 {
        0
    } else {
        start as usize
    }
}

/// Which row each place of `CACHE_INDEX50` has, and the answers of [`search_pulses`] by row and
/// number of bits.
static ANSWERS: ([u8; CACHE_INDEX50.len()], [[u8; 256]; ROWS]) = {
    let mut row_of = [0; CACHE_INDEX50.len()];
    let mut answers = [[0; 256]; ROWS];
    let (mut rows, mut i) = (0, 0);
    while i < CACHE_INDEX50.len() {
        let first = first_with_row(i);
        if first == i {
            row_of[i] = rows as u8;
            let mut bits = 0;
            while bits < 256 {
                answers[rows][bits] = search_pulses(row_start(i), bits as i32) as u8;
                bits += 1;
            }
            rows += 1;
        } else {
            row_of[i] = row_of[first];
        }
        i += 1;
    }
    (row_of, answers)
};

/// `bits2pulses`: most answers are looked up, as this is asked for every codeword.
#[inline]
pub fn bits2pulses(band: usize, lm: i32, bits: i32) -> i32 {
    let place = (lm + 1) as usize * NB_EBANDS + band;
    match u8::try_from(bits) {
        Ok(bits) => i32::from(ANSWERS.1[usize::from(ANSWERS.0[place])][usize::from(bits)]),
        Err(_) => search_pulses(row_start(place), bits),
    }
}

/// `bits2pulses` as the reference works it out, for the pulse cache's row at `start`.
const fn search_pulses(start: usize, bits: i32) -> i32 {
    let cache = CACHE_BITS50.split_at(start).1;
    let mut lo: i32 = 0;
    let mut hi: i32 = cache[0] as i32;
    let bits = bits - 1;
    let mut step = 0;
    while step < LOG_MAX_PSEUDO {
        let mid = (lo + hi + 1) >> 1;
        let above = cache[mid as usize] as i32 >= bits;
        (lo, hi) = if above { (lo, mid) } else { (mid, hi) };
        step += 1;
    }
    let lov = if lo == 0 {
        -1
    } else {
        cache[lo as usize] as i32
    };
    if bits - lov <= cache[hi as usize] as i32 - bits {
        lo
    } else {
        hi
    }
}

/// `pulses2bits`
pub fn pulses2bits(band: usize, lm: i32, pulses: i32) -> i32 {
    let cache = cache_row(band, lm);
    if pulses == 0 {
        0
    } else {
        cache[pulses as usize] as i32 + 1
    }
}

#[inline]
fn eb(i: usize) -> i32 {
    EBAND5MS[i] as i32
}

#[allow(clippy::too_many_arguments)]
fn interp_bits2pulses(
    start: usize,
    end: usize,
    skip_start: usize,
    bits1: &[i32],
    bits2: &[i32],
    thresh: &[i32],
    cap: &[i32],
    mut total: i32,
    balance_out: &mut i32,
    skip_rsv: i32,
    intensity: &mut i32,
    mut intensity_rsv: i32,
    dual_stereo: &mut i32,
    mut dual_stereo_rsv: i32,
    bits: &mut [i32],
    ebits: &mut [i32],
    fine_priority: &mut [i32],
    c: i32,
    lm: i32,
    ec: &mut RangeDecoder,
) -> usize {
    let alloc_floor = c << BITRES;
    let stereo = (c > 1) as i32;
    let log_m = lm << BITRES;
    let mut lo = 0i32;
    let mut hi = 1i32 << ALLOC_STEPS;
    for _ in 0..ALLOC_STEPS {
        let mid = (lo + hi) >> 1;
        let mut psum = 0i32;
        let mut done = false;
        for j in (start..end).rev() {
            let tmp = bits1[j] + ((mid * bits2[j]) >> ALLOC_STEPS);
            if tmp >= thresh[j] || done {
                done = true;
                psum += tmp.min(cap[j]);
            } else if tmp >= alloc_floor {
                psum += alloc_floor;
            }
        }
        if psum > total {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    let mut psum = 0i32;
    let mut done = false;
    for j in (start..end).rev() {
        let mut tmp = bits1[j] + ((lo * bits2[j]) >> ALLOC_STEPS);
        if tmp < thresh[j] && !done {
            tmp = if tmp >= alloc_floor { alloc_floor } else { 0 };
        } else {
            done = true;
        }
        tmp = tmp.min(cap[j]);
        bits[j] = tmp;
        psum += tmp;
    }
    let mut coded_bands = end;
    loop {
        let j = coded_bands - 1;
        if j <= skip_start {
            total += skip_rsv;
            break;
        }
        let mut left = total - psum;
        let span = (eb(coded_bands) - eb(start)) as u32;
        let percoeff = celt_udiv(left as u32, span) as i32;
        left -= (eb(coded_bands) - eb(start)) * percoeff;
        let rem = (left - (eb(j) - eb(start))).max(0);
        let band_width = eb(coded_bands) - eb(j);
        let mut band_bits = bits[j] + percoeff * band_width + rem;
        if band_bits >= thresh[j].max(alloc_floor + (1 << BITRES)) {
            if ec.bit_logp(1) {
                break;
            }
            psum += 1 << BITRES;
            band_bits -= 1 << BITRES;
        }
        psum -= bits[j] + intensity_rsv;
        if intensity_rsv > 0 {
            intensity_rsv = LOG2_FRAC_TABLE[j - start] as i32;
        }
        psum += intensity_rsv;
        if band_bits >= alloc_floor {
            psum += alloc_floor;
            bits[j] = alloc_floor;
        } else {
            bits[j] = 0;
        }
        coded_bands -= 1;
    }
    if intensity_rsv > 0 {
        *intensity = start as i32 + ec.uint((coded_bands + 1 - start) as u32) as i32;
    } else {
        *intensity = 0;
    }
    if *intensity <= start as i32 {
        total += dual_stereo_rsv;
        dual_stereo_rsv = 0;
    }
    if dual_stereo_rsv > 0 {
        *dual_stereo = ec.bit_logp(1) as i32;
    } else {
        *dual_stereo = 0;
    }
    let mut left = total - psum;
    let span = (eb(coded_bands) - eb(start)) as u32;
    let percoeff = celt_udiv(left as u32, span) as i32;
    left -= (eb(coded_bands) - eb(start)) * percoeff;
    for j in start..coded_bands {
        bits[j] += percoeff * (eb(j + 1) - eb(j));
    }
    for j in start..coded_bands {
        let tmp = left.min(eb(j + 1) - eb(j));
        bits[j] += tmp;
        left -= tmp;
    }
    let mut balance = 0i32;
    let mut j = start;
    while j < coded_bands {
        let n0 = eb(j + 1) - eb(j);
        let n = n0 << lm;
        let bit = bits[j] + balance;
        let mut excess;
        if n > 1 {
            excess = (bit - cap[j]).max(0);
            bits[j] = bit - excess;
            let den =
                c * n + ((c == 2 && n > 2 && *dual_stereo == 0 && (j as i32) < *intensity) as i32);
            let nclogn = den * (LOGN400[j] as i32 + log_m);
            let mut offset = (nclogn >> 1) - den * FINE_OFFSET;
            if n == 2 {
                offset += (den << BITRES) >> 2;
            }
            if bits[j] + offset < (den * 2) << BITRES {
                offset += nclogn >> 2;
            } else if bits[j] + offset < (den * 3) << BITRES {
                offset += nclogn >> 3;
            }
            ebits[j] = (bits[j] + offset + (den << (BITRES - 1))).max(0);
            ebits[j] = (celt_udiv(ebits[j] as u32, den as u32) >> BITRES) as i32;
            if c * ebits[j] > (bits[j] >> BITRES) {
                ebits[j] = bits[j] >> stereo >> BITRES;
            }
            ebits[j] = ebits[j].min(MAX_FINE_BITS);
            fine_priority[j] = (ebits[j] * (den << BITRES) >= bits[j] + offset) as i32;
            bits[j] -= (c * ebits[j]) << BITRES;
        } else {
            excess = (bit - (c << BITRES)).max(0);
            bits[j] = bit - excess;
            ebits[j] = 0;
            fine_priority[j] = 1;
        }
        if excess > 0 {
            let extra_fine = (excess >> (stereo + BITRES as i32)).min(MAX_FINE_BITS - ebits[j]);
            ebits[j] += extra_fine;
            let extra_bits = (extra_fine * c) << BITRES;
            fine_priority[j] = (extra_bits >= excess - balance) as i32;
            excess -= extra_bits;
        }
        balance = excess;
        j += 1;
    }
    *balance_out = balance;
    while j < end {
        ebits[j] = bits[j] >> stereo >> BITRES;
        bits[j] = 0;
        fine_priority[j] = (ebits[j] < 1) as i32;
        j += 1;
    }
    coded_bands
}

/// `clt_compute_allocation` (decoder: `encode` = 0).
#[allow(clippy::too_many_arguments)]
pub fn clt_compute_allocation(
    start: usize,
    end: usize,
    offsets: &[i32],
    cap: &[i32],
    alloc_trim: i32,
    intensity: &mut i32,
    dual_stereo: &mut i32,
    total: i32,
    balance: &mut i32,
    pulses: &mut [i32],
    ebits: &mut [i32],
    fine_priority: &mut [i32],
    c: i32,
    lm: i32,
    ec: &mut RangeDecoder,
) -> usize {
    let mut total = total.max(0);
    let len = NB_EBANDS;
    let mut skip_start = start;
    let skip_rsv = if total >= 1 << BITRES { 1 << BITRES } else { 0 };
    total -= skip_rsv;
    let mut intensity_rsv = 0;
    let mut dual_stereo_rsv = 0;
    if c == 2 {
        intensity_rsv = LOG2_FRAC_TABLE[end - start] as i32;
        if intensity_rsv > total {
            intensity_rsv = 0;
        } else {
            total -= intensity_rsv;
            dual_stereo_rsv = if total >= 1 << BITRES { 1 << BITRES } else { 0 };
            total -= dual_stereo_rsv;
        }
    }
    let mut bits1 = [0i32; NB_EBANDS];
    let mut bits2 = [0i32; NB_EBANDS];
    let mut thresh = [0i32; NB_EBANDS];
    let mut trim_offset = [0i32; NB_EBANDS];
    for j in start..end {
        thresh[j] = (c << BITRES).max(((3 * (eb(j + 1) - eb(j))) << lm << BITRES) >> 4);
        trim_offset[j] = (c
            * (eb(j + 1) - eb(j))
            * (alloc_trim - 5 - lm)
            * (end as i32 - j as i32 - 1)
            * (1 << (lm + BITRES as i32)))
            >> 6;
        if (eb(j + 1) - eb(j)) << lm == 1 {
            trim_offset[j] -= c << BITRES;
        }
    }
    let mut lo: i32 = 1;
    let mut hi: i32 = NB_ALLOC_VECTORS - 1;
    loop {
        let mut done = false;
        let mut psum = 0i32;
        let mid = (lo + hi) >> 1;
        for j in (start..end).rev() {
            let n = eb(j + 1) - eb(j);
            let mut bitsj = (c * n * BAND_ALLOCATION[mid as usize * len + j] as i32) << lm >> 2;
            if bitsj > 0 {
                bitsj = (bitsj + trim_offset[j]).max(0);
            }
            bitsj += offsets[j];
            if bitsj >= thresh[j] || done {
                done = true;
                psum += bitsj.min(cap[j]);
            } else if bitsj >= c << BITRES {
                psum += c << BITRES;
            }
        }
        if psum > total {
            hi = mid - 1;
        } else {
            lo = mid + 1;
        }
        if lo > hi {
            break;
        }
    }
    hi = lo;
    lo -= 1;
    for j in start..end {
        let n = eb(j + 1) - eb(j);
        let mut bits1j = (c * n * BAND_ALLOCATION[lo as usize * len + j] as i32) << lm >> 2;
        let mut bits2j = if hi >= NB_ALLOC_VECTORS {
            cap[j]
        } else {
            (c * n * BAND_ALLOCATION[hi as usize * len + j] as i32) << lm >> 2
        };
        if bits1j > 0 {
            bits1j = (bits1j + trim_offset[j]).max(0);
        }
        if bits2j > 0 {
            bits2j = (bits2j + trim_offset[j]).max(0);
        }
        if lo > 0 {
            bits1j += offsets[j];
        }
        bits2j += offsets[j];
        if offsets[j] > 0 {
            skip_start = j;
        }
        bits2j = (bits2j - bits1j).max(0);
        bits1[j] = bits1j;
        bits2[j] = bits2j;
    }
    interp_bits2pulses(
        start,
        end,
        skip_start,
        &bits1,
        &bits2,
        &thresh,
        cap,
        total,
        balance,
        skip_rsv,
        intensity,
        intensity_rsv,
        dual_stereo,
        dual_stereo_rsv,
        pulses,
        ebits,
        fine_priority,
        c,
        lm,
        ec,
    )
}
