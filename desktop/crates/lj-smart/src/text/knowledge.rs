// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The parts of `ArtistKnowledge.kt` and `ArtistKnowledgePack.kt` (core/smart, `smart.text`) that
//! SMART needs beyond what `lj-analysis` ported for the trusted text: the adapter fallback of
//! `descriptor`, `adapterDescriptor`, `entity`, `knownArtists`, `entityFacts`, and the pack's
//! `namedEntity` and `factsOfEntity`.
//!
//! `lj_analysis::text::KnowledgePack` keeps a record's confidence and fingerprint private, so
//! [`PackRecords`] reads them from the same bytes with the same layout arithmetic. Should move
//! into `lj-analysis`'s `KnowledgePack` later (`named_entity`, `facts_of_entity`).

use lj_analysis::bytes::SharedBytes;
use lj_analysis::text::knowledge::fingerprint;
use lj_analysis::text::{ArtistFacts, ArtistKnowledge, EntityIndex, KnowledgePack};

use super::adapter::ArtistAdapter;
use super::artist_sets::KnownArtists;
use crate::kt::strings::is_blank;

/// Marks an artist key that names a pack entity, so it never equals a name hash (`ENTITY_KEY`).
pub const ENTITY_KEY: i64 = 0x4000_0000_0000_0000;

const HEADER_SIZE: usize = 21;
const RECORD_TAIL: usize = 6;
const RECORD_TAIL_COMPACT: usize = 4;
const MIN_CONFIDENCE: u32 = 128;

/// Where a pack's records are and how to read a record's confidence and name fingerprint
/// (`record`, `confidence`, `fingerprintOf`, `rank`, `present` of ArtistKnowledgePack.kt), for
/// bytes `KnowledgePack::parse` accepted.
#[derive(Debug, Clone)]
pub struct PackRecords {
    bytes: SharedBytes,
    subspaces: usize,
    entity_count: usize,
    records_offset: usize,
    presence_offset: usize,
    ranks: Option<Vec<i32>>,
}

fn u16_at(b: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(*b.get(at)?) | (usize::from(*b.get(at + 1)?) << 8))
}

fn u32_at(b: &[u8], at: usize) -> Option<usize> {
    Some(u16_at(b, at)? | (u16_at(b, at + 2)? << 16))
}

impl PackRecords {
    /// For pack bytes that `KnowledgePack::parse` accepts; `None` otherwise.
    pub fn parse(bytes: impl Into<SharedBytes>) -> Option<PackRecords> {
        let bytes = bytes.into();
        KnowledgePack::parse(bytes.clone())?;
        let version = u32_at(&bytes, 8)?;
        let dimension = u16_at(&bytes, 12)?;
        let subspaces = usize::from(*bytes.get(14)?);
        let centroids = u16_at(&bytes, 15)?;
        let entity_count = u32_at(&bytes, 17)?;
        let book_values = subspaces * centroids * (dimension / subspaces);
        let after_books = HEADER_SIZE + book_values * 2;
        if version == 2 {
            return Some(PackRecords {
                bytes,
                subspaces,
                entity_count,
                records_offset: after_books,
                presence_offset: 0,
                ranks: None,
            });
        }
        let words = entity_count.div_ceil(64);
        let blocks = entity_count.div_ceil(512) + 1;
        let ranks_offset = after_books + words * 8;
        let mut ranks = Vec::with_capacity(blocks);
        for i in 0..blocks {
            ranks.push(u32_at(&bytes, ranks_offset + i * 4)? as i32);
        }
        Some(PackRecords {
            bytes,
            subspaces,
            entity_count,
            records_offset: ranks_offset + blocks * 4,
            presence_offset: after_books,
            ranks: Some(ranks),
        })
    }

    fn record_size(&self) -> usize {
        self.subspaces
            + if self.ranks.is_some() {
                RECORD_TAIL_COMPACT
            } else {
                RECORD_TAIL
            }
    }

    fn word(&self, index: usize) -> u64 {
        let at = self.presence_offset + index * 8;
        self.bytes
            .get(at..at + 8)
            .and_then(|b| b.try_into().ok())
            .map_or(0, u64::from_le_bytes)
    }

    fn rank(&self, entity: usize, ranks: &[i32]) -> usize {
        let mut count = ranks.get(entity >> 9).copied().unwrap_or(0) as usize;
        for index in (entity >> 9) * 8..(entity >> 6) {
            count += self.word(index).count_ones() as usize;
        }
        let below = entity & 63;
        if below > 0 {
            count += (self.word(entity >> 6) & ((1u64 << below) - 1)).count_ones() as usize;
        }
        count
    }

    fn record(&self, entity: usize) -> usize {
        let slot = match &self.ranks {
            Some(ranks) => self.rank(entity, ranks),
            None => entity,
        };
        self.records_offset + slot * self.record_size()
    }

    fn in_range(&self, entity: i32) -> bool {
        entity >= 0 && (entity as usize) < self.entity_count
    }

    fn confidence(&self, entity: usize) -> u32 {
        match &self.ranks {
            None => self
                .bytes
                .get(self.record(entity) + self.subspaces + 5)
                .map_or(0, |&b| u32::from(b)),
            Some(_) => {
                if (self.word(entity >> 6) >> (entity & 63)) & 1 == 1 {
                    255
                } else {
                    0
                }
            }
        }
    }

    fn fingerprint_of(&self, entity: usize) -> Option<u32> {
        u16_at(&self.bytes, self.record(entity) + self.subspaces).map(|v| v as u32)
    }

    /// Whether `entity` is a confident record of this pack.
    pub fn confident(&self, entity: i32) -> bool {
        self.in_range(entity) && self.confidence(entity as usize) >= MIN_CONFIDENCE
    }

    /// `ArtistKnowledgePack.namedEntity`: the confident entity whose own name is `artist` (its
    /// name fingerprint matches), or `None`: a whole-name match, never a member, an alias token
    /// or a single word of a longer name.
    pub fn named_entity(&self, entity_ids: &[i32], artist: &str) -> Option<i32> {
        let own = fingerprint(artist);
        entity_ids
            .iter()
            .copied()
            .find(|&e| self.confident(e) && self.fingerprint_of(e as usize) == Some(own))
    }
}

/// `ArtistKnowledgePack.factsOfEntity`: the facts of one confident `entity` id, or `None`.
pub fn facts_of_entity(
    pack: &KnowledgePack,
    records: &PackRecords,
    entity: i32,
) -> Option<ArtistFacts> {
    if !records.confident(entity) {
        return None;
    }
    // A one-id key always reads its only confident entity (ArtistKnowledgePack.entity).
    pack.facts(&[entity], "")
}

/// `ArtistKnowledge` with the adapter and the SMART-side lookups.
#[derive(Debug, Clone, Default)]
pub struct SmartKnowledge {
    base: ArtistKnowledge,
    records: Option<PackRecords>,
    adapter: Option<ArtistAdapter>,
}

impl SmartKnowledge {
    /// From the entity index, the pack's bytes and the adapter's bytes; each may be absent or
    /// fail to parse, and then counts as absent (`ArtistKnowledge`'s lazy, failing-closed loads).
    pub fn new(
        entities: Option<EntityIndex>,
        pack: Option<Vec<u8>>,
        adapter: Option<&[u8]>,
    ) -> SmartKnowledge {
        SmartKnowledge::shared(entities, pack.map(SharedBytes::from), adapter)
    }

    /// [`Self::new`] over pack bytes that its two readers (records and descriptors) share
    /// instead of each keeping a copy (4 MB), and that may be a mapped file.
    pub fn shared(
        entities: Option<EntityIndex>,
        pack: Option<SharedBytes>,
        adapter: Option<&[u8]>,
    ) -> SmartKnowledge {
        let records = pack.clone().and_then(PackRecords::parse);
        let pack = pack.and_then(KnowledgePack::parse);
        SmartKnowledge {
            base: ArtistKnowledge::new(entities, pack),
            records,
            adapter: adapter.and_then(ArtistAdapter::parse),
        }
    }

    /// The `lj-analysis` knowledge underneath (language and decade for the trusted text).
    pub fn base(&self) -> &ArtistKnowledge {
        &self.base
    }

    /// The adapter, when it loaded.
    pub fn adapter(&self) -> Option<&ArtistAdapter> {
        self.adapter.as_ref()
    }

    /// `ArtistKnowledge.descriptor`: the pack's descriptor for a track tagged `artist` (the whole
    /// tag, then `primary_artist`); when the pack knows neither, the adapter's guess from `text`.
    /// Without the pack, nothing (the adapter only fills the pack's gaps).
    pub fn descriptor(
        &self,
        artist: Option<&str>,
        primary_artist: Option<&str>,
        text: Option<&[f32]>,
    ) -> Option<Vec<f32>> {
        self.base.pack()?;
        let known = self.base.descriptor(artist, primary_artist);
        if known.is_some() {
            return known;
        }
        text.and_then(|t| self.adapter.as_ref()?.descriptor(t))
    }

    /// `ArtistKnowledge.adapterDescriptor`: the adapter's guess from `text`, when the pack and the
    /// adapter both loaded.
    pub fn adapter_descriptor(&self, text: Option<&[f32]>) -> Option<Vec<f32>> {
        self.base.pack()?;
        self.adapter.as_ref()?.descriptor(text?)
    }

    /// `ArtistKnowledge.facts`.
    pub fn facts(&self, artist: Option<&str>, primary_artist: Option<&str>) -> Option<ArtistFacts> {
        self.base.facts(artist, primary_artist)
    }

    /// `ArtistKnowledge.entity`: the pack entity `descriptor` and `facts` read, or `None`.
    pub fn entity(&self, artist: Option<&str>, primary_artist: Option<&str>) -> Option<i32> {
        let pack = self.base.pack()?;
        let index = self.base.entities()?;
        let primary = primary_artist.filter(|p| Some(*p) != artist);
        [artist, primary]
            .into_iter()
            .flatten()
            .filter(|n| !is_blank(n))
            .find_map(|name| {
                let ids = index.resolve(name);
                if ids.is_empty() {
                    None
                } else {
                    pack.entity_of(&ids, name)
                }
            })
    }

    /// `ArtistKnowledge.knownArtists`: a credit part is known when the pack holds an entity of
    /// exactly that name, keyed by that entity; nothing without the pack.
    pub fn known_artists(&self) -> PackKnownArtists<'_> {
        PackKnownArtists { knowledge: self }
    }

    /// `ArtistKnowledge.entityFacts`: the facts of the pack entity a [`Self::known_artists`] key
    /// names, or `None` for a name-hash key or an entity without a confident record.
    pub fn entity_facts(&self, artist_key: i64) -> Option<ArtistFacts> {
        if ((artist_key as u64) >> 31) != ((ENTITY_KEY as u64) >> 31) {
            return None;
        }
        let pack = self.base.pack()?;
        facts_of_entity(
            pack,
            self.records.as_ref()?,
            (artist_key & !ENTITY_KEY) as i32,
        )
    }
}

/// The artist list of [`SmartKnowledge::known_artists`].
#[derive(Clone, Copy)]
pub struct PackKnownArtists<'a> {
    knowledge: &'a SmartKnowledge,
}

impl KnownArtists for PackKnownArtists<'_> {
    fn canonical(&self, _match_key: i64) -> Option<i64> {
        None
    }

    fn canonical_of(&self, raw: &str) -> Option<i64> {
        let records = self.knowledge.records.as_ref()?;
        self.knowledge.base.pack()?;
        let ids = self.knowledge.base.entities()?.resolve(raw);
        if ids.is_empty() {
            return None;
        }
        records
            .named_entity(&ids, raw)
            .map(|e| ENTITY_KEY | i64::from(e))
    }
}
