// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The JDK's fdlibm functions Kotlin's math reaches on the JVM the goldens ran on, written out
//! so the result is the same on every platform:
//!
//! - [`java_pow`]: `StrictMath.pow`, fdlibm's `__ieee754_pow` (`e_pow.c`, also
//!   `java.lang.FdLibm.Pow`);
//! - [`tanh`] and [`expm1`]: `Math.tanh` as a JDK 21 computes it, `StrictMath.tanh` (fdlibm's
//!   `s_tanh.c` over `s_expm1.c`; HotSpot 21 has no `tanh` intrinsic). Rust's `f64::tanh` calls
//!   the platform's libm, whose last bit may differ. Android's bionic `tanh` is FreeBSD msun's,
//!   also fdlibm's.
//! - [`log`]: `StrictMath.log`, fdlibm's `__ieee754_log` (`e_log.c`), which `Math.log` gave for
//!   every positive float on the JDK 21 the goldens ran on.
//!
//! On `pow`:
//! Kotlin's `Double.pow` is `Math.pow`. On HotSpot for aarch64 that is the fdlibm algorithm (no
//! intrinsic), and the Kotlin goldens were pinned there; the platform `pow` behind Rust's `powf`
//! (macOS libm, glibc, the Windows CRT) differs from it in the last bit on about one argument in
//! ten. HotSpot on x86-64 uses an Intel intrinsic and ART uses bionic's `pow`, which may round a
//! last bit differently from fdlibm; fdlibm is what the JVM goldens record.

// fdlibm's own decimal literals, kept digit for digit (each rounds to the double fdlibm means).
#![allow(clippy::excessive_precision, clippy::approx_constant)]

const BP: [f64; 2] = [1.0, 1.5];
const DP_H: [f64; 2] = [0.0, 5.849_624_872_207_641_601_56e-1];
const DP_L: [f64; 2] = [0.0, 1.350_039_202_129_748_971_28e-8];
const TWO53: f64 = 9_007_199_254_740_992.0;
const HUGE: f64 = 1.0e300;
const TINY: f64 = 1.0e-300;
const L1: f64 = 5.999_999_999_999_946_487_25e-1;
const L2: f64 = 4.285_714_285_785_501_842_52e-1;
const L3: f64 = 3.333_333_298_183_774_329_18e-1;
const L4: f64 = 2.727_281_238_085_340_064_89e-1;
const L5: f64 = 2.306_607_457_755_617_540_67e-1;
const L6: f64 = 2.069_750_178_003_384_177_84e-1;
const P1: f64 = 1.666_666_666_666_660_190_37e-1;
const P2: f64 = -2.777_777_777_701_559_338_42e-3;
const P3: f64 = 6.613_756_321_437_934_361_17e-5;
const P4: f64 = -1.653_390_220_546_525_153_90e-6;
const P5: f64 = 4.138_136_797_057_238_460_39e-8;
const LG2: f64 = 6.931_471_805_599_452_862_27e-1;
const LG2_H: f64 = 6.931_471_824_645_996_093_75e-1;
const LG2_L: f64 = -1.904_654_299_957_768_045_25e-9;
const OVT: f64 = 8.008_566_259_537_294_437_2e-17;
const CP: f64 = 9.617_966_939_259_755_543_29e-1;
const CP_H: f64 = 9.617_967_009_544_372_558_59e-1;
const CP_L: f64 = -7.028_461_650_952_758_265_16e-9;
const IVLN2: f64 = 1.442_695_040_888_963_387_00e0;
const IVLN2_H: f64 = 1.442_695_021_629_333_496_09e0;
const IVLN2_L: f64 = 1.925_962_991_126_617_468_87e-8;

fn hi(x: f64) -> i32 {
    (x.to_bits() >> 32) as i32
}

fn lo(x: f64) -> u32 {
    x.to_bits() as u32
}

fn with_hi(x: f64, high: i32) -> f64 {
    f64::from_bits((u64::from(high as u32) << 32) | u64::from(lo(x)))
}

fn with_lo_zero(x: f64) -> f64 {
    f64::from_bits(x.to_bits() & 0xffff_ffff_0000_0000)
}

/// `scalbn(z, n)` for a normal `z`: one rounding, as fdlibm's.
fn scalbn(mut z: f64, mut n: i32) -> f64 {
    let two_m1000 = f64::from_bits(((1023 - 1000) as u64) << 52);
    let two_p1000 = f64::from_bits(((1023 + 1000) as u64) << 52);
    while n < -1000 {
        z *= two_m1000;
        n += 1000;
    }
    while n > 1000 {
        z *= two_p1000;
        n -= 1000;
    }
    z * f64::from_bits(((1023 + n) as u64) << 52)
}

/// `StrictMath.pow(x, y)`, which is `Math.pow` on the JVM the Kotlin goldens ran on.
pub fn java_pow(x: f64, y: f64) -> f64 {
    let hx = hi(x);
    let lx = lo(x);
    let hy = hi(y);
    let ly = lo(y);
    let mut ix = hx & 0x7fff_ffff;
    let iy = hy & 0x7fff_ffff;

    // y == 0: x**0 = 1.
    if (iy as u32 | ly) == 0 {
        return 1.0;
    }
    // NaN arguments.
    if ix > 0x7ff0_0000
        || (ix == 0x7ff0_0000 && lx != 0)
        || iy > 0x7ff0_0000
        || (iy == 0x7ff0_0000 && ly != 0)
    {
        return x + y;
    }

    // yisint: 0 not an integer, 1 odd, 2 even (only for x < 0).
    let mut yisint = 0;
    if hx < 0 {
        if iy >= 0x4340_0000 {
            yisint = 2;
        } else if iy >= 0x3ff0_0000 {
            let k = (iy >> 20) - 0x3ff;
            if k > 20 {
                let j = ly >> (52 - k);
                if (j << (52 - k)) == ly {
                    yisint = 2 - (j & 1) as i32;
                }
            } else if ly == 0 {
                let j = iy >> (20 - k);
                if (j << (20 - k)) == iy {
                    yisint = 2 - (j & 1);
                }
            }
        }
    }

    // Special values of y.
    if ly == 0 {
        if iy == 0x7ff0_0000 {
            if ((ix - 0x3ff0_0000) as u32 | lx) == 0 {
                return f64::NAN; // (+-1)**+-inf
            } else if ix >= 0x3ff0_0000 {
                return if hy >= 0 { y } else { 0.0 };
            } else {
                return if hy < 0 { -y } else { 0.0 };
            }
        }
        if iy == 0x3ff0_0000 {
            return if hy < 0 { 1.0 / x } else { x };
        }
        if hy == 0x4000_0000 {
            return x * x;
        }
        if hy == 0x3fe0_0000 && hx >= 0 {
            return x.sqrt();
        }
    }

    let mut ax = x.abs();
    // Special values of x.
    if lx == 0 && (ix == 0x7ff0_0000 || ix == 0 || ix == 0x3ff0_0000) {
        let mut z = ax;
        if hy < 0 {
            z = 1.0 / z;
        }
        if hx < 0 {
            if ((ix - 0x3ff0_0000) | yisint) == 0 {
                z = f64::NAN;
            } else if yisint == 1 {
                z = -z;
            }
        }
        return z;
    }

    let mut n = (hx >> 31) + 1;
    // (x < 0)**(non-int) is NaN.
    if (n | yisint) == 0 {
        return f64::NAN;
    }
    let s = if (n | (yisint - 1)) == 0 { -1.0 } else { 1.0 };

    let (t1, t2) = if iy > 0x41e0_0000 {
        // |y| > 2**31.
        if iy > 0x43f0_0000 {
            if ix <= 0x3fef_ffff {
                return if hy < 0 { HUGE * HUGE } else { TINY * TINY };
            }
            if ix >= 0x3ff0_0000 {
                return if hy > 0 { HUGE * HUGE } else { TINY * TINY };
            }
        }
        if ix < 0x3fef_ffff {
            return if hy < 0 {
                s * HUGE * HUGE
            } else {
                s * TINY * TINY
            };
        }
        if ix > 0x3ff0_0000 {
            return if hy > 0 {
                s * HUGE * HUGE
            } else {
                s * TINY * TINY
            };
        }
        let t = ax - 1.0;
        let w = (t * t) * (0.5 - t * (0.333_333_333_333_333_333_333_3 - t * 0.25));
        let u = IVLN2_H * t;
        let v = t * IVLN2_L - w * IVLN2;
        let t1 = with_lo_zero(u + v);
        (t1, v - (t1 - u))
    } else {
        n = 0;
        if ix < 0x0010_0000 {
            ax *= TWO53;
            n -= 53;
            ix = hi(ax);
        }
        n += (ix >> 20) - 0x3ff;
        let j = ix & 0x000f_ffff;
        ix = j | 0x3ff0_0000;
        let k: usize;
        if j <= 0x3988e {
            k = 0;
        } else if j < 0xbb67a {
            k = 1;
        } else {
            k = 0;
            n += 1;
            ix -= 0x0010_0000;
        }
        ax = with_hi(ax, ix);

        let u = ax - BP[k];
        let v = 1.0 / (ax + BP[k]);
        let ss = u * v;
        let s_h = with_lo_zero(ss);
        let t_h = f64::from_bits(
            u64::from((((ix >> 1) | 0x2000_0000) + 0x0008_0000 + ((k as i32) << 18)) as u32) << 32,
        );
        let t_l = ax - (t_h - BP[k]);
        let s_l = v * ((u - s_h * t_h) - s_h * t_l);
        let mut s2 = ss * ss;
        let mut r = s2 * s2 * (L1 + s2 * (L2 + s2 * (L3 + s2 * (L4 + s2 * (L5 + s2 * L6)))));
        r += s_l * (s_h + ss);
        s2 = s_h * s_h;
        let t_h = with_lo_zero(3.0 + s2 + r);
        let t_l = r - ((t_h - 3.0) - s2);
        let u = s_h * t_h;
        let v = s_l * t_h + t_l * ss;
        let p_h = with_lo_zero(u + v);
        let p_l = v - (p_h - u);
        let z_h = CP_H * p_h;
        let z_l = CP_L * p_h + p_l * CP + DP_L[k];
        let t = f64::from(n);
        let t1 = with_lo_zero(((z_h + z_l) + DP_H[k]) + t);
        (t1, z_l - (((t1 - t) - DP_H[k]) - z_h))
    };

    // (y1 + y2) * (t1 + t2).
    let y1 = with_lo_zero(y);
    let p_l = (y - y1) * t1 + y * t2;
    let mut p_h = y1 * t1;
    let z = p_l + p_h;
    let j = hi(z);
    let i = lo(z);
    if j >= 0x4090_0000 {
        if ((j - 0x4090_0000) as u32 | i) != 0 || p_l + OVT > z - p_h {
            return s * HUGE * HUGE;
        }
    } else if (j & 0x7fff_ffff) >= 0x4090_cc00
        && ((j.wrapping_sub(0xc090_cc00_u32 as i32)) as u32 | i != 0 || p_l <= z - p_h)
    {
        return s * TINY * TINY;
    }

    // 2**(p_h + p_l).
    let i = j & 0x7fff_ffff;
    let mut k = (i >> 20) - 0x3ff;
    let mut n = 0;
    if i > 0x3fe0_0000 {
        n = j + (0x0010_0000 >> (k + 1));
        k = ((n & 0x7fff_ffff) >> 20) - 0x3ff;
        let t = f64::from_bits(u64::from((n & !(0x000f_ffff >> k)) as u32) << 32);
        n = ((n & 0x000f_ffff) | 0x0010_0000) >> (20 - k);
        if j < 0 {
            n = -n;
        }
        p_h -= t;
    }
    let t = with_lo_zero(p_l + p_h);
    let u = t * LG2_H;
    let v = (p_l - (t - p_h)) * LG2 + t * LG2_L;
    let mut z = u + v;
    let w = v - (z - u);
    let t = z * z;
    let t1 = z - t * (P1 + t * (P2 + t * (P3 + t * (P4 + t * P5))));
    let r = (z * t1) / (t1 - 2.0) - (w + z * w);
    z = 1.0 - (r - z);
    let j = hi(z).wrapping_add(n << 20);
    if (j >> 20) <= 0 {
        z = scalbn(z, n);
    } else {
        z = with_hi(z, j);
    }
    s * z
}

#[cfg(test)]
mod tests {
    use super::java_pow;

    #[test]
    fn special_values_follow_the_java_rules() {
        assert_eq!(1.0, java_pow(f64::NAN, 0.0));
        assert!(java_pow(f64::NAN, 1.0).is_nan());
        assert!(java_pow(1.0, f64::INFINITY).is_nan());
        assert_eq!(f64::INFINITY, java_pow(2.0, f64::INFINITY));
        assert_eq!(0.0, java_pow(0.5, f64::INFINITY));
        assert_eq!(0.25, java_pow(0.5, 2.0));
        assert_eq!(3.0, java_pow(9.0, 0.5));
        assert_eq!(-8.0, java_pow(-2.0, 3.0));
        assert!(java_pow(-2.0, 0.5).is_nan());
        assert_eq!(f64::INFINITY, java_pow(0.0, -1.0));
        assert_eq!(f64::NEG_INFINITY, java_pow(-0.0, -1.0));
        assert_eq!(0.0, java_pow(2.0, -1100.0));
        assert_eq!(f64::INFINITY, java_pow(2.0, 1100.0));
        assert_eq!(f64::from_bits(1), java_pow(2.0, -1074.0));
        assert_eq!(f64::from_bits(1 << 44), java_pow(2.0, -1030.0));
    }

    #[test]
    fn values_the_jvm_gave() {
        // Math.pow on HotSpot aarch64 (= StrictMath.pow), where the platform pow rounds the other way.
        assert_eq!(
            0.363_638_711_087_598_93,
            java_pow(0.5, 1.459_422_305_362_654_3)
        );
        assert_eq!(
            0.741_135_502_688_689_9,
            java_pow(0.5, 0.432_190_758_584_104_94)
        );
        assert_eq!(
            0.355_403_568_244_534,
            java_pow(0.5, 1.492_469_928_819_444_5)
        );
        assert_eq!(0.820_317_050_920_913, java_pow(0.5, 0.285_746_478_587_963));
    }
}

/// The high word of `x`, unsigned (the tanh/expm1 code's `__HI`).
fn hi_u32(x: f64) -> u32 {
    (x.to_bits() >> 32) as u32
}

/// `x` with its high word replaced (unsigned).
fn with_hi_u32(x: f64, high: u32) -> f64 {
    f64::from_bits((u64::from(high) << 32) | u64::from(lo(x)))
}

/// fdlibm `expm1` (`s_expm1.c`).
pub fn expm1(x: f64) -> f64 {
    let o_threshold = f64::from_bits(0x4086_2E42_FEFA_39EF);
    let ln2_hi = f64::from_bits(0x3fe6_2e42_fee0_0000);
    let ln2_lo = f64::from_bits(0x3dea_39ef_3579_3c76);
    let invln2 = f64::from_bits(0x3ff7_1547_652b_82fe);
    let q1 = f64::from_bits(0xBFA1_1111_1111_10F4);
    let q2 = f64::from_bits(0x3F5A_01A0_19FE_5585);
    let q3 = f64::from_bits(0xBF14_CE19_9EAA_DBB7);
    let q4 = f64::from_bits(0x3ED0_CFCA_86E6_5239);
    let q5 = f64::from_bits(0xBE8A_FDB7_6E09_C32D);

    let mut x = x;
    let mut hx = hi_u32(x);
    let xsb = hx & 0x8000_0000;
    hx &= 0x7fff_ffff;

    // Huge and non-finite arguments.
    if hx >= 0x4043_687A {
        if hx >= 0x4086_2E42 {
            if hx >= 0x7ff0_0000 {
                if ((hx & 0xfffff) | lo(x)) != 0 {
                    return x + x;
                }
                return if xsb == 0 { x } else { -1.0 };
            }
            if x > o_threshold {
                return HUGE * HUGE;
            }
        }
        if xsb != 0 && x + TINY < 0.0 {
            return TINY - 1.0;
        }
    }

    // Argument reduction.
    let k: i32;
    let mut c = 0.0;
    if hx > 0x3fd6_2e42 {
        let (h, l);
        if hx < 0x3FF0_A2B2 {
            if xsb == 0 {
                h = x - ln2_hi;
                l = ln2_lo;
                k = 1;
            } else {
                h = x + ln2_hi;
                l = -ln2_lo;
                k = -1;
            }
        } else {
            k = (invln2 * x + if xsb == 0 { 0.5 } else { -0.5 }) as i32;
            let t = f64::from(k);
            h = x - t * ln2_hi;
            l = t * ln2_lo;
        }
        x = h - l;
        c = (h - x) - l;
    } else if hx < 0x3c90_0000 {
        let t = HUGE + x;
        return x - (t - (HUGE + x));
    } else {
        k = 0;
    }

    // x is now in the primary range.
    let hfx = 0.5 * x;
    let hxs = x * hfx;
    let r1 = 1.0 + hxs * (q1 + hxs * (q2 + hxs * (q3 + hxs * (q4 + hxs * q5))));
    let t = 3.0 - r1 * hfx;
    let mut e = hxs * ((r1 - t) / (6.0 - x * t));
    if k == 0 {
        return x - (x * e - hxs);
    }
    e = x * (e - c) - c;
    e -= hxs;
    if k == -1 {
        return 0.5 * (x - e) - 0.5;
    }
    if k == 1 {
        if x < -0.25 {
            return -2.0 * (e - (x + 0.5));
        }
        return 1.0 + 2.0 * (x - e);
    }
    if k <= -2 || k > 56 {
        let y = 1.0 - (e - x);
        let y = with_hi_u32(y, hi_u32(y).wrapping_add((k << 20) as u32));
        return y - 1.0;
    }
    if k < 20 {
        let t = with_hi_u32(1.0, 0x3ff0_0000 - (0x0020_0000u32 >> k));
        let y = t - (e - x);
        with_hi_u32(y, hi_u32(y).wrapping_add((k << 20) as u32))
    } else {
        let t = with_hi_u32(1.0, ((0x3ff - k) << 20) as u32);
        let mut y = x - (e + t);
        y += 1.0;
        with_hi_u32(y, hi_u32(y).wrapping_add((k << 20) as u32))
    }
}

/// fdlibm `tanh` (`s_tanh.c`): `StrictMath.tanh`, which `Math.tanh` is on a JDK 21.
pub fn tanh(x: f64) -> f64 {
    let jx = hi_u32(x) as i32;
    let ix = jx & 0x7fff_ffff;
    if ix >= 0x7ff0_0000 {
        return if jx >= 0 {
            1.0 / x + 1.0
        } else {
            1.0 / x - 1.0
        };
    }
    let z;
    if ix < 0x4036_0000 {
        if ix < 0x3c80_0000 {
            return x * (1.0 + x);
        }
        if ix >= 0x3ff0_0000 {
            let t = expm1(2.0 * x.abs());
            z = 1.0 - 2.0 / (t + 2.0);
        } else {
            let t = expm1(-2.0 * x.abs());
            z = -t / (t + 2.0);
        }
    } else {
        z = 1.0 - TINY;
    }
    if jx >= 0 {
        z
    } else {
        -z
    }
}

#[cfg(test)]
mod tanh_tests {
    use super::*;

    #[test]
    fn tanh_of_landmarks() {
        assert_eq!(tanh(0.0).to_bits(), 0.0f64.to_bits());
        assert_eq!(tanh(-0.0).to_bits(), (-0.0f64).to_bits());
        assert_eq!(tanh(f64::INFINITY), 1.0);
        assert_eq!(tanh(f64::NEG_INFINITY), -1.0);
        assert!(tanh(f64::NAN).is_nan());
        assert_eq!(tanh(30.0), 1.0);
        assert!((tanh(0.5) - 0.46211715726000974).abs() < 1e-16);
        assert!((tanh(-1.5) + 0.9051482536448664).abs() < 1e-16);
    }

    #[test]
    fn expm1_of_landmarks() {
        assert_eq!(expm1(0.0), 0.0);
        assert!((expm1(1.0) - 1.718281828459045).abs() < 1e-15);
        assert!((expm1(-1.0) + 0.6321205588285577).abs() < 1e-16);
        assert_eq!(expm1(-100.0), -1.0);
        assert_eq!(expm1(1000.0), f64::INFINITY);
        assert!((expm1(30.0) - 10686474581523.463).abs() < 1e-2);
    }
}

/// fdlibm `__ieee754_log` (`e_log.c`): `StrictMath.log` (also `java.lang.FdLibm.Log`). Rust's
/// `f64::ln` calls the platform's libm (macOS libm, glibc, the Windows CRT), whose last bit may
/// differ between them; this gives one answer everywhere. Android's bionic `log` is FreeBSD
/// msun's `e_log.c`, the same algorithm.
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
