// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The few JVM numeric primitives the personal layer's Kotlin calls, to the bit: `Math.min` /
//! `Math.max` (NaN wins, −0 is below +0), Kotlin's `coerceIn` / `coerceAtLeast` (plain comparisons,
//! so a NaN passes through), `Double.pow` (`Math.pow`) and `Math.floorDiv`.

/// `Math.min(double, double)`.
pub(crate) fn min_f64(a: f64, b: f64) -> f64 {
    if a.is_nan() {
        return a;
    }
    if a == 0.0 && b == 0.0 && b.to_bits() == (-0.0f64).to_bits() {
        return b;
    }
    if a <= b {
        a
    } else {
        b
    }
}

/// `Math.max(double, double)`.
pub(crate) fn max_f64(a: f64, b: f64) -> f64 {
    if a.is_nan() {
        return a;
    }
    if a == 0.0 && b == 0.0 && a.to_bits() == (-0.0f64).to_bits() {
        return b;
    }
    if a >= b {
        a
    } else {
        b
    }
}

/// `Math.min(float, float)`.
pub(crate) fn min_f32(a: f32, b: f32) -> f32 {
    if a.is_nan() {
        return a;
    }
    if a == 0.0 && b == 0.0 && b.to_bits() == (-0.0f32).to_bits() {
        return b;
    }
    if a <= b {
        a
    } else {
        b
    }
}

/// `Math.max(float, float)`.
pub(crate) fn max_f32(a: f32, b: f32) -> f32 {
    if a.is_nan() {
        return a;
    }
    if a == 0.0 && b == 0.0 && a.to_bits() == (-0.0f32).to_bits() {
        return b;
    }
    if a >= b {
        a
    } else {
        b
    }
}

/// Kotlin's `Double.coerceIn(min, max)` for `min <= max` (Kotlin throws otherwise; no caller here
/// can pass such bounds, and this returns the comparison result instead of panicking).
pub(crate) fn coerce_in_f64(x: f64, min: f64, max: f64) -> f64 {
    if x < min {
        min
    } else if x > max {
        max
    } else {
        x
    }
}

/// Kotlin's `Float.coerceIn(min, max)`, as [coerce_in_f64].
pub(crate) fn coerce_in_f32(x: f32, min: f32, max: f32) -> f32 {
    if x < min {
        min
    } else if x > max {
        max
    } else {
        x
    }
}

/// Kotlin's `Float.coerceAtLeast(min)`.
pub(crate) fn coerce_at_least_f32(x: f32, min: f32) -> f32 {
    if x < min {
        min
    } else {
        x
    }
}

/// Kotlin's `Double.pow(x)` (`Math.pow`), as fdlibm computes it ([super::fdlibm::java_pow]).
///
/// Rust's `powf` would call the platform C library's `pow`, which differs from the JVM's in the
/// last bit on about one argument in ten; the fdlibm port gives the JVM's bits on every platform.
pub(crate) fn pow(base: f64, exponent: f64) -> f64 {
    super::fdlibm::java_pow(base, exponent)
}

/// `Math.floorDiv(a, b)` for `b > 0`, written as `PersonalModel.kt`'s private `floorDiv`.
pub(crate) fn floor_div(a: i64, b: i64) -> i64 {
    if a >= 0 {
        a / b
    } else {
        // `-((-a + b - 1) / b)` with Kotlin's wrapping Long arithmetic.
        (a.wrapping_neg().wrapping_add(b).wrapping_sub(1) / b).wrapping_neg()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn min_and_max_follow_the_jvm_on_zeros_and_nan() {
        assert_eq!(min_f64(0.0, -0.0).to_bits(), (-0.0f64).to_bits());
        assert_eq!(min_f64(-0.0, 0.0).to_bits(), (-0.0f64).to_bits());
        assert_eq!(max_f64(-0.0, 0.0).to_bits(), 0.0f64.to_bits());
        assert!(min_f64(f64::NAN, 1.0).is_nan());
        assert!(min_f64(1.0, f64::NAN).is_nan());
        assert!(max_f32(f32::NAN, 1.0).is_nan());
        assert!(max_f32(1.0, f32::NAN).is_nan());
        assert_eq!(min_f32(2.0, 1.0), 1.0);
        assert!(coerce_in_f64(f64::NAN, 0.0, 1.0).is_nan());
        assert_eq!(coerce_in_f32(-1.0, 0.0, 1.0), 0.0);
        assert_eq!(coerce_at_least_f32(-1.0, 0.0), 0.0);
    }

    #[test]
    fn floor_div_rounds_down() {
        assert_eq!(floor_div(-1, 86_400_000), -1);
        assert_eq!(floor_div(-86_400_000, 86_400_000), -1);
        assert_eq!(floor_div(86_399_999, 86_400_000), 0);
    }
}
