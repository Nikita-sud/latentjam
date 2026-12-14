// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The few Kotlin number rules the port has to keep so its results are the phone's.
//!
//! * `Long * Float` and `Float / Long` turn the `Long` into a `Float` first: write
//!   `(x as f32) * y` in Rust, never `(x as f64 * y as f64) as f32`.
//! * `Float.roundToInt()` / `roundToLong()` round halves up (towards positive infinity, the JVM's
//!   `Math.round`); Rust's `round()` rounds them away from zero. Use [`round_f32_to_i32`] and kin.
//! * `minOf` / `maxOf` on floating point carry a NaN through and order `-0.0` below `0.0`; Rust's
//!   `f32::min` drops the NaN. Use [`min_f32`] and kin where a NaN can arrive.
//! * Math on `Float` (`sin`, `cos`, `pow`, `log10`, ...) runs in `Double` on the JVM and is rounded back
//!   to `Float`: use [`pow_f32`] and the `*_f32` helpers below.
//! * No fused multiply-add anywhere: `a * b + c` is written as it reads, never with `mul_add`.

/// Kotlin's `Double.roundToLong()`: the nearest whole number, halves up; panics on NaN like Kotlin.
pub fn round_f64_to_i64(x: f64) -> i64 {
    assert!(!x.is_nan(), "Cannot round NaN value.");
    let floor = x.floor();
    // `x - floor` is exact for every finite double, so the half is decided exactly.
    let rounded = if x - floor >= 0.5 { floor + 1.0 } else { floor };
    rounded as i64
}

/// Kotlin's `Double.roundToInt()`: as [`round_f64_to_i64`], saturated to the `Int` range.
pub fn round_f64_to_i32(x: f64) -> i32 {
    assert!(!x.is_nan(), "Cannot round NaN value.");
    let floor = x.floor();
    let rounded = if x - floor >= 0.5 { floor + 1.0 } else { floor };
    rounded as i32
}

/// Kotlin's `Float.roundToLong()` (the value goes through `Double`, which is exact).
pub fn round_f32_to_i64(x: f32) -> i64 {
    round_f64_to_i64(x as f64)
}

/// Kotlin's `Float.roundToInt()` (`Math.round(float)`: halves up, saturated).
pub fn round_f32_to_i32(x: f32) -> i32 {
    round_f64_to_i32(x as f64)
}

/// Kotlin's `Float.pow(Float)` on the JVM: `Math.pow` in `Double`, rounded back to `Float`.
pub fn pow_f32(base: f32, exponent: f32) -> f32 {
    (base as f64).powf(exponent as f64) as f32
}

/// Kotlin's `sin(Float)` on the JVM.
pub fn sin_f32(x: f32) -> f32 {
    (x as f64).sin() as f32
}

/// Kotlin's `cos(Float)` on the JVM.
pub fn cos_f32(x: f32) -> f32 {
    (x as f64).cos() as f32
}

/// Kotlin's `tanh(Float)` on the JVM.
pub fn tanh_f32(x: f32) -> f32 {
    (x as f64).tanh() as f32
}

/// Kotlin's `log10(Float)` on the JVM.
pub fn log10_f32(x: f32) -> f32 {
    (x as f64).log10() as f32
}

/// Kotlin's `sqrt(Float)` (correctly rounded either way).
pub fn sqrt_f32(x: f32) -> f32 {
    x.sqrt()
}

/// Kotlin's `atan2(Float, Float)` on the JVM.
pub fn atan2_f32(y: f32, x: f32) -> f32 {
    (y as f64).atan2(x as f64) as f32
}

/// Kotlin's `minOf(Float, Float)` (`Math.min`): NaN wins, `-0.0` is below `0.0`.
pub fn min_f32(a: f32, b: f32) -> f32 {
    if a.is_nan() {
        return a;
    }
    if b.is_nan() {
        return b;
    }
    if a == 0.0 && b == 0.0 {
        return if a.is_sign_negative() { a } else { b };
    }
    if a <= b {
        a
    } else {
        b
    }
}

/// Kotlin's `maxOf(Float, Float)` (`Math.max`): NaN wins, `0.0` is above `-0.0`.
pub fn max_f32(a: f32, b: f32) -> f32 {
    if a.is_nan() {
        return a;
    }
    if b.is_nan() {
        return b;
    }
    if a == 0.0 && b == 0.0 {
        return if a.is_sign_negative() { b } else { a };
    }
    if a >= b {
        a
    } else {
        b
    }
}

/// Kotlin's `minOf(Double, Double)` (`Math.min`).
pub fn min_f64(a: f64, b: f64) -> f64 {
    if a.is_nan() {
        return a;
    }
    if b.is_nan() {
        return b;
    }
    if a == 0.0 && b == 0.0 {
        return if a.is_sign_negative() { a } else { b };
    }
    if a <= b {
        a
    } else {
        b
    }
}

/// Kotlin's `maxOf(Double, Double)` (`Math.max`).
pub fn max_f64(a: f64, b: f64) -> f64 {
    if a.is_nan() {
        return a;
    }
    if b.is_nan() {
        return b;
    }
    if a == 0.0 && b == 0.0 {
        return if a.is_sign_negative() { b } else { a };
    }
    if a >= b {
        a
    } else {
        b
    }
}

/// Kotlin's `Float.coerceIn(min, max)`: a NaN stays NaN; panics when `min > max`, like Kotlin.
pub fn coerce_in_f32(x: f32, min: f32, max: f32) -> f32 {
    assert!(
        min <= max,
        "Cannot coerce value to an empty range: maximum {max} is less than minimum {min}."
    );
    if x < min {
        min
    } else if x > max {
        max
    } else {
        x
    }
}

/// Kotlin's `Double.coerceIn(min, max)`.
pub fn coerce_in_f64(x: f64, min: f64, max: f64) -> f64 {
    assert!(
        min <= max,
        "Cannot coerce value to an empty range: maximum {max} is less than minimum {min}."
    );
    if x < min {
        min
    } else if x > max {
        max
    } else {
        x
    }
}

/// Java's `String.hashCode()`: `s[0]*31^(n-1) + ... + s[n-1]` over UTF-16 code units, wrapping.
pub fn java_string_hash(s: &str) -> i32 {
    let mut hash: i32 = 0;
    for unit in s.encode_utf16() {
        hash = hash.wrapping_mul(31).wrapping_add(unit as i32);
    }
    hash
}

/// Kotlin's `Float == Float` as `assertEquals` sees it (boxed `equals`): NaN equals NaN and
/// `0.0` differs from `-0.0`. Plain `==` is right everywhere else.
pub fn float_equals(a: f32, b: f32) -> bool {
    a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_round_up_like_math_round() {
        assert_eq!(round_f32_to_i32(0.5), 1);
        assert_eq!(round_f32_to_i32(-0.5), 0);
        assert_eq!(round_f32_to_i32(-1.5), -1);
        assert_eq!(round_f32_to_i32(2.5), 3);
        assert_eq!(round_f64_to_i64(0.49999999999999994), 0);
        assert_eq!(round_f32_to_i64(1e20), i64::MAX);
        assert_eq!(round_f64_to_i32(1e12), i32::MAX);
        assert_eq!(round_f64_to_i32(-1e12), i32::MIN);
    }

    #[test]
    fn min_and_max_keep_nan_and_signed_zero() {
        assert!(min_f32(f32::NAN, 1.0).is_nan());
        assert!(max_f32(1.0, f32::NAN).is_nan());
        assert!(min_f32(0.0, -0.0).is_sign_negative());
        assert!(max_f32(-0.0, 0.0).is_sign_positive());
        assert_eq!(min_f64(2.0, 3.0), 2.0);
        assert_eq!(max_f64(2.0, 3.0), 3.0);
    }

    #[test]
    fn string_hash_is_java_s() {
        assert_eq!(java_string_hash(""), 0);
        assert_eq!(java_string_hash("a"), 97);
        assert_eq!(java_string_hash("hello"), 99162322);
        // A character outside the BMP counts as its two UTF-16 units.
        assert_eq!(java_string_hash("\u{1F600}"), 0xD83D * 31 + 0xDE00);
    }
}
