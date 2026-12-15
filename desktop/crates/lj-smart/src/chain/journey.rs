// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `JourneySequencer.kt`: orders the chain's selected rows into smoother local journeys. It
//! cannot add a track, repeat one or shorten the queue.
//!
//! The rows go in windows of [`WINDOW_SIZE`]; each window keeps its first pick and its
//! destination (a continued walk's first window starts from the track already playing, so its
//! first pick may move). Inside a window, 2-opt reversals lower the sum of squared distances,
//! distance = `1 - similarity`, similarity = audio blended with the descriptor cosine at
//! [`SEMANTIC_WEIGHT`]. Same-artist neighbours cost more, and neighbours of one marked playlist
//! less, in spreads of the window's costs.

use lj_playback::kt::coerce_in_f32;

use super::space::{ChainSpace, CompanionWeights};

/// `WINDOW_SIZE`.
pub const WINDOW_SIZE: usize = 12;
/// `SEMANTIC_WEIGHT`: the descriptor's share of a neighbour's similarity.
pub const SEMANTIC_WEIGHT: f32 = 0.35;
/// `MIN_GAIN`: a reversal must lower the cost by more than this.
pub const MIN_GAIN: f32 = 1e-6;

/// `object JourneySequencer`.
pub struct JourneySequencer;

impl JourneySequencer {
    /// `JourneySequencer.order(snapshot, rows, from, sameArtistCost, companions, togetherCost)`.
    ///
    /// * `from`: the row playing right before `rows` when they continue a walk (never one of
    ///   `rows`); `None` keeps every window's first pick.
    /// * `same_artist_cost`: what two neighbours by one artist add, in standard deviations of the
    ///   window's step costs (`ChainTuning.artistRunPenalty`); 0 leaves the order alone.
    /// * `companions` / `together_cost`: the marked playlists; neighbours sharing one pay
    ///   `same_artist_cost` only times `1 - specificity` and save `together_cost` times it.
    pub fn order(
        space: &dyn ChainSpace,
        rows: &[usize],
        from: Option<usize>,
        same_artist_cost: f32,
        companions: Option<&dyn CompanionWeights>,
        together_cost: f32,
    ) -> Vec<usize> {
        let mut out = Vec::with_capacity(rows.len());
        for (index, window) in rows.chunks(WINDOW_SIZE).enumerate() {
            match from {
                Some(from) if index == 0 => {
                    let mut with_from = Vec::with_capacity(window.len() + 1);
                    with_from.push(from);
                    with_from.extend_from_slice(window);
                    let ordered = order_window(
                        space,
                        &with_from,
                        same_artist_cost,
                        companions,
                        together_cost,
                    );
                    out.extend_from_slice(&ordered[1..]);
                }
                _ => out.extend(order_window(
                    space,
                    window,
                    same_artist_cost,
                    companions,
                    together_cost,
                )),
            }
        }
        out
    }

    /// `order(snapshot, rows)` with every default: no `from`, no artist or playlist terms.
    pub fn order_plain(space: &dyn ChainSpace, rows: &[usize]) -> Vec<usize> {
        Self::order(space, rows, None, 0.0, None, 0.0)
    }
}

/// `orderWindow`.
fn order_window(
    space: &dyn ChainSpace,
    rows: &[usize],
    same_artist_cost: f32,
    companions: Option<&dyn CompanionWeights>,
    together_cost: f32,
) -> Vec<usize> {
    if rows.len() < 4 {
        return rows.to_vec();
    }
    let n = rows.len();
    let mut costs = vec![vec![0f32; n]; n];
    for a in 0..n {
        for b in 0..a {
            let audio = coerce_in_f32(space.centered_cosine(rows[a], rows[b]), -1.0, 1.0);
            let similarity = match space.descriptor_cosine(rows[a], rows[b]) {
                None => audio,
                Some(semantic) => {
                    audio * (1.0 - SEMANTIC_WEIGHT)
                        + coerce_in_f32(semantic, -1.0, 1.0) * SEMANTIC_WEIGHT
                }
            };
            let distance = 1.0 - similarity;
            costs[a][b] = distance * distance;
            costs[b][a] = costs[a][b];
        }
    }
    if same_artist_cost > 0.0 || (companions.is_some() && together_cost > 0.0) {
        adjust(
            space,
            rows,
            &mut costs,
            same_artist_cost,
            companions,
            together_cost,
        );
    }
    let mut route: Vec<usize> = (0..n).collect();
    for _ in 0..n * 2 {
        let mut gain = MIN_GAIN;
        let mut found: Option<(usize, usize)> = None;
        for i in 1..n - 2 {
            for j in i + 1..n - 1 {
                let before = costs[route[i - 1]][route[i]] + costs[route[j]][route[j + 1]];
                let after = costs[route[i - 1]][route[j]] + costs[route[i]][route[j + 1]];
                if before - after > gain {
                    gain = before - after;
                    found = Some((i, j));
                }
            }
        }
        let Some((mut left, mut right)) = found else {
            return route.iter().map(|&r| rows[r]).collect();
        };
        while left < right {
            route.swap(left, right);
            left += 1;
            right -= 1;
        }
    }
    route.iter().map(|&r| rows[r]).collect()
}

/// `adjust`: same-artist neighbours cost more and neighbours from one marked playlist less, in
/// spreads (population standard deviation, in `Double`) of the window's costs.
fn adjust(
    space: &dyn ChainSpace,
    rows: &[usize],
    costs: &mut [Vec<f32>],
    weight: f32,
    companions: Option<&dyn CompanionWeights>,
    together_cost: f32,
) {
    let n = rows.len();
    let mut sum = 0.0f64;
    let mut squares = 0.0f64;
    let mut count = 0i32;
    for a in 0..n {
        for b in 0..a {
            sum += costs[a][b] as f64;
            squares += costs[a][b] as f64 * costs[a][b] as f64;
            count += 1;
        }
    }
    let mean = sum / count as f64;
    // `coerceAtLeast(0.0)` keeps a NaN, as `f64::max` would not.
    let variance = squares / count as f64 - mean * mean;
    let variance = if variance < 0.0 { 0.0 } else { variance };
    let spread = variance.sqrt() as f32;
    if spread <= 0.0 {
        return;
    }
    for a in 0..n {
        for b in 0..a {
            let together = match companions {
                Some(c) if c.shares_group(rows[a], rows[b]) => c.weight(rows[a], rows[b]),
                _ => 0.0,
            };
            if weight > 0.0 && space.shares_artist(rows[a], rows[b]) {
                costs[a][b] += if together == 0.0 {
                    weight * spread
                } else {
                    weight * spread * (1.0 - together)
                };
            }
            if together_cost > 0.0 {
                costs[a][b] -= together_cost * together * spread;
            }
            costs[b][a] = costs[a][b];
        }
    }
}
