// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Exact-bit digests and times of every stage of the map's layout, over synthetic libraries:
//! `map_digest <threads> [digest] [small|1000|2000|3000|10000 ...]`.
//!
//! Standard output gets one line per case and stage (`case stage fnv64`) and nothing that depends
//! on the machine or the thread count, so two builds, or two thread counts, are compared with
//! `diff`. Standard error gets the stages' wall times. With `digest`, the warm start and the
//! refresh run as well (slower, for comparisons rather than for times). Vectors are made up from a
//! seeded generator; no listener's library is read.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use lj_map::kt::barnes_hut_tsne as bh;
use lj_map::kt::layout_progress::{no_progress, Control};
use lj_map::kt::library_layout::{LayoutPoint, COMPONENTS, EXACT_MAX_TRACKS};
use lj_map::kt::library_vector_fusion as fusion;
use lj_map::kt::library_vector_rows::{rows_from_indexes, LibraryVectorRows, SharedIndex};
use lj_map::kt::map_refresh_state::map_refresh_state_codec as codec;
use lj_map::kt::quad_tree::QuadTree;
use lj_map::kt::workers::Workers;
use lj_map::kt::{library_layout_refresh, library_layout_store, sampled_tsne, tsne};

const AUDIO: usize = 960;
const TEXT: usize = 384;
const SEED: i32 = 0x1A_7E27;

fn on_threads<R>(threads: usize, run: impl FnOnce(&mut Control) -> R) -> R {
    let mut active = || true;
    let mut progress = no_progress;
    let mut control = Control::new(&mut active, &mut progress).with_workers(Workers {
        most: threads,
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
    Identical,
    /// Every vector ten times over.
    Copies,
    /// Vectors about 1e-4 and 1e15 long, some with one modality only.
    Scales,
    AudioOnly,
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
        }
        let lone = kind == Kind::Scales && i % 11 == 0;
        if !(lone && i % 2 == 0) {
            audio.insert(id.clone(), a);
        }
        if kind != Kind::AudioOnly && !(lone && i % 2 == 1) {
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

struct Report {
    case: String,
    started: Instant,
}

impl Report {
    fn stage(&mut self, stage: &str, digest: Fnv) {
        println!("{} {stage} {:016x}", self.case, digest.0);
    }
    fn timed<R>(&mut self, stage: &str, run: impl FnOnce() -> R) -> R {
        self.started = Instant::now();
        let r = run();
        let ms = self.started.elapsed().as_secs_f64() * 1e3;
        eprintln!("{},{stage},{ms:.2}", self.case);
        r
    }
}

fn run(case: &str, l: &Library, threads: usize, full: bool) {
    let mut out = Report {
        case: case.to_string(),
        started: Instant::now(),
    };
    let Some(mut source) = out.timed("coverage", || rows(l)) else {
        println!("{case} rows none");
        return;
    };
    out.stage(
        "fingerprint",
        fnv().bytes(&source.fingerprint().to_le_bytes()),
    );
    if let Some(space) = fusion::build(&l.ids, &*l.audio, Some(&*l.text), AUDIO, TEXT) {
        out.stage("space", fnv().floats(space.peek_rows()));
    }
    let (n, dim) = (source.size(), source.dim());

    if n >= 3 {
        let mut read = |row: usize, to: &mut [f32]| source.read(row, to);
        let reduced = out
            .timed("reduce-serial-reads", || {
                on_threads(threads, |c| {
                    sampled_tsne::reduce(&mut read, n, dim, None, COMPONENTS, SEED, None, c)
                })
            })
            .unwrap();
        out.stage("reduced", fnv().floats(&reduced));
        let k = reduced.len() / n;
        if n <= EXACT_MAX_TRACKS {
            let p = out.timed("affinities", || {
                on_threads(threads, |c| tsne::affinities_with(&reduced, n, k, c))
            });
            out.stage("p", fnv().floats(&p));
            let y = out.timed("embed-exact", || {
                on_threads(threads, |c| tsne::embed_with(&reduced, n, k, SEED, None, c))
            });
            out.stage("y", fnv().floats(&y));
        }
        // Both optimizers at every small size: the approximate one takes over above 2,000 tracks.
        if n > EXACT_MAX_TRACKS || full {
            let kk = bh::NEIGHBORS.min(n - 1);
            let nb = out
                .timed("neighbours", || {
                    on_threads(threads, |c| {
                        bh::nearest_neighbours_with(&reduced, n, k, kk, c)
                    })
                })
                .unwrap();
            out.stage("nb", fnv().ints(&nb.index).floats(&nb.distance));
            let p = out
                .timed("bandwidths", || {
                    on_threads(threads, |c| bh::joint_probabilities_with(&nb, n, kk, c))
                })
                .unwrap();
            let start: Vec<i32> = p.start.iter().map(|&s| s as i32).collect();
            out.stage(
                "sparse-p",
                fnv().ints(&start).ints(&p.column).floats(&p.value),
            );
            let mut y = tsne::initial_positions(n, SEED, None);
            out.timed("optimize", || {
                on_threads(threads, |c| bh::optimize(&p, n, &mut y, c, 1000, 250, 0))
            });
            out.stage("bh-y", fnv().floats(&y));
        }
    }

    // The app's path, whole: the points, the cache entries and the refresh state's bytes.
    let build = |l: &Library, previous: &HashMap<String, [f32; 2]>| {
        on_threads(threads, |c| {
            library_layout_refresh::build(&mut rows(l).unwrap(), previous, "digest", c, i64::MAX)
        })
        .unwrap()
        .unwrap()
    };
    let built = out.timed("build", || build(l, &HashMap::new()));
    out.stage("points", points(&built.points));
    let entries = library_layout_store::layout_entries(&built.points, Some(source.fingerprint()));
    let mut h = fnv();
    for (key, value) in entries.unwrap() {
        h = h.bytes(key.as_bytes()).floats(&value);
    }
    out.stage("cache", h);
    if let Some(s) = &built.snapshot {
        out.stage("state", fnv().bytes(&codec::encode(s).unwrap()));
    }
    if !full {
        return;
    }
    let previous: HashMap<String, [f32; 2]> = built
        .points
        .iter()
        .map(|p| (p.track_id.clone(), [p.x, p.y]))
        .collect();
    let warm = build(l, &previous);
    out.stage("warm", points(&warm.points));
    if let Some(snapshot) = &built.snapshot {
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
        let refreshed = out
            .timed("refresh", || {
                on_threads(threads, |c| {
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
            })
            .unwrap();
        match refreshed {
            Some(r) => {
                out.stage("refreshed", points(&r.points));
                out.stage(
                    "refreshed-state",
                    fnv().bytes(&codec::encode(&r.snapshot.unwrap()).unwrap()),
                );
            }
            None => println!("{case} refreshed none"),
        }
    }
}

/// The optimizer's own edges: positions that coincide, overflow or vanish.
fn trees(threads: usize) {
    let mut random = Random(99);
    for n in [1usize, 2, 3, 5, 64, 700, 3000] {
        for (name, scale, distinct) in [
            ("plain", 1.0f32, n),
            ("copies", 1.0, n.div_ceil(7)),
            ("one", 3.0, 1),
            ("tiny", 1e-30, n),
            ("huge", 1e18, n),
            ("max", 1e38, n),
            ("near", 1.0, 0),
            ("zero", 0.0, n),
        ] {
            let seeds: Vec<[f32; 2]> = (0..distinct)
                .map(|_| [random.bell() * scale, random.bell() * scale])
                .collect();
            let y: Vec<f32> = (0..n)
                .flat_map(|i| match distinct {
                    // Neighbouring floats: cells smaller than the rounding of a position.
                    0 => [
                        f32::from_bits(50f32.to_bits() + (i % 5) as u32),
                        f32::from_bits(50f32.to_bits() + (i % 3) as u32),
                    ],
                    d => seeds[i * 31 % d],
                })
                .collect();
            let mut tree = QuadTree::new(n);
            tree.build(&y);
            let mut force = vec![0.0f32; n * 2];
            let mut h = fnv();
            for i in 0..n {
                let r = tree.repel(i);
                (force[i * 2], force[i * 2 + 1]) = (r.x, r.y);
                h = h.bytes(&f64::from(r.z).to_bits().to_le_bytes());
            }
            println!("tree-{n}-{name} repel {:016x}", h.floats(&force).0);
            // A ring of affinities, uneven rows.
            let mut p = bh::SparseAffinities {
                start: vec![0],
                column: Vec::new(),
                value: Vec::new(),
            };
            for i in 0..n {
                for step in 1..=(i * 7 % 23).min(n - 1) {
                    p.column.push(((i + step) % n) as i32);
                    p.value.push(random.next().abs() / n as f32);
                }
                p.start.push(p.column.len());
            }
            let mut y = y;
            on_threads(threads, |c| bh::optimize(&p, n, &mut y, c, 40, 10, 240));
            println!("tree-{n}-{name} optimize {:016x}", fnv().floats(&y).0);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let threads: usize = args.first().and_then(|a| a.parse().ok()).unwrap_or(1);
    let full = args.iter().any(|a| a == "digest");
    for what in args.iter().skip(1) {
        match what.as_str() {
            "digest" => {}
            "small" => {
                trees(threads);
                for n in [0usize, 1, 2, 3, 4, 5, 17, 61, 62, 255, 256, 257, 600] {
                    let l = library(n, 5, Kind::Clusters);
                    run(&format!("n{n}"), &l, threads, full);
                }
                for (name, kind) in [
                    ("identical", Kind::Identical),
                    ("copies", Kind::Copies),
                    ("scales", Kind::Scales),
                    ("audio", Kind::AudioOnly),
                ] {
                    for n in [5usize, 300, 2001] {
                        run(&format!("{name}{n}"), &library(n, 6, kind), threads, full);
                    }
                }
            }
            n => {
                let n: usize = n.parse().expect("a size");
                for seed in if full { 1..3 } else { 1..2 } {
                    let l = library(n, seed, Kind::Clusters);
                    run(&format!("{n}/{seed}"), &l, threads, full);
                }
            }
        }
    }
}
