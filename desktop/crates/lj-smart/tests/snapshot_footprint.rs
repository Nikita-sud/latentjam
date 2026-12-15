// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The snapshot half of SmartPressFootprintTest.kt: the 1,100-track fixture library built as the
//! Kotlin engine builds it (audio and text vectors through the engine's tables, descriptors from an
//! artist pack for the artists it knows and the adapter for the rest, rows without text, energies on
//! some, and a restart whose history names tracks the library no longer lists), and the FNV digests
//! of every snapshot array the Kotlin test pins (`RECORDED_FIRST_SNAPSHOT`,
//! `RECORDED_RESTARTED_SNAPSHOT`). The queues it also pins belong to the chain, not to this layer.
//!
//! The engine's own steps are reproduced here from DefaultSimilarityEngine.kt: `indexLibrary` and
//! `ensureMetadataVectors` upsert into `InMemoryVectorIndex` (normalised once), a restart adopts the
//! saved rows (normalised again), `textString` builds the trusted string with the pack's facts,
//! `snapshotFor` orders the rows and asks `ArtistKnowledge` for each known row's descriptor.

#![allow(clippy::needless_range_loop)]

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lj_analysis::index::VectorTable;
use lj_analysis::text::entities::fnv1a64;
use lj_analysis::text::knowledge::{fingerprint, half_to_float, LANGUAGES};
use lj_analysis::text::{
    foreign_entity, metadata_string, ArtistKnowledge, EntityIndex, KnowledgePack,
};
use lj_smart::snapshot::engine::{build_press_snapshot, snapshot_rows, PressInputs};
use lj_smart::snapshot::{
    CentredRows, Portable, ScaledRows, SmartSnapshot, SmartTrack, AUDIO_DIM, TEXT_DIM,
};

// ------------------------------------------------------------------------------ the fixture

/// xorshift64*; the top 24 bits give exact floats in [0, 1).
struct Stream(i64);

impl Stream {
    fn new(seed: i64) -> Stream {
        Stream(seed | 1)
    }
    fn next_long(&mut self) -> i64 {
        let mut s = self.0;
        s ^= ((s as u64) >> 12) as i64;
        s ^= s << 25;
        s ^= ((s as u64) >> 27) as i64;
        self.0 = s;
        s.wrapping_mul(2685821657736338717)
    }
    fn next_int(&mut self, bound: i32) -> i32 {
        (((self.next_long() as u64) >> 33) as i64 % i64::from(bound)) as i32
    }
    fn unit(&mut self) -> f32 {
        (((self.next_long() as u64) >> 40) as i32) as f32 / 16_777_216f32
    }
    fn centred(&mut self) -> f32 {
        self.unit() + self.unit() + self.unit() - 1.5
    }
}

fn hash(text: &str) -> i64 {
    let mut hash: i64 = -0x340d_631b_7bdd_dcdb;
    for &b in text.as_bytes() {
        hash = (hash ^ i64::from(b)).wrapping_mul(0x100_0000_01b3);
    }
    hash
}

const SYLLABLES: [&str; 10] = ["ka", "lo", "mi", "ra", "zu", "te", "no", "vi", "sa", "dre"];
const GENRES: [&str; 8] = [
    "Rock",
    "Pop",
    "Jazz",
    "Electronic",
    "Folk",
    "Hip-Hop",
    "Classical",
    "Metal",
];
/// ±1/16, ±1/8 and 0 as FP16 bit patterns.
const HALVES: [u16; 5] = [0x2C00, 0xAC00, 0x3000, 0xB000, 0x0000];

fn artists() -> Vec<String> {
    (0..48)
        .map(|a| {
            let s = format!(
                "{}{}{}",
                SYLLABLES[a % 10],
                SYLLABLES[(a / 10 + a) % 10],
                SYLLABLES[(a * 7 + 3) % 10]
            );
            let mut c = s.chars();
            let first = c.next().unwrap().to_uppercase().collect::<String>();
            first + c.as_str()
        })
        .collect()
}

/// The `TrackDescriptor` fields the snapshot path reads.
#[derive(Clone)]
struct Track {
    id: String,
    title: Option<String>,
    artist: Option<String>,
    artists: Vec<String>,
    genre: Option<String>,
    year: Option<i32>,
    energy: Option<f32>,
}

fn library(artists: &[String]) -> Vec<Track> {
    let mut stream = Stream::new(0x5EED);
    (0..1_100)
        .map(|k| {
            let id = format!("t{k:04}");
            let untagged = k % 25 == 7;
            let artist = artists[stream.next_int(artists.len() as i32) as usize].clone();
            let partner = (k % 19 == 4)
                .then(|| artists[stream.next_int(artists.len() as i32) as usize].clone());
            let index_of = artists.iter().position(|a| *a == artist).unwrap();
            Track {
                id,
                title: (!untagged).then(|| format!("Song {k}")),
                artist: if untagged {
                    None
                } else if let Some(p) = &partner {
                    Some(format!("{artist} & {p}"))
                } else {
                    Some(artist.clone())
                },
                artists: partner
                    .as_ref()
                    .map_or(Vec::new(), |p| vec![artist.clone(), p.clone()]),
                genre: (!untagged).then(|| GENRES[index_of % GENRES.len()].to_string()),
                year: (!(untagged || k % 5 == 0)).then(|| 1960 + (k * 7) % 60),
                energy: (k % 3 == 0).then(|| (k % 10) as f32 / 10f32),
            }
        })
        .collect()
}

/// Sixteen sound clusters around a shared offset.
fn audio_vectors(library: &[Track]) -> Vec<Vec<f32>> {
    let mut stream = Stream::new(0xA0D10);
    let offset: Vec<f32> = (0..AUDIO_DIM).map(|_| stream.centred() * 0.8).collect();
    let centres: Vec<Vec<f32>> = (0..16)
        .map(|_| (0..AUDIO_DIM).map(|_| stream.centred()).collect())
        .collect();
    library
        .iter()
        .map(|_| {
            let centre = &centres[stream.next_int(16) as usize];
            (0..AUDIO_DIM)
                .map(|d| offset[d] + centre[d] + 0.7 * stream.centred())
                .collect()
        })
        .collect()
}

/// `FixtureTextEncoder.encode`: genre and artist set the direction, the rest a little noise.
fn encode(metadata: &str) -> Vec<f32> {
    let first = metadata.split("; ").next().unwrap_or("");
    let mut genre = Stream::new(hash(first));
    let mut rest = Stream::new(hash(metadata));
    (0..TEXT_DIM)
        .map(|_| {
            let g = genre.centred();
            g + 0.4 * rest.centred()
        })
        .collect()
}

/// `EntityIndexBytes.of(...)`: the LJENT2 layout.
fn entity_index_bytes(mappings: &[(String, Vec<i32>)], entity_count: i32) -> Vec<u8> {
    const HEADER: usize = 24;
    const KEYS_OFFSET: usize = HEADER + 65_537 * 4;
    const KEY_SIZE: usize = 7;
    let mut ordered: Vec<(u64, &Vec<i32>)> = mappings
        .iter()
        .map(|(k, ids)| (fnv1a64(k.as_bytes()) & 0xffff_ffff_ffff, ids))
        .collect();
    ordered.sort_by_key(|e| e.0);
    let value_count: usize = ordered.iter().map(|e| e.1.len()).sum();
    let mut bytes = vec![0u8; KEYS_OFFSET + ordered.len() * KEY_SIZE + value_count * 3];
    bytes[..8].copy_from_slice(b"LJENT2\0\0");
    let put = |b: &mut [u8], at: usize, v: i32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    let put24 =
        |b: &mut [u8], at: usize, v: i32| b[at..at + 3].copy_from_slice(&v.to_le_bytes()[..3]);
    put(&mut bytes, 8, ordered.len() as i32);
    put(&mut bytes, 12, value_count as i32);
    put(&mut bytes, 16, entity_count);
    let mut per_bucket = vec![0i32; 65_537];
    for (h, _) in &ordered {
        per_bucket[(h >> 32) as usize + 1] += 1;
    }
    for b in 0..65_536 {
        per_bucket[b + 1] += per_bucket[b];
    }
    for (b, &start) in per_bucket.iter().enumerate() {
        put(&mut bytes, HEADER + b * 4, start);
    }
    let values_start = KEYS_OFFSET + ordered.len() * KEY_SIZE;
    let mut value_offset = 0usize;
    for (index, (h, ids)) in ordered.iter().enumerate() {
        let key = KEYS_OFFSET + index * KEY_SIZE;
        put(&mut bytes, key, (h & 0xffff_ffff) as u32 as i32);
        put24(&mut bytes, key + 4, value_offset as i32);
        for (o, &id) in ids.iter().enumerate() {
            put24(&mut bytes, values_start + (value_offset + o) * 3, id);
        }
        value_offset += ids.len();
    }
    bytes
}

/// `packBytes()`: version 2, 384 wide, two sub-spaces of four centroids, every known artist confident.
fn pack_bytes(known: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    let u8_ = |o: &mut Vec<u8>, v: u32| o.push(v as u8);
    let u16_ = |o: &mut Vec<u8>, v: u32| {
        o.push((v & 0xff) as u8);
        o.push(((v >> 8) & 0xff) as u8);
    };
    let u32_ = |o: &mut Vec<u8>, v: u32| {
        u16_(o, v & 0xffff);
        u16_(o, v >> 16);
    };
    let mut stream = Stream::new(0xBAC4);
    out.extend_from_slice(b"LJKNOW1\0");
    u32_(&mut out, 2);
    u16_(&mut out, TEXT_DIM as u32);
    u8_(&mut out, 2);
    u16_(&mut out, 4);
    u32_(&mut out, known.len() as u32);
    for _ in 0..2 * 4 * TEXT_DIM / 2 {
        u16_(
            &mut out,
            u32::from(HALVES[stream.next_int(HALVES.len() as i32) as usize]),
        );
    }
    let ro = LANGUAGES.iter().position(|&l| l == "ro").unwrap() as u32;
    for (id, name) in known.iter().enumerate() {
        let id = id as u32;
        u8_(&mut out, id % 4);
        u8_(&mut out, (id / 4) % 4);
        u16_(&mut out, fingerprint(name));
        u8_(&mut out, if id.is_multiple_of(3) { ro + 1 } else { 0 });
        u8_(&mut out, 0);
        u8_(
            &mut out,
            if id.is_multiple_of(2) {
                (1970 - 1000) / 10 + 1 + id % 4
            } else {
                0
            },
        );
        u8_(&mut out, 200);
    }
    out
}

/// `adapterBytes()` decoded: version 1, input 384, hidden 8, the first layer zero.
struct Adapter {
    width: usize,
    hidden: usize,
    w1: Vec<f32>,
    b1: Vec<f32>,
    w2: Vec<f32>,
    b2: Vec<f32>,
}

impl Adapter {
    fn fixture() -> Adapter {
        let mut stream = Stream::new(0xADA97);
        let (width, hidden) = (TEXT_DIM, 8);
        let w1 = vec![half_to_float(0); hidden * width];
        let b1 = vec![half_to_float(0); hidden];
        let mut draw = |n: usize| -> Vec<f32> {
            (0..n)
                .map(|_| {
                    half_to_float(u32::from(
                        HALVES[stream.next_int(HALVES.len() as i32) as usize],
                    ))
                })
                .collect()
        };
        let w2 = draw(width * hidden);
        let b2 = draw(width);
        Adapter {
            width,
            hidden,
            w1,
            b1,
            w2,
            b2,
        }
    }

    fn gelu(x: f32) -> f32 {
        const SQRT_2_OVER_PI: f32 = 0.797_884_6;
        0.5 * x * (1.0 + (f64::from(SQRT_2_OVER_PI * (x + 0.044715 * x * x * x))).tanh() as f32)
    }

    /// `ArtistAdapter.descriptor(text)` (DenseWeights): `normalize(text + W2 · gelu(W1 · text + b1) + b2)`.
    fn descriptor(&self, text: &[f32]) -> Option<Vec<f32>> {
        if text.len() != self.width {
            return None;
        }
        let h: Vec<f32> = (0..self.hidden)
            .map(|j| {
                let mut sum = self.b1[j];
                for i in 0..self.width {
                    sum += self.w1[j * self.width + i] * text[i];
                }
                Self::gelu(sum)
            })
            .collect();
        let mut out: Vec<f32> = (0..self.width)
            .map(|i| {
                let mut sum = self.b2[i] + text[i];
                for j in 0..self.hidden {
                    sum += self.w2[i * self.hidden + j] * h[j];
                }
                sum
            })
            .collect();
        let mut norm = 0f64;
        for &v in &out {
            norm += f64::from(v) * f64::from(v);
        }
        if norm <= 0.0 {
            return None;
        }
        let scale = (1.0 / norm.sqrt()) as f32;
        for v in out.iter_mut() {
            *v *= scale;
        }
        Some(out)
    }
}

struct Knowledge {
    pack: ArtistKnowledge,
    adapter: Adapter,
}

impl Knowledge {
    fn fixture(known: &[String]) -> Knowledge {
        let mappings: Vec<(String, Vec<i32>)> = known
            .iter()
            .enumerate()
            .map(|(id, n)| (n.to_lowercase(), vec![id as i32]))
            .collect();
        let entities =
            EntityIndex::parse(entity_index_bytes(&mappings, known.len() as i32)).unwrap();
        let pack = KnowledgePack::parse(pack_bytes(known)).unwrap();
        Knowledge {
            pack: ArtistKnowledge::new(Some(entities), Some(pack)),
            adapter: Adapter::fixture(),
        }
    }

    fn primary(t: &Track) -> Option<&str> {
        t.artists.first().map(String::as_str)
    }

    /// `isForeignPackEntity()`.
    fn foreign(&self, t: &Track) -> bool {
        self.pack
            .facts(t.artist.as_deref(), Self::primary(t))
            .is_some_and(|f| foreign_entity(f.language, t.title.as_deref()))
    }

    /// `textString()`: the trusted string with the pack's facts unless foreign.
    fn text_string(&self, t: &Track) -> String {
        let facts = self
            .pack
            .facts(t.artist.as_deref(), Self::primary(t))
            .filter(|f| !foreign_entity(f.language, t.title.as_deref()));
        metadata_string(
            t.genre.as_deref(),
            t.artist.as_deref(),
            t.title.as_deref(),
            t.year,
            None,
            None,
            facts.as_ref().and_then(|f| f.language),
            facts.as_ref().and_then(|f| f.decade),
            true,
        )
    }

    /// `snapshotFor`'s `descriptorOf` for a known track: the adapter for a foreign pack entity, else
    /// `ArtistKnowledge.descriptor(artist, primary, text)` (the pack, else the adapter's guess).
    fn descriptor(&self, t: &Track, text: Option<&[f32]>) -> Option<Vec<f32>> {
        if self.foreign(t) {
            return text.and_then(|x| self.adapter.descriptor(x));
        }
        self.pack
            .descriptor(t.artist.as_deref(), Self::primary(t))
            .or_else(|| text.and_then(|x| self.adapter.descriptor(x)))
    }
}

// ------------------------------------------------------------------------------- the digests

struct Fnv(i64);

impl Fnv {
    fn new() -> Fnv {
        Fnv(-0x340d_631b_7bdd_dcdb)
    }
    fn byte(&mut self, b: u8) {
        self.0 = (self.0 ^ i64::from(b)).wrapping_mul(0x100_0000_01b3);
    }
    fn float_bits(&mut self, v: f32) {
        for b in v.to_bits().to_le_bytes() {
            self.byte(b);
        }
    }
    fn hex(&self) -> String {
        format!("{:x}", self.0 as u64)
    }
}

fn floats(values: &[f32]) -> String {
    let mut f = Fnv::new();
    values.iter().for_each(|&v| f.float_bits(v));
    format!("{}:{}", values.len(), f.hex())
}

fn centred(values: Option<&CentredRows>) -> String {
    let Some(values) = values else {
        return "null".into();
    };
    let mut f = Fnv::new();
    let mut row = vec![0f32; values.dim()];
    for r in 0..values.size() {
        values.copy_row(r, &mut row, 0);
        row.iter().for_each(|&v| f.float_bits(v));
    }
    format!("{}:{}", values.size() * values.dim(), f.hex())
}

fn rows(values: Option<&ScaledRows>) -> String {
    let Some(values) = values else {
        return "null".into();
    };
    let mut f = Fnv::new();
    for r in 0..values.size() {
        for d in 0..values.dim() {
            f.float_bits(values.get(r, d));
        }
    }
    format!("{}:{}", values.size() * values.dim(), f.hex())
}

fn booleans(values: Option<&[bool]>) -> String {
    let Some(values) = values else {
        return "null".into();
    };
    let mut f = Fnv::new();
    values.iter().for_each(|&b| f.byte(u8::from(b)));
    format!(
        "{}/{}:{}",
        values.iter().filter(|&&b| b).count(),
        values.len(),
        f.hex()
    )
}

/// SmartPressFootprintTest.digest: one FNV-1a 64 per field.
fn digest(s: &SmartSnapshot) -> String {
    let mut ids = Fnv::new();
    s.tracks()
        .iter()
        .for_each(|t| t.id.bytes().for_each(|b| ids.byte(b)));
    let mut energy = Fnv::new();
    s.tracks().iter().for_each(|t| energy.float_bits(t.energy));
    [
        format!("size={}", s.size()),
        format!("ids={}", ids.hex()),
        format!("energy={}", energy.hex()),
        format!("rawAudio={}", rows(Some(s.raw_audio()))),
        format!("centeredAudio={}", centred(Some(s.centered_audio()))),
        format!("hubPenalty={}", floats(s.hub_penalty())),
        format!("typicality={}", floats(s.typicality())),
        format!("centeredText={}", centred(s.centered_text())),
        format!("hasText={}", booleans(s.has_text())),
        format!("rawText={}", rows(s.raw_text())),
        format!("descriptorDim={}", s.descriptor_dim()),
        format!("centeredDescriptor={}", centred(s.centered_descriptor())),
        format!("hasDescriptor={}", booleans(s.has_descriptor())),
    ]
    .join("\n")
}

/// Recorded by the Kotlin test (fix/low-memory-launch, 10d997b1).
const RECORDED_FIRST_SNAPSHOT: &str = "size=1100
ids=20b983bccbb82217
energy=53b4618bdf687be2
rawAudio=1056000:aa0581cd6e317998
centeredAudio=1056000:43af54e706928b34
hubPenalty=1100:7dbc15cd62357426
typicality=1100:1d61bfa0f90cb040
centeredText=422400:680ecd119088f9ee
hasText=1056/1100:50c93651befb3c45
rawText=422400:b0c16aec78ea6922
descriptorDim=384
centeredDescriptor=422400:91f8af2ac45217f5
hasDescriptor=1057/1100:b830b4143d899f10";

const RECORDED_RESTARTED_SNAPSHOT: &str = "size=1004
ids=1c2f678a39cbb857
energy=86315682949ace46
rawAudio=963840:c2b9a9ea55e54b1f
centeredAudio=963840:28cf7f3f8d0252ea
hubPenalty=1004:e3f3cbbdc6fc988e
typicality=1004:db9512c85be2b51e
centeredText=385536:7938ef89bc340844
hasText=964/1004:923d8d45e328dc59
rawText=385536:fd7d97554967899
descriptorDim=384
centeredDescriptor=385536:998ab39d5f8679cc
hasDescriptor=961/1004:38536dbd15782020";

// ---------------------------------------------------------------------------------- the engine

/// The engine's two tables as `indexLibrary` + `ensureMetadataVectors` leave them.
struct Tables {
    audio: VectorTable,
    text: VectorTable,
}

fn first_tables(library: &[Track], audio: &[Vec<f32>], knowledge: &Knowledge) -> Tables {
    let mut a = VectorTable::new(AUDIO_DIM, false);
    for (t, v) in library.iter().zip(audio) {
        a.upsert(&t.id, v).unwrap();
    }
    let mut x = VectorTable::new(TEXT_DIM, false);
    for t in library {
        let s = knowledge.text_string(t);
        if s.trim().is_empty() {
            continue;
        }
        x.upsert(&t.id, &encode(&s)).unwrap();
    }
    Tables { audio: a, text: x }
}

/// A restart: every saved row adopted (normalised once more) in the saved order.
fn restored(tables: &Tables) -> Tables {
    let again = |t: &VectorTable, dim| {
        let mut out = VectorTable::new(dim, false);
        for (id, v) in t.entries() {
            out.upsert(id, &v).unwrap();
        }
        out
    };
    Tables {
        audio: again(&tables.audio, AUDIO_DIM),
        text: again(&tables.text, TEXT_DIM),
    }
}

/// `snapshotFor(history)` over `known` (the engine's known tracks, in order).
fn snapshot_for(
    tables: &Tables,
    known: &[Track],
    history: &[&str],
    knowledge: &Knowledge,
) -> SmartSnapshot {
    let audio: HashMap<&str, Vec<f32>> = tables.audio.entries().collect();
    let text: HashMap<&str, Vec<f32>> = tables.text.entries().collect();
    let by_id: HashMap<&str, &Track> = known.iter().map(|t| (t.id.as_str(), t)).collect();
    let known_rows = known.iter().map(|t| {
        audio.get(t.id.as_str()).map(|a| SmartTrack {
            id: &t.id,
            audio: a,
            text: text.get(t.id.as_str()).map(Vec::as_slice),
            descriptor: None,
            energy: t.energy.unwrap_or(f32::NAN),
            sem_text: None,
        })
    });
    let rows = snapshot_rows(known_rows, history, &HashSet::new(), |id| {
        let (id, a) = audio.get_key_value(id)?;
        Some(SmartTrack {
            text: text.get(id).map(Vec::as_slice),
            ..SmartTrack::new(id, a)
        })
    });
    let descriptor_of = |row: &SmartTrack<'_>| -> Option<Vec<f32>> {
        let track = by_id.get(row.id)?;
        knowledge.descriptor(track, row.text)
    };
    build_press_snapshot::<()>(
        rows,
        PressInputs {
            semantics: &HashMap::new(),
            stored_energies: &HashMap::new(),
            kernel: Arc::new(Portable),
            descriptor_key_of: None,
            descriptor_of: Some(&descriptor_of),
            background_hub: false,
            audio_revision: 0,
            hub_cache: None,
        },
    )
    .unwrap()
    .snapshot
}

#[test]
fn a_smart_press_builds_the_recorded_snapshots() {
    let artists = artists();
    let knowledge = Knowledge::fixture(&artists[..16]);
    let library = library(&artists);
    let audio = audio_vectors(&library);
    let history: Vec<&str> = [1_010, 1_050, 12, 1_099, 330, 1_020]
        .iter()
        .map(|&k| library[k].id.as_str())
        .collect();

    let first = first_tables(&library, &audio, &knowledge);
    let first_snapshot = digest(&snapshot_for(&first, &library, &[], &knowledge));

    // A restart restores both tables; the library it lists has lost its last hundred tracks, and the
    // history still names a few of them.
    let restarted = restored(&first);
    let listed = &library[..1_000];
    let restarted_snapshot = digest(&snapshot_for(&restarted, listed, &history, &knowledge));

    assert_eq!(
        RECORDED_FIRST_SNAPSHOT, first_snapshot,
        "first engine's snapshot"
    );
    assert_eq!(
        RECORDED_RESTARTED_SNAPSHOT, restarted_snapshot,
        "restarted engine's snapshot"
    );
}
