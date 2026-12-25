// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The time from SMART started on a song that is not analysed yet to its first pick, with the
//! real analysis process and models: no process running, one just used, and one in the middle of a
//! pass.
//!
//! ```text
//! seed_bench <songs> <rows> <data>   <songs>: a folder of at least 24 audio files; <rows>: how
//!                                    many made-up analysed songs stand beside them; <data>: a
//!                                    folder for the stores, emptied first
//! ```

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lj_analysis::identity::{audio_vector_identity, token_of};
use lj_analysis::library::Stores;
use lj_analysis::store::{Snapshot, StoredRow};
use lj_app_analysis::{Analysis, Config, State};
use lj_player::{Command, SmartRequest, TrackDescriptor as Row, TrackId};
use lj_smart_service::descriptor::smart_descriptor;
use lj_smart_service::{ServiceConfig, SmartService};

const PRESSES: usize = 6;

fn track(path: PathBuf, i: usize) -> lj_core::Track {
    let meta = std::fs::metadata(&path).ok();
    lj_core::Track {
        id: lj_core::track_key(&path),
        path,
        title: format!("Song {i}"),
        artists: vec![format!("Artist {}", i % 400)],
        credit: None,
        album: None,
        album_artist: None,
        track_number: None,
        disc_number: None,
        year: Some(1990 + (i % 30) as i32),
        original_year: None,
        genre: Some(["Rock", "Jazz", "Folk"][i % 3].to_string()),
        duration_ms: 240_000,
        file_size: meta.map_or(3_000_000, |m| m.len()),
        mtime_ms: 1_700_000_000_000,
        added_ms: 1_700_000_000_000,
    }
}

fn vector(i: usize) -> Vec<f32> {
    let mut x = (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (0..lj_smart::snapshot::AUDIO_DIM)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 40) as f32 / (1u64 << 23) as f32 - 1.0
        })
        .collect()
}

fn write_rows(data: &Path, tracks: &[lj_core::Track]) {
    let rows = tracks.iter().enumerate().map(|(i, t)| {
        let d = smart_descriptor(t);
        let identity = audio_vector_identity(
            d.audio_uri.as_deref(),
            d.duration_ms,
            d.source_revision.as_deref(),
        );
        StoredRow {
            id: d.id,
            vector: vector(i),
            identity: Some(token_of(&identity)),
        }
    });
    let snapshot = Snapshot {
        rows: rows.collect(),
        failed: Vec::new(),
    };
    Stores::in_dir(data)
        .audio
        .save_snapshot(lj_analysis::audio::AUDIO_MODEL_VERSION, &snapshot)
        .unwrap();
}

struct Bench {
    service: SmartService,
    player: Receiver<Command>,
    token: u64,
}

impl Bench {
    fn press(&mut self, what: &str, seed: &lj_core::Track) {
        self.token += 1;
        let id = TrackId(seed.id.0.clone());
        let begun = Instant::now();
        self.service.planner().plan(SmartRequest {
            token: self.token,
            seed: Row::new(id.clone()),
            recent_ids: Vec::new(),
            queued: [id].into(),
            removed: HashSet::new(),
            pool: None,
            may_continue: false,
            taken: None,
        });
        loop {
            match self.player.recv().unwrap() {
                Command::SmartAnswer(a) if a.token == self.token => break,
                _ => {}
            }
        }
        println!(
            "{what}\t{:.0} ms\t{:?}",
            begun.elapsed().as_secs_f64() * 1e3,
            self.service.status().last_label
        );
    }
}

fn main() {
    if std::env::args().any(|a| a == lj_app_analysis::WORKER_ARG) {
        lj_app_analysis::worker_main();
        return;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [songs, rows, data] = &args[..] else {
        eprintln!("seed_bench <songs> <rows> <data>");
        std::process::exit(2);
    };
    let (rows, data): (usize, PathBuf) = (rows.parse().unwrap(), data.into());
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(&data).unwrap();
    let mut files: Vec<PathBuf> = std::fs::read_dir(songs)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    let real: Vec<_> = (files.into_iter().enumerate())
        .map(|(i, p)| track(p, rows + i))
        .collect();
    assert!(real.len() >= 4 * PRESSES, "too few songs");
    let mut tracks: Vec<_> = (0..rows)
        .map(|i| track(PathBuf::from(format!("/made-up/{i}.flac")), i))
        .collect();
    write_rows(&data, &tracks);
    tracks.extend(real.iter().cloned());

    let analysis = Arc::new(Analysis::start(Config {
        models_dir: Some(lj_analysis::assets::models_dir()),
        power: Box::new(|| None),
        // The app's minute would make the runs long.
        linger: Duration::from_secs(1),
        ..Config::for_app(data.clone())
    }));
    let service = SmartService::start(ServiceConfig::new(data));
    let (tx, player) = mpsc::channel();
    service.connect(tx);
    let first = Arc::clone(&analysis);
    service.connect_analysis(Arc::new(move |t, reply| first.analyse_first(t, reply)));
    service.set_library(tracks.clone().into(), HashSet::new(), true);
    while !service.status().loaded {
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut bench = Bench {
        service,
        player,
        token: 0,
    };
    // The engine's own first plan is not part of the wait.
    bench.press("an analysed song, the first plan", &tracks[0]);
    bench.press("an analysed song", &tracks[1]);
    for pair in real[..2 * PRESSES].chunks(2) {
        bench.press("no process", &pair[0]);
        bench.press("a process just used", &pair[1]);
        // The process ends.
        std::thread::sleep(Duration::from_secs(4));
    }
    analysis.set_playing(true);
    analysis.set_library(tracks.into(), [], true);
    let done = analysis.status().done;
    while analysis.status().state != State::Running || analysis.status().done < done.max(rows) + 1 {
        std::thread::sleep(Duration::from_millis(5));
    }
    for seed in real.iter().rev().take(PRESSES) {
        bench.press("mid-pass", seed);
    }
    let s = analysis.status();
    println!("the pass then: {} of {}, {:?}", s.done, s.total, s.state);
    bench.service.shutdown();
    analysis.shutdown();
}
