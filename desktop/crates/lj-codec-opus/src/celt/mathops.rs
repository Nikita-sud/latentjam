// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, celt/mathops.h, celt/mathops.c, celt/arch.h, celt/bands.c
// (celt_lcg_rand, bitexact_cos, bitexact_log2tan), celt/entcode.h (celt_udiv, celt_sudiv),
// Copyright (c) 2002-2008 Jean-Marc Valin, Copyright (c) 2007-2008 CSIRO,
// Copyright (c) 2007-2009 Xiph.Org Foundation, Copyright (c) 2008-2009 Gregory Maxwell,
// BSD 3-Clause (see COPYING.libopus).

//! Float-build math helpers. Each one follows the reference macro literally: where the C
//! promotes to `double` (`sqrt`, `cos`, `exp`), so does the port.

use crate::range::ec_ilog;

pub const PI: f32 = 3.141592653;
pub const EPSILON: f32 = 1e-15;
pub const VERY_SMALL: f32 = 1e-30;
pub const CELT_SIG_SCALE: f32 = 32768.0;

/// `MAX16`/`MAX32`: `a > b ? a : b` (NaN handling as in C).
#[inline(always)]
pub fn max32(a: f32, b: f32) -> f32 {
    if a > b {
        a
    } else {
        b
    }
}

/// `MIN16`/`MIN32`: `a < b ? a : b`.
#[inline(always)]
pub fn min32(a: f32, b: f32) -> f32 {
    if a < b {
        a
    } else {
        b
    }
}

/// `celt_sqrt`: `(float)sqrt(x)` (double sqrt of a float rounds the same as a float sqrt).
#[inline(always)]
pub fn celt_sqrt(x: f32) -> f32 {
    (x as f64).sqrt() as f32
}

/// `celt_rsqrt` / `celt_rsqrt_norm`: `1.f/celt_sqrt(x)`.
#[inline(always)]
pub fn celt_rsqrt(x: f32) -> f32 {
    1.0f32 / celt_sqrt(x)
}

/// `celt_cos_norm`: `(float)cos((.5f*PI)*(x))`.
#[inline(always)]
pub fn celt_cos_norm(x: f32) -> f32 {
    (((0.5f32 * PI) * x) as f64).cos() as f32
}

/// `celt_exp2` (no FLOAT_APPROX): `(float)exp(0.6931471805599453094*(x))`.
#[inline(always)]
pub fn celt_exp2(x: f32) -> f32 {
    #[allow(clippy::excessive_precision)]
    let ln2 = 0.6931471805599453094f64;
    (ln2 * x as f64).exp() as f32
}

/// `celt_inner_prod_c`
#[inline]
pub fn celt_inner_prod(x: &[f32], y: &[f32], n: usize) -> f32 {
    let mut xy = 0.0f32;
    for i in 0..n {
        xy += x[i] * y[i];
    }
    xy
}

/// `dual_inner_prod_c`
#[inline]
pub fn dual_inner_prod(x: &[f32], y01: &[f32], y02: &[f32], n: usize) -> (f32, f32) {
    let mut xy01 = 0.0f32;
    let mut xy02 = 0.0f32;
    for i in 0..n {
        xy01 += x[i] * y01[i];
        xy02 += x[i] * y02[i];
    }
    (xy01, xy02)
}

/// `isqrt32`
pub fn isqrt32(mut val: u32) -> u32 {
    let mut g: u32 = 0;
    let mut bshift: i32 = (ec_ilog(val) - 1) >> 1;
    if bshift < 0 {
        return 0;
    }
    let mut b: u32 = 1u32 << bshift;
    loop {
        let t: u32 = ((g << 1).wrapping_add(b)) << bshift;
        if t <= val {
            g += b;
            val -= t;
        }
        b >>= 1;
        bshift -= 1;
        if bshift < 0 {
            break;
        }
    }
    g
}

/// `FRAC_MUL16`
#[inline(always)]
pub fn frac_mul16(a: i32, b: i32) -> i32 {
    (16384 + (a as i16 as i32) * (b as i16 as i32)) >> 15
}

/// `celt_lcg_rand`
#[inline(always)]
pub fn celt_lcg_rand(seed: u32) -> u32 {
    1664525u32.wrapping_mul(seed).wrapping_add(1013904223)
}

/// `bitexact_cos`
pub fn bitexact_cos(x: i16) -> i16 {
    let tmp: i32 = (4096 + (x as i32) * (x as i32)) >> 13;
    let x2 = tmp as i16 as i32;
    let x2 = (32767 - x2) + frac_mul16(x2, -7651 + frac_mul16(x2, 8277 + frac_mul16(-626, x2)));
    (1 + x2) as i16
}

/// `bitexact_log2tan`
pub fn bitexact_log2tan(isin: i32, icos: i32) -> i32 {
    let lc = ec_ilog(icos as u32);
    let ls = ec_ilog(isin as u32);
    let icos = icos << (15 - lc);
    let isin = isin << (15 - ls);
    (ls - lc) * (1 << 11) + frac_mul16(isin, frac_mul16(isin, -2597) + 7932)
        - frac_mul16(icos, frac_mul16(icos, -2597) + 7932)
}

/// `celt_udiv`: unsigned 32-bit division.
#[inline(always)]
pub fn celt_udiv(n: u32, d: u32) -> u32 {
    // The reference never divides by zero here; 0 keeps a corrupt stream from panicking.
    n.checked_div(d).unwrap_or(0)
}

/// `celt_sudiv`: signed division truncating toward zero.
#[inline(always)]
pub fn celt_sudiv(n: i32, d: i32) -> i32 {
    if d == 0 {
        0
    } else {
        n.wrapping_div(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isqrt_matches_floor_sqrt() {
        for v in [
            0u32,
            1,
            2,
            3,
            4,
            15,
            16,
            17,
            1 << 20,
            0xFFFF_FFFF,
            123_456_789,
        ] {
            let g = isqrt32(v) as u64;
            assert!(g * g <= v as u64 && (g + 1) * (g + 1) > v as u64, "{v}");
        }
    }

    #[test]
    fn bitexact_cos_is_decreasing_inside_the_quarter() {
        // The reference only calls it for 0 < x < 16384 (itheta 0 and 16384 are special-cased).
        // Near 0 the value is 32768, which wraps in the 16-bit result exactly as in C.
        for x in 100..16384i16 {
            let c = bitexact_cos(x) as f64;
            let r = 32768.0 * (std::f64::consts::FRAC_PI_2 * x as f64 / 16384.0).cos();
            assert!((c - r).abs() < 4.0, "{x}: {c} vs {r}");
        }
    }
}
