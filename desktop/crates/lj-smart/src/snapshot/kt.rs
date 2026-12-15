// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Kotlin number rules the snapshot code leans on.

/// `SmartSnapshot.norm` (SmartSnapshot.kt:562): `sqrt(Σ x.toDouble() · x)` in double, rounded to float.
pub fn norm(v: &[f32]) -> f32 {
    let mut sum_sq = 0f64;
    for &x in v {
        sum_sq += f64::from(x) * f64::from(x);
    }
    sum_sq.sqrt() as f32
}

/// Kotlin's `Float.coerceAtLeast(minimum)`: `minimum` when the value is below it, else the value
/// (a NaN stays NaN, unlike `f32::max`).
pub fn coerce_at_least(value: f32, minimum: f32) -> f32 {
    if value < minimum {
        minimum
    } else {
        value
    }
}

/// Kotlin's `Float.coerceIn(minimum, maximum)` (`minimum ≤ maximum`): a NaN stays NaN.
pub fn coerce_in(value: f32, minimum: f32, maximum: f32) -> f32 {
    if value < minimum {
        minimum
    } else if value > maximum {
        maximum
    } else {
        value
    }
}

/// Kotlin's `Float.compareTo`: a total order with `-0.0 < 0.0` and NaN above everything.
pub fn compare_f32(a: f32, b: f32) -> std::cmp::Ordering {
    // `java.lang.Float.compare`: numeric order, then the raw bits of the canonical NaN; total_cmp
    // agrees on every non-NaN value and puts positive NaNs above +∞.
    match (a.is_nan(), b.is_nan()) {
        (true, true) => std::cmp::Ordering::Equal,
        (true, false) => std::cmp::Ordering::Greater,
        (false, true) => std::cmp::Ordering::Less,
        (false, false) => a.total_cmp(&b),
    }
}
