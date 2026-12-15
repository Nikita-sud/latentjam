// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Kotlin's ordering rules the chain's leaves sort with. The number rules themselves are
//! `lj_playback::kt`'s (coercion, `Math.min`); the comparisons are `lj_history::kotlin`'s.

use std::cmp::Ordering;

pub use lj_history::kotlin::{java_double_compare, java_float_compare};

/// `sortedByDescending { key }` over floats: a stable sort whose comparator is
/// `Float.compareTo` reversed (NaN first, `0.0` before `-0.0`); equal keys keep their order.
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
