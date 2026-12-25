// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The service end to end over the golden stand libraries: the stand's rows written as the
//! analysis process writes them (the phone's store files in a data folder), the service started
//! over that folder as the app starts it, and its answers to top-up requests made as the player
//! makes them (the queue's tail, the ten before it, everything queued) compared with the queues
//! the Kotlin chooser served (`out/queues.jsonl`, the `topup/empty` scenarios). The player's own
//! side of the request is checked in lj-player's tests.
//!
//! The planned starts (`start/empty`, `start/history`) are direct `smartQueue` calls (For You);
//! they go through [`SmartService::plan_queue`] in the second test.
//!
//! Skipped when the golden folder (`LJ_SMART_GOLDEN`) or the artist assets are absent. Release
//! only: the debug build plans a 3,030-track library too slowly.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lj_analysis::store::Snapshot;
use lj_history::files::FileHistoryStore;
use lj_history::history::ListeningHistory;
use lj_player::{Command, SmartRequest, TrackDescriptor as Row, TrackId};
use lj_smart::chain::engine_config::SmartEngineConfig;
use lj_smart::golden::inputs::read_vectors;
use lj_smart::golden::model::ScenarioKind;
use lj_smart::golden::Golden;
use lj_smart::SmartPlaylist;
use lj_smart_service::{ServiceConfig, SmartService, SmartSettings};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-smart-service-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// Copies one golden vector file into `store` under its version.
fn copy_rows(
    golden: &Golden,
    path: &str,
    version: &str,
    store: &mut dyn lj_analysis::store::IndexStore,
) {
    let file = read_vectors(golden, path, version).expect(path);
    let snapshot = Snapshot {
        rows: file.rows,
        failed: file.failed,
    };
    store.save_snapshot(version, &snapshot).expect(path);
}

/// The answer to `token`, waiting for the service.
fn answer_of(rx: &mpsc::Receiver<Command>, token: u64) -> lj_player::SmartAnswer {
    loop {
        match rx.recv_timeout(Duration::from_secs(120)) {
            Ok(Command::SmartAnswer(a)) if a.token == token => return a,
            Ok(_) => {}
            Err(e) => panic!("no answer: {e}"),
        }
    }
}

#[test]
#[cfg_attr(debug_assertions, ignore = "release only: run with --release")]
fn the_service_tops_up_the_stand_libraries_as_the_kotlin_chooser() {
    let Some(golden) = Golden::locate() else {
        eprintln!("skipped: no golden folder (set LJ_SMART_GOLDEN)");
        return;
    };
    let models = lj_analysis::assets::models_dir();
    if !models.join(lj_analysis::assets::ARTIST_KNOWLEDGE).is_file() {
        eprintln!("skipped: the artist assets are missing");
        return;
    }
    let mut scenarios = 0;
    let mut queues = 0;
    let mut exact = 0;
    let mut presses: Vec<Duration> = Vec::new();
    let mut mismatches: Vec<String> = Vec::new();
    for replay in golden.stream().expect("golden stream") {
        let replay = replay.expect("scenario");
        let s = &replay.scenario;
        if !s.scenario.starts_with("topup/empty/") {
            continue;
        }
        let ScenarioKind::Chooser {
            personal_layers,
            recent_window,
            hops,
            ..
        } = s.settings.kind.clone()
        else {
            continue;
        };
        scenarios += 1;
        // The service builds the production engine for the artist variety: the scenario's.
        assert_eq!(
            SmartEngineConfig::production(s.settings.artist_variety_level),
            s.engine_config,
            "{}",
            s.scenario
        );
        assert_eq!(recent_window, 10, "the player's window");

        let dir = temp_dir(&s.library);
        let mut stores = lj_analysis::library::Stores::in_dir(&dir);
        let f = &s.files;
        copy_rows(
            &golden,
            &f.audio.path,
            &f.audio.version,
            stores.audio.as_mut(),
        );
        copy_rows(
            &golden,
            &f.energy.path,
            &f.energy.version,
            stores.energy.as_mut(),
        );
        copy_rows(&golden, &f.text.path, &f.text.version, stores.text.as_mut());
        if let Some(b) = &f.engine_b_text {
            copy_rows(&golden, &b.path, &b.version, stores.sem_text.as_mut());
        }
        drop(stores);

        let now = Arc::new(AtomicI64::new(s.clock_ms));
        let clock = Arc::clone(&now);
        let history = Arc::new(ListeningHistory::new(FileHistoryStore::new(
            dir.join("listening_history.log"),
        )));
        let service = SmartService::start(ServiceConfig {
            models_dir: Some(models.clone()),
            history: Some(history),
            settings: SmartSettings {
                enabled: true,
                learn_from_habits: personal_layers,
                artist_variety: s.settings.artist_variety_level,
            },
            clock: Some(Arc::new(move || clock.load(Ordering::SeqCst))),
            zone: Some(Arc::new(|_ms: i64| 3_600_000)),
            ..ServiceConfig::new(dir.clone())
        });
        let (tx, rx) = mpsc::channel();
        service.connect(tx);
        service.set_playlists(
            s.playlists
                .iter()
                .map(|p| SmartPlaylist {
                    track_ids: p.track_ids.clone(),
                    include_in_smart: p.include_in_smart,
                })
                .collect(),
        );
        service.set_favourites(s.favourites.clone());
        service.set_library_descriptors(replay.library.tracks.clone(), HashSet::new(), true);
        let mut planner = service.planner();
        let mut token = 0u64;

        for queue in &replay.queues {
            queues += 1;
            now.store(queue.clock_ms, Ordering::SeqCst);
            let mut played: Vec<String> = vec![queue.seed.clone()];
            let mut picks: Vec<(String, i32)> = Vec::new();
            let mut stopped = "hops";
            for _ in 0..hops {
                token += 1;
                let before = played.len() - 1;
                let start = before.saturating_sub(recent_window as usize);
                let request = SmartRequest {
                    token,
                    seed: Row::new(TrackId(played[before].clone())),
                    recent_ids: played[start..before]
                        .iter()
                        .map(|id| TrackId(id.clone()))
                        .collect(),
                    queued: played.iter().map(|id| TrackId(id.clone())).collect(),
                    removed: HashSet::new(),
                    pool: None,
                    may_continue: false,
                    taken: Some(token - 1),
                };
                let at = Instant::now();
                planner.plan(request);
                let answer = answer_of(&rx, token);
                presses.push(at.elapsed());
                match answer.track {
                    Some(t) => {
                        assert!(!answer.continuation, "no continuation was allowed");
                        picks.push((t.id.0.clone(), answer.plan_position.unwrap_or(0)));
                        played.push(t.id.0);
                    }
                    None => {
                        stopped = "abstained";
                        break;
                    }
                }
            }
            let same = stopped == queue.stopped
                && picks.len() == queue.picks.len()
                && picks
                    .iter()
                    .zip(&queue.picks)
                    .all(|(g, w)| g.0 == w.id && g.1 == w.plan_position);
            if same {
                exact += 1;
            } else {
                let first = picks
                    .iter()
                    .zip(&queue.picks)
                    .position(|(g, w)| g.0 != w.id || g.1 != w.plan_position);
                mismatches.push(format!(
                    "{} seed {} press {}: first difference at {first:?}, {} vs {} picks, {stopped} vs {}",
                    s.scenario,
                    queue.seed,
                    queue.press,
                    picks.len(),
                    queue.picks.len(),
                    queue.stopped
                ));
            }
        }
        let status = service.status();
        assert!(status.loaded, "{}", s.scenario);
        assert_eq!(status.eligible, replay.library.tracks.len());
        drop(service);
        let _ = std::fs::remove_dir_all(&dir);
    }
    if scenarios == 0 {
        eprintln!("skipped: the golden folder has no topup/empty scenario");
        return;
    }
    presses.sort();
    eprintln!(
        "service over the stand: {scenarios} scenarios, queues {exact}/{queues} exact, {} answers, \
         median {:.1} ms, worst {:.1} ms",
        presses.len(),
        presses[presses.len() / 2].as_secs_f64() * 1000.0,
        presses.last().map_or(0.0, |d| d.as_secs_f64() * 1000.0)
    );
    for m in &mismatches {
        eprintln!("  {m}");
    }
    assert!(mismatches.is_empty(), "{} queues differ", mismatches.len());
}

/// The planned starts (`start/...`: direct `smartQueue` calls, as a For You start makes them)
/// through [`SmartService::plan_queue`], over the same data folder the top-ups use, with the
/// scenario's history log as the service's listening history.
#[test]
#[cfg_attr(debug_assertions, ignore = "release only: run with --release")]
fn the_service_plans_the_stand_starts_as_the_kotlin_engine() {
    let Some(golden) = Golden::locate() else {
        eprintln!("skipped: no golden folder (set LJ_SMART_GOLDEN)");
        return;
    };
    let models = lj_analysis::assets::models_dir();
    if !models.join(lj_analysis::assets::ARTIST_KNOWLEDGE).is_file() {
        eprintln!("skipped: the artist assets are missing");
        return;
    }
    let mut scenarios = 0;
    let mut calls = 0;
    let mut exact = 0;
    let mut mismatches: Vec<String> = Vec::new();
    for replay in golden.stream().expect("golden stream") {
        let replay = replay.expect("scenario");
        let s = &replay.scenario;
        if !(s.scenario.starts_with("start/empty/") || s.scenario.starts_with("start/history/")) {
            continue;
        }
        if !matches!(s.settings.kind, ScenarioKind::SmartQueue { .. }) {
            continue;
        }
        scenarios += 1;
        let dir = temp_dir(&format!("start-{}", s.library));
        let mut stores = lj_analysis::library::Stores::in_dir(&dir);
        let f = &s.files;
        copy_rows(
            &golden,
            &f.audio.path,
            &f.audio.version,
            stores.audio.as_mut(),
        );
        copy_rows(
            &golden,
            &f.energy.path,
            &f.energy.version,
            stores.energy.as_mut(),
        );
        copy_rows(&golden, &f.text.path, &f.text.version, stores.text.as_mut());
        if let Some(b) = &f.engine_b_text {
            copy_rows(&golden, &b.path, &b.version, stores.sem_text.as_mut());
        }
        drop(stores);
        let log = dir.join("listening_history.log");
        if let Some(path) = &s.history.log {
            std::fs::copy(golden.root().join(path), &log).expect("history log");
        }
        let now = Arc::new(AtomicI64::new(s.clock_ms));
        let clock = Arc::clone(&now);
        let service = SmartService::start(ServiceConfig {
            models_dir: Some(models.clone()),
            history: Some(Arc::new(ListeningHistory::new(FileHistoryStore::new(log)))),
            settings: SmartSettings {
                enabled: true,
                learn_from_habits: true,
                artist_variety: s.settings.artist_variety_level,
            },
            clock: Some(Arc::new(move || clock.load(Ordering::SeqCst))),
            zone: Some(Arc::new(|_ms: i64| 3_600_000)),
            ..ServiceConfig::new(dir.clone())
        });
        service.set_playlists(
            s.playlists
                .iter()
                .map(|p| SmartPlaylist {
                    track_ids: p.track_ids.clone(),
                    include_in_smart: p.include_in_smart,
                })
                .collect(),
        );
        service.set_library_descriptors(replay.library.tracks.clone(), HashSet::new(), true);
        for resolved in &replay.calls {
            let call = &resolved.call;
            calls += 1;
            now.store(call.clock_ms, Ordering::SeqCst);
            let planned = service.plan_queue(&call.seed, call.length).expect("a plan");
            let ids: Vec<&str> = planned.tracks.iter().map(|t| t.id.0.as_str()).collect();
            let want: Vec<&str> = call.out.ids.iter().map(String::as_str).collect();
            let positions_ok = want.iter().enumerate().all(|(i, id)| {
                planned.positions.get(&TrackId((*id).to_owned())) == Some(&(i as i32 + 1))
            });
            if ids == want && positions_ok {
                exact += 1;
            } else {
                let first = ids.iter().zip(&want).position(|(a, b)| a != b);
                mismatches.push(format!(
                    "{} seed {} length {}: first difference at {first:?}, {} vs {} ids",
                    s.scenario,
                    call.seed,
                    call.length,
                    ids.len(),
                    want.len()
                ));
            }
        }
        drop(service);
        let _ = std::fs::remove_dir_all(&dir);
    }
    if scenarios == 0 {
        eprintln!("skipped: the golden folder has no start scenario");
        return;
    }
    eprintln!(
        "planned starts through the service: {scenarios} scenarios, {exact}/{calls} plans exact"
    );
    for m in &mismatches {
        eprintln!("  {m}");
    }
    assert!(mismatches.is_empty(), "{} plans differ", mismatches.len());
}
