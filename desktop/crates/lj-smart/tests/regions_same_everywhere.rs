// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The map's regions are the same on every machine: over made-up libraries they have the digests
//! written down here, which were taken on an Apple Silicon Mac. (The digests are what
//! `examples/regions_digest.rs` prints for the same cases; `lj-map`'s `same_everywhere.rs` does
//! the same for the layout.)
//!
//! The libraries come from an integer generator, sums and products alone. The regions ask the
//! system's C library for something in one place only: `sin` and `cos` of the projection that is
//! used above 3,000 tracks. That has a test of its own here.
//! After a change that is meant to move the regions, take the new numbers from the failed test.

use std::collections::HashMap;
use std::sync::Arc;

use lj_map::kt::library_vector_fusion::{self as fusion, LibraryVectorSpace};
use lj_map::kt::library_vector_rows::{rows_from_indexes, LibraryVectorRows, SharedIndex};
use lj_map::kt::workers::Workers;
use lj_smart::cluster::average_linkage::{self, MAX_TRACKS};
use lj_smart::cluster::region_identity::{self as identity, RegionIdentitySnapshot};
use lj_smart::cluster::regions::{
    playlist_names, refresh, PlaylistIdentity, RegionsInput, RegionsOutcome, RegionsOutput,
};
use lj_smart::cluster::{library_worlds, track_clustering, LibraryWorld, TrackCluster, Work};
use lj_smart::TrackDescriptor;

const AUDIO: usize = 960;
const TEXT: usize = 384;

struct Fnv(u64);

impl Fnv {
    fn bytes(mut self, bytes: &[u8]) -> Fnv {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
        self
    }
    fn float(self, v: f32) -> Fnv {
        // A NaN's payload is the one thing the arithmetic does not promise.
        let bits = if v.is_nan() { 0x7fc0_0000 } else { v.to_bits() };
        self.bytes(&bits.to_le_bytes())
    }
}

fn fnv() -> Fnv {
    Fnv(0xcbf2_9ce4_8422_2325)
}

struct Random(u64);

impl Random {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 23) as f32 - 1.0
    }
    /// Roughly normal.
    fn bell(&mut self) -> f32 {
        self.next() + self.next() + self.next()
    }
    fn below(&mut self, n: usize) -> usize {
        ((self.next().abs() * n as f32) as usize).min(n - 1)
    }
}

type Table = HashMap<String, Vec<f32>>;

#[derive(Clone)]
struct Library {
    tracks: Vec<TrackDescriptor>,
    albums: Vec<(Option<String>, Vec<String>)>,
    playlists: Vec<PlaylistIdentity>,
    audio: Arc<Table>,
    text: Arc<Table>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Clusters,
    /// Vectors about 1e-4 and 1e15 long, some with one modality only, some zero, NaN or infinite.
    Scales,
}

const GENRES: [&str; 12] = [
    "Rock",
    "Indie Rock; Rock",
    "Pop",
    "Synthpop",
    "Jazz",
    "Hip-Hop",
    "Techno",
    "House; Electronic",
    "Classical",
    "Metal",
    "Folk",
    "Phonk",
];

fn library(n: usize, seed: u64, kind: Kind) -> Library {
    let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let groups = (n / 60).clamp(1, 40);
    let mut centres = |dim: usize| -> Vec<Vec<f32>> {
        (0..groups)
            .map(|_| (0..dim).map(|_| random.bell()).collect())
            .collect()
    };
    let (centres_a, centres_t) = (centres(AUDIO), centres(TEXT));
    let (mut audio, mut text) = (Table::new(), Table::new());
    let mut tracks = Vec::new();
    for i in 0..n {
        let id = format!("track-{seed}-{i:05}");
        let g = random.below(groups);
        // Groups of uneven spread: tight ones, loose ones, and some that fall apart.
        let spread = 0.4 + 0.12 * (g % 12) as f32;
        let mut around =
            |c: &[f32]| -> Vec<f32> { c.iter().map(|v| v + spread * random.bell()).collect() };
        let (mut a, mut t) = (around(&centres_a[g]), around(&centres_t[g]));
        if kind == Kind::Scales {
            let scale = if i % 2 == 0 { 1e-4 } else { 1e15 };
            a.iter_mut().for_each(|v| *v *= scale);
            t.iter_mut().for_each(|v| *v *= scale);
            match i % 23 {
                3 => a.fill(0.0),
                5 => a[7] = f32::NAN,
                9 => t[9] = f32::INFINITY,
                12 => {
                    a.fill(0.0);
                    t.fill(0.0);
                }
                _ => {}
            }
        }
        let lone = kind == Kind::Scales && i % 11 == 0;
        if !(lone && i % 2 == 0) {
            audio.insert(id.clone(), a);
        }
        if !(lone && i % 2 == 1) {
            text.insert(id.clone(), t);
        }
        let genre = match random.below(10) {
            0 => None,
            1 | 2 => Some(GENRES[random.below(GENRES.len())]),
            _ => Some(GENRES[g % GENRES.len()]),
        };
        let artist = random.below((n / 25).max(1));
        tracks.push(TrackDescriptor {
            title: Some(format!("Song {i}")),
            artist: Some(format!("Artist {artist}")),
            album: Some(format!("Album {}", i / 9)),
            genre: genre.map(str::to_string),
            year: Some(1960 + (g as i32 * 7 + random.below(12) as i32) % 64),
            ..TrackDescriptor::new(id)
        });
    }
    let ids_of = |range: std::ops::Range<usize>| -> Vec<String> {
        tracks[range].iter().map(|t| t.id.clone()).collect()
    };
    let albums = (0..n.div_ceil(9))
        .map(|a| {
            let title = (a % 17 != 0).then(|| format!("Album {a}"));
            (title, ids_of(a * 9..n.min(a * 9 + 9)))
        })
        .collect();
    let playlists = (0..(n / 100).min(30))
        .map(|p| {
            // Half of a group, by its place in the made-up genres, and some strays.
            let mut track_ids: Vec<String> = tracks
                .iter()
                .enumerate()
                .filter(|(i, t)| {
                    t.genre.as_deref() == Some(GENRES[p % GENRES.len()]) && i % 3 != p % 3
                        || i % 97 == p
                })
                .map(|(_, t)| t.id.clone())
                .collect();
            track_ids.push("a file that is gone".into());
            PlaylistIdentity {
                id: format!("p{p}"),
                name: format!("Playlist {p}"),
                track_ids,
            }
        })
        .collect();
    Library {
        tracks,
        albums,
        playlists,
        audio: Arc::new(audio),
        text: Arc::new(text),
    }
}

fn ids(l: &Library) -> Vec<String> {
    l.tracks.iter().map(|t| t.id.clone()).collect()
}

fn space(l: &Library) -> Option<LibraryVectorSpace> {
    fusion::build(&ids(l), &*l.audio, Some(&*l.text), AUDIO, TEXT)
}

fn rows(l: &Library) -> Option<LibraryVectorRows<'static>> {
    rows_from_indexes(
        &ids(l),
        l.audio.clone() as SharedIndex<'static>,
        Some(l.text.clone() as SharedIndex<'static>),
        AUDIO,
        TEXT,
    )
}

fn clusters(c: &[TrackCluster]) -> Fnv {
    let mut h = fnv();
    for c in c {
        h = h.bytes(&(c.members.len() as u64).to_le_bytes());
        for id in &c.members {
            h = h.bytes(id.as_bytes());
        }
        for m in &c.memberships {
            h = h.float(m.centroid_similarity).float(m.assignment_margin);
        }
    }
    h
}

fn worlds(w: &[LibraryWorld]) -> Fnv {
    let mut h = fnv();
    for w in w {
        h = h.bytes(w.name.as_bytes()).bytes(&[0]);
        h = h.bytes(format!("{:?} {:?}", w.name_source, w.blend_families).as_bytes());
        for t in &w.tracks {
            h = h.bytes(t.id.as_bytes());
        }
    }
    h
}

type Stages = Vec<(String, u64)>;

fn on_four_threads<R>(run: impl FnOnce(Work<'_>) -> R) -> R {
    let active = || true;
    run(Work::alone(&active).with_workers(Workers {
        most: 4,
        now: None,
        on_start: None,
    }))
}

/// A refresh as the map's service runs it.
fn regions(
    stages: &mut Stages,
    stage: &str,
    l: &Library,
    previous: Option<&RegionIdentitySnapshot>,
    budget: i64,
) -> Option<RegionIdentitySnapshot> {
    let semantics = HashMap::new();
    let names = playlist_names(&l.playlists);
    let input = RegionsInput {
        library: &l.tracks,
        space: space(l).expect("the library has vectors"),
        semantics: &semantics,
        playlists: &l.playlists,
        playlist_names: Some(&names),
        albums: &l.albums,
        include_novelty_mixes: false,
        metadata_ready: true,
        audio_ready: true,
        work_budget_bytes: budget,
        identity_enabled: true,
        previous_identity: previous.cloned(),
        rebuild: false,
    };
    let out: RegionsOutput =
        on_four_threads(|work| refresh(input, &mut || rows(l), work)).expect("not cancelled");
    let how = match out.outcome {
        RegionsOutcome::Joined => 0u8,
        RegionsOutcome::Discovered(p) => 1 + p as u8,
    };
    let drawn = worlds(&out.worlds).bytes(&[how, u8::from(out.rebuild_wanted)]);
    stages.push((stage.into(), drawn.0));
    if let Some(s) = &out.identity {
        let kept = fnv().bytes(&identity::encode(s));
        stages.push((format!("{stage}-identity"), kept.0));
    }
    out.identity
}

fn linkage(stages: &mut Stages, l: &Library, limit: usize) {
    let c = on_four_threads(|work| {
        average_linkage::cluster(&mut space(l).unwrap(), 4, work, limit).unwrap()
    });
    stages.push((format!("linkage-{limit}"), clusters(&c).0));
}

/// `l` with every `step`th track's vectors changed, the first ten tracks gone and thirty new ones.
fn changed(l: &Library, step: usize) -> Library {
    let n = l.tracks.len();
    let other = library(n + 30, 77, Kind::Clusters);
    let (mut audio, mut text) = ((*l.audio).clone(), (*l.text).clone());
    let mut tracks: Vec<TrackDescriptor> = l.tracks[10.min(n)..].to_vec();
    for (i, new) in other.tracks.iter().enumerate() {
        let id = if i >= n {
            tracks.push(new.clone());
            &new.id
        } else if i % step == 0 {
            &l.tracks[i].id
        } else {
            continue;
        };
        audio.insert(id.clone(), other.audio[&new.id].clone());
        text.insert(id.clone(), other.text[&new.id].clone());
    }
    Library {
        tracks,
        audio: Arc::new(audio),
        text: Arc::new(text),
        ..l.clone()
    }
}

/// Every stage at once, so that a machine that differs says where it starts to.
fn compare(got: &[(String, u64)], expected: &[(&str, u64)]) {
    let got: Vec<(&str, u64)> = got.iter().map(|(s, d)| (s.as_str(), *d)).collect();
    if got != expected {
        let table: String = got
            .iter()
            .map(|(stage, digest)| {
                let same = expected.contains(&(*stage, *digest));
                let note = if same { "" } else { " // differs" };
                format!("(\"{stage}\", 0x{digest:016x}),{note}\n")
            })
            .collect();
        panic!("not the expected digests; here they are\n{table}");
    }
}

/// Discovery, both ways of clustering, and a library that changed since.
fn stages(l: &Library) -> Stages {
    let mut out = Stages::new();
    let first = regions(&mut out, "discover", l, None, i64::MAX);
    linkage(&mut out, l, MAX_TRACKS);
    let k = library_worlds::recommended_k(l.tracks.len());
    let c = on_four_threads(|work| {
        track_clustering::cluster_space(&mut space(l).unwrap(), k, 4, 20, work).unwrap()
    });
    out.push(("k-means".into(), clusters(&c).0));
    regions(&mut out, "small-budget", l, None, 0);
    let few = changed(l, 90);
    regions(&mut out, "few-changed", &few, first.as_ref(), i64::MAX);
    out
}

#[test]
fn the_regions_are_the_same_on_every_machine() {
    compare(
        &stages(&library(600, 5, Kind::Clusters)),
        &[
            ("discover", 0x0d60e7e982254365),
            ("discover-identity", 0x1ef347a540347b10),
            ("linkage-3000", 0xddf0e8cfc917b4e3),
            ("k-means", 0x50d3dbaf9b433fd7),
            ("small-budget", 0x8d50dfe5f25f2bd4),
            ("small-budget-identity", 0xb0babd0316b17ffc),
            ("few-changed", 0xcea0fbfa2440c5d2),
            ("few-changed-identity", 0x25e5c9f911c8d8a4),
        ],
    );
}

#[test]
fn vectors_of_every_length_give_the_same_regions_on_every_machine() {
    compare(
        &stages(&library(300, 6, Kind::Scales)),
        &[
            ("discover", 0x933e1f2b86557626),
            ("discover-identity", 0xddb3755e7237ad12),
            ("linkage-3000", 0xe9bacc5d9c45c8a1),
            ("k-means", 0x53257602657cb041),
            ("small-budget", 0x6e74f79fe3ae0869),
            ("small-budget-identity", 0xe5337dbc1e7869de),
            ("few-changed", 0x16dd753ba3883c1e),
            ("few-changed-identity", 0xa5a71afd0c9d0d13),
        ],
    );
}

/// The one place where the system's `sin` and `cos` take part. The projection rounds them to
/// `f32`, and none of its values is nearer than 2,000 `f64` steps to where that rounding turns, so
/// a C library that is off by a step or two draws the same one. (The projection itself has a test
/// beside its code: `the_projection_is_the_same_on_every_machine`.)
#[test]
fn the_regions_of_a_library_above_the_exact_limit_are_the_same_on_every_machine() {
    const N: usize = 3100;
    const { assert!(N > MAX_TRACKS) };
    let mut out = Stages::new();
    linkage(&mut out, &library(600, 5, Kind::Clusters), 7);
    regions(
        &mut out,
        "discover",
        &library(N, 1, Kind::Clusters),
        None,
        i64::MAX,
    );
    compare(
        &out,
        &[
            ("linkage-7", 0xd1bf1fa1b70b582a),
            ("discover", 0xbc098bce0bd72e70),
            ("discover-identity", 0x5ae8062e5930d7a8),
        ],
    );
}
