// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The artist knowledge pack (`ArtistKnowledgePack.kt`, layouts `LJKNOW1` v2 and v3) and the part
//! of `ArtistKnowledge.kt` the trusted text reads: an artist's language and decade.
//!
//! The pack's descriptors (SMART's artist vectors) are decoded too, as the phone decodes them, so
//! SMART on the desktop can read them from here; the adapter that guesses descriptors for unknown
//! artists (`ArtistAdapter.kt`) is not part of the analysis pass and is not ported.

use super::entities::{fnv1a64, normalize, EntityIndex};
use crate::bytes::SharedBytes;
use crate::unicode::kotlin_is_blank;

const MAGIC: &[u8; 8] = b"LJKNOW1\0";
const VERSION: u64 = 2;
const VERSION_COMPACT: u64 = 3;
const HEADER_SIZE: usize = 21;
const RECORD_TAIL: usize = 6;
const RECORD_TAIL_COMPACT: usize = 4;
const MIN_CONFIDENCE: u32 = 128;
const SPECIFIC_KEY_SIZE: usize = 3;

/// The language bytes' codes, in the order of LANGUAGES in tools/research/build_artist_knowledge.py.
pub const LANGUAGES: [&str; 41] = [
    "en",
    "ru",
    "ro",
    "uk",
    "ja",
    "ko",
    "zh",
    "es",
    "pt",
    "fr",
    "de",
    "it",
    "tr",
    "pl",
    "ar",
    "hi",
    "kk",
    "be",
    "sr",
    "hr",
    "bg",
    "el",
    "he",
    "fa",
    "nl",
    "sv",
    "fi",
    "no",
    "da",
    "cs",
    "hu",
    "id",
    "th",
    "vi",
    "tl",
    "ka",
    "hy",
    "az",
    "uz",
    "la",
    "instrumental",
];

/// What the teacher said about an artist: the ISO 639-1 code of the language they mainly sing in
/// (or `instrumental`) and the middle of the decades they were most active in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtistFacts {
    /// Language code, from [`LANGUAGES`].
    pub language: Option<&'static str>,
    /// A decade such as 1980.
    pub decade: Option<i32>,
}

/// A parsed knowledge pack; records are read in place.
#[derive(Debug, Clone)]
pub struct KnowledgePack {
    bytes: SharedBytes,
    /// Width of a descriptor.
    pub dimension: usize,
    subspaces: usize,
    centroids: usize,
    entity_count: usize,
    codebooks: Vec<f32>,
    records_offset: usize,
    presence_offset: usize,
    ranks: Option<Vec<i32>>,
}

fn u8_at(b: &[u8], at: usize) -> u32 {
    u32::from(b[at])
}

fn u16_at(b: &[u8], at: usize) -> u32 {
    u8_at(b, at) | (u8_at(b, at + 1) << 8)
}

fn u32_at(b: &[u8], at: usize) -> u64 {
    u64::from(u16_at(b, at)) | (u64::from(u16_at(b, at + 2)) << 16)
}

fn le32(b: &[u8], at: usize) -> i32 {
    u32_at(b, at) as u32 as i32
}

impl KnowledgePack {
    /// `None` for a missing, corrupt or newer-format asset.
    pub fn parse(bytes: impl Into<SharedBytes>) -> Option<KnowledgePack> {
        let bytes = bytes.into();
        if bytes.len() < HEADER_SIZE || bytes[..8] != MAGIC[..] {
            return None;
        }
        let version = u32_at(&bytes, 8);
        if version != VERSION && version != VERSION_COMPACT {
            return None;
        }
        let dimension = u16_at(&bytes, 12) as usize;
        let subspaces = u8_at(&bytes, 14) as usize;
        let centroids = u16_at(&bytes, 15) as usize;
        let entities = u32_at(&bytes, 17);
        if dimension == 0
            || subspaces == 0
            || !dimension.is_multiple_of(subspaces)
            || !(1..=256).contains(&centroids)
        {
            return None;
        }
        let book_values = subspaces as u64 * centroids as u64 * (dimension / subspaces) as u64;
        if version == VERSION_COMPACT {
            return Self::parse_compact(
                bytes,
                dimension,
                subspaces,
                centroids,
                entities,
                book_values,
            );
        }
        let records_offset = HEADER_SIZE as u64 + book_values * 2;
        if records_offset + entities * (subspaces + RECORD_TAIL) as u64 != bytes.len() as u64 {
            return None;
        }
        let books = read_books(&bytes, book_values as usize)?;
        let records_offset = records_offset as usize;
        if centroids < 256 {
            for entity in 0..entities as usize {
                let at = records_offset + entity * (subspaces + RECORD_TAIL);
                if (0..subspaces).any(|s| u8_at(&bytes, at + s) as usize >= centroids) {
                    return None;
                }
            }
        }
        Some(KnowledgePack {
            bytes,
            dimension,
            subspaces,
            centroids,
            entity_count: entities as usize,
            codebooks: books,
            records_offset,
            presence_offset: 0,
            ranks: None,
        })
    }

    fn parse_compact(
        bytes: SharedBytes,
        dimension: usize,
        subspaces: usize,
        centroids: usize,
        entities: u64,
        book_values: u64,
    ) -> Option<KnowledgePack> {
        if entities > (i32::MAX / 2) as u64 {
            return None;
        }
        let words = entities.div_ceil(64) as usize;
        let blocks = entities.div_ceil(512) as usize + 1;
        let presence_offset = HEADER_SIZE as u64 + book_values * 2;
        let ranks_offset = presence_offset + words as u64 * 8;
        let records_offset = ranks_offset + blocks as u64 * 4;
        if records_offset > bytes.len() as u64 {
            return None;
        }
        let ranks: Vec<i32> = (0..blocks)
            .map(|i| le32(&bytes, ranks_offset as usize + i * 4))
            .collect();
        let mut counted: i64 = 0;
        let presence = presence_offset as usize;
        for word in 0..words {
            if word & 7 == 0 && i64::from(ranks[word >> 3]) != counted {
                return None;
            }
            let at = presence + word * 8;
            let value =
                u64::from(le32(&bytes, at) as u32) | (u64::from(le32(&bytes, at + 4) as u32) << 32);
            if word == words - 1 && !entities.is_multiple_of(64) && value >> (entities % 64) != 0 {
                return None;
            }
            counted += i64::from(value.count_ones());
        }
        if i64::from(ranks[blocks - 1]) != counted {
            return None;
        }
        let record_size = (subspaces + RECORD_TAIL_COMPACT) as u64;
        if records_offset + counted as u64 * record_size != bytes.len() as u64 {
            return None;
        }
        let books = read_books(&bytes, book_values as usize)?;
        let records_offset = records_offset as usize;
        if centroids < 256 {
            for record in 0..counted as usize {
                let at = records_offset + record * record_size as usize;
                if (0..subspaces).any(|s| u8_at(&bytes, at + s) as usize >= centroids) {
                    return None;
                }
            }
        }
        Some(KnowledgePack {
            bytes,
            dimension,
            subspaces,
            centroids,
            entity_count: entities as usize,
            codebooks: books,
            records_offset,
            presence_offset: presence,
            ranks: Some(ranks),
        })
    }

    fn compact(&self) -> bool {
        self.ranks.is_some()
    }

    fn record_size(&self) -> usize {
        self.subspaces
            + if self.compact() {
                RECORD_TAIL_COMPACT
            } else {
                RECORD_TAIL
            }
    }

    /// The unit-length descriptor for a library artist whose name resolved to `entity_ids`.
    pub fn descriptor(&self, entity_ids: &[i32], artist: &str) -> Option<Vec<f32>> {
        self.entity(entity_ids, artist).map(|e| self.decode(e))
    }

    /// What the teacher says about the entity [`Self::descriptor`] picks.
    pub fn facts(&self, entity_ids: &[i32], artist: &str) -> Option<ArtistFacts> {
        self.entity(entity_ids, artist).map(|e| self.facts_at(e))
    }

    /// The confident entity read for `artist`, or `None`.
    pub fn entity_of(&self, entity_ids: &[i32], artist: &str) -> Option<i32> {
        self.entity(entity_ids, artist)
    }

    fn in_range(&self, entity: i32) -> bool {
        entity >= 0 && (entity as usize) < self.entity_count
    }

    fn facts_at(&self, entity: i32) -> ArtistFacts {
        let at = self.record(entity) + self.subspaces + 2;
        let decade = u8_at(&self.bytes, at + if self.compact() { 1 } else { 2 }) as i32;
        let language = (u8_at(&self.bytes, at) as usize)
            .checked_sub(1)
            .and_then(|i| LANGUAGES.get(i).copied());
        ArtistFacts {
            language,
            decade: (decade != 0).then(|| 1000 + (decade - 1) * 10),
        }
    }

    fn entity(&self, entity_ids: &[i32], artist: &str) -> Option<i32> {
        let confident: Vec<i32> = entity_ids
            .iter()
            .copied()
            .filter(|&e| self.in_range(e) && self.confidence(e) >= MIN_CONFIDENCE)
            .collect();
        let first = *confident.first()?;
        let own = fingerprint(artist);
        if let Some(&e) = confident.iter().find(|&&e| self.fingerprint_of(e) == own) {
            return Some(e);
        }
        let several_words = normalize(artist).contains(' ');
        (several_words || entity_ids.len() <= SPECIFIC_KEY_SIZE).then_some(first)
    }

    fn record(&self, entity: i32) -> usize {
        let slot = if self.compact() {
            self.rank(entity)
        } else {
            entity as usize
        };
        self.records_offset + slot * self.record_size()
    }

    fn confidence(&self, entity: i32) -> u32 {
        if !self.compact() {
            u8_at(&self.bytes, self.record(entity) + self.subspaces + 5)
        } else if self.present(entity) {
            255
        } else {
            0
        }
    }

    fn word(&self, index: usize) -> u64 {
        let at = self.presence_offset + index * 8;
        u64::from_le_bytes(self.bytes[at..at + 8].try_into().unwrap())
    }

    fn present(&self, entity: i32) -> bool {
        let e = entity as usize;
        (self.word(e >> 6) >> (e & 63)) & 1 == 1
    }

    fn rank(&self, entity: i32) -> usize {
        let e = entity as usize;
        let ranks = self.ranks.as_ref().unwrap();
        let mut count = ranks[e >> 9] as usize;
        for index in (e >> 9) * 8..(e >> 6) {
            count += self.word(index).count_ones() as usize;
        }
        let below = e & 63;
        if below > 0 {
            count += (self.word(e >> 6) & ((1u64 << below) - 1)).count_ones() as usize;
        }
        count
    }

    fn fingerprint_of(&self, entity: i32) -> u32 {
        u16_at(&self.bytes, self.record(entity) + self.subspaces)
    }

    fn decode(&self, entity: i32) -> Vec<f32> {
        let width = self.dimension / self.subspaces;
        let mut out = vec![0f32; self.dimension];
        let at = self.record(entity);
        for j in 0..self.subspaces {
            let start = (j * self.centroids + self.bytes[at + j] as usize) * width;
            out[j * width..(j + 1) * width].copy_from_slice(&self.codebooks[start..start + width]);
        }
        let mut norm = 0f64;
        for &v in &out {
            norm += f64::from(v) * f64::from(v);
        }
        let scale = if norm > 0.0 {
            (1.0 / norm.sqrt()) as f32
        } else {
            0f32
        };
        for v in out.iter_mut() {
            *v *= scale;
        }
        out
    }
}

fn read_books(bytes: &[u8], count: usize) -> Option<Vec<f32>> {
    let books: Vec<f32> = (0..count)
        .map(|i| half_to_float(u16_at(bytes, HEADER_SIZE + 2 * i)))
        .collect();
    books.iter().all(|v| v.is_finite()).then_some(books)
}

/// The 16-bit fingerprint of a normalized artist name that each record carries.
pub fn fingerprint(artist: &str) -> u32 {
    (fnv1a64(normalize(artist).as_bytes()) & 0xffff) as u32
}

/// IEEE 754 binary16 to binary32, the pack's own decoder (ArtistKnowledgePack.kt:259-268).
pub fn half_to_float(bits: u32) -> f32 {
    let exponent = (bits >> 10) & 0x1f;
    let mantissa = bits & 0x3ff;
    let magnitude = match exponent {
        0 => mantissa as f32 / 1024f32 / 16384f32,
        0x1f => {
            if mantissa == 0 {
                f32::INFINITY
            } else {
                f32::NAN
            }
        }
        _ => (1f32 + mantissa as f32 / 1024f32) * f32::from_bits((exponent + 127 - 15) << 23),
    };
    if (bits >> 15) & 1 == 1 {
        -magnitude
    } else {
        magnitude
    }
}

/// The entity index and the pack together: `ArtistKnowledge.facts` and `.descriptor` without the
/// adapter. Either asset may be absent; then nothing is known.
#[derive(Debug, Clone, Default)]
pub struct ArtistKnowledge {
    entities: Option<EntityIndex>,
    pack: Option<KnowledgePack>,
}

impl ArtistKnowledge {
    /// From the two parsed assets.
    pub fn new(entities: Option<EntityIndex>, pack: Option<KnowledgePack>) -> ArtistKnowledge {
        ArtistKnowledge { entities, pack }
    }

    /// The pack, when it loaded.
    pub fn pack(&self) -> Option<&KnowledgePack> {
        self.pack.as_ref()
    }

    /// The entity index, when it loaded.
    pub fn entities(&self) -> Option<&EntityIndex> {
        self.entities.as_ref()
    }

    /// The teacher's language and decade for a track tagged `artist`, the whole tag first, then
    /// `primary_artist` (the first credited artist).
    pub fn facts(&self, artist: Option<&str>, primary_artist: Option<&str>) -> Option<ArtistFacts> {
        let pack = self.pack.as_ref()?;
        self.first_known(artist, primary_artist, |ids, name| pack.facts(ids, name))
    }

    /// The pack descriptor for a track tagged `artist` (no adapter guess).
    pub fn descriptor(
        &self,
        artist: Option<&str>,
        primary_artist: Option<&str>,
    ) -> Option<Vec<f32>> {
        let pack = self.pack.as_ref()?;
        self.first_known(artist, primary_artist, |ids, name| {
            pack.descriptor(ids, name)
        })
    }

    fn first_known<T>(
        &self,
        artist: Option<&str>,
        primary_artist: Option<&str>,
        read: impl Fn(&[i32], &str) -> Option<T>,
    ) -> Option<T> {
        let index = self.entities.as_ref()?;
        let primary = primary_artist.filter(|p| Some(*p) != artist);
        [artist, primary]
            .into_iter()
            .flatten()
            .filter(|n| !kotlin_is_blank(n))
            .find_map(|name| {
                let ids = index.resolve(name);
                if ids.is_empty() {
                    None
                } else {
                    read(&ids, name)
                }
            })
    }
}

#[cfg(test)]
mod tests;
