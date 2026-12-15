// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `Math.tanh` as a JDK 21 computes it: `StrictMath.tanh`, fdlibm's `s_tanh.c` over its
//! `s_expm1.c` (HotSpot 21 has no `tanh` intrinsic). Rust's `f64::tanh` calls the platform's
//! libm, whose last bit may differ; [`tanh`] is the JVM's, bit for bit (checked against a JDK 21
//! in `tests/text_regex_oracle.rs`). Android's bionic `tanh` is FreeBSD msun's, also fdlibm's.

fn hi(x: f64) -> u32 {
    (x.to_bits() >> 32) as u32
}

fn lo(x: f64) -> u32 {
    x.to_bits() as u32
}

fn with_hi(x: f64, high: u32) -> f64 {
    f64::from_bits((u64::from(high) << 32) | u64::from(lo(x)))
}

const HUGE: f64 = 1.0e300;
const TINY: f64 = 1.0e-300;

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
    let mut hx = hi(x);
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
        let y = with_hi(y, hi(y).wrapping_add((k << 20) as u32));
        return y - 1.0;
    }
    if k < 20 {
        let t = with_hi(1.0, 0x3ff0_0000 - (0x0020_0000u32 >> k));
        let y = t - (e - x);
        with_hi(y, hi(y).wrapping_add((k << 20) as u32))
    } else {
        let t = with_hi(1.0, ((0x3ff - k) << 20) as u32);
        let mut y = x - (e + t);
        y += 1.0;
        with_hi(y, hi(y).wrapping_add((k << 20) as u32))
    }
}

/// fdlibm `tanh` (`s_tanh.c`): `StrictMath.tanh`, which `Math.tanh` is on a JDK 21.
pub fn tanh(x: f64) -> f64 {
    let jx = hi(x) as i32;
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
mod tests {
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
