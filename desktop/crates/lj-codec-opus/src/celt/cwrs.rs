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

/// `cwrsi`: the codeword index `i` to the pulse vector `y`, returning its squared norm (a sum of
/// whole numbers below 2^24, exact in any order).
pub(crate) fn cwrsi(mut n: i32, mut k: i32, mut i: u32, y: &mut [i32]) -> f32 {
    let mut yy = 0.0f32;
    let mut yi = 0usize;
    let mut p: u32;
    let mut s: i32;
    let mut k0: i32;
    let mut val: i16;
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
                yy += 1.0;
            }
            return yy;
        }
        let q: u32;
        if k >= n {
            let nr = n as usize;
            p = pvq_u_row(nr, (k + 1) as usize);
            s = -((i >= p) as i32);
            i = i.wrapping_sub(p & s as u32);
            k0 = k;
            q = pvq_u_row(nr, nr);
            if q > i {
                k = n;
                loop {
                    k -= 1;
                    p = pvq_u_row(k as usize, nr);
                    if p <= i {
                        break;
                    }
                }
            } else {
                p = pvq_u_row(nr, k as usize);
                while p > i {
                    k -= 1;
                    p = pvq_u_row(nr, k as usize);
                }
            }
            i = i.wrapping_sub(p);
            val = ((k0 - k + s) ^ s) as i16;
            y[yi] = val as i32;
            yi += 1;
            yy += (val as f32) * (val as f32);
        } else {
            let nr = n as usize;
            p = pvq_u_row(k as usize, nr);
            q = pvq_u_row((k + 1) as usize, nr);
            if p <= i && i < q {
                i = i.wrapping_sub(p);
                y[yi] = 0;
                yi += 1;
            } else {
                s = -((i >= q) as i32);
                i = i.wrapping_sub(q & s as u32);
                k0 = k;
                loop {
                    k -= 1;
                    p = pvq_u_row(k as usize, nr);
                    if p <= i {
                        break;
                    }
                }
                i = i.wrapping_sub(p);
                val = ((k0 - k + s) ^ s) as i16;
                y[yi] = val as i32;
                yi += 1;
                yy += (val as f32) * (val as f32);
            }
        }
        n -= 1;
    }
    // n == 2
    p = (2 * k + 1) as u32;
    s = -((i >= p) as i32);
    i = i.wrapping_sub(p & s as u32);
    k0 = k;
    k = ((i.wrapping_add(1)) >> 1) as i32;
    if k != 0 {
        i = i.wrapping_sub((2 * k - 1) as u32);
    }
    val = ((k0 - k + s) ^ s) as i16;
    y[yi] = val as i32;
    yi += 1;
    yy += (val as f32) * (val as f32);
    // n == 1
    s = -(i as i32);
    val = ((k + s) ^ s) as i16;
    y[yi] = val as i32;
    yy += (val as f32) * (val as f32);
    yy
}

/// `decode_pulses`
pub fn decode_pulses(y: &mut [i32], n: i32, k: i32, dec: &mut RangeDecoder) -> f32 {
    let v = pvq_v(n, k);
    let idx = dec.uint(v.max(2));
    cwrsi(n, k, idx, y)
}
