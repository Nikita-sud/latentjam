// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! How long the finder takes over a synthetic 10,000-track library of 960-dimensional audio rows
//! (the SMART audio index's size), with 200 pairs of copies among them. Run with `--release` for
//! the figure that matters; the bound in a debug build is only a guard against a runaway.

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use lj_backup::dismissals::Exclusions;
use lj_duplicates::scan::{find_audio_duplicates, Gatherers};
use lj_duplicates::ReleaseParts;

const TRACKS: usize = 10_000;
const DIM: usize = 960;
const COPIES: usize = 200;

struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 40) as f32 / (1u64 << 24) as f32) - 0.5
    }
}

fn unit(row: Vec<f32>) -> Vec<f32> {
    let norm = row.iter().map(|v| v * v).sum::<f32>().sqrt();
    row.into_iter().map(|v| v / norm).collect()
}

#[test]
fn ten_thousand_tracks_are_scanned_in_reasonable_time() {
    let mut random = Lcg(7);
    let mut vectors: HashMap<String, Vec<f32>> = HashMap::with_capacity(TRACKS);
    let mut durations: HashMap<String, i64> = HashMap::with_capacity(TRACKS);
    for index in 0..TRACKS - COPIES {
        let row = unit((0..DIM).map(|_| random.next()).collect());
        let id = format!("/music/artist-{}/track-{index:05}.flac", index % 300);
        // Popular-music lengths, two to seven minutes, so the duration windows hold many rows.
        let length = 120_000 + (index as i64 * 7_919) % 300_000;
        if index < COPIES {
            // A copy a lossy encode away, a second longer.
            let copy: Vec<f32> = row.iter().map(|v| v + random.next() * 0.002).collect();
            let copy_id = format!("/music/copies/track-{index:05}.mp3");
            vectors.insert(copy_id.clone(), unit(copy));
            durations.insert(copy_id, length + 1_000);
        }
        vectors.insert(id.clone(), row);
        durations.insert(id, length);
    }
    assert_eq!(vectors.len(), TRACKS);

    let gather = Gatherers::new(Arc::new(|_| None), Arc::new(|_| None));
    let started = Instant::now();
    let groups = find_audio_duplicates(
        &vectors,
        &durations,
        &Exclusions::default(),
        &ReleaseParts::new(&[]),
        &gather,
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap();
    let elapsed = started.elapsed();
    eprintln!(
        "duplicate scan: {TRACKS} tracks x {DIM} dims, {} groups in {elapsed:?}",
        groups.len()
    );
    assert_eq!(groups.len(), COPIES);
    assert!(groups.iter().all(|g| g.len() == 2));
    let bound = if cfg!(debug_assertions) { 120.0 } else { 10.0 };
    assert!(elapsed.as_secs_f64() < bound, "took {elapsed:?}");
}
