// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The analysis process can be ended at any moment (the app quits and it does not finish in
//! time, a decoder aborts it, the system kills it). The analysis files must then hold what the
//! last save held: never half a file. This test runs itself as a child that analyses (fake
//! vectors, saved after every few tracks, as the real pass saves every 30 s), ends it with a
//! kill at varied moments, and reopens the files each time.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use lj_analysis::audio::EMBEDDING_DIM;
use lj_analysis::library::{Library, Track, TrackOutcome};

const CHILD_ENV: &str = "LJ_KILL_TEST_DIR";
const TRACKS: usize = 400;

fn tracks() -> Vec<Track> {
    (0..TRACKS)
        .map(|i| Track {
            id: format!("/music/t{i:04}.flac"),
            path: Some(PathBuf::from(format!("/music/t{i:04}.flac"))),
            duration_ms: Some(200_000),
            source_revision: Some(format!("desktop-file-v1:{i}:1")),
            title: Some(format!("Track {i}")),
            artist: Some("Artist".into()),
            artists: vec!["Artist".into()],
            genre: None,
            year: None,
            original_year: None,
            language: None,
        })
        .collect()
}

fn vector(i: usize) -> Vec<f32> {
    (0..EMBEDDING_DIM)
        .map(|k| ((i * 31 + k * 7) % 101) as f32 / 101.0 + 0.01)
        .collect()
}

/// The child: analyses what is missing, saving after every 3 tracks, until killed or done.
fn child(dir: &Path) {
    let all = tracks();
    let mut lib = Library::open_dir(dir);
    let plan = lib.plan(&all);
    for (n, t) in plan.to_embed.iter().enumerate() {
        let i: usize = t.id[8..12].parse().unwrap();
        let outcome = lib.install(t, Ok(vector(i)));
        assert_eq!(outcome, Some(TrackOutcome::Indexed));
        if n % 3 == 2 {
            lib.persist().expect("save");
        }
    }
    lib.persist().expect("save");
}

#[test]
fn the_files_survive_a_kill_at_any_moment() {
    if let Some(dir) = std::env::var_os(CHILD_ENV) {
        child(Path::new(&dir));
        return;
    }
    let dir = std::env::temp_dir().join(format!("lj-kill-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let exe = std::env::current_exe().unwrap();
    let all = tracks();
    let mut last = 0usize;
    let mut kills = 0;
    let mut rows = Vec::new();
    // Varied moments: a pseudo-random delay per round (no clock seed: reproducible).
    let mut seed = 0x9E37_79B9u32;
    for _round in 0..40 {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let delay = Duration::from_micros(u64::from(seed % 40_000) + 2_000);
        let mut child = Command::new(&exe)
            .args([
                "--exact",
                "the_files_survive_a_kill_at_any_moment",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_ENV, &dir)
            .spawn()
            .unwrap();
        let start = Instant::now();
        let mut finished = false;
        while start.elapsed() < delay {
            if child.try_wait().unwrap().is_some() {
                finished = true;
                break;
            }
            std::thread::sleep(Duration::from_micros(200));
        }
        if !finished {
            let _ = child.kill();
            kills += 1;
        }
        let status = child.wait().unwrap();
        // Reopened after every end: whole, and never fewer rows than before.
        let lib = Library::open_dir(&dir);
        assert!(
            !lib.audio_restore_failed(),
            "round {_round}: the store did not open"
        );
        let n = lib.counts()[0];
        assert!(n >= last, "round {_round}: {n} rows after {last}");
        for id in lib.audio_ids() {
            let i: usize = id[8..12].parse().unwrap();
            // Stored normalised: the same direction as written.
            let got = lib.audio_vector(&id).expect("a listed row has a vector");
            let want = vector(i);
            let dot: f32 = got.iter().zip(&want).map(|(a, b)| a * b).sum();
            let norm = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
            let cos = dot / (norm(&got) * norm(&want));
            assert!(cos > 0.9999, "round {_round}: {id} differs ({cos})");
        }
        last = n;
        rows.push(n);
        if finished {
            assert!(status.success());
            break;
        }
    }
    eprintln!("{kills} kills; rows after each end: {rows:?}");
    assert!(
        kills >= 3,
        "only {kills} kills: the child finished too fast to test anything"
    );
    // Finished without a kill: everything is there, and nothing stored is analysed again.
    let status = Command::new(&exe)
        .args([
            "--exact",
            "the_files_survive_a_kill_at_any_moment",
            "--test-threads=1",
        ])
        .env(CHILD_ENV, &dir)
        .status()
        .unwrap();
    assert!(status.success());
    let mut lib = Library::open_dir(&dir);
    assert_eq!(lib.counts()[0], TRACKS);
    assert!(lib.plan(&all).to_embed.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
