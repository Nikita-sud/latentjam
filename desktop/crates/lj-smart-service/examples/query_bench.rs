// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Search by meaning and a planned For You queue, timed over a data folder `smart_scale write`
//! filled (the golden L08 stand tiled to the size asked; no listener's data): measurement only.
//!
//! ```text
//! query_bench <tracks> <dir>
//! ```
//!
//! Starts the service as `smart_scale plan` does, waits until the engine has read the rows, then
//! times `semantic_search` (the encoder run and the nearest-row scan apart, as the service
//! reports them) for 40 queries, and `plan_queue` (a whole 50-track queue, `smartQueue`) for 21
//! seeds. Needs the golden folder (`LJ_SMART_GOLDEN`) and the models.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use lj_smart::golden::Golden;
use lj_smart::TrackDescriptor;
use lj_smart_service::{ServiceConfig, SmartService};

const STAND: &str = "L08_eclectic";

fn stand_tracks() -> Vec<TrackDescriptor> {
    let golden = Golden::locate().expect("the golden folder (LJ_SMART_GOLDEN)");
    for replay in golden.stream().expect("golden stream") {
        let replay = replay.expect("scenario");
        if replay.scenario.library == STAND {
            return replay.library.tracks.clone();
        }
    }
    panic!("no {STAND} scenario");
}

/// The same tiling as `smart_scale` (copy k of a track: its own id and file).
fn tiled(base: &[TrackDescriptor], n: usize) -> Vec<TrackDescriptor> {
    (0..n)
        .map(|i| {
            let t = &base[i % base.len()];
            let k = i / base.len();
            if k == 0 {
                t.clone()
            } else {
                TrackDescriptor {
                    id: format!("{}#{k}", t.id),
                    audio_uri: t.audio_uri.as_ref().map(|u| format!("{u}#{k}")),
                    ..t.clone()
                }
            }
        })
        .collect()
}

fn stats(v: &mut [f64]) -> String {
    v.sort_by(|a, b| a.total_cmp(b));
    format!(
        "median {:.2} ms, p10 {:.2}, p90 {:.2}, max {:.2}",
        v[v.len() / 2],
        v[v.len() / 10],
        v[v.len() * 9 / 10],
        v[v.len() - 1]
    )
}

const QUERIES: [&str; 8] = [
    "calm piano",
    "loud guitars",
    "summer dance",
    "sad songs in the rain",
    "jazz",
    "80s synth pop",
    "acoustic folk ballad",
    "techno",
];

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let n: usize = args[1].parse().expect("tracks");
    let dir = PathBuf::from(&args[2]);
    let tracks = tiled(&stand_tracks(), n);
    let service = SmartService::start(ServiceConfig {
        models_dir: Some(lj_analysis::assets::models_dir()),
        ..ServiceConfig::new(dir)
    });
    let (tx, _rx) = mpsc::channel();
    service.connect(tx);
    let t0 = Instant::now();
    service.set_library_descriptors(tracks.clone(), HashSet::new(), true);
    while !service.status().loaded {
        std::thread::sleep(Duration::from_millis(5));
    }
    eprintln!(
        "engine loaded after {:.0} ms",
        t0.elapsed().as_secs_f64() * 1e3
    );
    // The first query also loads the text encoder.
    let t = Instant::now();
    let first = service.semantic_search(QUERIES[0], 200);
    println!(
        "{n} tracks: first semantic_search {:.1} ms (encoder load included; encode {:.2} ms, nearest {:.2} ms, {} candidates)",
        t.elapsed().as_secs_f64() * 1e3,
        first.encode.as_secs_f64() * 1e3,
        first.nearest.as_secs_f64() * 1e3,
        first.candidates.len()
    );
    let (mut total, mut enc, mut near) = (Vec::new(), Vec::new(), Vec::new());
    for k in 0..40 {
        let q = QUERIES[k % QUERIES.len()];
        let t = Instant::now();
        let a = service.semantic_search(q, 200);
        total.push(t.elapsed().as_secs_f64() * 1e3);
        enc.push(a.encode.as_secs_f64() * 1e3);
        near.push(a.nearest.as_secs_f64() * 1e3);
    }
    println!(
        "{n} tracks: semantic_search round trip {}",
        stats(&mut total)
    );
    println!("{n} tracks:   encode {}", stats(&mut enc));
    println!("{n} tracks:   nearest {}", stats(&mut near));
    let mut plans = Vec::new();
    for s in 0..21 {
        let seed = &tracks[(s * 7919 + 13) % n];
        let t = Instant::now();
        let q = service.plan_queue(&seed.id, 50);
        plans.push(t.elapsed().as_secs_f64() * 1e3);
        assert!(q.is_some(), "planned");
    }
    let first_plan = plans[0];
    println!(
        "{n} tracks: plan_queue(50) first {first_plan:.1} ms; all {}",
        stats(&mut plans)
    );
}
