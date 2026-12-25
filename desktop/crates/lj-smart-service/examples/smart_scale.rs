// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! SMART's press time at library sizes the stand does not reach: the golden L08 stand (3,030
//! analysed tracks) tiled to the size asked, each copy a new file (its own id, file and identity)
//! with its sound vector nudged so no two rows are equal.
//!
//! ```text
//! smart_scale write <tracks> <dir>   writes the tiled rows into <dir> as the analysis does
//! smart_scale plan <tracks> <dir>    starts the service over <dir> and times the presses
//! ```
//!
//! Run the two in separate processes (under `/usr/bin/time -l` for the peak memory of planning
//! alone). Needs the golden folder (`LJ_SMART_GOLDEN`) and the artist assets.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use lj_analysis::identity::{audio_vector_identity, token_of};
use lj_analysis::store::{IndexStore, Snapshot, StoredRow};
use lj_player::{Command, SmartRequest, TrackDescriptor as Row, TrackId};
use lj_smart::golden::inputs::read_vectors;
use lj_smart::golden::Golden;
use lj_smart::TrackDescriptor;
use lj_smart_service::{ServiceConfig, SmartService};

const STAND: &str = "L08_eclectic";

/// The system allocator, counting the bytes live when `HEAP` is set: the heap SMART holds, apart
/// from what the allocator keeps back (which `ps` counts as resident). Off by default, since the
/// shared counter slows the threads that allocate at once.
struct Counting;

static COUNTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

static LIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static PEAK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

// SAFETY: every call is passed to the system allocator unchanged; only the counters are added.
unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        // SAFETY: the caller's contract is the system allocator's.
        let p = unsafe { std::alloc::System.alloc(layout) };
        if !p.is_null() && counting() {
            grew(layout.size());
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        // SAFETY: as above.
        unsafe { std::alloc::System.dealloc(ptr, layout) };
        if counting() {
            LIVE.fetch_sub(layout.size(), std::sync::atomic::Ordering::Relaxed);
        }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        // SAFETY: as above.
        let p = unsafe { std::alloc::System.realloc(ptr, layout, new_size) };
        if !p.is_null() && counting() {
            LIVE.fetch_sub(layout.size(), std::sync::atomic::Ordering::Relaxed);
            grew(new_size);
        }
        p
    }
}

fn counting() -> bool {
    COUNTING.load(std::sync::atomic::Ordering::Relaxed)
}

/// Allocations of 32 KB and more by power-of-two size class, counted when `HEAP` is set.
static LARGE: [std::sync::atomic::AtomicUsize; 32] =
    [const { std::sync::atomic::AtomicUsize::new(0) }; 32];

fn grew(bytes: usize) {
    if bytes >= 32 * 1024 {
        LARGE[bytes.ilog2() as usize].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    let live = LIVE.fetch_add(bytes, std::sync::atomic::Ordering::Relaxed) + bytes;
    PEAK.fetch_max(live, std::sync::atomic::Ordering::Relaxed);
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The live heap, in bytes.
fn heap_live() -> usize {
    LIVE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Resident memory and the live heap, for the log.
fn memory() -> String {
    if !counting() {
        return format!("{:.0} MB", rss_mb());
    }
    format!(
        "{:.0} MB (heap live {:.0} MB, heap peak {:.0} MB)",
        rss_mb(),
        heap_live() as f64 / 1048576.0,
        PEAK.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1048576.0
    )
}

/// The stand's library and the files its scenarios read.
struct Stand {
    golden: Golden,
    tracks: Vec<TrackDescriptor>,
    files: lj_smart::golden::model::ScenarioFiles,
}

fn stand() -> Stand {
    let golden = Golden::locate().expect("the golden folder (LJ_SMART_GOLDEN)");
    for replay in golden.stream().expect("golden stream") {
        let replay = replay.expect("scenario");
        if replay.scenario.library == STAND {
            return Stand {
                tracks: replay.library.tracks.clone(),
                files: replay.scenario.files.clone(),
                golden,
            };
        }
    }
    panic!("no {STAND} scenario");
}

/// Copy `k` of a stand track: its own id and file.
fn copy_of(t: &TrackDescriptor, k: usize) -> TrackDescriptor {
    if k == 0 {
        return t.clone();
    }
    TrackDescriptor {
        id: format!("{}#{k}", t.id),
        audio_uri: t.audio_uri.as_ref().map(|u| format!("{u}#{k}")),
        ..t.clone()
    }
}

fn tiled(stand: &Stand, n: usize) -> Vec<TrackDescriptor> {
    (0..n)
        .map(|i| {
            copy_of(
                &stand.tracks[i % stand.tracks.len()],
                i / stand.tracks.len(),
            )
        })
        .collect()
}

fn audio_token(t: &TrackDescriptor) -> String {
    token_of(&audio_vector_identity(
        t.audio_uri.as_deref(),
        t.duration_ms,
        t.source_revision.as_deref(),
    ))
}

/// A small fixed nudge per (row, copy), renormalised.
fn nudged(v: &[f32], seed: u64) -> Vec<f32> {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out: Vec<f32> = v
        .iter()
        .map(|x| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            x + ((state >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 0.02
        })
        .collect();
    let norm = out.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        out.iter_mut().for_each(|x| *x /= norm);
    }
    out
}

fn write(stand: &Stand, n: usize, dir: &Path) {
    std::fs::create_dir_all(dir).expect("dir");
    let tracks = tiled(stand, n);
    let f = &stand.files;
    let audio = read_vectors(&stand.golden, &f.audio.path, &f.audio.version).expect("audio");
    let energy = read_vectors(&stand.golden, &f.energy.path, &f.energy.version).expect("energy");
    let text = read_vectors(&stand.golden, &f.text.path, &f.text.version).expect("text");
    let sem = f.engine_b_text.as_ref().map(|b| {
        (
            read_vectors(&stand.golden, &b.path, &b.version).expect("engine b"),
            b.version.clone(),
        )
    });
    let index = |rows: &[StoredRow]| -> std::collections::HashMap<String, usize> {
        rows.iter()
            .enumerate()
            .map(|(i, r)| (r.id.clone(), i))
            .collect()
    };
    let (ai, ei, ti) = (index(&audio.rows), index(&energy.rows), index(&text.rows));
    let si = sem.as_ref().map(|(s, _)| index(&s.rows));
    let base = stand.tracks.len();
    let mut rows = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (i, t) in tracks.iter().enumerate() {
        let original = &stand.tracks[i % base];
        let k = i / base;
        if let Some(&r) = ai.get(&original.id) {
            let v = if k == 0 {
                audio.rows[r].vector.clone()
            } else {
                nudged(&audio.rows[r].vector, (i as u64) << 1)
            };
            rows.0.push(StoredRow {
                id: t.id.clone(),
                vector: v,
                identity: Some(audio_token(t)),
            });
        }
        if let Some(&r) = ei.get(&original.id) {
            rows.1.push(StoredRow {
                id: t.id.clone(),
                vector: energy.rows[r].vector.clone(),
                identity: Some(audio_token(t)),
            });
        }
        if let Some(&r) = ti.get(&original.id) {
            rows.2.push(StoredRow {
                id: t.id.clone(),
                ..text.rows[r].clone()
            });
        }
        if let (Some((s, _)), Some(si)) = (&sem, &si) {
            if let Some(&r) = si.get(&original.id) {
                rows.3.push(StoredRow {
                    id: t.id.clone(),
                    ..s.rows[r].clone()
                });
            }
        }
    }
    let save = |store: &mut Box<dyn IndexStore + Send>, version: &str, rows: Vec<StoredRow>| {
        store
            .save_snapshot(
                version,
                &Snapshot {
                    rows,
                    failed: Vec::new(),
                },
            )
            .expect("saved");
    };
    let mut stores = lj_analysis::library::Stores::in_dir(dir);
    save(&mut stores.audio, &audio.version, rows.0);
    save(&mut stores.energy, &energy.version, rows.1);
    save(&mut stores.text, &text.version, rows.2);
    if let Some((_, version)) = &sem {
        save(&mut stores.sem_text, version, rows.3);
    }
    println!("wrote {n} tracks into {}", dir.display());
}

/// This process's resident memory in MB, as `ps` reports it.
fn rss_mb() -> f64 {
    std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|t| t.trim().parse::<f64>().ok())
        .map_or(0.0, |kb| kb / 1024.0)
}

fn plan(stand: &Stand, n: usize, dir: &Path) {
    if counting() {
        lj_smart::stage::set_heap_probe(heap_live);
    }
    eprintln!("resident before the service: {}", memory());
    let tracks = tiled(stand, n);
    let started = Instant::now();
    let service = SmartService::start(ServiceConfig {
        models_dir: Some(lj_analysis::assets::models_dir()),
        ..ServiceConfig::new(dir.to_path_buf())
    });
    let (tx, rx) = mpsc::channel();
    service.connect(tx);
    service.set_library_descriptors(tracks.clone(), HashSet::new(), true);
    let mut planner = service.planner();
    // `WARM=<seconds>`: the first press comes that long after the library, as in the app, where
    // the warm-up runs before anyone presses; it is then timed from the request alone.
    let warm: Option<u64> = std::env::var("WARM").ok().and_then(|v| v.parse().ok());
    if let Some(secs) = warm {
        std::thread::sleep(Duration::from_secs(secs));
        eprintln!("resident after the warm-up: {}", memory());
    }
    let mut times: Vec<Duration> = Vec::new();
    let seeds = std::env::var("PRESSES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(21);
    for s in 0..seeds {
        let seed = &tracks[(s * 7919) % n];
        let request = SmartRequest {
            token: s as u64 + 1,
            seed: Row::new(TrackId(seed.id.clone())),
            recent_ids: Vec::new(),
            queued: HashSet::from([TrackId(seed.id.clone())]),
            removed: HashSet::new(),
            pool: None,
            may_continue: false,
            taken: None,
        };
        let at = if s == 0 && warm.is_none() {
            started
        } else {
            Instant::now()
        };
        let live_before = heap_live();
        for c in &LARGE {
            c.store(0, std::sync::atomic::Ordering::Relaxed);
        }
        PEAK.store(live_before, std::sync::atomic::Ordering::Relaxed);
        planner.plan(request);
        loop {
            match rx.recv_timeout(Duration::from_secs(600)) {
                Ok(Command::SmartAnswer(a)) if a.token == s as u64 + 1 => {
                    assert!(a.track.is_some(), "SMART answered");
                    break;
                }
                Ok(_) => {}
                Err(e) => panic!("no answer: {e}"),
            }
        }
        times.push(at.elapsed());
        if counting() {
            eprintln!(
                "press {}: heap {:+.1} MB at most during it, {:+.1} MB after",
                s + 1,
                (PEAK.load(std::sync::atomic::Ordering::Relaxed) - live_before) as f64 / 1048576.0,
                (heap_live() as f64 - live_before as f64) / 1048576.0
            );
            let classes: Vec<String> = LARGE
                .iter()
                .enumerate()
                .filter(|(_, c)| c.load(std::sync::atomic::Ordering::Relaxed) > 0)
                .map(|(b, c)| {
                    format!(
                        "{}K:{}",
                        (1usize << b) / 1024,
                        c.load(std::sync::atomic::Ordering::Relaxed)
                    )
                })
                .collect();
            eprintln!(
                "  allocations of 32 KB and more by size class: {}",
                classes.join(" ")
            );
        }
        if s % 5 == 0 {
            eprintln!("resident after press {}: {}", s + 1, memory());
        }
        if s == 0 {
            // Lets the service's catch-up (the warm-up) finish, as between two real presses.
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    eprintln!("resident after {seeds} presses: {}", memory());
    if std::env::var_os("RELIEF").is_some() {
        let t = Instant::now();
        lj_platform::prio::give_back_freed_memory();
        eprintln!("after give-back ({:?}): {}", t.elapsed(), memory());
    }
    if let Some(secs) = std::env::var("HOLD").ok().and_then(|v| v.parse().ok()) {
        // Time to look at the process from outside (vmmap, heap).
        std::thread::sleep(Duration::from_secs(secs));
    }
    let status = service.status();
    let first = times[0];
    let mut later = times[1..].to_vec();
    later.sort();
    println!(
        "{n} tracks ({} sound rows, {} text rows, Engine B rows {:?} (ran: {}), label {:?}): \
         first press {:.0} ms (start, read, sync, plan); later presses median {:.1} ms, worst \
         {:.1} ms",
        status.audio_rows,
        status.text_rows,
        status.engine_b_rows,
        status.engine_b,
        status.last_label,
        first.as_secs_f64() * 1000.0,
        later[later.len() / 2].as_secs_f64() * 1000.0,
        later.last().map_or(0.0, |d| d.as_secs_f64() * 1000.0),
    );
}

fn main() {
    // Counted from the first allocation on, so every free meets its allocation.
    if std::env::var_os("HEAP").is_some() {
        COUNTING.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    let args: Vec<String> = std::env::args().collect();
    let (Some(mode), Some(n), Some(dir)) = (args.get(1), args.get(2), args.get(3)) else {
        eprintln!("usage: smart_scale write|plan <tracks> <dir>");
        std::process::exit(2);
    };
    let n: usize = n.parse().expect("a track count");
    let dir = PathBuf::from(dir);
    let stand = stand();
    match mode.as_str() {
        "write" => write(&stand, n, &dir),
        "plan" => plan(&stand, n, &dir),
        _ => {
            eprintln!("usage: smart_scale write|plan <tracks> <dir>");
            std::process::exit(2);
        }
    }
}
