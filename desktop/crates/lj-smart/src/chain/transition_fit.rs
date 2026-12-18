// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `TransitionFit.kt`: how naturally one track follows another, relative to the listener's own
//! library (the player sizes the crossfade with it, issue #25). These are its pure parts; the
//! engine's `transitionFit`, which samples the library, is `SmartEngine::transition_fit`.

use crate::kt::coerce_in_f32;

use crate::kt::{double_to_int, sort_doubles};

/// `data class TransitionFit`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransitionFit {
    /// The share of the library further from the outgoing track than the incoming one is.
    pub closeness: f32,
    /// The energy gap against the library's spread, 0 alike to 1 at
    /// [`ENERGY_GAP_FULL_SPREADS`] interquartile ranges; `None` when an energy is unknown.
    pub energy_gap: Option<f32>,
}

/// `ENERGY_GAP_FULL_SPREADS`.
pub const ENERGY_GAP_FULL_SPREADS: f64 = 2.0;
/// `TRANSITION_MIN_SAMPLE`: fewer comparison tracks give no fit.
pub const TRANSITION_MIN_SAMPLE: usize = 16;
/// `TRANSITION_SAMPLE_SIZE`: at most this many library tracks are compared per transition.
pub const TRANSITION_SAMPLE_SIZE: usize = 256;

/// `closenessPercentile(target, others)`: `(below + ties * 0.5) / size`, in `[0, 1]`.
pub fn closeness_percentile(target: f32, others: &[f32]) -> Option<f32> {
    if others.len() < TRANSITION_MIN_SAMPLE || !target.is_finite() {
        return None;
    }
    let mut below = 0i32;
    let mut ties = 0i32;
    for &value in others {
        if value < target {
            below += 1;
        } else if value == target {
            ties += 1;
        }
    }
    // Int + Float is Float: `below` and the size convert to Float, as in Kotlin.
    let share = (below as f32 + ties as f32 * 0.5) / others.len() as f32;
    Some(coerce_in_f32(share, 0.0, 1.0))
}

/// `energyGap(a, b, interquartileRange)`.
pub fn energy_gap(a: Option<f64>, b: Option<f64>, interquartile_range: Option<f64>) -> Option<f32> {
    let (a, b, iqr) = (a?, b?, interquartile_range?);
    if !a.is_finite() || !b.is_finite() || !(iqr > 0.0) {
        return None;
    }
    Some(coerce_in_f32(
        ((a - b).abs() / (ENERGY_GAP_FULL_SPREADS * iqr)) as f32,
        0.0,
        1.0,
    ))
}

/// `interquartileRange(values)`: `sorted[(size-1)*0.75] - sorted[(size-1)*0.25]` (indices
/// truncated), `None` under [`TRANSITION_MIN_SAMPLE`] values or for a range that is not positive.
pub fn interquartile_range(values: &[f64]) -> Option<f64> {
    if values.len() < TRANSITION_MIN_SAMPLE {
        return None;
    }
    let mut sorted = values.to_vec();
    sort_doubles(&mut sorted);
    let at = |q: f64| sorted[double_to_int((sorted.len() - 1) as f64 * q) as usize];
    let range = at(0.75) - at(0.25);
    if range > 0.0 {
        Some(range)
    } else {
        None
    }
}

/// `transitionCosine(a, b)`: in `Double`, NaN for mismatched or empty vectors or a zero norm.
pub fn transition_cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return f32::NAN;
    }
    let mut dot = 0.0f64;
    let mut na = 0.0f64;
    let mut nb = 0.0f64;
    for i in 0..a.len() {
        dot += a[i] as f64 * b[i] as f64;
        na += a[i] as f64 * a[i] as f64;
        nb += b[i] as f64 * b[i] as f64;
    }
    if !(na > 0.0) || !(nb > 0.0) {
        return f32::NAN;
    }
    (dot / (na * nb).sqrt()) as f32
}
