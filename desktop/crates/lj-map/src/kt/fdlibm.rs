// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// `exp` and `log` below are ports of fdlibm's C sources (as in FreeBSD's msun), which carry these
// notices. e_exp.c:
//
// ====================================================
// Copyright (C) 2004 by Sun Microsystems, Inc. All rights reserved.
//
// Permission to use, copy, modify, and distribute this
// software is freely granted, provided that this notice
// is preserved.
// ====================================================
//
// e_log.c:
//
// ====================================================
// Copyright (C) 1993 by Sun Microsystems, Inc. All rights reserved.
//
// Developed at SunSoft, a Sun Microsystems, Inc. business.
// Permission to use, copy, modify, and distribute this
// software is freely granted, provided that this notice
// is preserved.
// ====================================================

//! The two transcendental functions the Kotlin map layout calls, as the JVM computes them, so the
//! layout is the same on every platform:
//!
//! - [`exp`]: fdlibm's `__ieee754_exp` (`e_exp.c`), which is `StrictMath.exp` (JDK 21's
//!   `java.lang.FdLibm.Exp`) and, on the JDK 21 aarch64 the goldens ran on, `Math.exp`;
//! - [`log`]: fdlibm's `__ieee754_log` (`e_log.c`), `StrictMath.log`, which `Math.log` gave for
//!   every positive float there (also SMART's: `lj-smart` re-exports it as `kt::fdlibm::log`).
//!
//! Both are written from fdlibm's C sources; the JDK is only run, as the oracle the goldens
//! recorded.
//!
//! Kotlin's `exp(Float)` and `ln(Float)` are `Math.exp(x.toDouble()).toFloat()` and
//! `Math.log(x.toDouble()).toFloat()`: [`exp_f32`] and [`ln_f32`]. Rust's `f32::exp` / `f64::exp`
//! call the platform's libm, whose last bit differs between macOS, glibc and the Windows CRT, and
//! one bit in the perplexity search moves the whole map; nothing decisive here uses them.

// fdlibm's own decimal literals, kept digit for digit (each rounds to the double fdlibm means).
#![allow(clippy::excessive_precision, clippy::approx_constant)]

fn hi(x: f64) -> i32 {
    (x.to_bits() >> 32) as i32
}

fn lo(x: f64) -> u32 {
    x.to_bits() as u32
}

fn with_hi(x: f64, high: i32) -> f64 {
    f64::from_bits((u64::from(high as u32) << 32) | u64::from(lo(x)))
}

/// Kotlin's `exp(x: Float)` on the JVM: `Math.exp(x.toDouble()).toFloat()`.
#[inline]
pub fn exp_f32(x: f32) -> f32 {
    exp(f64::from(x)) as f32
}

/// Kotlin's `ln(x: Float)` on the JVM: `Math.log(x.toDouble()).toFloat()`.
#[inline]
pub fn ln_f32(x: f32) -> f32 {
    log(f64::from(x)) as f32
}

/// fdlibm `__ieee754_exp` (`e_exp.c`): `StrictMath.exp`.
pub fn exp(x: f64) -> f64 {
    const ONE: f64 = 1.0;
    const HALF: [f64; 2] = [0.5, -0.5];
    const HUGE: f64 = 1.0e300;
    const TWOM1000: f64 = 9.332_636_185_032_188_789_90e-302;
    const O_THRESHOLD: f64 = 7.097_827_128_933_839_730_96e2;
    const U_THRESHOLD: f64 = -7.451_332_191_019_411_084_20e2;
    const LN2_HI: [f64; 2] = [
        6.931_471_803_691_238_164_90e-1,
        -6.931_471_803_691_238_164_90e-1,
    ];
    const LN2_LO: [f64; 2] = [
        1.908_214_929_270_587_700_02e-10,
        -1.908_214_929_270_587_700_02e-10,
    ];
    const INVLN2: f64 = 1.442_695_040_888_963_387_00e0;
    const P1: f64 = 1.666_666_666_666_660_190_37e-1;
    const P2: f64 = -2.777_777_777_701_559_338_42e-3;
    const P3: f64 = 6.613_756_321_437_934_361_17e-5;
    const P4: f64 = -1.653_390_220_546_525_153_90e-6;
    const P5: f64 = 4.138_136_797_057_238_460_39e-8;

    let mut x = x;
    let mut hx = hi(x) as u32;
    let xsb = ((hx >> 31) & 1) as usize;
    hx &= 0x7fff_ffff;

    // Non-finite and out-of-range arguments.
    if hx >= 0x4086_2e42 {
        if hx >= 0x7ff0_0000 {
            if ((hx & 0x000f_ffff) | lo(x)) != 0 {
                return x + x; // NaN
            }
            return if xsb == 0 { x } else { 0.0 }; // exp(+-inf) = {inf, 0}
        }
        if x > O_THRESHOLD {
            return HUGE * HUGE; // overflow
        }
        if x < U_THRESHOLD {
            return TWOM1000 * TWOM1000; // underflow
        }
    }

    // Argument reduction.
    let mut high = 0.0;
    let mut low = 0.0;
    let k: i32;
    if hx > 0x3fd6_2e42 {
        // |x| > 0.5 ln2
        if hx < 0x3ff0_a2b2 {
            // and |x| < 1.5 ln2
            high = x - LN2_HI[xsb];
            low = LN2_LO[xsb];
            k = 1 - xsb as i32 - xsb as i32;
        } else {
            k = (INVLN2 * x + HALF[xsb]) as i32;
            let t = f64::from(k);
            high = x - t * LN2_HI[0]; // t * ln2HI is exact here
            low = t * LN2_LO[0];
        }
        x = high - low;
    } else if hx < 0x3e30_0000 {
        // |x| < 2^-28
        if HUGE + x > ONE {
            return ONE + x; // trigger inexact
        }
        k = 0;
    } else {
        k = 0;
    }

    // x is now in the primary range.
    let t = x * x;
    let c = x - t * (P1 + t * (P2 + t * (P3 + t * (P4 + t * P5))));
    if k == 0 {
        return ONE - ((x * c) / (c - 2.0) - x);
    }
    let y = ONE - ((low - (x * c) / (2.0 - c)) - high);
    if k >= -1021 {
        with_hi(y, hi(y).wrapping_add(k << 20)) // add k to y's exponent
    } else {
        with_hi(y, hi(y).wrapping_add((k + 1000) << 20)) * TWOM1000
    }
}

/// fdlibm `__ieee754_log` (`e_log.c`): `StrictMath.log` (also `java.lang.FdLibm.Log`).
pub fn log(x: f64) -> f64 {
    const LN2_HI: f64 = 6.931_471_803_691_238_164_90e-1;
    const LN2_LO: f64 = 1.908_214_929_270_587_700_02e-10;
    const TWO54: f64 = 1.801_439_850_948_198_400_00e16;
    const LG1: f64 = 6.666_666_666_666_735_130e-1;
    const LG2: f64 = 3.999_999_999_940_941_908e-1;
    const LG3: f64 = 2.857_142_874_366_239_149e-1;
    const LG4: f64 = 2.222_219_843_214_978_396e-1;
    const LG5: f64 = 1.818_357_216_161_805_012e-1;
    const LG6: f64 = 1.531_383_769_920_937_332e-1;
    const LG7: f64 = 1.479_819_860_511_658_591e-1;
    const ZERO: f64 = 0.0;

    let mut x = x;
    let mut hx = hi(x);
    let lx = lo(x);
    let mut k: i32 = 0;
    if hx < 0x0010_0000 {
        // x < 2^-1022: zero, negative or subnormal.
        if ((hx & 0x7fff_ffff) as u32 | lx) == 0 {
            return -TWO54 / ZERO;
        }
        if hx < 0 {
            // fdlibm's `(x - x) / zero`: log of a negative number is NaN.
            return f64::NAN;
        }
        k -= 54;
        x *= TWO54;
        hx = hi(x);
    }
    if hx >= 0x7ff0_0000 {
        return x + x;
    }
    k += (hx >> 20) - 1023;
    hx &= 0x000f_ffff;
    let i = (hx + 0x95f64) & 0x10_0000;
    // Normalize x or x/2.
    x = with_hi(x, hx | (i ^ 0x3ff0_0000));
    k += i >> 20;
    let f = x - 1.0;
    if (0x000f_ffff & (2 + hx)) < 3 {
        // |f| < 2^-20.
        if f == ZERO {
            if k == 0 {
                return ZERO;
            }
            let dk = f64::from(k);
            return dk * LN2_HI + dk * LN2_LO;
        }
        let r = f * f * (0.5 - 0.333_333_333_333_333_33 * f);
        if k == 0 {
            return f - r;
        }
        let dk = f64::from(k);
        return dk * LN2_HI - ((r - dk * LN2_LO) - f);
    }
    let s = f / (2.0 + f);
    let dk = f64::from(k);
    let z = s * s;
    let mut i = hx - 0x6147a;
    let w = z * z;
    let j = 0x6b851 - hx;
    let t1 = w * (LG2 + w * (LG4 + w * LG6));
    let t2 = z * (LG1 + w * (LG3 + w * (LG5 + w * LG7)));
    i |= j;
    let r = t2 + t1;
    if i > 0 {
        let hfsq = 0.5 * f * f;
        if k == 0 {
            f - (hfsq - s * (hfsq + r))
        } else {
            dk * LN2_HI - ((hfsq - (s * (hfsq + r) + dk * LN2_LO)) - f)
        }
    } else if k == 0 {
        f - s * (f - r)
    } else {
        dk * LN2_HI - ((s * (f - r) - dk * LN2_LO) - f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exp_of_landmarks() {
        assert_eq!(exp(0.0), 1.0);
        assert_eq!(exp(-0.0), 1.0);
        assert_eq!(exp(f64::NEG_INFINITY), 0.0);
        assert_eq!(exp(f64::INFINITY), f64::INFINITY);
        assert!(exp(f64::NAN).is_nan());
        assert_eq!(exp(1000.0), f64::INFINITY);
        assert_eq!(exp(-1000.0), 0.0);
        // Bits read from a JVM (`Math.exp` and `StrictMath.exp` agree): fdlibm is not correctly
        // rounded at 1.0 (one ulp above `E`).
        assert_eq!(exp(1.0).to_bits(), 0x4005_bf0a_8b14_576a);
        assert_eq!(exp(-1.0).to_bits(), 0x3fd7_8b56_362c_ef38);
        assert_eq!(exp(2.0).to_bits(), 0x401d_8e64_b8d4_ddae);
        assert_eq!(exp(20.0).to_bits(), 0x41bc_eb08_8b68_e804);
        assert_eq!(exp(709.78).to_bits(), 0x7fef_e9ce_5c4c_52b4);
        assert_eq!(exp(-745.0).to_bits(), 1); // the smallest subnormal
    }

    #[test]
    fn exp_is_within_one_ulp_of_the_platform_everywhere_the_layout_reaches() {
        // The layout's arguments are -distance * beta: from 0 down to the underflow edge.
        let mut x = 0.0f64;
        while x > -800.0 {
            let ours = exp(x);
            let platform = x.exp();
            let ulps = (ours.to_bits() as i64 - platform.to_bits() as i64).abs();
            assert!(ulps <= 1, "exp({x}) = {ours:e}, platform {platform:e}");
            x -= 0.037_1;
        }
    }

    #[test]
    fn log_of_landmarks() {
        assert_eq!(log(1.0), 0.0);
        assert_eq!(log(std::f64::consts::E), 1.0);
        assert_eq!(log(0.0), f64::NEG_INFINITY);
        assert!(log(-1.0).is_nan());
        assert_eq!(ln_f32(20.0), 2.995_732_3);
    }
}
