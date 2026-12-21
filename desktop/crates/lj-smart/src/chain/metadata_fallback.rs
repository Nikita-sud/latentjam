// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `MetadataFallbackQueue.kt` (core/smart, `smart.chain`): the honest first-run queue from the
//! trusted metadata vectors alone, for the interval before audio embeddings exist.

use std::collections::{HashSet, VecDeque};

use super::chain_config as cfg;
use super::companion::CompanionMembership;
use super::tuning::duration_sanity_multiplier;
use crate::kt::{coerce_in_f32, ln_f32};
use crate::personal::recency::RecencyRerank;
use crate::text::metadata::{adjust_multiplier, TrackMeta, TrackMetaFields};
use crate::types::{SmartHistoryEvent, TrackDescriptor};

/// The text index as the fallback reads it (`VectorIndex.storedRow`): a track's stored metadata
/// vector, `None` when it has none.
pub trait TextRows {
    /// `storedRow(id)`.
    fn text_row(&self, id: &str) -> Option<Vec<f32>>;
}

struct Candidate<'a> {
    track: &'a TrackDescriptor,
    vector: Vec<f32>,
    companion_row: usize,
}

/// `TrackDescriptor.toMeta()` of the fallback: no artist set, languages or placeholder key.
fn to_meta(track: &TrackDescriptor) -> TrackMeta {
    TrackMeta::new(TrackMetaFields {
        title: track.title.clone(),
        artist: track.artist.clone(),
        album: track.ranking_album().map(str::to_string),
        genre: track.genre.clone(),
        year: track.year,
        duration_ms: track.duration_ms,
        primary_artist: track.artists.first().cloned(),
        original_year: track.original_year,
        ..TrackMetaFields::default()
    })
}

/// `cosine(left, right)`: the plain dot product, 0 when the sizes differ.
fn cosine(left: &[f32], right: &[f32]) -> f32 {
    if left.len() != right.len() {
        return 0.0;
    }
    let mut dot = 0f32;
    for index in 0..left.len() {
        dot += left[index] * right[index];
    }
    dot
}

/// `MetadataFallbackQueue.build(seed, library, length, textIndex, historyEvents, companionGroups)`:
/// up to `length` ids; empty without a text index, a seed vector or any candidate vector.
pub fn build<T: std::borrow::Borrow<TrackDescriptor>>(
    seed: &TrackDescriptor,
    library: &[T],
    length: i32,
    text_index: Option<&dyn TextRows>,
    history_events: &[SmartHistoryEvent],
    companion_groups: &[Vec<String>],
) -> Vec<String> {
    let Some(text_index) = text_index else {
        return Vec::new();
    };
    if length <= 0 {
        return Vec::new();
    }
    let length = length as usize;
    let Some(seed_vector) = text_index.text_row(&seed.id) else {
        return Vec::new();
    };
    // `library.distinctBy { it.id }.filterNot { it.id == seed.id }`.
    let mut seen_ids: HashSet<&str> = HashSet::new();
    let candidate_tracks: Vec<&TrackDescriptor> = library
        .iter()
        .map(std::borrow::Borrow::borrow)
        .filter(|t| seen_ids.insert(t.id.as_str()))
        .filter(|t| t.id != seed.id)
        .collect();
    let mut row_ids: Vec<&str> = Vec::with_capacity(candidate_tracks.len() + 1);
    row_ids.push(&seed.id);
    row_ids.extend(candidate_tracks.iter().map(|t| t.id.as_str()));
    let companions = CompanionMembership::build(&row_ids, companion_groups);
    let seed_row = 0usize;
    let candidates: Vec<Candidate<'_>> = candidate_tracks
        .iter()
        .enumerate()
        .filter_map(|(candidate_index, track)| {
            text_index.text_row(&track.id).map(|vector| Candidate {
                track,
                vector,
                companion_row: candidate_index + 1,
            })
        })
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    let metas: Vec<TrackMeta> = candidates.iter().map(|c| to_meta(c.track)).collect();

    let mut result: Vec<String> = Vec::with_capacity(length.min(candidates.len()));
    let mut used: HashSet<&str> = HashSet::new();
    let seed_meta = to_meta(seed);
    let recency = RecencyRerank::new(history_events);
    let mut anchor_meta: &TrackMeta = &seed_meta;
    let mut anchor_vector: &[f32] = &seed_vector;
    let mut anchor_companion_row = seed_row;
    let seed_companion_groups = companions.quota_groups_of(seed_row);
    let mut quota_position_by_group: Vec<i32> = vec![-1; companions.group_count()];
    for (position, &group) in seed_companion_groups.iter().enumerate() {
        quota_position_by_group[group] = position as i32;
    }
    let mut next_quota_group_position = 0usize;
    let mut recent_artists: VecDeque<String> = VecDeque::new();
    recent_artists.push_back(seed_meta.artist_key().to_string());
    let mut seen_titles: HashSet<(String, String)> = HashSet::new();
    if let Some(t) = seed_meta.title_artist_key() {
        seen_titles.insert(t.clone());
    }

    while result.len() < length {
        let mut best: Option<usize> = None;
        let mut best_score = f32::NEG_INFINITY;
        let mut best_companions: Vec<Option<usize>> = vec![None; seed_companion_groups.len()];
        let mut best_companion_scores = vec![f32::NEG_INFINITY; seed_companion_groups.len()];
        for (c, candidate) in candidates.iter().enumerate() {
            if used.contains(candidate.track.id.as_str()) {
                continue;
            }
            let meta = &metas[c];
            if !meta.artist_key().is_empty()
                && recent_artists.iter().any(|a| a == meta.artist_key())
            {
                continue;
            }
            if meta
                .title_artist_key()
                .is_some_and(|k| seen_titles.contains(k))
            {
                continue;
            }
            let multiplier = coerce_in_f32(
                adjust_multiplier(anchor_meta, meta)
                    * duration_sanity_multiplier(meta.fields().duration_ms)
                    * recency.multiplier(&candidate.track.track_id()),
                cfg::MULTIPLIER_MIN,
                cfg::MULTIPLIER_MAX,
            );
            let companion =
                if companions.shares_group(anchor_companion_row, candidate.companion_row) {
                    cfg::COMPANION_BONUS
                        * companions.weight(anchor_companion_row, candidate.companion_row)
                } else {
                    0.0
                };
            let score = cfg::COSINE_BLEND_WEIGHT * cosine(anchor_vector, &candidate.vector)
                + cfg::CHAIN_SEED_GRAVITY * cosine(&seed_vector, &candidate.vector)
                + ln_f32(multiplier)
                + companion;
            if score > best_score {
                best = Some(c);
                best_score = score;
            }
            for &group in companions.groups_of(candidate.companion_row) {
                let position = quota_position_by_group[group];
                if position >= 0 && score > best_companion_scores[position as usize] {
                    best_companion_scores[position as usize] = score;
                    best_companions[position as usize] = Some(c);
                }
            }
        }
        let Some(mut picked) = best else {
            break;
        };
        let quota_hop = !seed_companion_groups.is_empty()
            && (result.len() as i32 + 1) % cfg::COMPANION_QUOTA_STRIDE == 0;
        if quota_hop {
            for offset in 0..seed_companion_groups.len() {
                let position = (next_quota_group_position + offset) % seed_companion_groups.len();
                if let Some(companion) = best_companions[position] {
                    picked = companion;
                    next_quota_group_position = (position + 1) % seed_companion_groups.len();
                    break;
                }
            }
        }
        let candidate = &candidates[picked];
        let meta = &metas[picked];
        result.push(candidate.track.id.clone());
        used.insert(candidate.track.id.as_str());
        if let Some(t) = meta.title_artist_key() {
            seen_titles.insert(t.clone());
        }
        recent_artists.push_back(meta.artist_key().to_string());
        while recent_artists.len() > cfg::CHAIN_ARTIST_SPACING as usize {
            recent_artists.pop_front();
        }
        anchor_meta = meta;
        anchor_vector = &candidate.vector;
        anchor_companion_row = candidate.companion_row;
    }
    result
}
