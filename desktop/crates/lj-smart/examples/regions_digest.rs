// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Exact-bit digests and times of the library's regions, over synthetic libraries:
//! `regions_digest <threads> [digest] [small|1000|3000|10000|12000 ...]`.
//!
//! Standard output gets one line per case and stage (`case stage fnv64`) and nothing that depends
//! on the machine or the thread count, so two builds, or two thread counts, are compared with
//! `diff`. Standard error gets the stages' wall
//! times. Without `digest` only a first discovery runs, as the map's first visit does (for times
//! and, under `/usr/bin/time -l`, for the peak memory). Vectors and tags are made up from a seeded
//! generator; no listener's library is read.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use lj_map::kt::library_vector_fusion::{
    self as fusion, LibraryVectorSource, LibraryVectorSpace, METADATA_WEIGHT,
};
use lj_map::kt::library_vector_rows::{rows_from_indexes, LibraryVectorRows, SharedIndex};
use lj_map::kt::workers::Workers;
use lj_smart::cluster::average_linkage::{self, DISTANCE_CUT, MAX_LIBRARY_TRACKS, MAX_TRACKS};
use lj_smart::cluster::region_identity::{self as identity, RegionIdentitySnapshot};
use lj_smart::cluster::regions::{
    playlist_names, refresh, PlaylistIdentity, RegionsInput, RegionsOutcome, RegionsOutput,
};
use lj_smart::cluster::{track_clustering, LibraryWorld, TrackCluster, Work};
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
    /// No groups at all: every track its own direction.
    Noise,
    Identical,
    /// Every vector ten times over.
    Copies,
    /// Vectors about 1e-4 and 1e15 long, some with one modality only, some zero, NaN or infinite.
    Scales,
    AudioOnly,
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
    let mut last: Option<(Vec<f32>, Vec<f32>)> = None;
    for i in 0..n {
        let id = format!("track-{seed}-{i:05}");
        let g = random.below(groups);
        let own = if kind == Kind::Noise { 0.0 } else { 1.0 };
        // Groups of uneven spread: tight ones, loose ones, and some that fall apart.
        let spread = 0.4 + 0.12 * (g % 12) as f32;
        let mut around = |c: &[f32]| -> Vec<f32> {
            c.iter().map(|v| own * v + spread * random.bell()).collect()
        };
        let (mut a, mut t) = (around(&centres_a[g]), around(&centres_t[g]));
        let repeat = match kind {
            Kind::Identical => i > 0,
            Kind::Copies => i % 10 > 0,
            _ => false,
        };
        if repeat {
            (a, t) = last.clone().unwrap();
        }
        last = Some((a.clone(), t.clone()));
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
        if kind != Kind::AudioOnly && !(lone && i % 2 == 1) {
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

struct Report<'a> {
    case: String,
    work: Work<'a>,
}

impl Report<'_> {
    fn stage(&self, stage: &str, digest: Fnv) {
        println!("{} {stage} {:016x}", self.case, digest.0);
    }
    fn timed<R>(&self, stage: &str, run: impl FnOnce() -> R) -> R {
        let started = Instant::now();
        let r = run();
        let ms = started.elapsed().as_secs_f64() * 1e3;
        eprintln!("{},{stage},{ms:.2}", self.case);
        r
    }
    fn output(&self, stage: &str, out: &RegionsOutput) {
        let how = match out.outcome {
            RegionsOutcome::Joined => 0u8,
            RegionsOutcome::Discovered(p) => 1 + p as u8,
        };
        self.stage(
            stage,
            worlds(&out.worlds).bytes(&[how, u8::from(out.rebuild_wanted)]),
        );
        if let Some(s) = &out.identity {
            self.stage(
                &format!("{stage}-identity"),
                fnv().bytes(&identity::encode(s)),
            );
        }
    }
}

/// A refresh as the map's service runs it.
fn regions(
    out: &Report<'_>,
    stage: &str,
    l: &Library,
    previous: Option<&RegionIdentitySnapshot>,
    rebuild: bool,
    budget: i64,
) -> Option<RegionsOutput> {
    let space = space(l)?;
    let semantics = HashMap::new();
    let names = playlist_names(&l.playlists);
    let input = RegionsInput {
        library: &l.tracks,
        space,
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
        rebuild,
    };
    let r = out
        .timed(stage, || refresh(input, &mut || rows(l), out.work))
        .expect("not cancelled");
    out.output(stage, &r);
    Some(r)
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

fn run(case: &str, l: &Library, work: Work<'_>, full: bool) {
    let out = Report {
        case: case.into(),
        work,
    };
    let Some(first) = regions(&out, "discover", l, None, false, i64::MAX) else {
        println!("{case} space none");
        return;
    };
    if !full {
        return;
    }
    let n = l.tracks.len();
    if n <= MAX_LIBRARY_TRACKS {
        // Small libraries on the sampled path too, down to samples of a few tracks.
        for limit in [MAX_TRACKS, 1000, 64, 7, 1] {
            if limit > n && limit != MAX_TRACKS || n > 3000 && limit < 1000 {
                continue;
            }
            let c = out.timed(&format!("linkage-{limit}"), || {
                average_linkage::cluster(&mut space(l).unwrap(), 4, work, limit).unwrap()
            });
            out.stage(&format!("linkage-{limit}"), clusters(&c));
        }
    }
    let k = lj_smart::cluster::library_worlds::recommended_k(n);
    let c = out.timed("k-means", || {
        track_clustering::cluster_space(&mut space(l).unwrap(), k, 4, 20, work).unwrap()
    });
    out.stage("k-means", clusters(&c));
    regions(&out, "small-budget", l, None, false, 0);

    let snapshot = first.identity.as_ref();
    regions(&out, "same", l, snapshot, false, i64::MAX);
    regions(&out, "rebuilt", l, snapshot, true, i64::MAX);
    let few = changed(l, 90);
    let joined = regions(&out, "few-changed", &few, snapshot, false, i64::MAX).unwrap();
    let joined = joined.identity.as_ref();
    regions(&out, "few-rebuilt", &few, joined, true, i64::MAX);
    regions(
        &out,
        "many-changed",
        &changed(l, 3),
        joined,
        false,
        i64::MAX,
    );
}

/// The clustering's own edges, on matrices no fusion would give.
fn matrices(work: Work<'_>) {
    let mut random = Random(99);
    for (n, dim) in [
        (1usize, 1usize),
        (2, 3),
        (3, 8),
        (4, 4),
        (5, 17),
        (9, 2),
        (33, 31),
        (130, 5),
        (257, 66),
    ] {
        for (name, scale, distinct) in [
            ("plain", 1.0f32, n),
            ("copies", 1.0, n.div_ceil(7)),
            ("one", 3.0, 1),
            ("tiny", 1e-30, n),
            ("least", 1e-44, n),
            ("huge", 1e18, n),
            ("max", 1e38, n),
            ("axes", 0.0, n),
            ("zero", 0.0, 0),
        ] {
            let seeds: Vec<f32> = (0..distinct * dim).map(|_| random.bell() * scale).collect();
            let rows: Vec<f32> = (0..n)
                .flat_map(|i| {
                    let seeds = &seeds;
                    (0..dim).map(move |d| match name {
                        "axes" => f32::from(u8::from(i % dim == d)),
                        "zero" => 0.0,
                        _ => seeds[i % distinct * dim + d],
                    })
                })
                .collect();
            let out = Report {
                case: format!("matrix-{n}x{dim}-{name}"),
                work,
            };
            let ids: Vec<String> = (0..n).map(|i| format!("row-{i}")).collect();
            let space = || {
                LibraryVectorSpace::new(
                    ids.clone(),
                    rows.clone(),
                    dim,
                    LibraryVectorSource::Audio,
                    0,
                )
            };
            for (min, limit) in [(1, MAX_TRACKS), (4, MAX_TRACKS), (1, 20), (2, 3), (4, 1)] {
                let c = average_linkage::cluster(&mut space(), min, work, limit).unwrap();
                out.stage(&format!("linkage-{min}-{limit}"), clusters(&c));
            }
            for k in [1, 2, 7, 40] {
                let c = track_clustering::cluster_space(&mut space(), k, 1, 20, work).unwrap();
                out.stage(&format!("k-means-{k}"), clusters(&c));
            }
            let has_direction = |r: &[f32]| {
                let sum: f64 = r.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
                sum.sqrt() > 1e-12
            };
            if rows.chunks(dim).all(has_direction) {
                for cut in [0.0, 0.2, DISTANCE_CUT, 1.0, 2.0] {
                    let labels = average_linkage::assign(&rows, n, dim, cut, work).unwrap();
                    out.stage(
                        &format!("assign-{cut}"),
                        labels
                            .iter()
                            .fold(fnv(), |h, &l| h.bytes(&(l as u64).to_le_bytes())),
                    );
                }
            }
        }
    }
}

fn main() {
    // The fused rows this tool compares are the app's.
    assert_eq!(METADATA_WEIGHT, 0.75);
    let args: Vec<String> = std::env::args().skip(1).collect();
    let threads: usize = args.first().and_then(|a| a.parse().ok()).unwrap_or(1);
    let active = || true;
    let work = Work::alone(&active).with_workers(Workers {
        most: threads,
        now: None,
        on_start: None,
    });
    let full = args.iter().any(|a| a == "digest");
    for what in args.iter().skip(1) {
        match what.as_str() {
            "digest" => {}
            "small" => {
                matrices(work);
                for n in [0usize, 1, 2, 3, 4, 5, 8, 17, 61, 255, 256, 257, 600] {
                    let l = library(n, 5, Kind::Clusters);
                    run(&format!("n{n}"), &l, work, full);
                }
                for (name, kind) in [
                    ("noise", Kind::Noise),
                    ("identical", Kind::Identical),
                    ("copies", Kind::Copies),
                    ("scales", Kind::Scales),
                    ("audio", Kind::AudioOnly),
                ] {
                    for n in [5usize, 300, 1100] {
                        run(&format!("{name}{n}"), &library(n, 6, kind), work, full);
                    }
                }
            }
            n => {
                let n: usize = n.parse().expect("a size");
                for seed in if full { 1..3 } else { 1..2 } {
                    let l = library(n, seed, Kind::Clusters);
                    run(&format!("{n}/{seed}"), &l, work, full);
                }
            }
        }
    }
}
