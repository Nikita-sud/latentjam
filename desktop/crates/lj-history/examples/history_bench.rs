// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Measures the history on a large log: `history_bench <lines> <phase>`, phase `write` (creates the
//! log in the temp directory), `load` (parses it), `stats` (load + normalize + overview + insights)
//! or `all`. Peak memory is read from outside (for example `/usr/bin/time -v`).

use std::collections::HashMap;
use std::io::Write;
use std::time::Instant;

use lj_history::files::FileHistoryStore;
use lj_history::history::ListeningHistory;
use lj_history::insights::{self, InsightsOptions};
use lj_history::overview::{self, OverviewOptions};
use lj_history::time::utc_time_point;
use lj_history::types::{ListenEvent, ListenOrigin, ListenStart, TrackDescriptor, TrackId};

const TRACKS: usize = 10_000;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let lines: usize = args
        .get(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(1_000_000);
    let phase = args.get(2).map(String::as_str).unwrap_or("all");
    let path = std::env::temp_dir().join(format!("lj-history-bench-{lines}.log"));
    let now = 1_600_000_000_000i64 + lines as i64 * 150_000;

    if phase == "write" || phase == "all" {
        let started = Instant::now();
        let file = std::fs::File::create(&path).expect("create");
        let mut out = std::io::BufWriter::new(file);
        let mut state = 0x2545_f491u64;
        for i in 0..lines {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let track = (state % TRACKS as u64) as usize;
            let skipped = state.is_multiple_of(5);
            let event = ListenEvent::new(
                format!(
                    "/music/artist {}/album {}/track {track}.flac",
                    track % 700,
                    track % 900
                ),
                1_600_000_000_000 + i as i64 * 150_000,
                if skipped { 9_000 } else { 200_000 },
                Some(210_000),
                !skipped,
                skipped,
            )
            .with_shuffle_mode(if state.is_multiple_of(3) {
                "SMART"
            } else {
                "OFF"
            })
            .with_listened_ms(if skipped { 9_000 } else { 200_000 })
            .with_origin(ListenOrigin::of_start(
                ListenStart::ALL[(state % 6) as usize],
            ));
            writeln!(out, "{}", event.serialize()).expect("write");
        }
        out.flush().expect("flush");
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        println!(
            "write: {lines} lines, {size} bytes, {:?}",
            started.elapsed()
        );
    }
    if phase == "load" || phase == "stats" || phase == "all" {
        let started = Instant::now();
        let history = ListeningHistory::new(FileHistoryStore::new(&path));
        let events = history.all_events().expect("load");
        let tracks = history.stats().expect("stats").len();
        println!(
            "load: {} events, {tracks} tracks, {:?}",
            events.len(),
            started.elapsed()
        );
        if phase != "load" {
            let catalog: HashMap<TrackId, TrackDescriptor> = (0..TRACKS)
                .map(|t| {
                    let id = TrackId::new(format!(
                        "/music/artist {}/album {}/track {t}.flac",
                        t % 700,
                        t % 900
                    ));
                    let mut d = TrackDescriptor::new(id.clone())
                        .with_artist(&format!("Artist {}", t % 700));
                    d.album = Some(format!("Album {}", t % 900));
                    d.genre = Some(format!("Genre {}", t % 30));
                    d.year = Some(1960 + (t % 60) as i32);
                    (id, d)
                })
                .collect();
            let started = Instant::now();
            let normalized = lj_history::normalize(&events, now);
            println!(
                "normalize: {} listens, {:?}",
                normalized.len(),
                started.elapsed()
            );
            let started = Instant::now();
            let artist_of = |id: &TrackId| catalog.get(id).and_then(|d| d.artist.clone());
            let summary = overview::summarize(
                &normalized.events,
                &artist_of,
                Some(now - 30 * 86_400_000),
                now,
                &OverviewOptions::new(&utc_time_point),
            );
            println!(
                "overview (30 days): {} plays, {:?}",
                summary.plays,
                started.elapsed()
            );
            let options = InsightsOptions::new(&utc_time_point);
            let started = Instant::now();
            let habits = insights::habits(&normalized, &catalog, TRACKS as i32, now, &options);
            println!(
                "habits: {} repeat rows, {:?}",
                habits.on_repeat.len(),
                started.elapsed()
            );
            let started = Instant::now();
            let period = insights::period(&normalized, &catalog, None, now, &options);
            println!(
                "period (all time): {} artists, {:?}",
                period.played_artists,
                started.elapsed()
            );
        }
    }
}
