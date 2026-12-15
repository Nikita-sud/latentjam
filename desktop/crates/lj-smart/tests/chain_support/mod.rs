// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Fixtures shared by the chain tests: unit vectors on named axes and snapshots of them, as the
//! Kotlin chain tests build them.

#![allow(dead_code)]

use lj_smart::chain::smart_chain::EngineTuning;
use lj_smart::chain::snapshot_space::ChainSnapshot;
use lj_smart::chain::{ChainResult, ChainTuning, SmartChain};
use lj_smart::snapshot::{BuildOptions, SmartTrack, AUDIO_DIM};
use lj_smart::text::metadata::TrackMeta;

/// `unit(axis to value, ...)`: a 960-wide vector with those parts, normalised as the tests do
/// (the squares summed as `Double`, the norm back in `Float`).
pub fn unit(parts: &[(usize, f32)]) -> Vec<f32> {
    let mut v = vec![0f32; AUDIO_DIM];
    for &(axis, value) in parts {
        v[axis] += value;
    }
    let norm = v.iter().map(|&x| f64::from(x * x)).sum::<f64>().sqrt() as f32;
    for x in &mut v {
        *x /= norm;
    }
    v
}

/// A snapshot of `(audio, artist)` rows: row `i` is track `"i"`, `TrackMeta("Title i", artist)`.
pub fn snapshot_of(tracks: &[(Vec<f32>, String)]) -> ChainSnapshot {
    let ids: Vec<String> = (0..tracks.len()).map(|i| i.to_string()).collect();
    let rows: Vec<SmartTrack<'_>> = tracks
        .iter()
        .zip(&ids)
        .map(|((audio, _), id)| SmartTrack::new(id, audio))
        .collect();
    let meta = tracks
        .iter()
        .enumerate()
        .map(|(i, (_, artist))| {
            TrackMeta::basic(Some(&format!("Title {i}")), Some(artist), None, None, None)
        })
        .collect();
    ChainSnapshot::build::<()>(&rows, meta, BuildOptions::default()).expect("usable rows")
}

/// `ChainTuning(continueAfterExhaustion = true, neighbourhoodBonus = 0f)`.
pub fn soft() -> EngineTuning {
    ChainTuning {
        continue_after_exhaustion: true,
        neighbourhood_bonus: 0.0,
        ..ChainTuning::default()
    }
}

/// `SmartChain(snapshot, null, companionGroups = groups, tuning = tuning).build(seed, length, …)`.
pub fn build(
    snapshot: &ChainSnapshot,
    groups: &[Vec<String>],
    tuning: EngineTuning,
    seed: &str,
    length: i32,
) -> ChainResult {
    SmartChain::new(snapshot, None, 0.0, groups, tuning).build(seed, length, &[], None, None)
}

/// Ids `"from"..="to"` as one group.
pub fn group(rows: std::ops::RangeInclusive<usize>) -> Vec<String> {
    rows.map(|i| i.to_string()).collect()
}

/// The artist of `row`.
pub fn artist(snapshot: &ChainSnapshot, row: usize) -> Option<&str> {
    snapshot
        .meta(row)
        .and_then(|m| m.fields().artist.as_deref())
}
