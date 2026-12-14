// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! IEEE 754 binary16, the storage of the audio vectors: a port of the phone's `HalfFloat.kt`, so
//! the same float gives the same 16 bits on every platform. Rounds to nearest, ties to even; values
//! beyond the half range (infinity included) saturate to ±65504; NaN stays a quiet NaN.

/// `value` rounded to the nearest half, as its 16 bits.
pub fn to_half(value: f32) -> u16 {
    let bits = value.to_bits() as i32;
    let sign = ((bits as u32) >> 16) as i32 & 0x8000;
    let exponent = ((bits as u32) >> 23) as i32 & 0xff;
    let mantissa = bits & 0x7f_ffff;
    if exponent == 0xff {
        return (sign | if mantissa != 0 { 0x7e00 } else { 0x7bff }) as u16;
    }
    let e = exponent - 127 + 15;
    if e >= 0x1f {
        return (sign | 0x7bff) as u16;
    }
    if e <= 0 {
        if e < -10 {
            return sign as u16;
        }
        let significand = mantissa | 0x80_0000;
        let shift = 14 - e;
        let half = significand >> shift;
        let remainder = significand & ((1 << shift) - 1);
        let midpoint = 1 << (shift - 1);
        let rounded = if remainder > midpoint || (remainder == midpoint && (half & 1) == 1) {
            half + 1
        } else {
            half
        };
        return (sign | rounded) as u16;
    }
    let half = (e << 10) | (mantissa >> 13);
    let remainder = mantissa & 0x1fff;
    let rounded = if remainder > 0x1000 || (remainder == 0x1000 && (half & 1) == 1) {
        half + 1
    } else {
        half
    };
    (sign | rounded.min(0x7bff)) as u16
}

/// The float `half` represents, exactly.
pub fn to_float(half: u16) -> f32 {
    let h = u32::from(half);
    let sign = (h & 0x8000) << 16;
    let exponent = (h >> 10) & 0x1f;
    let mantissa = h & 0x3ff;
    match exponent {
        0 => {
            if mantissa == 0 {
                return f32::from_bits(sign);
            }
            let mut m = mantissa;
            let mut e: i32 = -14;
            while m & 0x400 == 0 {
                m <<= 1;
                e -= 1;
            }
            f32::from_bits(sign | (((e + 127) as u32) << 23) | ((m & 0x3ff) << 13))
        }
        0x1f => f32::from_bits(sign | 0x7f80_0000 | (mantissa << 13)),
        _ => f32::from_bits(sign | ((exponent + 127 - 15) << 23) | (mantissa << 13)),
    }
}

/// `value` as the nearest half widened back: what a half store keeps of it.
pub fn round(value: f32) -> f32 {
    to_float(to_half(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kotlin_random::KotlinRandom;

    fn bits(v: f32) -> u32 {
        u32::from(to_half(v))
    }

    #[test]
    fn known_values() {
        assert_eq!(0x3c00, bits(1.0));
        assert_eq!(0xbc00, bits(-1.0));
        assert_eq!(0x0000, bits(0.0));
        assert_eq!(0x8000, bits(-0.0));
        assert_eq!(0x7bff, bits(65504.0));
        assert_eq!(0x7bff, bits(1e9));
        assert_eq!(0x7bff, bits(f32::INFINITY));
        assert_eq!(0x0001, bits(5.960_464_5e-8));
        assert_eq!(0x0000, bits(2.980_232_2e-8));
        assert_eq!(0x0400, bits(6.103_515_6e-5));
        assert_eq!(0x2e66, bits(0.1));
        assert_eq!(0x3555, bits(1.0 / 3.0));
        assert_eq!(0x3c00, bits(1.0 + 1.0 / 2048.0));
        assert_eq!(0x3c02, bits(1.0 + 3.0 / 2048.0));
        assert!(to_float(to_half(f32::NAN)).is_nan());
    }

    #[test]
    fn every_half_round_trips_exactly() {
        for h in 0u32..0x10000 {
            let value = to_float(h as u16);
            if value.is_nan() {
                continue;
            }
            let back = bits(value);
            if value.is_infinite() {
                assert_eq!(if h & 0x8000 != 0 { 0xfbff } else { 0x7bff }, back);
            } else {
                assert_eq!(h, back, "half {h}");
            }
        }
    }

    #[test]
    fn rounding_is_nearest() {
        let mut random = KotlinRandom::new(1);
        for _ in 0..100_000 {
            let v =
                (random.next_float() * 2.0 - 1.0) * if random.next_boolean() { 1.0 } else { 1e-3 };
            let r = round(v);
            let h = bits(v) as i32;
            for n in [h - 1, h + 1] {
                let other = to_float(n as u16);
                if !other.is_nan() {
                    assert!((other - v).abs() >= (r - v).abs(), "{v}: {r} vs {other}");
                }
            }
        }
    }

    /// The phone's equivalence fixture (HalfFloatTest.equivalenceFixture): the same numbers on the
    /// JVM, on iOS and here, with Kotlin's own seeded `Random`.
    #[test]
    fn equivalence_fixture() {
        let mut random = KotlinRandom::new(20261028);
        let mut hash: i64 = -0x340d_631b_7bdd_dcdb;
        let vectors: Vec<Vec<f32>> = (0..200)
            .map(|_| {
                let v: Vec<f32> = (0..960)
                    .map(|_| (random.next_double() * 2.0 - 1.0) as f32)
                    .collect();
                let norm = v.iter().map(|&x| f64::from(x * x)).sum::<f64>().sqrt() as f32;
                v.iter().map(|&x| x / norm).collect()
            })
            .collect();
        for v in &vectors {
            for &x in v {
                hash = (hash ^ i64::from(bits(x))).wrapping_mul(0x100_0000_01b3);
            }
        }
        let mut dot = 0f32;
        for (a, b) in vectors[0].iter().zip(&vectors[1]).take(960) {
            dot += round(*a) * round(*b);
        }
        assert_eq!(-1088617212811394025i64, hash, "half bits of the fixture");
        assert_eq!(-0.005_449_006_3f32, dot, "a float32 dot of widened halves");
    }
}
