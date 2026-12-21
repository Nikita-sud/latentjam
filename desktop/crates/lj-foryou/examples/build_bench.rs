// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! How long one For You page takes to build (`lj_foryou::build`) on a synthetic library and
//! listening history (no listener's data): measurement only.
//!
//! ```text
//! build_bench <tracks> [reps]
//! ```
//!
//! The library has `<tracks>` tracks over tracks/12 artists and tracks/10 albums; the history
//! has played a third of them (4,000 recent events, the page's own limit), spread over 400
//! days. No worlds (the map's regions are measured by `lj-smart-service`'s `map_measure`).

use std::sync::Arc;
use std::time::Instant;

use lj_foryou::{BuildOptions, Stats};
use lj_history::types::{ListenEvent, TrackStats};
use lj_smart::TrackDescriptor;

const NOW: i64 = 1_800_000_000_000;
const DAY: i64 = 24 * 60 * 60 * 1000;
const HOUR: i64 = 60 * 60 * 1000;

fn utc_day(at: i64) -> i64 {
    at.div_euclid(DAY)
}

fn utc_hour(at: i64) -> i32 {
    (at.rem_euclid(DAY) / HOUR) as i32
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let n: usize = args.get(1).and_then(|a| a.parse().ok()).unwrap_or(3000);
    let reps: usize = args.get(2).and_then(|a| a.parse().ok()).unwrap_or(15);
    let library: Vec<TrackDescriptor> = (0..n)
        .map(|i| TrackDescriptor {
            title: Some(format!("Title {i}")),
            artist: Some(format!("Artist {}", i % (n / 12).max(1))),
            album: Some(format!("Album {}", i % (n / 10).max(1))),
            genre: Some(["Rock", "Jazz", "Electronic", "Folk"][i % 4].to_string()),
            year: Some(1970 + (i % 50) as i32),
            added_at_ms: Some(NOW - (i as i64 % 900) * DAY),
            duration_ms: Some(200_000),
            ..TrackDescriptor::new(format!("t{i}"))
        })
        .collect();
    let mut s = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s
    };
    let stats: Stats = (0..n)
        .filter(|i| i % 3 == 0)
        .map(|i| {
            let plays = 1 + (next() % 30) as i32;
            let last = NOW - (next() % 400) as i64 * DAY - (next() % 24) as i64 * HOUR;
            (
                Arc::from(format!("t{i}").as_str()),
                TrackStats::new(plays, plays - plays / 4, plays / 5, 0, last),
            )
        })
        .collect();
    let played: Vec<&Arc<str>> = stats.keys().collect();
    let mut events: Vec<Arc<ListenEvent>> = (0..4000)
        .map(|k| {
            let id = played[(next() as usize) % played.len()];
            let at = NOW - (4000 - k) as i64 * 2 * HOUR;
            let done = next() % 4 != 0;
            Arc::new(ListenEvent::new(
                id.to_string(),
                at,
                if done { 200_000 } else { 20_000 },
                Some(200_000),
                done,
                !done,
            ))
        })
        .collect();
    events.sort_by_key(|e| e.started_at_ms);
    let o = BuildOptions::new(&utc_hour, &utc_day);
    let mut times = Vec::new();
    let mut sections = 0;
    for _ in 0..reps {
        let t = Instant::now();
        let page = lj_foryou::build(&library, &stats, &events, NOW, &o);
        times.push(t.elapsed().as_secs_f64() * 1e3);
        sections = page.sections.len();
    }
    let first = times[0];
    times.sort_by(|a, b| a.total_cmp(b));
    println!(
        "for you build, {n} tracks, {} played, {} events: {sections} sections; first {first:.2} ms, median {:.2} ms, min {:.2}, max {:.2}",
        stats.len(),
        events.len(),
        times[times.len() / 2],
        times[0],
        times[times.len() - 1]
    );
}
