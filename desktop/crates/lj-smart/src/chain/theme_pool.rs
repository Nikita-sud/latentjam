// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `ThemePool.kt`: a queue's theme as a candidate channel (2026-10-28). A small linear model over
//! [`FEATURES`] seed-relative features, fitted to a teacher's queues, ranks the library; its top
//! rows take up to `slots` of the chain's pool.

use super::kt::{sort_by_descending_f32, sorted_descending_f32};
use super::space::ChainSpace;

/// `FEATURES`.
pub const FEATURES: usize = 8;
/// `DEFAULT_SLOTS`.
pub const DEFAULT_SLOTS: i32 = 25;
/// `ENERGY_GAP`: index of energy_gap in [`FEATURE_NAMES`].
pub const ENERGY_GAP: usize = 7;
/// `FEATURE_NAMES`, the order every weight list is written in.
pub const FEATURE_NAMES: [&str; FEATURES] = [
    "audio_z",
    "descriptor_z",
    "family_jaccard",
    "family_any",
    "same_language",
    "same_era",
    "same_artist",
    "energy_gap",
];

/// `UNKNOWN_ERA`: unknown era, the neutral value a known pair averages to.
const UNKNOWN_ERA: f32 = 0.5;
/// `UNKNOWN_ENERGY_GAP`.
const UNKNOWN_ENERGY_GAP: f32 = 0.3;
/// `ERA_YEARS`.
const ERA_YEARS: i32 = 10;
/// `POOL_NEIGHBOURS`.
const POOL_NEIGHBOURS: usize = 100;

/// Why a [`ThemePool`] was not made: `require(weights.size == FEATURES)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrongWeightCount(pub usize);

impl std::fmt::Display for WrongWeightCount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ThemePool needs {FEATURES} weights, got {}", self.0)
    }
}

impl std::error::Error for WrongWeightCount {}

/// `class ThemePool(weights, slots, bonus)`.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemePool {
    /// One per feature, in [`FEATURE_NAMES`] order.
    pub weights: [f32; FEATURES],
    /// How many of the pool's rows the theme may take.
    pub slots: i32,
    /// Spreads of the hop's scores a candidate gains per unit of its theme z-score; 0 leaves the
    /// theme a pool channel only.
    pub bonus: f32,
}

impl ThemePool {
    /// The constructor's `require`: exactly [`FEATURES`] weights.
    pub fn new(weights: &[f32], slots: i32, bonus: f32) -> Result<ThemePool, WrongWeightCount> {
        let weights: [f32; FEATURES] = weights
            .try_into()
            .map_err(|_| WrongWeightCount(weights.len()))?;
        Ok(ThemePool {
            weights,
            slots,
            bonus,
        })
    }

    /// `ThemePool(weights)` with the default slots and no bonus.
    pub fn with_weights(weights: [f32; FEATURES]) -> ThemePool {
        ThemePool {
            weights,
            slots: DEFAULT_SLOTS,
            bonus: 0.0,
        }
    }

    fn score(&self, features: &[f32], row: usize) -> f32 {
        let mut s = 0f32;
        for k in 0..FEATURES {
            s += self.weights[k] * features[row * FEATURES + k];
        }
        s
    }

    /// `ranking(snapshot, reference, eligible, features)`: the eligible rows other than
    /// `reference`, best theme score first (stable among equal scores). `features` defaults to
    /// [`features`] of `reference`.
    pub fn ranking(
        &self,
        space: &dyn ChainSpace,
        reference: usize,
        eligible: &[bool],
        features: Option<&[f32]>,
    ) -> Vec<usize> {
        let owned;
        let features = match features {
            Some(f) => f,
            None => {
                owned = self::features(space, reference);
                &owned
            }
        };
        let n = space.size();
        let scores: Vec<f32> = (0..n).map(|row| self.score(features, row)).collect();
        let mut rows: Vec<usize> = (0..n).filter(|&r| r != reference && eligible[r]).collect();
        sort_by_descending_f32(&mut rows, |&r| scores[r]);
        rows
    }

    /// `withoutEnergyGap()`: Engine B's theme, the energy_gap weight at 0.
    pub fn without_energy_gap(&self) -> ThemePool {
        let mut weights = self.weights;
        weights[ENERGY_GAP] = 0.0;
        ThemePool {
            weights,
            slots: self.slots,
            bonus: self.bonus,
        }
    }

    /// `zScores(n, features)`: every row's theme score as a z-score over the library.
    pub fn z_scores_of(&self, n: usize, features: &[f32]) -> Vec<f32> {
        let scores: Vec<f32> = (0..n).map(|row| self.score(features, row)).collect();
        z_scores(&scores, None)
    }
}

/// `ThemePool.features(snapshot, reference)`: row-major `n × FEATURES` features of every row
/// against `reference`.
pub fn features(space: &dyn ChainSpace, reference: usize) -> Vec<f32> {
    let n = space.size();
    let mut out = vec![0f32; n * FEATURES];
    let audio = z_scores(&space.centered_cosines(reference), None);
    let descriptor_cos = space.descriptor_cosines(reference);
    let has = space.has_descriptor();
    let descriptor = match (descriptor_cos, has) {
        (Some(cos), Some(has)) if has[reference] => Some(z_scores(&cos, Some(has))),
        _ => None,
    };
    let mut others: Vec<f32> = audio
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != reference)
        .map(|(_, &v)| v)
        .collect();
    sorted_descending_f32(&mut others);
    others.truncate(POOL_NEIGHBOURS);
    let same_artist_floor = if others.is_empty() {
        f32::NEG_INFINITY
    } else {
        others[others.len() / 2]
    };
    let ref_families = space.genre_families(reference);
    let ref_language = space.language(reference);
    let ref_era = space.era_year(reference);
    let ref_energy = space.energy(reference);
    for row in 0..n {
        let o = row * FEATURES;
        out[o] = audio[row];
        out[o + 1] = descriptor.as_ref().map_or(0.0, |d| d[row]);
        let a = ref_families;
        let b = space.genre_families(row);
        if !a.is_empty() && !b.is_empty() {
            let shared = a.iter().filter(|f| b.contains(f)).count();
            out[o + 2] = shared as f32 / (a.len() + b.len() - shared) as f32;
            out[o + 3] = if shared > 0 { 1.0 } else { 0.0 };
        }
        out[o + 4] = if space.language(row) == ref_language {
            1.0
        } else {
            0.0
        };
        out[o + 5] = match (ref_era, space.era_year(row)) {
            (Some(ya), Some(yb)) => {
                if (ya - yb).abs() <= ERA_YEARS {
                    1.0
                } else {
                    0.0
                }
            }
            _ => UNKNOWN_ERA,
        };
        out[o + 6] = if space.shares_artist(reference, row) && audio[row] >= same_artist_floor {
            1.0
        } else {
            0.0
        };
        let energy = space.energy(row);
        out[o + 7] = if ref_energy.is_nan() || energy.is_nan() {
            UNKNOWN_ENERGY_GAP
        } else {
            (ref_energy - energy).abs()
        };
    }
    out
}

/// `ThemePool.zScores(values, mask)`: z-scores (population deviation, in `Double`) over the rows
/// `mask` keeps (all when `None`); other rows 0, and all 0 for fewer than two rows or a deviation
/// at or under 1e-9.
pub fn z_scores(values: &[f32], mask: Option<&[bool]>) -> Vec<f32> {
    let kept = |i: usize| mask.is_none_or(|m| m[i]);
    let mut n = 0i32;
    let mut sum = 0.0f64;
    for (i, &v) in values.iter().enumerate() {
        if kept(i) {
            sum += v as f64;
            n += 1;
        }
    }
    if n < 2 {
        return vec![0.0; values.len()];
    }
    let mean = sum / n as f64;
    let mut sq = 0.0f64;
    for (i, &v) in values.iter().enumerate() {
        if kept(i) {
            let d = v as f64 - mean;
            sq += d * d;
        }
    }
    let sd = (sq / n as f64).sqrt();
    // `takeIf { it > 1e-9 }`: a NaN deviation fails it too.
    if !(sd > 1e-9) {
        return vec![0.0; values.len()];
    }
    values
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            if kept(i) {
                ((v as f64 - mean) / sd) as f32
            } else {
                0.0
            }
        })
        .collect()
}
