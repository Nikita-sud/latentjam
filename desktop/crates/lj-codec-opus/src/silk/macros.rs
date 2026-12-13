// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, silk/SigProc_FIX.h, silk/macros.h, silk/Inlines.h,
// Copyright (c) 2006-2011 Skype Limited, BSD 3-Clause (see COPYING.libopus).

//! The SILK fixed-point macros as functions. C's two's-complement wrap-around (what the
//! reference relies on, built with gcc) is spelled out with `wrapping_*` so debug builds never
//! panic; shifts on `i32` are arithmetic, as in C on every target libopus supports.

/// `silk_SMULWB`: (a32 * (i16)b32) >> 16.
#[inline(always)]
pub fn smulwb(a: i32, b: i32) -> i32 {
    ((a as i64 * (b as i16) as i64) >> 16) as i32
}

/// `silk_SMLAWB`: a32 + ((b32 * (i16)c32) >> 16).
#[inline(always)]
pub fn smlawb(a: i32, b: i32, c: i32) -> i32 {
    a.wrapping_add(smulwb(b, c))
}

/// `silk_SMULBB`: (i16)a32 * (i16)b32.
#[inline(always)]
pub fn smulbb(a: i32, b: i32) -> i32 {
    (a as i16 as i32) * (b as i16 as i32)
}

/// `silk_SMLABB`: a32 + (i16)b32 * (i16)c32.
#[inline(always)]
pub fn smlabb(a: i32, b: i32, c: i32) -> i32 {
    a.wrapping_add(smulbb(b, c))
}

/// `silk_SMULWW`: (a32 * b32) >> 16.
#[inline(always)]
pub fn smulww(a: i32, b: i32) -> i32 {
    ((a as i64 * b as i64) >> 16) as i32
}

/// `silk_SMLAWW`: a32 + ((b32 * c32) >> 16).
#[inline(always)]
pub fn smlaww(a: i32, b: i32, c: i32) -> i32 {
    a.wrapping_add(smulww(b, c))
}

/// `silk_SMMUL`: (a32 * b32) >> 32.
#[inline(always)]
pub fn smmul(a: i32, b: i32) -> i32 {
    ((a as i64 * b as i64) >> 32) as i32
}

/// `silk_SMULTT`: (a32 >> 16) * (b32 >> 16).
#[inline(always)]
pub fn smultt(a: i32, b: i32) -> i32 {
    (a >> 16).wrapping_mul(b >> 16)
}

/// `silk_MLA`: a32 + b32 * c32 (wraps).
#[inline(always)]
pub fn mla(a: i32, b: i32, c: i32) -> i32 {
    a.wrapping_add(b.wrapping_mul(c))
}

/// `silk_ADD_SAT32`
#[inline(always)]
pub fn add_sat32(a: i32, b: i32) -> i32 {
    a.saturating_add(b)
}

/// `silk_SUB_SAT32`
#[inline(always)]
pub fn sub_sat32(a: i32, b: i32) -> i32 {
    a.saturating_sub(b)
}

/// `silk_SAT16` (result still an `i32`).
#[inline(always)]
pub fn sat16(a: i32) -> i32 {
    a.clamp(i16::MIN as i32, i16::MAX as i32)
}

/// `silk_LSHIFT` / `silk_LSHIFT32` / `silk_LSHIFT_ovflw`: shift through `u32`.
#[inline(always)]
pub fn lshift(a: i32, s: i32) -> i32 {
    ((a as u32) << s) as i32
}

/// `silk_RSHIFT_ROUND`
#[inline(always)]
pub fn rshift_round(a: i32, s: i32) -> i32 {
    if s == 1 {
        (a >> 1).wrapping_add(a & 1)
    } else {
        ((a >> (s - 1)).wrapping_add(1)) >> 1
    }
}

/// `silk_RSHIFT_ROUND64`
#[inline(always)]
pub fn rshift_round64(a: i64, s: i32) -> i64 {
    if s == 1 {
        (a >> 1).wrapping_add(a & 1)
    } else {
        ((a >> (s - 1)).wrapping_add(1)) >> 1
    }
}

/// `silk_LIMIT`
#[inline(always)]
pub fn limit(a: i32, l1: i32, l2: i32) -> i32 {
    if l1 > l2 {
        if a > l1 {
            l1
        } else if a < l2 {
            l2
        } else {
            a
        }
    } else if a > l2 {
        l2
    } else if a < l1 {
        l1
    } else {
        a
    }
}

/// `silk_LSHIFT_SAT32`
#[inline(always)]
pub fn lshift_sat32(a: i32, s: i32) -> i32 {
    lshift(limit(a, i32::MIN >> s, i32::MAX >> s), s)
}

/// `silk_abs` (wraps on `i32::MIN`, like the C on gcc).
#[inline(always)]
pub fn abs(a: i32) -> i32 {
    if a > 0 {
        a
    } else {
        a.wrapping_neg()
    }
}

/// `silk_RAND`
#[inline(always)]
pub fn rand(seed: i32) -> i32 {
    907_633_515u32.wrapping_add((seed as u32).wrapping_mul(196_314_165)) as i32
}

/// `silk_CLZ32`
#[inline(always)]
pub fn clz32(x: i32) -> i32 {
    (x as u32).leading_zeros() as i32
}

/// `silk_ROR32`
#[inline(always)]
pub fn ror32(a: i32, rot: i32) -> i32 {
    (a as u32).rotate_right(rot.rem_euclid(32) as u32) as i32
}

/// `silk_CLZ_FRAC`: leading zeros and the 7 bits after the leading one.
#[inline(always)]
pub fn clz_frac(x: i32) -> (i32, i32) {
    let lz = clz32(x);
    (lz, ror32(x, 24 - lz) & 0x7f)
}

/// `silk_SQRT_APPROX`
#[inline]
pub fn sqrt_approx(x: i32) -> i32 {
    if x <= 0 {
        return 0;
    }
    let (lz, frac_q7) = clz_frac(x);
    let mut y: i32 = if lz & 1 != 0 { 32768 } else { 46214 };
    y >>= lz >> 1;
    smlawb(y, y, smulbb(213, frac_q7))
}

/// `silk_DIV32_varQ`: approximately (a32 << q_res) / b32.
#[inline]
pub fn div32_varq(a32: i32, b32: i32, q_res: i32) -> i32 {
    debug_assert!(b32 != 0);
    let a_headrm = clz32(abs(a32)) - 1;
    let mut a32_nrm = lshift(a32, a_headrm);
    let b_headrm = clz32(abs(b32)) - 1;
    let b32_nrm = lshift(b32, b_headrm);
    let b32_inv = (i32::MAX >> 2) / (b32_nrm >> 16);
    let mut result = smulwb(a32_nrm, b32_inv);
    a32_nrm = a32_nrm.wrapping_sub(lshift(smmul(b32_nrm, result), 3));
    result = smlawb(result, a32_nrm, b32_inv);
    let ls = 29 + a_headrm - b_headrm - q_res;
    if ls < 0 {
        lshift_sat32(result, -ls)
    } else if ls < 32 {
        result >> ls
    } else {
        0
    }
}

/// `silk_INVERSE32_varQ`: approximately (1 << q_res) / b32.
#[inline]
pub fn inverse32_varq(b32: i32, q_res: i32) -> i32 {
    debug_assert!(b32 != 0);
    let b_headrm = clz32(abs(b32)) - 1;
    let b32_nrm = lshift(b32, b_headrm);
    let b32_inv = (i32::MAX >> 2) / (b32_nrm >> 16);
    let mut result = lshift(b32_inv, 16);
    let err_q32 = lshift((1i32 << 29).wrapping_sub(smulwb(b32_nrm, b32_inv)), 3);
    result = smlaww(result, err_q32, b32_inv);
    let ls = 61 - b_headrm - q_res;
    if ls <= 0 {
        lshift_sat32(result, -ls)
    } else if ls < 32 {
        result >> ls
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_wide_forms_agree() {
        // The 32-bit split forms of the macros (used when OPUS_FAST_INT64 is off) equal the
        // 64-bit forms used here.
        let vals = [
            0,
            1,
            -1,
            0x7fff,
            -0x8000,
            0x8000,
            0x1234_5678,
            -0x1234_5678,
            i32::MAX,
            i32::MIN,
            65535,
            -65536,
        ];
        for &a in &vals {
            for &b in &vals {
                let split = (a >> 16)
                    .wrapping_mul(b as i16 as i32)
                    .wrapping_add(((a & 0xffff) * (b as i16 as i32)) >> 16);
                assert_eq!(smulwb(a, b), split);
                let rr = rshift_round(b, 16);
                assert_eq!(smulww(a, b), mla(smulwb(a, b), a, rr), "{a} {b}");
            }
        }
    }

    #[test]
    fn inverse_and_sqrt() {
        assert_eq!(sqrt_approx(0), 0);
        assert_eq!(sqrt_approx(1 << 16), 256);
        assert!((inverse32_varq(1 << 16, 32) - 65536).abs() <= 1);
        assert!((div32_varq(3 << 16, 1 << 16, 16) - (3 << 16)).abs() <= 1);
    }
}
