// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Measures the map service end to end on the synthetic stand libraries (never a listener's
//! library): `prepare <tracks> <dir>` writes the first `<tracks>` tracks of the stand libraries,
//! in order, with their stored rows into a fresh data folder as the analysis would; `run <dir>`
//! then starts the service over it with the Map and For You open, and prints how long the inputs
//! took to become a shown map, and a relaunch over the files the first run left. Run `run` under
//! `/usr/bin/time -l` (macOS) or `/usr/bin/time -v` for the peak memory.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lj_analysis::store::{FileStore, IndexStore, Snapshot, StoredRow};
use lj_smart::chain::engine_config::AUDIO_MODEL_VERSION;
use lj_smart::engine::TEXT_INDEX_VERSION;
use lj_smart::golden::inputs::read_all;
use lj_smart::golden::Golden;
use lj_smart::TrackDescriptor;
use lj_smart_service::map::MapPhase;
use lj_smart_service::map_service::{AnalysisProgress, MapService, MapServiceConfig};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("prepare") => prepare(args[1].parse().expect("tracks"), Path::new(&args[2])),
        Some("run") => run(Path::new(&args[1])),
        _ => eprintln!("usage: map_measure prepare <tracks> <dir> | run <dir>"),
    }
}

fn prepare(take: usize, dir: &Path) {
    let golden = Golden::locate().expect("the stand folder (LJ_SMART_GOLDEN)");
    let inputs = golden.root().join("inputs");
    let mut libraries: Vec<PathBuf> = std::fs::read_dir(&inputs)
        .expect("inputs")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("library.jsonl").exists() && p.join("text_index.ljix").exists())
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy().to_string();
            n.starts_with('L') && !n.ends_with("_meta")
        })
        .collect();
    libraries.sort();
    let (mut tracks, mut audio, mut text) = (Vec::new(), Vec::new(), Vec::new());
    let mut seen = std::collections::HashSet::new();
    for lib in libraries {
        if tracks.len() >= take {
            break;
        }
        let name = lib.file_name().unwrap().to_string_lossy().to_string();
        let library: Vec<TrackDescriptor> =
            read_all(&golden, &format!("inputs/{name}/library.jsonl")).expect("library");
        let rows = |file: &str, version: &str| -> Vec<StoredRow> {
            let mut store = FileStore::new(&lib, file, false);
            store.load_snapshot(version).unwrap().unwrap().rows
        };
        let a = rows("audio_index.ljix", AUDIO_MODEL_VERSION);
        let t = rows("text_index.ljix", TEXT_INDEX_VERSION);
        let wanted: std::collections::HashSet<String> = library
            .iter()
            .filter(|d| !seen.contains(&d.id))
            .take(take - tracks.len())
            .map(|d| d.id.clone())
            .collect();
        audio.extend(a.into_iter().filter(|r| wanted.contains(&r.id)));
        text.extend(t.into_iter().filter(|r| wanted.contains(&r.id)));
        for d in library {
            if wanted.contains(&d.id) && seen.insert(d.id.clone()) {
                tracks.push(d);
            }
        }
    }
    // The stand libraries share one corpus of some 3,000 tracks: larger libraries are tiled, each
    // copy under its own ids, its vectors moved a little (no two dots in one place).
    let base = tracks.len();
    let (base_audio, base_text) = (audio.clone(), text.clone());
    let mut copy = 1usize;
    while tracks.len() < take {
        let n = (take - tracks.len()).min(base);
        let ids: std::collections::HashSet<&str> =
            tracks[..n].iter().map(|t| t.id.as_str()).collect();
        let moved = |rows: &[StoredRow]| -> Vec<StoredRow> {
            rows.iter()
                .filter(|r| ids.contains(r.id.as_str()))
                .map(|r| StoredRow {
                    id: format!("{}~{copy}", r.id),
                    vector: r
                        .vector
                        .iter()
                        .enumerate()
                        .map(|(i, v)| {
                            let h = (i as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15)
                                ^ (copy as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                            v + ((h >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 0.02
                        })
                        .collect(),
                    identity: r.identity.clone(),
                })
                .collect()
        };
        audio.extend(moved(&base_audio));
        text.extend(moved(&base_text));
        let copies: Vec<TrackDescriptor> = tracks[..n]
            .iter()
            .map(|t| TrackDescriptor {
                id: format!("{}~{copy}", t.id),
                ..t.clone()
            })
            .collect();
        tracks.extend(copies);
        copy += 1;
    }
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).expect("dir");
    let mut stores = lj_analysis::library::Stores::in_dir(dir);
    let audio_rows = audio.len();
    let text_rows = text.len();
    stores
        .audio
        .save_snapshot(
            AUDIO_MODEL_VERSION,
            &Snapshot {
                rows: audio,
                failed: Vec::new(),
            },
        )
        .expect("audio");
    stores
        .text
        .save_snapshot(
            TEXT_INDEX_VERSION,
            &Snapshot {
                rows: text,
                failed: Vec::new(),
            },
        )
        .expect("text");
    let lines: Vec<String> = tracks.iter().map(|t| t.id.clone()).collect();
    std::fs::write(dir.join("measure_ids.txt"), lines.join("\n")).expect("ids");
    eprintln!(
        "{} tracks, {audio_rows} sound rows, {text_rows} text rows",
        tracks.len()
    );
}

/// The stand's descriptors of the ids `prepare` chose.
fn library(dir: &Path) -> Vec<TrackDescriptor> {
    let golden = Golden::locate().expect("the stand folder");
    let ids: Vec<String> = std::fs::read_to_string(dir.join("measure_ids.txt"))
        .expect("prepare first")
        .lines()
        .map(str::to_string)
        .collect();
    let mut by_id = std::collections::HashMap::new();
    for e in std::fs::read_dir(golden.root().join("inputs"))
        .unwrap()
        .flatten()
    {
        let name = e.file_name().to_string_lossy().to_string();
        if !e.path().join("library.jsonl").exists() {
            continue;
        }
        let library: Vec<TrackDescriptor> =
            read_all(&golden, &format!("inputs/{name}/library.jsonl")).unwrap_or_default();
        for d in library {
            by_id.entry(d.id.clone()).or_insert(d);
        }
    }
    ids.iter()
        .filter_map(|id| {
            let base = id.split('~').next().unwrap_or(id);
            by_id.get(base).map(|d: &TrackDescriptor| TrackDescriptor {
                id: id.clone(),
                ..d.clone()
            })
        })
        .collect()
}

fn run(dir: &Path) {
    let tracks = library(dir);
    for round in ["cold", "relaunch"] {
        let service = MapService::start(MapServiceConfig::new(dir.to_path_buf()));
        let began = Instant::now();
        service.set_library_descriptors(tracks.clone(), Vec::new());
        service.set_analysis(AnalysisProgress {
            done: tracks.len(),
            total: tracks.len(),
            running: false,
            complete: true,
        });
        service.set_pages(true, true);
        let mut worlds_at = None;
        loop {
            let s = service.snapshot();
            if worlds_at.is_none() && !s.worlds.is_empty() {
                worlds_at = Some(began.elapsed());
            }
            match &s.phase {
                MapPhase::Ready { rebuilding: false } if s.layout.is_some() => {
                    let n = s.layout.as_ref().map_or(0, |l| l.ids.len());
                    println!(
                        "{round}: {} tracks, {n} laid out, {} regions: regions {} ms, ready {} ms",
                        tracks.len(),
                        s.worlds.len(),
                        worlds_at.unwrap_or_default().as_millis(),
                        began.elapsed().as_millis()
                    );
                    break;
                }
                MapPhase::TooLarge { .. }
                | MapPhase::MemoryLimited
                | MapPhase::Unavailable { .. } => {
                    println!("{round}: {:?}", s.phase);
                    break;
                }
                _ => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        drop(service);
    }
}
