// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Throughput, memory and CPU of a background pass over a folder of audio files.
//!
//! ```text
//! cargo run --release -p lj-analysis --example analysis_bench -- <folder> <workers|auto> [playback]
//! ```
//!
//! Every file in the folder becomes a track (duration from its decoder). The pass starts on an
//! empty data folder in the system temp folder. With `playback`, the pass runs throttled as while
//! music plays. Prints tracks per minute, and on Linux the peak resident memory (`VmHWM`) and the
//! process's CPU use (user + system time over wall time, in cores).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use lj_analysis::audio::decode::probe_duration_ms;
use lj_analysis::library::{Library, Track};
use lj_analysis::scheduler::{default_workers, Analyzer, Models, Options};

fn proc_status(key: &str) -> Option<String> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    s.lines()
        .find(|l| l.starts_with(key))
        .map(|l| l[key.len()..].trim().to_string())
}

/// User + system CPU seconds of this process (Linux).
fn cpu_seconds() -> Option<f64> {
    let s = std::fs::read_to_string("/proc/self/stat").ok()?;
    let after = &s[s.rfind(')')? + 2..];
    let f: Vec<&str> = after.split(' ').collect();
    let ticks: f64 = f.get(11)?.parse::<f64>().ok()? + f.get(12)?.parse::<f64>().ok()?;
    Some(ticks / 100.0)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: analysis_bench <folder> <workers|auto> [playback]");
        std::process::exit(2);
    }
    let folder = PathBuf::from(&args[1]);
    let workers = if args[2] == "auto" {
        default_workers()
    } else {
        args[2].parse().expect("a worker count")
    };
    let playback = args.get(3).is_some_and(|a| a == "playback");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&folder)
        .expect("the folder")
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    let tracks: Vec<Track> = files
        .iter()
        .enumerate()
        .map(|(i, p)| Track {
            id: format!("t{i}"),
            duration_ms: probe_duration_ms(p).ok().flatten().map(|d| d as i64),
            path: Some(p.clone()),
            source_revision: Some("1".into()),
            title: p.file_stem().map(|s| s.to_string_lossy().into_owned()),
            genre: Some("Electronic".into()),
            year: Some(2020),
            ..Track::default()
        })
        .collect();
    let models = Models::load(&lj_analysis::assets::models_dir()).expect("models");
    let data = std::env::temp_dir().join(format!("lj-analysis-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let library = Arc::new(Mutex::new(Library::open_dir(&data)));
    let rss_before = proc_status("VmRSS:");
    let cpu0 = cpu_seconds();
    let started = Instant::now();
    let pass = Analyzer::start(
        Arc::clone(&library),
        models,
        tracks.clone(),
        Options {
            workers,
            ..Options::default()
        },
    );
    if playback {
        pass.set_playback_active(true);
    }
    let progress = pass.wait();
    let wall = started.elapsed().as_secs_f64();
    let cpu = cpu0.zip(cpu_seconds()).map(|(a, b)| b - a);
    let _ = std::fs::remove_dir_all(&data);
    println!(
        "tracks={} workers={workers} playback={playback} indexed={} failed={} wall_s={wall:.1} tracks_per_min={:.1} cpu_cores={} rss_before={} peak_rss={}",
        tracks.len(),
        progress.indexed,
        progress.failed,
        progress.indexed as f64 / wall * 60.0,
        cpu.map_or("n/a".into(), |c| format!("{:.2}", c / wall)),
        rss_before.unwrap_or_else(|| "n/a".into()),
        proc_status("VmHWM:").unwrap_or_else(|| "n/a".into()),
    );
    for (id, e) in progress.errors.iter().take(5) {
        println!("  failed {id}: {e}");
    }
}
