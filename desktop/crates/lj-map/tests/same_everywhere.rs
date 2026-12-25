// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The map is the same on every machine: the layout of made-up libraries, stage by stage, has the
//! digests written down here, which were taken on an Apple Silicon Mac. (`threads.rs` compares a
//! machine with itself; the digests are what `examples/map_digest.rs` prints for the same cases,
//! so a stage that differs can be looked at there.)
//!
//! The libraries come from an integer generator, sums and products alone: no function of the
//! system's C library has a part in them, nor in the layout, which has its own `exp` and `ln`.
//! After a change that is meant to move the map, take the new numbers from the failed test.

use std::collections::HashMap;
use std::sync::Arc;

use lj_map::kt::barnes_hut_tsne as bh;
use lj_map::kt::layout_progress::{no_progress, Control};
use lj_map::kt::library_layout::{LayoutPoint, COMPONENTS, EXACT_MAX_TRACKS};
use lj_map::kt::library_vector_rows::{rows_from_indexes, LibraryVectorRows, SharedIndex};
use lj_map::kt::map_refresh_state::map_refresh_state_codec as codec;
use lj_map::kt::workers::Workers;
use lj_map::kt::{library_layout_refresh, sampled_tsne, tsne};

const AUDIO: usize = 960;
const TEXT: usize = 384;
const SEED: i32 = 0x1A_7E27;

fn on_four_threads<R>(run: impl FnOnce(&mut Control) -> R) -> R {
    let mut active = || true;
    let mut progress = no_progress;
    let mut control = Control::new(&mut active, &mut progress).with_workers(Workers {
        most: 4,
        now: None,
        on_start: None,
    });
    run(&mut control)
}

struct Fnv(u64);

impl Fnv {
    fn bytes(mut self, bytes: &[u8]) -> Fnv {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
        self
    }
    fn floats(mut self, values: &[f32]) -> Fnv {
        for v in values {
            self = self.bytes(&v.to_bits().to_le_bytes());
        }
        self
    }
    fn ints(mut self, values: &[i32]) -> Fnv {
        for v in values {
            self = self.bytes(&v.to_le_bytes());
        }
        self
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
}

type Table = HashMap<String, Vec<f32>>;

struct Library {
    ids: Vec<String>,
    audio: Arc<Table>,
    text: Arc<Table>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Clusters,
    /// Every vector ten times over.
    Copies,
    /// Vectors about 1e-4 and 1e15 long, some with one modality only.
    Scales,
}

fn library(n: usize, seed: u64, kind: Kind) -> Library {
    let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let groups = (n / 60).clamp(1, 40);
    let mut centres = |dim: usize| -> Vec<Vec<f32>> {
        (0..groups)
            .map(|_| (0..dim).map(|_| random.bell()).collect())
            .collect()
    };
    let (centres_a, centres_t) = (centres(AUDIO), centres(TEXT));
    let mut library = Library {
        ids: (0..n).map(|i| format!("track-{seed}-{i:05}")).collect(),
        audio: Arc::default(),
        text: Arc::default(),
    };
    let (mut audio, mut text) = (Table::new(), Table::new());
    let mut last: Option<(Vec<f32>, Vec<f32>)> = None;
    for (i, id) in library.ids.iter().enumerate() {
        let g = (random.next().abs() * groups as f32) as usize % groups;
        let mut around =
            |c: &[f32]| -> Vec<f32> { c.iter().map(|v| v + 0.6 * random.bell()).collect() };
        let (mut a, mut t) = (around(&centres_a[g]), around(&centres_t[g]));
        if kind == Kind::Copies && i % 10 > 0 {
            (a, t) = last.clone().unwrap();
        }
        last = Some((a.clone(), t.clone()));
        if kind == Kind::Scales {
            let scale = if i % 2 == 0 { 1e-4 } else { 1e15 };
            a.iter_mut().for_each(|v| *v *= scale);
            t.iter_mut().for_each(|v| *v *= scale);
        }
        let lone = kind == Kind::Scales && i % 11 == 0;
        if !(lone && i % 2 == 0) {
            audio.insert(id.clone(), a);
        }
        if !(lone && i % 2 == 1) {
            text.insert(id.clone(), t);
        }
    }
    library.audio = Arc::new(audio);
    library.text = Arc::new(text);
    library
}

fn rows(l: &Library) -> Option<LibraryVectorRows<'static>> {
    rows_from_indexes(
        &l.ids,
        l.audio.clone() as SharedIndex<'static>,
        Some(l.text.clone() as SharedIndex<'static>),
        AUDIO,
        TEXT,
    )
}

fn points(p: &[LayoutPoint]) -> Fnv {
    let mut h = fnv();
    for p in p {
        h = h.bytes(p.track_id.as_bytes()).floats(&[p.x, p.y]);
    }
    h
}

/// The digests of every stage, and the app's whole path last.
fn stages(l: &Library) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let mut stage = |name: &str, digest: Fnv| out.push((name.to_string(), digest.0));
    let mut source = rows(l).expect("the library has rows");
    stage(
        "fingerprint",
        fnv().bytes(&source.fingerprint().to_le_bytes()),
    );
    let (n, dim) = (source.size(), source.dim());
    let mut read = |row: usize, to: &mut [f32]| source.read(row, to);
    let reduced = on_four_threads(|c| {
        sampled_tsne::reduce(&mut read, n, dim, None, COMPONENTS, SEED, None, c)
    })
    .unwrap();
    stage("reduced", fnv().floats(&reduced));
    let k = reduced.len() / n;
    if n <= EXACT_MAX_TRACKS {
        let p = on_four_threads(|c| tsne::affinities_with(&reduced, n, k, c));
        stage("p", fnv().floats(&p));
        let y = on_four_threads(|c| tsne::embed_with(&reduced, n, k, SEED, None, c));
        stage("y", fnv().floats(&y));
    } else {
        let kk = bh::NEIGHBORS;
        let nb = on_four_threads(|c| bh::nearest_neighbours_with(&reduced, n, k, kk, c)).unwrap();
        stage("nb", fnv().ints(&nb.index).floats(&nb.distance));
        let p = on_four_threads(|c| bh::joint_probabilities_with(&nb, n, kk, c)).unwrap();
        let start: Vec<i32> = p.start.iter().map(|&s| s as i32).collect();
        stage(
            "sparse-p",
            fnv().ints(&start).ints(&p.column).floats(&p.value),
        );
        let mut y = tsne::initial_positions(n, SEED, None);
        on_four_threads(|c| bh::optimize(&p, n, &mut y, c, 1000, 250, 0));
        stage("bh-y", fnv().floats(&y));
    }

    let build = |previous: &HashMap<String, [f32; 2]>| {
        on_four_threads(|c| {
            library_layout_refresh::build(&mut rows(l).unwrap(), previous, "digest", c, i64::MAX)
        })
        .unwrap()
        .unwrap()
    };
    let built = build(&HashMap::new());
    stage("points", points(&built.points));
    let previous: HashMap<String, [f32; 2]> = built
        .points
        .iter()
        .map(|p| (p.track_id.clone(), [p.x, p.y]))
        .collect();
    let Some(snapshot) = &built.snapshot else {
        // Small enough to be laid out anew each time, from where the tracks were.
        stage("warm", points(&build(&previous).points));
        return out;
    };
    stage("state", fnv().bytes(&codec::encode(snapshot).unwrap()));
    // Every 90th track changes, the first ten go, thirty come.
    let mut moved = library(n + 30, 77, Kind::Clusters);
    let (mut audio, mut text) = ((*l.audio).clone(), (*l.text).clone());
    let mut ids: Vec<String> = l.ids[10..].to_vec();
    for (i, new) in moved.ids.iter().enumerate() {
        let id = if i >= n {
            ids.push(new.clone());
            new
        } else if i % 90 == 0 {
            &l.ids[i]
        } else {
            continue;
        };
        audio.insert(id.clone(), moved.audio[new].clone());
        text.insert(id.clone(), moved.text[new].clone());
    }
    moved = Library {
        ids,
        audio: Arc::new(audio),
        text: Arc::new(text),
    };
    let state = codec::read(codec::encode(snapshot).unwrap()).unwrap();
    let refreshed = on_four_threads(|c| {
        library_layout_refresh::refresh(
            &mut rows(&moved).unwrap(),
            &previous,
            &state,
            "digest",
            c,
            false,
            None,
        )
    })
    .unwrap()
    .expect("so few changes are a refresh");
    stage("refreshed", points(&refreshed.points));
    stage(
        "refreshed-state",
        fnv().bytes(&codec::encode(&refreshed.snapshot.unwrap()).unwrap()),
    );
    out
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

#[test]
fn a_small_librarys_map_is_the_same_on_every_machine() {
    compare(
        &stages(&library(600, 5, Kind::Clusters)),
        &[
            ("fingerprint", 0x3fbdb02dcc36b926),
            ("reduced", 0xbdbb8ebed76f56a2),
            ("p", 0x3536a22dff6eb0ff),
            ("y", 0xd571443c01b2200d),
            ("points", 0xeaeb32d17398156a),
            ("warm", 0x271bdddd271a8b65),
        ],
    );
}

#[test]
fn vectors_of_every_length_and_copies_give_the_same_map_on_every_machine() {
    compare(
        &stages(&library(300, 6, Kind::Scales)),
        &[
            ("fingerprint", 0xe074389a163a4676),
            ("reduced", 0x72549b63eacf7d3d),
            ("p", 0x5b9077736c19637e),
            ("y", 0x2ba4042845732536),
            ("points", 0x88f5e806b213ea8c),
            ("warm", 0x90f8a2d048fcea0a),
        ],
    );
    compare(
        &stages(&library(300, 6, Kind::Copies)),
        &[
            ("fingerprint", 0x09810bddc65a06e2),
            ("reduced", 0xe1c5d07881304539),
            ("p", 0xa61b5bac22856118),
            ("y", 0x0da7d218889afbbc),
            ("points", 0xf48b18bded17af71),
            ("warm", 0x521c47684eedfdc2),
        ],
    );
}

#[test]
fn a_large_librarys_map_and_its_refresh_are_the_same_on_every_machine() {
    // Just above the size where the approximate optimizer takes over.
    const N: usize = 2100;
    const { assert!(N > EXACT_MAX_TRACKS) };
    compare(
        &stages(&library(N, 1, Kind::Clusters)),
        &[
            ("fingerprint", 0x32b99f278074e942),
            ("reduced", 0x48c630c01964bafd),
            ("nb", 0x617489454ef632e7),
            ("sparse-p", 0x5073460312446024),
            ("bh-y", 0x348f1c19623b3c38),
            ("points", 0x55588faaf60da3a8),
            ("state", 0xced1308755a85a74),
            ("refreshed", 0x8f70d25a977fb99e),
            ("refreshed-state", 0xcbfb97396c231eb3),
        ],
    );
}
