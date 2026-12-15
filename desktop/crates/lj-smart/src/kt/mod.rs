// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Kotlin/JVM rules the port keeps so its results are the JVM's, in one place:
//!
//! - numbers (this module): `Math.min`/`Math.max` (NaN wins, `-0.0` below `0.0`), Kotlin's
//!   `coerceIn`/`coerceAtLeast` (plain comparisons, so a NaN passes through; never a panic),
//!   `Float.compareTo` and the stable sorts Kotlin's `sortedBy`/`sortedByDescending` are, the
//!   double norm `SmartSnapshot.norm`, `Math.floorDiv`, `Double.toInt`, and `ln`/`exp` on `Float`
//!   (computed in `Double` and rounded back, as the JVM's `kotlin.math` does);
//! - [`strings`]: `String.lowercase()`, `trim()`, the regex classes the text layer matches by hand;
//! - [`fdlibm`]: `StrictMath.pow` (Kotlin's `Double.pow` on the JVM), `Math.log`, `Math.tanh`
//!   and `expm1`: no SMART decision calls the platform's libm.
//!
//! Numeric code never uses `mul_add`: `a * b + c` is written as it reads.

use std::cmp::Ordering;

pub mod fdlibm;
pub mod strings;

pub use lj_history::kotlin::{java_double_compare, java_float_compare, java_string_hash};

/// `Math.min(double, double)`.
pub fn min_f64(a: f64, b: f64) -> f64 {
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
pub fn max_f64(a: f64, b: f64) -> f64 {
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

/// `Math.min(float, float)` (Kotlin's `minOf`).
pub fn min_f32(a: f32, b: f32) -> f32 {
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

/// `Math.max(float, float)` (Kotlin's `maxOf`).
pub fn max_f32(a: f32, b: f32) -> f32 {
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

/// Kotlin's `Double.coerceIn(min, max)` for `min <= max` (Kotlin throws otherwise; this returns
/// the comparison result instead of panicking). A NaN stays NaN.
pub fn coerce_in_f64(x: f64, min: f64, max: f64) -> f64 {
    if x < min {
        min
    } else if x > max {
        max
    } else {
        x
    }
}

/// Kotlin's `Float.coerceIn(min, max)`, as [`coerce_in_f64`].
pub fn coerce_in_f32(x: f32, min: f32, max: f32) -> f32 {
    if x < min {
        min
    } else if x > max {
        max
    } else {
        x
    }
}

/// Kotlin's `Float.coerceAtLeast(min)`: a NaN stays NaN, unlike `f32::max`.
pub fn coerce_at_least_f32(x: f32, min: f32) -> f32 {
    if x < min {
        min
    } else {
        x
    }
}

/// Kotlin's `Float.compareTo` (`java.lang.Float.compare`): a total order with `-0.0 < 0.0` and NaN
/// above everything.
pub fn compare_f32(a: f32, b: f32) -> Ordering {
    java_float_compare(a, b)
}

/// `SmartSnapshot.norm` (SmartSnapshot.kt:562): `sqrt(Σ x.toDouble() · x)` in double, rounded to float.
pub fn norm(v: &[f32]) -> f32 {
    let mut sum_sq = 0f64;
    for &x in v {
        sum_sq += f64::from(x) * f64::from(x);
    }
    sum_sq.sqrt() as f32
}

/// Whether two floats are the same value to the bit, any NaN counting as any other NaN.
///
/// A NaN's sign and payload are platform noise: x86-64 makes `-inf * 0` the NaN `ffc00000`,
/// arm64 (and so the JVM that recorded the Kotlin oracles there) `7fc00000`. Comparisons with
/// recorded Kotlin values go through this; no production decision reads a NaN's bits.
pub fn same_bits_f32(a: f32, b: f32) -> bool {
    a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
}

/// [`same_bits_f32`] for doubles.
pub fn same_bits_f64(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
}

/// `kotlin.math.ln(Float)` on the JVM: `Math.log` of the widened value, rounded to float.
///
/// `Math.log` is fdlibm's [`fdlibm::log`] here: on a JDK 21 (HotSpot, arm64) it gave the same
/// double as `StrictMath.log` for every positive finite float, and so does [`fdlibm::log`]
/// (tests/kt_strictmath_log.rs). The platform `ln` (macOS libm, glibc, the Windows CRT) would make
/// a queue depend on the operating system.
pub fn ln_f32(x: f32) -> f32 {
    fdlibm::log(f64::from(x)) as f32
}

/// Kotlin's `Double.pow(x)` (`Math.pow`), as fdlibm computes it ([`fdlibm::java_pow`]). Rust's
/// `powf` would call the platform C library's `pow`, which differs from the JVM's in the last bit
/// on about one argument in ten.
pub fn pow(base: f64, exponent: f64) -> f64 {
    fdlibm::java_pow(base, exponent)
}

/// `Math.floorDiv(a, b)` for `b > 0`, written as `PersonalModel.kt`'s private `floorDiv`.
pub fn floor_div(a: i64, b: i64) -> i64 {
    if a >= 0 {
        a / b
    } else {
        // `-((-a + b - 1) / b)` with Kotlin's wrapping Long arithmetic.
        (a.wrapping_neg().wrapping_add(b).wrapping_sub(1) / b).wrapping_neg()
    }
}

/// `sortedByDescending { key }` over floats: a stable sort whose comparator is `Float.compareTo`
/// reversed (NaN first, `0.0` before `-0.0`); equal keys keep their order.
pub fn sort_by_descending_f32<T>(items: &mut [T], key: impl Fn(&T) -> f32) {
    items.sort_by(|a, b| java_float_compare(key(b), key(a)));
}

/// `List<Float>.sortedDescending()`: the natural order (`Float.compareTo`) reversed, stable.
pub fn sorted_descending_f32(values: &mut [f32]) {
    values.sort_by(|a, b| java_float_compare(*b, *a));
}

/// `DoubleArray.sortedArray()` (`java.util.Arrays.sort(double[])`): ascending, `-0.0` before
/// `0.0`, NaN last. Equal doubles are indistinguishable, so stability does not matter.
pub fn sort_doubles(values: &mut [f64]) {
    values.sort_by(|a, b| java_double_compare(*a, *b));
}

/// `Double.toInt()`: towards zero, NaN to 0, saturated to the `Int` range.
pub fn double_to_int(x: f64) -> i32 {
    // Rust's `as` already saturates and sends NaN to 0, as the JVM does.
    x as i32
}

/// `compareTo` for two `Int` lists, element by element and then by length (the comparator
/// `CompanionMembership.build` sorts its groups with).
pub fn compare_int_lists(left: &[usize], right: &[usize]) -> Ordering {
    for index in 0..left.len().min(right.len()) {
        let comparison = left[index].cmp(&right[index]);
        if comparison != Ordering::Equal {
            return comparison;
        }
    }
    left.len().cmp(&right.len())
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

    #[test]
    fn descending_sort_is_stable_and_puts_nan_first() {
        let mut rows = vec![(0, 1.0f32), (1, f32::NAN), (2, 1.0), (3, -0.0), (4, 0.0)];
        sort_by_descending_f32(&mut rows, |r| r.1);
        let order: Vec<i32> = rows.iter().map(|r| r.0).collect();
        assert_eq!(order, vec![1, 0, 2, 4, 3]);
    }

    #[test]
    fn doubles_sort_with_negative_zero_first_and_nan_last() {
        let mut v = vec![f64::NAN, 0.0, -0.0, -1.0];
        sort_doubles(&mut v);
        assert_eq!(v[0], -1.0);
        assert!(v[1].is_sign_negative() && v[1] == 0.0);
        assert!(v[2].is_sign_positive() && v[2] == 0.0);
        assert!(v[3].is_nan());
    }

    #[test]
    fn double_to_int_truncates_and_saturates() {
        assert_eq!(double_to_int(2.9), 2);
        assert_eq!(double_to_int(-2.9), -2);
        assert_eq!(double_to_int(f64::NAN), 0);
        assert_eq!(double_to_int(1e12), i32::MAX);
    }
}
