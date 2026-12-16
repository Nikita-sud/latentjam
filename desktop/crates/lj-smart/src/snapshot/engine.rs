// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The pure part of `DefaultSimilarityEngine.snapshotFor` (DefaultSimilarityEngine.kt:2259-2370):
//! which rows a press's snapshot holds and in what order, their energy, and the kept hub penalty
//! of `SmartEngineConfig.backgroundHub`. The snapshot cache, the walk cache and the background hub
//! job are the engine's state and stay with the integration.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::Arc;

use super::build::{BuildOptions, DescriptorKeyOf, DescriptorOf, SmartSnapshot, SmartTrack};
use super::energy::apply_library_energy;
use super::kernel::BatchDotProducts;

/// `snapshotFor`'s rows: the known tracks that have an audio row, in the engine's order (the
/// `TrackTable` insertion order), then each distinct history id — in history order — that is
/// neither a known track nor out of sight (`notShownIds`) and has an audio row, read through
/// `history_row` (energy NaN and no descriptor, as the Kotlin's empty `TrackMeta`).
///
/// `known` holds every known track in engine order, `None` for one without an audio row.
pub fn snapshot_rows<'a>(
    known: impl IntoIterator<Item = Option<SmartTrack<'a>>>,
    history: &[&str],
    not_shown: &HashSet<&str>,
    mut history_row: impl FnMut(&str) -> Option<SmartTrack<'a>>,
) -> Vec<SmartTrack<'a>> {
    let mut rows: Vec<SmartTrack<'a>> = known.into_iter().flatten().collect();
    // `rows.mapTo(HashSet()) { it.id }`: the ids of the rows, not of every known track.
    let row_ids: HashSet<&str> = rows.iter().map(|r| r.id).collect();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut extra = Vec::new();
    for &id in history {
        if !seen.insert(id) {
            continue;
        }
        if row_ids.contains(id) || not_shown.contains(id) {
            continue;
        }
        if let Some(mut row) = history_row(id) {
            row.energy = f32::NAN;
            row.descriptor = None;
            extra.push(row);
        }
    }
    rows.extend(extra);
    rows
}

/// `HubKey`: the rows a hub penalty was computed for — the audio rows' revision and the ids in
/// row order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HubKey {
    /// `audioRevision`.
    pub audio_revision: i64,
    /// `rows`.
    pub rows: usize,
    /// `digest`: FNV-1a 64 over the ids' UTF-16 units, `0x1F` after each id.
    pub digest: i64,
}

/// `hubKeyOf(ids)`.
pub fn hub_key_of(audio_revision: i64, ids: &[String]) -> HubKey {
    let mut digest: i64 = -0x340d_631b_7bdd_dcdb;
    for id in ids {
        for unit in id.encode_utf16() {
            digest = (digest ^ i64::from(unit)).wrapping_mul(0x100_0000_01b3);
        }
        digest = (digest ^ 0x1F).wrapping_mul(0x100_0000_01b3);
    }
    HubKey {
        audio_revision,
        rows: ids.len(),
        digest,
    }
}

/// `HubCache`: a hub penalty kept for exactly the rows `key` names.
#[derive(Debug, Clone, PartialEq)]
pub struct HubCache {
    /// `key`.
    pub key: HubKey,
    /// `ids`, in row order.
    pub ids: Vec<String>,
    /// `penalty`, one per row.
    pub penalty: Vec<f32>,
}

/// What [`build_press_snapshot`] reads besides the rows.
pub struct PressInputs<'f, K = ()> {
    /// `semanticCache`'s energy scores (head outputs computed this process), by id.
    pub semantics: &'f HashMap<String, f32>,
    /// `energies`: the stored energy scores, for rows `semantics` does not cover.
    pub stored_energies: &'f HashMap<String, f32>,
    /// The kernel (the Kotlin's `batchDotProducts`).
    pub kernel: Arc<dyn BatchDotProducts>,
    /// `descriptorKeyOf`.
    pub descriptor_key_of: Option<DescriptorKeyOf<'f, K>>,
    /// `descriptorOf`: must give `None` for the history-only rows (no known track); default: the
    /// row's [`SmartTrack::descriptor`].
    pub descriptor_of: Option<DescriptorOf<'f>>,
    /// `SmartEngineConfig.backgroundHub`: whether a kept hub penalty is used and kept.
    pub background_hub: bool,
    /// `audioRevision`: names the audio rows a kept hub was computed for.
    pub audio_revision: i64,
    /// `hubCache`: the kept hub penalty.
    pub hub_cache: Option<&'f HubCache>,
    /// The buffer the rows' trusted-text vectors are slices of, when they are
    /// ([`BuildOptions::text_rows`]).
    pub text_rows: Option<Arc<Vec<f32>>>,
}

/// A press's snapshot and, under `backgroundHub`, the hub penalty to keep from now on.
#[derive(Debug, Clone)]
pub struct PressSnapshot {
    /// The snapshot.
    pub snapshot: SmartSnapshot,
    /// `hubCache` after the build: `Some` when this build computed the exact hub for rows the kept
    /// one was not for (the engine replaces its cache with it).
    pub new_hub_cache: Option<HubCache>,
    /// The key of the rows the hub was asked for (`built.key`), under `backgroundHub`.
    pub hub_key: Option<HubKey>,
}

/// `withEnergy(rows)` then `SmartSnapshot.build(...)` with `hubPenaltyFor` (DefaultSimilarityEngine.kt
/// 2315-2342): `None` when no row has a usable audio row.
pub fn build_press_snapshot<K: Eq + Hash + Send>(
    mut rows: Vec<SmartTrack<'_>>,
    inputs: PressInputs<'_, K>,
) -> Option<PressSnapshot> {
    apply_library_energy(&mut rows, inputs.semantics, inputs.stored_energies);
    let mut asked: Option<HubKey> = None;
    let audio_revision = inputs.audio_revision;
    let cache = inputs.hub_cache;
    let mut hub_penalty_for = |ids: &[String]| -> Option<Vec<f32>> {
        let key = hub_key_of(audio_revision, ids);
        asked = Some(key);
        cache.filter(|c| c.key == key).map(|c| c.penalty.clone())
    };
    let snapshot = SmartSnapshot::build_with(
        &rows,
        BuildOptions {
            kernel: inputs.kernel,
            descriptor_key_of: inputs.descriptor_key_of,
            descriptor_of: inputs.descriptor_of,
            hub_penalty_of: if inputs.background_hub {
                Some(&mut hub_penalty_for)
            } else {
                None
            },
            text_rows: inputs.text_rows,
        },
    )?;
    // A hub computed inline (no kept one fitted these rows) is kept for the next build over them.
    let new_hub_cache = asked
        .filter(|key| cache.is_none_or(|c| c.key != *key))
        .map(|key| HubCache {
            key,
            ids: snapshot.tracks().iter().map(|t| t.id.clone()).collect(),
            penalty: snapshot.hub_penalty().to_vec(),
        });
    Some(PressSnapshot {
        snapshot,
        new_hub_cache,
        hub_key: asked,
    })
}
