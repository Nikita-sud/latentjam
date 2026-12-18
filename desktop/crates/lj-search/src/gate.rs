// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The confidence gate of the semantic ("sounds like") tier (`SemanticGate`,
//! SearchScreen.kt:1003-1035).
//!
//! The section shows only when `cos_top1 >= MIN_TOP1` and `cos_top1 − mean(cos[BG_LO..BG_HI]) >=
//! MIN_MARGIN`. The margin against the deep background band, not the near neighbours, is what
//! kills diffuse "blob" false positives. With fewer than [`BG_HI`] scored candidates the band
//! cannot be measured, so the section declines. `ranked` is sorted by score, best first, as the
//! engine returns it; when the gate fires, the top [`TOP_K`] eligible rows from above the band are
//! shown. A year restriction filters before that cap, and its own best match must clear the gate
//! against the original background.

/// A track and its cosine with the query (`ScoredTrack`).
#[derive(Clone, Debug, PartialEq)]
pub struct ScoredTrack {
    /// The track's id.
    pub id: String,
    /// Cosine with the query.
    pub score: f32,
}

/// Lowest cosine the best row may have.
pub const MIN_TOP1: f32 = 0.45;
/// Least margin of the best row over the background band's mean.
pub const MIN_MARGIN: f32 = 0.22;
/// First rank of the background band.
pub const BG_LO: usize = 50;
/// End (exclusive) of the background band.
pub const BG_HI: usize = 150;
/// Rows shown when the gate fires.
pub const TOP_K: usize = 10;

/// `SemanticGate.gate(ranked, eligible)`.
pub fn gate(
    ranked: &[ScoredTrack],
    mut eligible: impl FnMut(&ScoredTrack) -> bool,
) -> Vec<&ScoredTrack> {
    if ranked.len() < BG_HI {
        return Vec::new();
    }
    let candidates: Vec<&ScoredTrack> = ranked
        .iter()
        .take(BG_LO)
        .filter(|c| eligible(c))
        .take(TOP_K)
        .collect();
    let Some(top1) = candidates.first().map(|c| c.score) else {
        return Vec::new();
    };
    let mut bg_sum = 0.0f64;
    for row in &ranked[BG_LO..BG_HI] {
        bg_sum += f64::from(row.score);
    }
    let bg_mean = (bg_sum / (BG_HI - BG_LO) as f64) as f32;
    if top1 < MIN_TOP1 || top1 - bg_mean < MIN_MARGIN {
        return Vec::new();
    }
    candidates
}
