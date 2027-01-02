// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, celt/cwrs.c (the table-driven, non-SMALL_FOOTPRINT decoder),
// Copyright (c) 2007-2008 CSIRO, Copyright (c) 2007-2009 Xiph.Org Foundation,
// Copyright (c) 2007-2009 Timothy B. Terriberry, BSD 3-Clause (see COPYING.libopus).

//! Decoding of PVQ codewords (`decode_pulses`).

use super::tables::{CELT_PVQ_U_DATA, CELT_PVQ_U_ROW};
use crate::range::RangeDecoder;

/// `CELT_PVQ_U_ROW[r][c]`
#[inline(always)]
pub(crate) fn pvq_u_row(r: usize, c: usize) -> u32 {
    CELT_PVQ_U_DATA
        .get(CELT_PVQ_U_ROW.get(r).copied().unwrap_or(usize::MAX / 2) + c)
        .copied()
        .unwrap_or(0)
}

/// `CELT_PVQ_U(n, k)`
#[inline(always)]
fn pvq_u(n: i32, k: i32) -> u32 {
    pvq_u_row(n.min(k) as usize, n.max(k) as usize)
}

/// `CELT_PVQ_V(n, k)`
#[inline(always)]
pub fn pvq_v(n: i32, k: i32) -> u32 {
    pvq_u(n, k).wrapping_add(pvq_u(n, k + 1))
}

/// The largest `k` for which `CELT_PVQ_U_DATA` has U(n, k): every one that can be asked for.
pub(crate) const fn most_pulses(n: usize) -> usize {
    // Row r starts with its column r and ends where the next one starts.
    const fn last_column(r: usize) -> usize {
        if r + 1 < CELT_PVQ_U_ROW.len() {
            CELT_PVQ_U_ROW[r + 1] - CELT_PVQ_U_ROW[r] + r
        } else {
            CELT_PVQ_U_DATA.len() - 1 - CELT_PVQ_U_ROW[r]
        }
    }
    if n < CELT_PVQ_U_ROW.len() {
        return last_column(n);
    }
    let mut k = 0;
    while k + 1 < CELT_PVQ_U_ROW.len() && n <= last_column(k + 1) {
        k += 1;
    }
    k
}

/// Zeros in front of each line of `U_BY_N`.
const PAD: usize = 2;

/// Where in `U_BY_N` the line of each `n` starts.
static LINES: [u16; 178] = {
    let mut lines = [0; 178];
    let mut n = 0;
    while n < 177 {
        lines[n + 1] = lines[n] + (PAD + most_pulses(n) + 1) as u16;
        n += 1;
    }
    lines
};

/// The length of each line.
static LENGTHS: [u16; 177] = {
    let mut lengths = [0; 177];
    let mut n = 0;
    while n < 177 {
        lengths[n] = LINES[n + 1] - LINES[n];
        n += 1;
    }
    lengths
};

/// The same U(n, k) again, for each `n` those of all `k` side by side.
static U_BY_N: [u32; LINES[177] as usize] = {
    let mut u = [0; LINES[177] as usize];
    let mut n = 0;
    while n < 177 {
        let mut k = 0;
        while k <= most_pulses(n) {
            let (r, c) = if n < k { (n, k) } else { (k, n) };
            u[LINES[n] as usize + PAD + k] = CELT_PVQ_U_DATA[CELT_PVQ_U_ROW[r] + c];
            k += 1;
        }
        n += 1;
    }
    u
};

/// `cwrsi`: the codeword index `i` to the pulse vector `y`, returning its squared norm (a sum of
/// whole numbers below 2^24, exact in any order).
///
/// The reference looks for each place's pulses one comparison and one branch after the other, and
/// a processor guesses the wrong way about once a place. Here up to two pulses, which nine
/// places of ten have, are counted without a branch.
pub(crate) fn cwrsi(mut n: i32, mut k: i32, mut i: u32, y: &mut [i32]) -> f32 {
    let mut squares = 0i32;
    let mut yi = 0usize;
    let mut p: u32;
    let mut s: i32;
    let mut val: i16;
    let Some(&line) = LINES.get(n as usize) else {
        return 0.0;
    };
    // The place of U(n, k - 2), which is followed by those up to U(n, k + 1) and, below k = 0,
    // preceded by zeros. It is kept rather than worked out anew, as the next place waits for it.
    let mut at = usize::from(line) + k as usize;
    while n > 2 {
        if k <= 1 && i < 2 * n as u32 {
            // At most one pulse is left, and its place and sign follow from the index: the first
            // n indices are +1 at places 0 to n - 1, the other n are -1 at n - 1 down to 0.
            // Without a pulse (then `i` is 0) the rest is zeros.
            let rest = &mut y[yi..yi + n as usize];
            rest.fill(0);
            if k == 1 {
                let (at, sign) = if i < n as u32 {
                    (i, 1)
                } else {
                    (2 * n as u32 - 1 - i, -1)
                };
                rest[at as usize] = sign;
                squares += 1;
            }
            return squares as f32;
        }
        let Some(&[u2, u1, u0, up]) = U_BY_N.get(at..).and_then(|u| u.first_chunk()) else {
            return 0.0;
        };
        // The upper half of the indices is for a negative value.
        let negative = i >= up;
        i = i.wrapping_sub(if negative { up } else { 0 });
        // The pulses left for the places after this one: the most with U(n, left) <= i.
        let mut pulses = i32::from(i < u0) + i32::from(i < u1);
        p = if i < u0 { u1 } else { u0 };
        if i < u2 {
            pulses = 3;
            while pulses < k && U_BY_N[at + PAD - pulses as usize] > i {
                pulses += 1;
            }
            p = U_BY_N[at + PAD - pulses as usize];
        } else if i < u1 {
            p = u2;
        }
        i = i.wrapping_sub(p);
        k -= pulses;
        at = at - pulses as usize - usize::from(LENGTHS[n as usize - 1]);
        y[yi] = if negative { -pulses } else { pulses };
        yi += 1;
        squares += pulses * pulses;
        n -= 1;
    }
    // n == 2
    p = (2 * k + 1) as u32;
    s = -((i >= p) as i32);
    i = i.wrapping_sub(p & s as u32);
    let k0 = k;
    k = ((i.wrapping_add(1)) >> 1) as i32;
    if k != 0 {
        i = i.wrapping_sub((2 * k - 1) as u32);
    }
    val = ((k0 - k + s) ^ s) as i16;
    y[yi] = val as i32;
    yi += 1;
    squares += i32::from(val) * i32::from(val);
    // n == 1
    s = -(i as i32);
    val = ((k + s) ^ s) as i16;
    y[yi] = val as i32;
    squares += i32::from(val) * i32::from(val);
    squares as f32
}

/// `decode_pulses`
pub fn decode_pulses(y: &mut [i32], n: i32, k: i32, dec: &mut RangeDecoder) -> f32 {
    let v = pvq_v(n, k);
    let idx = dec.uint(v.max(2));
    cwrsi(n, k, idx, y)
}
