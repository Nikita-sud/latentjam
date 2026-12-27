// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Time per query on a synthetic 10,000-track library. Ignored by default; run it in release:
//! `cargo test --release -p lj-search --test perf -- --ignored --nocapture`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lj_analysis::index::VectorTable;
use lj_analysis::text::{TextEncoder, TEXT_DIM};
use lj_search::lyrics::LyricSearchDocument;
use lj_search::meaning::{encode_query, nearest, SEMANTIC_CANDIDATE_LIMIT};
use lj_search::{run_search, Listens, Search, SearchIndex, SearchTrack};

const TRACKS: usize = 10_000;
const WORDS: [&str; 24] = [
    "silver",
    "moon",
    "night",
    "river",
    "fire",
    "dance",
    "golden",
    "heart",
    "city",
    "rain",
    "summer",
    "shadow",
    "light",
    "дорога",
    "звезда",
    "ночь",
    "corazón",
    "amour",
    "nuit",
    "sky",
    "dream",
    "road",
    "ocean",
    "wild",
];
const GENRES: [&str; 6] = ["Rock", "Jazz", "Folk", "Electronic", "Hip-Hop", "Classical"];

fn next(state: &mut u64) -> usize {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    (*state >> 33) as usize
}

fn library() -> Vec<SearchTrack> {
    let mut s = 7u64;
    (0..TRACKS)
        .map(|i| {
            let title = (0..1 + next(&mut s) % 3)
                .map(|_| WORDS[next(&mut s) % WORDS.len()])
                .collect::<Vec<_>>()
                .join(" ");
            SearchTrack {
                id: format!("t{i}"),
                title: Some(format!("{title} {i}")),
                artist: Some(format!("Artist {} & The {}", i % 700, WORDS[i % 24])),
                album: Some(format!("Album {}", i % 1200)),
                genre: Some(GENRES[i % GENRES.len()].to_owned()),
                year: Some(1960 + (i % 64) as i32),
                original_year: None,
            }
        })
        .collect()
}

fn lyrics(songs: &[SearchTrack]) -> HashMap<String, Arc<LyricSearchDocument>> {
    let mut s = 11u64;
    songs
        .iter()
        .enumerate()
        .filter(|(i, _)| i % 3 == 0)
        .map(|(_, t)| {
            let text = (0..200)
                .map(|_| WORDS[next(&mut s) % WORDS.len()])
                .collect::<Vec<_>>()
                .join(" ");
            (
                t.id.clone(),
                Arc::new(LyricSearchDocument::build(&text).unwrap()),
            )
        })
        .collect()
}

fn median(mut times: Vec<Duration>) -> Duration {
    times.sort();
    times[times.len() / 2]
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

#[test]
#[ignore = "a timing, run in release with --ignored --nocapture"]
fn time_per_query_on_ten_thousand_tracks() {
    let songs = library();
    let started = Instant::now();
    let index = SearchIndex::build(songs.clone());
    let build = started.elapsed();
    let documents = lyrics(&songs);
    let stats: HashMap<String, Listens> = (0..TRACKS)
        .step_by(7)
        .map(|i| {
            (
                format!("t{i}"),
                Listens {
                    listens: (i % 40) as i32,
                    last_listened_at_ms: 1_700_000_000_000 - i as i64 * 3_600_000,
                },
            )
        })
        .collect();
    let alias = |_: &str, _: Option<&str>| false;
    let queries = [
        "s",
        "si",
        "silver",
        "silver moon",
        "artist 42",
        "phonk",
        "ночь",
        "nochʹ",
        "rock 80s",
        "golden 1985",
        "the wild",
        "xyzzy",
        "p",
        "philadelp",
    ];
    let reps = 15;

    println!("index build: {:.2} ms for {TRACKS} tracks", ms(build));
    let empty: HashMap<String, Arc<LyricSearchDocument>> = HashMap::new();
    for (label, docs) in [
        ("text only", &empty),
        ("text + lyrics (1/3 with lyrics)", &documents),
    ] {
        let mut all = Vec::new();
        for q in queries {
            let mut times = Vec::new();
            for _ in 0..reps {
                let search = Search {
                    stats: Some(&stats),
                    now_ms: 1_700_000_000_000,
                    alias_matches: Some(&alias),
                    ..Search::default()
                };
                let started = Instant::now();
                let out = run_search(&index, docs, q, &search).unwrap();
                times.push(started.elapsed());
                std::hint::black_box(out);
            }
            let m = median(times);
            all.push(m);
            println!("  {label:32} {q:14} {:7.3} ms", ms(m));
        }
        println!(
            "{label}: median {:.3} ms, worst {:.3} ms",
            ms(median(all.clone())),
            ms(*all.iter().max().unwrap())
        );
    }

    // The meaning part: the model on the query, the nearest of 10k text rows, then the fusion.
    let dir = lj_analysis::assets::models_dir();
    let started = Instant::now();
    let encoder = TextEncoder::new(
        &std::fs::read(dir.join(lj_analysis::assets::TEXT_MODEL)).unwrap(),
        &std::fs::read_to_string(dir.join(lj_analysis::assets::TEXT_VOCAB)).unwrap(),
    )
    .unwrap();
    let load = started.elapsed();
    let started = Instant::now();
    std::hint::black_box(encode_query(&encoder, "first query").unwrap());
    println!(
        "model load {:.2} ms, first encode {:.3} ms",
        ms(load),
        ms(started.elapsed())
    );
    let mut table = VectorTable::new(TEXT_DIM, false);
    let mut s = 3u64;
    for t in &songs {
        let v: Vec<f32> = (0..TEXT_DIM)
            .map(|_| (next(&mut s) % 2000) as f32 / 1000.0 - 1.0)
            .collect();
        table.upsert(&t.id, &v).unwrap();
    }
    let none = HashSet::new();
    let (mut enc, mut near, mut fuse) = (Vec::new(), Vec::new(), Vec::new());
    for q in [
        "silver moon",
        "energetic rock",
        "calm piano at night",
        "80s",
    ] {
        for _ in 0..reps {
            let started = Instant::now();
            let vector = encode_query(&encoder, q).unwrap();
            enc.push(started.elapsed());
            let started = Instant::now();
            let candidates = nearest(&table, &vector, SEMANTIC_CANDIDATE_LIMIT, &none);
            near.push(started.elapsed());
            let search = Search {
                semantic: &candidates,
                stats: Some(&stats),
                now_ms: 1_700_000_000_000,
                ..Search::default()
            };
            let started = Instant::now();
            let out = run_search(&index, &documents, q, &search).unwrap();
            fuse.push(started.elapsed());
            std::hint::black_box(out);
        }
    }
    println!(
        "meaning: model encode median {:.3} ms (worst {:.3}), nearest 200 of {TRACKS} median {:.3} ms, \
         search with the candidates (text + lyrics + gate + fusion) median {:.3} ms",
        ms(median(enc.clone())),
        ms(*enc.iter().max().unwrap()),
        ms(median(near)),
        ms(median(fuse))
    );
}
