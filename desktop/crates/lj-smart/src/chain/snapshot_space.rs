// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The chain's snapshot: [`SmartSnapshot`] (SmartSnapshot.kt) with each row's `TrackMeta`
//! (`SmartTrack.meta`, `SnapshotTrack.meta`), which the Rust snapshot does not carry. This is
//! what `SmartChain.kt`, `JourneySequencer.kt`, `ThemePool.kt` and `Rerank.kt` read; it
//! implements [`ChainSpace`].

use std::hash::Hash;
use std::sync::OnceLock;

use lj_history::types::TrackId;

use crate::snapshot::build::{usable_audio, BuildOptions, SmartSnapshot, SmartTrack};
use crate::text::metadata::TrackMeta;
use crate::text::queue_classes::kind_mask;

use super::space::ChainSpace;

/// `SmartSnapshot` with its rows' `TrackMeta`, row for row.
#[derive(Debug, Clone)]
pub struct ChainSnapshot {
    snapshot: SmartSnapshot,
    meta: Vec<TrackMeta>,
    /// Each row's queue kinds ([`kind_mask`]), worked out the first time a press asks: they
    /// depend on the row's metadata alone, so every press over this snapshot shares them.
    kinds: OnceLock<Vec<u16>>,
    /// The rows' ids as history ids, made once per snapshot.
    row_ids: OnceLock<Vec<TrackId>>,
}

impl ChainSnapshot {
    /// `SmartSnapshot.build(tracks)` where `meta[i]` is `tracks[i].meta`: the rows `build` drops
    /// (no usable audio row) drop their metadata with them. `None` when no row is usable or the
    /// two lists differ in length.
    pub fn build<K: Eq + Hash + Send>(
        tracks: &[SmartTrack<'_>],
        meta: Vec<TrackMeta>,
        options: BuildOptions<'_, K>,
    ) -> Option<ChainSnapshot> {
        if meta.len() != tracks.len() {
            return None;
        }
        let snapshot = SmartSnapshot::build_with(tracks, options)?;
        let meta: Vec<TrackMeta> = tracks
            .iter()
            .zip(meta)
            .filter(|(t, _)| usable_audio(t.audio))
            .map(|(_, m)| m)
            .collect();
        Self::from_parts(snapshot, meta)
    }

    /// A built snapshot and one `TrackMeta` per row; `None` when the counts differ.
    pub fn from_parts(snapshot: SmartSnapshot, meta: Vec<TrackMeta>) -> Option<ChainSnapshot> {
        (meta.len() == snapshot.size()).then_some(ChainSnapshot {
            snapshot,
            meta,
            kinds: OnceLock::new(),
            row_ids: OnceLock::new(),
        })
    }

    /// Each row's queue kinds ([`kind_mask`]), in row order.
    pub fn kind_masks(&self) -> &[u16] {
        self.kinds.get_or_init(|| {
            crate::parallel::map_ranges(self.meta.len(), 2_048, |rows| {
                self.meta[rows].iter().map(kind_mask).collect::<Vec<u16>>()
            })
            .concat()
        })
    }

    /// Each row's id as a history id (`TrackId(id)`), in row order.
    pub fn row_ids(&self) -> &[TrackId] {
        self.row_ids.get_or_init(|| {
            self.snapshot
                .tracks()
                .iter()
                .map(|t| TrackId::new(&t.id))
                .collect()
        })
    }

    /// The numeric snapshot.
    pub fn snapshot(&self) -> &SmartSnapshot {
        &self.snapshot
    }

    /// `SnapshotTrack.meta` of every row.
    pub fn metas(&self) -> &[TrackMeta] {
        &self.meta
    }

    /// `tracks[row].meta`.
    pub fn meta(&self, row: usize) -> Option<&TrackMeta> {
        self.meta.get(row)
    }

    /// `tracks[row].id`.
    pub fn id(&self, row: usize) -> Option<&str> {
        self.snapshot.tracks().get(row).map(|t| t.id.as_str())
    }

    /// `rowOf(id)`.
    pub fn row_of(&self, id: &str) -> Option<usize> {
        self.snapshot.row_of(id)
    }

    /// This snapshot with another hub penalty (`SmartSnapshot.withHubPenalty`).
    pub fn with_hub_penalty(&self, penalty: Vec<f32>) -> Option<ChainSnapshot> {
        Some(ChainSnapshot {
            snapshot: self.snapshot.with_hub_penalty(penalty)?,
            meta: self.meta.clone(),
            kinds: self.kinds.clone(),
            row_ids: self.row_ids.clone(),
        })
    }
}

impl ChainSpace for ChainSnapshot {
    fn size(&self) -> usize {
        self.snapshot.size()
    }

    fn centered_cosine(&self, row_a: usize, row_b: usize) -> f32 {
        self.snapshot.centered_cosine(Some(row_a), Some(row_b))
    }

    fn descriptor_cosine(&self, row_a: usize, row_b: usize) -> Option<f32> {
        self.snapshot.descriptor_cosine(Some(row_a), Some(row_b))
    }

    fn text_cosine(&self, row_a: usize, row_b: usize) -> Option<f32> {
        self.snapshot.text_cosine(Some(row_a), Some(row_b))
    }

    fn centered_cosines(&self, reference: usize) -> Vec<f32> {
        self.snapshot.centered_cosines(Some(reference))
    }

    fn descriptor_cosines(&self, reference: usize) -> Option<Vec<f32>> {
        self.snapshot.descriptor_cosines(Some(reference))
    }

    fn has_descriptor(&self) -> Option<&[bool]> {
        self.snapshot.has_descriptor()
    }

    fn energy(&self, row: usize) -> f32 {
        self.snapshot
            .tracks()
            .get(row)
            .map_or(f32::NAN, |t| t.energy)
    }

    fn shares_artist(&self, row_a: usize, row_b: usize) -> bool {
        match (self.meta.get(row_a), self.meta.get(row_b)) {
            (Some(a), Some(b)) => a.shares_artist_with(b),
            _ => false,
        }
    }

    fn genre_families(&self, row: usize) -> &[String] {
        self.meta.get(row).map_or(&[], TrackMeta::genre_families)
    }

    fn language(&self, row: usize) -> Option<&str> {
        self.meta.get(row).map(TrackMeta::language)
    }

    fn era_year(&self, row: usize) -> Option<i32> {
        self.meta.get(row).and_then(TrackMeta::era_year)
    }
}
