// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from Apple Lossless Audio Codec sources (ag_dec.c, aglib.h), Copyright (c) 2001-2011
// Apple Inc., Apache License 2.0.

//! ALAC's adaptive Golomb-Rice entropy decoder ("dyn_decomp"): Rice codes whose parameter follows
//! a running mean of the values, an escape for long prefixes, and run-length coded zeros when the
//! mean falls low.
//!
//! Where Apple's code reads from a 32-bit window (and so would see zeros where a code is longer
//! than the window), this reads the real bits; the two agree whenever the cookie's `kb` is 16 or
//! less (every known encoder writes 14).

use crate::bits::BitReader;

pub(crate) const QBSHIFT: u32 = 9;
pub(crate) const QB: u32 = 1 << QBSHIFT;
pub(crate) const MMULSHIFT: u32 = 2;
pub(crate) const MDENSHIFT: u32 = QBSHIFT - MMULSHIFT - 1;
pub(crate) const MOFF: u32 = 1 << (MDENSHIFT - 2);
pub(crate) const BITOFF: i64 = 24;
pub(crate) const MAX_PREFIX_16: u32 = 9;
pub(crate) const MAX_PREFIX_32: u32 = 9;
pub(crate) const MAX_DATATYPE_BITS_16: u32 = 16;
pub(crate) const N_MAX_MEAN_CLAMP: u32 = 0xffff;
pub(crate) const N_MEAN_CLAMP_VAL: u32 = 0xffff;

/// Parameters of one channel's entropy decoding.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AgParams {
    /// Initial mean (`mb0`).
    pub mb: u32,
    /// Adaptation rate.
    pub pb: u32,
    /// Limit of the Rice parameter.
    pub kb: u32,
}

impl AgParams {
    pub(crate) fn wb(&self) -> u32 {
        if self.kb >= 32 {
            u32::MAX
        } else {
            (1u32 << self.kb) - 1
        }
    }
}

/// Apple's `lg3a`: floor(log2(x + 3)).
#[inline]
pub(crate) fn lg3a(x: u32) -> u32 {
    31 - x.wrapping_add(3).leading_zeros().min(31)
}

/// `(1 << k) - 1` for any `k` (Apple never shifts by 32 or more).
#[inline]
pub(crate) fn mask(k: u32) -> u32 {
    if k >= 32 {
        u32::MAX
    } else {
        (1u32 << k) - 1
    }
}

/// The Rice parameter of a zero run for mean `mb` (`lead(mb) - BITOFF + ((mb + MOFF) >>
/// MDENSHIFT)`), clamped to 0..=32.
#[inline]
pub(crate) fn run_k(mb: u32) -> u32 {
    let k = mb.leading_zeros() as i64 - BITOFF + (mb.wrapping_add(MOFF) >> MDENSHIFT) as i64;
    k.clamp(0, 32) as u32
}

/// `dyn_get_32bit`: one value coded with Rice parameter `k` (divisor `m`), or escaped as
/// `maxbits` plain bits after 9 ones.
#[inline]
fn get_32bit(br: &BitReader<'_>, pos: &mut usize, m: u32, k: u32, maxbits: u32) -> u32 {
    let window = br.peek32_at(*pos);
    let prefix = (!window).leading_zeros();
    if prefix >= MAX_PREFIX_32 {
        let v = br.bits64_at(*pos + MAX_PREFIX_32 as usize, maxbits) as u32;
        *pos += (MAX_PREFIX_32 + maxbits) as usize;
        return v;
    }
    *pos += prefix as usize + 1;
    if k == 1 {
        return prefix;
    }
    if k == 0 {
        // Apple's arithmetic for k = 0 (a `kb` of 0, which no encoder writes): the terminating
        // zero is handed back and the value is 0.
        *pos -= 1;
        return 0;
    }
    let v = br.bits_at(*pos, k);
    *pos += k as usize - 1;
    let mut result = prefix.wrapping_mul(m);
    if v >= 2 {
        result = result.wrapping_add(v - 1);
        *pos += 1;
    }
    result
}

/// `dyn_get`: a zero-run length, escaped as 16 plain bits after 9 ones.
#[inline]
fn get_16bit(br: &BitReader<'_>, pos: &mut usize, m: u32, k: u32) -> u32 {
    let window = br.peek32_at(*pos);
    let pre = (!window).leading_zeros();
    if pre >= MAX_PREFIX_16 {
        let v = br.bits_at(*pos + MAX_PREFIX_16 as usize, MAX_DATATYPE_BITS_16);
        *pos += (MAX_PREFIX_16 + MAX_DATATYPE_BITS_16) as usize;
        return v;
    }
    *pos += pre as usize + 1;
    let v = br.bits_at(*pos, k.min(32));
    *pos += k as usize;
    let mut result = pre.wrapping_mul(m).wrapping_add(v).wrapping_sub(1);
    if v < 2 {
        result = result.wrapping_sub(v.wrapping_sub(1));
        *pos -= 1;
    }
    result
}

/// Decodes `out.len()` prediction residuals of at most `max_size` bits each. Errors where Apple's
/// decoder returns `kALAC_ParamError`: a sample starting past the packet, a zero run longer than
/// what is left, or a read past the end.
pub(crate) fn dyn_decomp(
    br: &mut BitReader<'_>,
    p: AgParams,
    out: &mut [i32],
    max_size: u32,
) -> Result<(), &'static str> {
    let num = out.len();
    let max_pos = br.len_bits();
    let mut pos = br.pos();
    let wb = p.wb();
    let pb = p.pb;
    let mut mb = p.mb;
    let mut zmode = 0u32;
    let mut c = 0usize;
    while c < num {
        if pos >= max_pos {
            br.set_pos(pos);
            return Err("entropy data runs past the packet");
        }
        let m0 = mb >> QBSHIFT;
        let k = lg3a(m0).min(p.kb);
        let m = mask(k);
        let n = get_32bit(br, &mut pos, m, k, max_size);
        let ndecode = n.wrapping_add(zmode);
        let multiplier = (-((ndecode & 1) as i32)) | 1;
        out[c] = ((ndecode.wrapping_add(1) >> 1) as i32).wrapping_mul(multiplier);
        c += 1;
        mb = pb
            .wrapping_mul(n.wrapping_add(zmode))
            .wrapping_add(mb)
            .wrapping_sub(pb.wrapping_mul(mb) >> QBSHIFT);
        if n > N_MAX_MEAN_CLAMP {
            mb = N_MEAN_CLAMP_VAL;
        }
        zmode = 0;
        if (mb << MMULSHIFT) < QB && c < num {
            zmode = 1;
            let k = run_k(mb);
            let mz = mask(k) & wb;
            let n = get_16bit(br, &mut pos, mz, k) as usize;
            if n > num - c {
                br.set_pos(pos);
                return Err("zero run longer than the frame");
            }
            out[c..c + n].fill(0);
            c += n;
            if n >= 65535 {
                zmode = 0;
            }
            mb = 0;
        }
    }
    br.set_pos(pos);
    if !br.not_past_end() {
        return Err("entropy data runs past the packet");
    }
    Ok(())
}
