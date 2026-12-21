// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The chain's snapshot: [`SmartSnapshot`] (SmartSnapshot.kt) with each row's `TrackMeta`
//! (`SmartTrack.meta`, `SnapshotTrack.meta`), which the Rust snapshot does not carry. This is
//! what `SmartChain.kt`, `JourneySequencer.kt`, `ThemePool.kt` and `Rerank.kt` read; it
//! implements [`ChainSpace`].

use std::hash::Hash;
use std::sync::OnceLock;

use lj_history::types::TrackId;

use crate::snapshot::build::{BuildOptions, SmartSnapshot, SmartTrack};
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
    /// The rows' title identities and artists as small numbers, made once per snapshot.
    keys: OnceLock<ChainKeys>,
}

/// Each row's `titleArtistKey` and `artists` as numbers: two rows share a number exactly when
/// their strings are equal, so the chain's repeat and cap bookkeeping can index vectors instead
/// of hashing strings on every press.
#[derive(Debug, Clone, Default)]
pub struct ChainKeys {
    title: Vec<u32>,
    titles: usize,
    artist_start: Vec<u32>,
    artist_ids: Vec<u32>,
    artists: usize,
}

impl ChainKeys {
    /// No title identity.
    pub const NONE: u32 = u32::MAX;

    fn build(meta: &[TrackMeta]) -> ChainKeys {
        use std::collections::HashMap;
        let mut titles: HashMap<&(String, String), u32> = HashMap::new();
        let mut artists: HashMap<&str, u32> = HashMap::new();
        let mut keys = ChainKeys {
            title: Vec::with_capacity(meta.len()),
            artist_start: Vec::with_capacity(meta.len() + 1),
            ..ChainKeys::default()
        };
        keys.artist_start.push(0);
        for m in meta {
            let title = match m.title_artist_key() {
                None => Self::NONE,
                Some(k) => {
                    let next = titles.len() as u32;
                    *titles.entry(k).or_insert(next)
                }
            };
            keys.title.push(title);
            for a in m.artists() {
                let next = artists.len() as u32;
                keys.artist_ids
                    .push(*artists.entry(a.as_str()).or_insert(next));
            }
            keys.artist_start.push(keys.artist_ids.len() as u32);
        }
        keys.titles = titles.len();
        keys.artists = artists.len();
        keys
    }

    /// The row's title identity, [`ChainKeys::NONE`] without one.
    pub fn title(&self, row: usize) -> u32 {
        self.title[row]
    }

    /// How many distinct title identities there are.
    pub fn title_count(&self) -> usize {
        self.titles
    }

    /// The row's artists in `TrackMeta::artists` order.
    pub fn artists(&self, row: usize) -> &[u32] {
        &self.artist_ids[self.artist_start[row] as usize..self.artist_start[row + 1] as usize]
    }

    /// How many distinct artists there are.
    pub fn artist_count(&self) -> usize {
        self.artists
    }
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
            .filter(|(t, _)| t.audio.usable())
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
            keys: OnceLock::new(),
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

    /// The rows' title identities and artists as numbers ([`ChainKeys`]).
    pub fn keys(&self) -> &ChainKeys {
        self.keys.get_or_init(|| ChainKeys::build(&self.meta))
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
            keys: self.keys.clone(),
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

#[cfg(test)]
mod chain_key_tests {
    use super::{ChainKeys, TrackMeta};
    use crate::text::metadata::TrackMetaFields;

    #[test]
    fn rows_share_a_number_exactly_when_their_strings_are_equal() {
        let row = |title: &str, artists: &[&str]| {
            TrackMeta::new(TrackMetaFields {
                title: Some(title.to_string()),
                artist: Some(artists.join(" & ")),
                artist_set: Some(artists.iter().map(|a| a.to_string()).collect()),
                ..TrackMetaFields::default()
            })
        };
        // Pairs that join to the same text, case twins, shared and repeated artists, no tags.
        let meta = [
            row("bc", &["a"]),
            row("c", &["ab"]),
            row("BC", &["A"]),
            row("bc", &["a", "ab"]),
            row("bc", &["ab", "a"]),
            row("other", &["a", "a"]),
            TrackMeta::new(TrackMetaFields::default()),
            TrackMeta::new(TrackMetaFields::default()),
        ];
        let keys = ChainKeys::build(&meta);
        let mut titles = std::collections::HashSet::new();
        let mut artists = std::collections::HashSet::new();
        for (i, a) in meta.iter().enumerate() {
            titles.extend(a.title_artist_key());
            artists.extend(a.artists());
            assert_eq!(
                keys.title(i) == ChainKeys::NONE,
                a.title_artist_key().is_none()
            );
            assert_eq!(keys.artists(i).len(), a.artists().len());
            for (j, b) in meta.iter().enumerate() {
                assert_eq!(
                    keys.title(i) == keys.title(j),
                    a.title_artist_key() == b.title_artist_key(),
                    "rows {i} and {j}"
                );
                for (x, name) in keys.artists(i).iter().zip(a.artists()) {
                    for (y, other) in keys.artists(j).iter().zip(b.artists()) {
                        assert_eq!(x == y, name == other, "{name} and {other}");
                    }
                }
            }
        }
        assert_eq!(keys.title_count(), titles.len());
        assert_eq!(keys.artist_count(), artists.len());
        assert!(titles.len() > 1 && artists.len() > 1);
    }
}
