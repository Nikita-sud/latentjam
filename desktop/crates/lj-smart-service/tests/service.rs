// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The service's thread with a synthetic library and rows written as the analysis writes them:
//! what SMART may recommend, what replans the rows ahead, the analysis' rows read when it stops,
//! the seed not analysed yet, and the continuation.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lj_analysis::identity::{audio_vector_identity, text_vector_identity, token_of};
use lj_analysis::store::{Snapshot, StoredRow};
use lj_history::files::LinesFile;
use lj_history::smart_exclusions::SmartExclusions;
use lj_player::{Command, SmartAnswer, SmartRequest, TrackDescriptor as Row, TrackId};
use lj_smart::chain::engine_config::SmartEngineConfig;
use lj_smart::engine::QueueLabel;
use lj_smart::SmartPlaylist;
use lj_smart_service::descriptor::smart_descriptor;
use lj_smart_service::{ServiceConfig, SmartService, SmartSettings};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lj-smart-service-test-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// `n` tracks; track `i` is by "Artist {i % 12}".
fn library(n: usize) -> Arc<[lj_core::Track]> {
    (0..n)
        .map(|i| lj_core::Track {
            id: lj_core::TrackId(format!("t{i}")),
            path: PathBuf::from(format!("/stand/a{}/t{i}.flac", i % 12)),
            title: format!("Song {i}"),
            artists: vec![format!("Artist {}", i % 12)],
            credit: None,
            album: Some(format!("Album {}", i % 12)),
            album_artist: None,
            track_number: Some((i % 10) as u32 + 1),
            disc_number: None,
            year: Some(1990 + (i % 30) as i32),
            original_year: None,
            genre: Some(["Rock", "Jazz", "Folk"][i % 3].to_string()),
            duration_ms: 180_000 + (i as u64) * 1_000,
            file_size: 3_000_000,
            mtime_ms: 1_700_000_000_000,
            added_ms: 1_700_000_000_000,
        })
        .collect::<Vec<_>>()
        .into()
}

/// A unit vector per track, pseudo-random but fixed.
fn vector(i: usize) -> Vec<f32> {
    let mut state = (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut v: Vec<f32> = (0..lj_smart::snapshot::AUDIO_DIM)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((state >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
        })
        .collect();
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    v.iter_mut().for_each(|x| *x /= norm);
    v
}

/// Writes the text rows of every track as the analysis process does (no artist knowledge).
fn write_text_rows(dir: &Path, tracks: &[lj_core::Track]) {
    let rows = tracks
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let d = smart_descriptor(t);
            let text = lj_analysis::text::metadata_string(
                d.genre.as_deref(),
                d.artist.as_deref(),
                d.title.as_deref(),
                d.year,
                d.original_year,
                d.language.as_deref(),
                None,
                None,
                true,
            );
            StoredRow {
                id: d.id.clone(),
                vector: vector(i + 1000)[..lj_smart::snapshot::TEXT_DIM].to_vec(),
                identity: Some(token_of(&text_vector_identity(&text))),
            }
        })
        .collect();
    let mut stores = lj_analysis::library::Stores::in_dir(dir);
    stores
        .text
        .save_snapshot(
            lj_smart::engine::TEXT_INDEX_VERSION,
            &Snapshot {
                rows,
                failed: Vec::new(),
            },
        )
        .expect("text rows saved");
}

/// Writes the sound rows of `analysed` as the analysis process does.
fn write_rows(dir: &Path, tracks: &[lj_core::Track], analysed: impl Fn(usize) -> bool) {
    let version = SmartEngineConfig::production(2).model_version;
    let rows = tracks
        .iter()
        .enumerate()
        .filter(|(i, _)| analysed(*i))
        .map(|(i, t)| {
            let d = smart_descriptor(t);
            StoredRow {
                id: d.id.clone(),
                vector: vector(i),
                identity: Some(token_of(&audio_vector_identity(
                    d.audio_uri.as_deref(),
                    d.duration_ms,
                    d.source_revision.as_deref(),
                ))),
            }
        })
        .collect();
    let mut stores = lj_analysis::library::Stores::in_dir(dir);
    stores
        .audio
        .save_snapshot(
            &version,
            &Snapshot {
                rows,
                failed: Vec::new(),
            },
        )
        .expect("rows saved");
}

fn start(dir: &Path, settings: SmartSettings) -> (SmartService, Receiver<Command>) {
    let service = SmartService::start(ServiceConfig {
        settings,
        clock: Some(Arc::new(|| 1_797_336_000_000)),
        zone: Some(Arc::new(|_ms: i64| 0)),
        ..ServiceConfig::new(dir.to_path_buf())
    });
    let (tx, rx) = mpsc::channel();
    service.connect(tx);
    (service, rx)
}

/// The next command within `wait`, other than answers.
fn next_command(rx: &Receiver<Command>, wait: Duration) -> Option<Command> {
    rx.recv_timeout(wait).ok()
}

fn eligible_of(rx: &Receiver<Command>) -> HashSet<String> {
    loop {
        match next_command(rx, Duration::from_secs(30)) {
            Some(Command::SetSmartLibrary(ids)) => {
                return ids.iter().map(|i| i.0.clone()).collect()
            }
            Some(_) => {}
            None => panic!("no library published"),
        }
    }
}

fn ask(service: &SmartService, rx: &Receiver<Command>, request: SmartRequest) -> SmartAnswer {
    let token = request.token;
    service.planner().plan(request);
    loop {
        match next_command(rx, Duration::from_secs(60)) {
            Some(Command::SmartAnswer(a)) if a.token == token => return a,
            Some(_) => {}
            None => panic!("no answer"),
        }
    }
}

fn request(token: u64, seed: &str, queued: &[&str]) -> SmartRequest {
    SmartRequest {
        token,
        seed: Row::new(TrackId(seed.to_string())),
        recent_ids: Vec::new(),
        queued: queued.iter().map(|q| TrackId(q.to_string())).collect(),
        removed: HashSet::new(),
        pool: None,
        may_continue: false,
        taken: None,
    }
}

fn wait_for(service: &SmartService, what: impl Fn(&lj_smart_service::SmartStatus) -> bool) {
    let until = Instant::now() + Duration::from_secs(30);
    while !what(&service.status()) {
        assert!(
            Instant::now() < until,
            "status never came: {:?}",
            service.status()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn smart_may_recommend_the_library_less_hidden_and_excluded_tracks() {
    let dir = temp_dir("eligible");
    let exclusions = SmartExclusions::new(LinesFile::new(dir.join("smart_exclusions.txt")));
    exclusions
        .exclude_track(&lj_history::types::TrackId::new("t2"))
        .unwrap();
    exclusions.exclude_artist("artist 3").unwrap();
    let (service, rx) = start(&dir, SmartSettings::default());
    let tracks = library(12);
    service.set_library(tracks, HashSet::from(["t1".to_string()]), true);
    let eligible = eligible_of(&rx);
    let mut want: HashSet<String> = (0..12).map(|i| format!("t{i}")).collect();
    for gone in ["t1", "t2", "t3"] {
        want.remove(gone);
    }
    assert_eq!(eligible, want);
    // Other surfaces that suggest leave out the same tracks; hidden ones are not in the library.
    let (first, not_recommended) = service.not_recommended();
    assert_eq!(
        *not_recommended,
        HashSet::from(["t2".to_string(), "t3".to_string()])
    );
    // By which name: none for the track that is excluded itself.
    assert_eq!(service.artists_hiding("t3"), ["artist 3"]);
    assert!(service.artists_hiding("t2").is_empty());
    // A track let back in is eligible again at the next change of the exclusions.
    exclusions
        .include_track(&lj_history::types::TrackId::new("t2"))
        .unwrap();
    service.exclusions_changed();
    let mut eligible = eligible_of(&rx);
    while !eligible.contains("t2") {
        eligible = eligible_of(&rx);
    }
    want.insert("t2".to_string());
    assert_eq!(eligible, want);
    let (second, not_recommended) = service.not_recommended();
    assert!(second > first);
    assert_eq!(*not_recommended, HashSet::from(["t3".to_string()]));
    let _ = std::fs::remove_dir_all(&dir);
}

/// An exclusions file that cannot be read (a folder has its name here) is not an empty one: it is
/// read again before the next queue is planned, and what was read before stays in force.
#[test]
fn exclusions_that_could_not_be_read_are_read_before_the_next_plan() {
    let dir = temp_dir("exclusions-unread");
    let file = dir.join("smart_exclusions.txt");
    std::fs::create_dir(&file).unwrap();
    let (service, rx) = start(&dir, SmartSettings::default());
    service.set_library(library(12), HashSet::new(), true);
    eligible_of(&rx);
    std::fs::remove_dir(&file).unwrap();
    SmartExclusions::new(LinesFile::new(file.clone()))
        .exclude_track(&lj_history::types::TrackId::new("t2"))
        .unwrap();
    let excluded = HashSet::from(["t2".to_string()]);
    let _ = service.plan_queue("t0", 5);
    assert_eq!(*service.not_recommended().1, excluded);
    assert!(!eligible_of(&rx).contains("t2"));
    // Unreadable again: the exclusions read before are kept.
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    service.exclusions_changed();
    let _ = service.plan_queue("t0", 5);
    assert_eq!(*service.not_recommended().1, excluded);
    // And what changed meanwhile is read before the next queue once the file can be read again.
    std::fs::remove_dir(&file).unwrap();
    let exclusions = SmartExclusions::new(LinesFile::new(file));
    for id in ["t2", "t4"] {
        exclusions
            .exclude_track(&lj_history::types::TrackId::new(id))
            .unwrap();
    }
    let _ = service.plan_queue("t0", 5);
    assert_eq!(
        *service.not_recommended().1,
        HashSet::from(["t2".to_string(), "t4".to_string()])
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_new_artist_variety_or_marked_playlist_replans_the_smart_rows_ahead() {
    let dir = temp_dir("replan");
    let (service, rx) = start(&dir, SmartSettings::default());
    service.set_library(library(6), HashSet::new(), true);
    eligible_of(&rx);
    let replans = |rx: &Receiver<Command>| {
        let mut n = 0;
        while let Some(c) = next_command(rx, Duration::from_millis(300)) {
            if matches!(c, Command::InvalidateSmartFuture) {
                n += 1;
            }
        }
        n
    };
    service.set_settings(SmartSettings {
        artist_variety: 3,
        ..SmartSettings::default()
    });
    assert_eq!(
        replans(&rx),
        0,
        "the window's first settings replan nothing"
    );
    service.set_settings(SmartSettings {
        artist_variety: 3,
        ..SmartSettings::default()
    });
    assert_eq!(replans(&rx), 0, "the same level changes nothing");
    service.set_settings(SmartSettings {
        artist_variety: 4,
        ..SmartSettings::default()
    });
    assert_eq!(replans(&rx), 1);
    let marked = |ids: &[&str]| SmartPlaylist {
        track_ids: ids.iter().map(|s| s.to_string()).collect(),
        include_in_smart: true,
    };
    service.set_playlists(vec![marked(&["t0", "t1"])]);
    assert_eq!(replans(&rx), 0, "the first playlists only set the groups");
    service.set_playlists(vec![marked(&["t0", "t1"])]);
    assert_eq!(replans(&rx), 0, "unchanged groups");
    service.set_playlists(vec![marked(&["t0", "t2"])]);
    assert_eq!(replans(&rx), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rows_the_analysis_wrote_are_read_once_it_stops() {
    let dir = temp_dir("reload");
    let tracks = library(100);
    let (service, rx) = start(&dir, SmartSettings::default());
    service.set_library(Arc::clone(&tracks), HashSet::new(), true);
    eligible_of(&rx);
    wait_for(&service, |s| s.loaded);
    assert_eq!(service.status().audio_rows, 0);
    // Nothing analysed: the seed has no sound row, and no text row for the tags' fallback.
    let a = ask(&service, &rx, request(1, "t0", &["t0"]));
    assert!(a.track.is_none(), "SMART abstains before any analysis");
    assert_eq!(
        service.status().last_label,
        Some(QueueLabel::MetadataSeedUnanalysed)
    );

    service.set_analysis_running(true);
    write_rows(&dir, &tracks, |_| true);
    service.set_analysis_running(false);
    wait_for(&service, |s| s.audio_rows == 100);
    let a = ask(&service, &rx, request(2, "t5", &["t5"]));
    assert!(a.track.is_some());
    assert_eq!(a.plan_position, Some(1));
    assert_eq!(
        a.personal_changed,
        Some(false),
        "no habits to change it yet"
    );
    assert_eq!(service.status().last_label, Some(QueueLabel::AudioGeometry));
    let _ = std::fs::remove_dir_all(&dir);
}

/// An answer the queue did not take (it changed while SMART chose) is not lost: its track is
/// the next answer, and the plan goes on after it.
#[test]
fn an_answer_the_queue_did_not_take_comes_again() {
    let dir = temp_dir("declined");
    let tracks = library(100);
    write_rows(&dir, &tracks, |_| true);
    let (service, rx) = start(&dir, SmartSettings::default());
    service.set_library(Arc::clone(&tracks), HashSet::new(), true);
    eligible_of(&rx);
    let next = |token: u64, queue: &[&str], taken: Option<u64>| {
        let (seed, before) = queue.split_last().expect("a queue");
        let a = ask(
            &service,
            &rx,
            SmartRequest {
                recent_ids: before.iter().map(|q| TrackId(q.to_string())).collect(),
                taken,
                ..request(token, seed, queue)
            },
        );
        (a.track.expect("a track").id.0, a.plan_position)
    };
    let first = next(1, &["t1", "t5"], None);
    assert_eq!(first.1, Some(1));
    assert_eq!(next(2, &["t1", "t5"], None), first);
    let queue = ["t1", "t5", first.0.as_str()];
    let second = next(3, &queue, Some(2));
    assert_eq!(second.1, Some(2));
    assert_ne!(second.0, first.0);
    assert_eq!(next(4, &queue, Some(2)), second);
    let queue = ["t1", "t5", first.0.as_str(), second.0.as_str()];
    assert_eq!(next(5, &queue, Some(4)).1, Some(3));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_seed_not_analysed_yet_plans_from_its_tags_and_is_not_remembered_as_failed() {
    let dir = temp_dir("unanalysed");
    let tracks = library(100);
    write_rows(&dir, &tracks, |i| i != 7);
    write_text_rows(&dir, &tracks);
    let (service, rx) = start(&dir, SmartSettings::default());
    service.set_library(Arc::clone(&tracks), HashSet::new(), true);
    eligible_of(&rx);
    let a = ask(&service, &rx, request(1, "t7", &["t7"]));
    assert!(a.track.is_some());
    assert_eq!(
        service.status().last_label,
        Some(QueueLabel::MetadataSeedUnanalysed)
    );
    // Its row arrives: it plans from its sound.
    write_rows(&dir, &tracks, |_| true);
    service.set_analysis_running(false);
    wait_for(&service, |s| s.audio_rows == 100);
    let a = ask(&service, &rx, request(2, "t7", &["t7", "t50"]));
    assert!(a.track.is_some());
    assert_eq!(service.status().last_label, Some(QueueLabel::AudioGeometry));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn when_smart_abstains_the_longest_unheard_track_keeps_the_music_going() {
    let dir = temp_dir("continuation");
    let tracks = library(100);
    write_rows(&dir, &tracks, |_| true);
    let (service, rx) = start(&dir, SmartSettings::default());
    service.set_library(Arc::clone(&tracks), HashSet::new(), true);
    eligible_of(&rx);
    // A queue started from a list outside the library: SMART's plan is of the library, none of
    // it may be queued from this pool, so SMART abstains.
    let outside: Vec<Row> = (0..3)
        .map(|i| Row {
            artist: Some(format!("Guest {i}")),
            ..Row::new(TrackId(format!("x{i}")))
        })
        .collect();
    let mut r = request(1, "t0", &["t0"]);
    r.pool = Some(outside.clone().into());
    let a = ask(&service, &rx, r.clone());
    assert!(a.track.is_none(), "no continuation unless allowed");
    r.token = 2;
    r.may_continue = true;
    let a = ask(&service, &rx, r.clone());
    assert!(a.continuation);
    assert_eq!(a.plan_position, None);
    assert_eq!(a.track.map(|t| t.id.0), Some("x0".to_string()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn smart_switched_off_reads_nothing_and_answers_nothing() {
    let dir = temp_dir("off");
    let tracks = library(100);
    write_rows(&dir, &tracks, |_| true);
    let (service, rx) = start(
        &dir,
        SmartSettings {
            enabled: false,
            ..SmartSettings::default()
        },
    );
    service.set_library(tracks, HashSet::new(), true);
    eligible_of(&rx);
    let a = ask(&service, &rx, request(1, "t0", &["t0"]));
    assert!(a.track.is_none());
    assert!(!service.status().loaded, "the stored analysis was not read");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_habits_are_given_to_the_statistics_and_not_with_smart_off() {
    use lj_history::types::ListenEvent;
    let dir = temp_dir("habits");
    let store = lj_history::files::FileHistoryStore::in_directory(&dir);
    let history = lj_history::ListeningHistory::new(store);
    let listens = (0..20).map(|i| ListenEvent {
        track_id: lj_history::types::TrackId::new(format!("t{}", i % 2)),
        started_at_ms: 1_797_336_000_000 - (20 - i / 2) * 86_400_000 + (i % 2) * 210_000,
        played_ms: 200_000,
        track_duration_ms: Some(200_000),
        completed: true,
        skipped: false,
        shuffle_mode: Some("OFF".into()),
        listened_ms: Some(200_000),
        origin: None,
        left_at_ms: None,
    });
    history.replace(listens.collect()).unwrap();
    let tracks = library(100);
    let service = SmartService::start(ServiceConfig {
        clock: Some(Arc::new(|| 1_797_336_000_000)),
        zone: Some(Arc::new(|_ms: i64| 0)),
        history: Some(Arc::new(history)),
        ..ServiceConfig::new(dir.to_path_buf())
    });
    assert!(service.personal_model().is_none(), "no library yet");
    let (tx, rx) = mpsc::channel();
    service.connect(tx);
    service.set_library(tracks, HashSet::new(), true);
    eligible_of(&rx);
    let model = service.personal_model().expect("the habits");
    assert!(model.song_count() > 0);
    service.set_settings(SmartSettings {
        enabled: false,
        ..SmartSettings::default()
    });
    assert!(service.personal_model().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn smart_switched_off_lets_go_of_what_it_read_and_reads_it_again_when_on() {
    let dir = temp_dir("off-later");
    let tracks = library(100);
    write_rows(&dir, &tracks, |_| true);
    let (service, rx) = start(&dir, SmartSettings::default());
    service.set_library(tracks, HashSet::new(), true);
    eligible_of(&rx);
    wait_for(&service, |s| s.loaded && s.audio_rows == 100);
    service.set_settings(SmartSettings {
        enabled: false,
        ..SmartSettings::default()
    });
    wait_for(&service, |s| !s.loaded && s.audio_rows == 0);
    assert!(ask(&service, &rx, request(1, "t5", &["t5"]))
        .track
        .is_none());
    service.set_settings(SmartSettings::default());
    let a = ask(&service, &rx, request(2, "t5", &["t5"]));
    assert!(a.track.is_some());
    assert_eq!(service.status().audio_rows, 100);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_planned_start_queues_the_library_after_its_seed_and_nothing_with_smart_off() {
    let dir = temp_dir("planned");
    let tracks = library(100);
    write_rows(&dir, &tracks, |_| true);
    let (service, rx) = start(&dir, SmartSettings::default());
    service.set_library(Arc::clone(&tracks), HashSet::from(["t5".to_string()]), true);
    eligible_of(&rx);
    let planned = service.plan_queue("t0", 20).expect("a plan");
    assert_eq!(planned.tracks.len(), 20);
    assert!(planned.label.is_some());
    // Never the seed, never a hidden track; every row numbered by its place in the plan.
    for (i, t) in planned.tracks.iter().enumerate() {
        assert_ne!(t.id.0, "t0");
        assert_ne!(t.id.0, "t5");
        assert_eq!(planned.positions.get(&t.id), Some(&(i as i32 + 1)));
    }
    // A seed the library does not hold plans nothing.
    assert!(service.plan_queue("elsewhere", 20).is_none());
    service.set_settings(SmartSettings {
        enabled: false,
        ..SmartSettings::default()
    });
    assert!(service.plan_queue("t0", 20).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The fit smart crossfade asks for, and the seam it reaches the player as.
fn fit_of(
    service: &SmartService,
    rx: &Receiver<Command>,
    from: &str,
    to: &str,
) -> Option<lj_playback::adaptive_crossfade::TransitionFit> {
    let mut source = service
        .planner()
        .transition_fits()
        .expect("SMART reads fits");
    // The read never waits: the answer comes back as a command.
    assert_eq!(source.fit(&TrackId(from.into()), &TrackId(to.into())), None);
    loop {
        match next_command(rx, Duration::from_secs(60)) {
            Some(Command::TransitionFit {
                outgoing,
                incoming,
                fit,
            }) => {
                assert_eq!((outgoing.0.as_str(), incoming.0.as_str()), (from, to));
                return fit;
            }
            Some(_) => {}
            None => panic!("no fit"),
        }
    }
}

#[test]
fn smart_crossfade_s_seams_are_read_by_the_engine_and_answered_to_the_player() {
    let dir = temp_dir("fits");
    let tracks = library(100);
    write_rows(&dir, &tracks, |i| i != 99);
    let (service, rx) = start(&dir, SmartSettings::default());
    service.set_library(tracks, HashSet::new(), true);
    eligible_of(&rx);
    let fit = fit_of(&service, &rx, "t0", "t1").expect("two analysed tracks fit");
    assert!((0.0..=1.0).contains(&fit.closeness), "{fit:?}");
    // A track not analysed has no fit: the seam keeps the slider.
    assert_eq!(fit_of(&service, &rx, "t0", "t99"), None);
    drop(service);

    // With SMART off, nothing is read for a seam either.
    let (service, rx) = start(
        &dir,
        SmartSettings {
            enabled: false,
            ..SmartSettings::default()
        },
    );
    assert_eq!(fit_of(&service, &rx, "t0", "t1"), None);
    assert!(!service.status().loaded, "the stored analysis was not read");
}

#[test]
fn search_by_meaning_answers_the_nearest_shown_text_rows_and_nothing_without_smart_or_model() {
    let dir = temp_dir("semantic");
    let tracks = library(60);
    write_rows(&dir, &tracks, |_| true);
    write_text_rows(&dir, &tracks);
    let hidden = HashSet::from(["t5".to_string()]);

    // Without the models nothing is encoded, so nothing is found.
    let (bare, rx) = start(&dir, SmartSettings::default());
    bare.set_library(Arc::clone(&tracks), hidden.clone(), true);
    eligible_of(&rx);
    assert!(bare.semantic_search("rock", 20).candidates.is_empty());
    drop(bare);

    let models = lj_analysis::assets::models_dir();
    let service = SmartService::start(ServiceConfig {
        settings: SmartSettings::default(),
        models_dir: Some(models.clone()),
        clock: Some(Arc::new(|| 1_797_336_000_000)),
        zone: Some(Arc::new(|_ms: i64| 0)),
        ..ServiceConfig::new(dir.clone())
    });
    let (tx, rx) = mpsc::channel();
    service.connect(tx);
    service.set_library(Arc::clone(&tracks), hidden.clone(), true);
    eligible_of(&rx);

    // The answer is the nearest rows to the query's vector, the hidden track left out.
    let encoder = lj_analysis::text::TextEncoder::new(
        &std::fs::read(models.join(lj_analysis::assets::TEXT_MODEL)).unwrap(),
        &std::fs::read_to_string(models.join(lj_analysis::assets::TEXT_VOCAB)).unwrap(),
    )
    .unwrap();
    let query = lj_search::meaning::encode_query(&encoder, "rock").unwrap();
    let mut table = lj_analysis::index::VectorTable::new(lj_smart::snapshot::TEXT_DIM, false);
    for (i, t) in tracks.iter().enumerate() {
        let id = smart_descriptor(t).id;
        table
            .upsert(&id, &vector(i + 1000)[..lj_smart::snapshot::TEXT_DIM])
            .unwrap();
    }
    let hidden_ids: HashSet<String> = tracks
        .iter()
        .filter(|t| hidden.contains(&t.id.0))
        .map(|t| smart_descriptor(t).id)
        .collect();
    let expected = lj_search::meaning::nearest(&table, &query, 200, &hidden_ids);
    let answer = service.semantic_search(" rock ", 200);
    assert_eq!(answer.candidates.len(), 59);
    assert_eq!(answer.candidates, expected);
    assert!(answer.encode > Duration::ZERO);

    assert!(service.semantic_search("   ", 200).candidates.is_empty());
    assert!(service.semantic_search("rock", 0).candidates.is_empty());
    service.set_settings(SmartSettings {
        enabled: false,
        ..SmartSettings::default()
    });
    assert!(service.semantic_search("rock", 200).candidates.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A search asked as the analysis ends reads what it wrote, and is not answered from the rows of
/// before.
#[test]
fn search_by_meaning_reads_the_rows_written_since_the_last_one() {
    let dir = temp_dir("semantic-new-rows");
    let tracks = library(60);
    write_rows(&dir, &tracks, |_| true);
    let service = SmartService::start(ServiceConfig {
        models_dir: Some(lj_analysis::assets::models_dir()),
        clock: Some(Arc::new(|| 1_797_336_000_000)),
        zone: Some(Arc::new(|_ms: i64| 0)),
        ..ServiceConfig::new(dir.clone())
    });
    let (tx, rx) = mpsc::channel();
    service.connect(tx);
    service.set_library(Arc::clone(&tracks), HashSet::new(), true);
    eligible_of(&rx);
    assert!(service.semantic_search("rock", 200).candidates.is_empty());
    service.set_analysis_running(true);
    write_text_rows(&dir, &tracks);
    service.set_analysis_running(false);
    let found = service.semantic_search("rock", 200).candidates;
    assert_eq!(found.len(), 60);
    drop(service);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A press's plan goes to SMART's impression log (one si1 line per planned row, a new queue named
/// after the seed's content hash), the served row is followed, and hearts after the first list
/// are logged by content hash.
#[test]
fn a_press_logs_its_plan_and_hearts_go_to_the_log() {
    use lj_history::smart_log::{parse, SmartLogLine};
    let dir = temp_dir("smart-log");
    let tracks = library(100);
    write_rows(&dir, &tracks, |_| true);
    let log = Arc::new(lj_history::smart_recorder::SmartLogRecorder::in_directory(
        &dir,
    ));
    let service = SmartService::start(ServiceConfig {
        clock: Some(Arc::new(|| 1_797_336_000_000)),
        zone: Some(Arc::new(|_ms: i64| 0)),
        smart_log: Some(Arc::clone(&log)),
        ..ServiceConfig::new(dir.clone())
    });
    let (tx, rx) = mpsc::channel();
    service.connect(tx);
    service.set_library(Arc::clone(&tracks), HashSet::new(), true);
    eligible_of(&rx);
    let a = ask(&service, &rx, request(1, "t5", &["t5"]));
    assert!(a.track.is_some());
    let read = || -> Vec<SmartLogLine> {
        std::fs::read_to_string(dir.join("smart_impressions.log"))
            .unwrap_or_default()
            .lines()
            .filter_map(parse)
            .collect()
    };
    let lines = read();
    assert_eq!(
        lines.len(),
        lj_smart::engine::chooser::CHAIN_LENGTH,
        "{lines:?}"
    );
    let seed = lj_smart_service::descriptor::content_hash(
        &lj_smart_service::descriptor::content_key(&smart_descriptor(&tracks[5])),
    );
    for (i, l) in lines.iter().enumerate() {
        let SmartLogLine::Impression(imp) = l else {
            panic!("{l:?}")
        };
        assert_eq!(imp.queue, format!("{}.c.1797336000000", &seed[..12]));
        assert_eq!(
            (imp.plan, imp.hop, imp.rank),
            (0, i as i32 + 1, i as i32 + 1)
        );
        assert_eq!(imp.track.len(), 16);
    }
    // Hearts: the first list is the baseline, the next one's change is logged.
    service.set_favourites(vec!["t1".into()]);
    service.set_favourites(vec!["t1".into(), "t2".into()]);
    let until = Instant::now() + Duration::from_secs(10);
    while read().len() == lj_smart::engine::chooser::CHAIN_LENGTH {
        assert!(Instant::now() < until, "no heart logged");
        std::thread::sleep(Duration::from_millis(10));
    }
    let hearts: Vec<_> = read()
        .into_iter()
        .filter_map(|l| match l {
            SmartLogLine::Favorite(f) => Some((f.track, f.favourite)),
            _ => None,
        })
        .collect();
    let t2 = lj_smart_service::descriptor::content_hash(
        &lj_smart_service::descriptor::content_key(&smart_descriptor(&tracks[2])),
    );
    assert_eq!(hearts, [(t2, true)]);
    drop(service);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Rebuild: once told the analysis was deleted, the engine reads the stores again.
#[test]
fn a_cleared_analysis_is_read_again() {
    let dir = temp_dir("cleared");
    let tracks = library(100);
    write_rows(&dir, &tracks, |_| true);
    let (service, rx) = start(&dir, SmartSettings::default());
    service.set_library(Arc::clone(&tracks), HashSet::new(), true);
    eligible_of(&rx);
    wait_for(&service, |s| s.loaded && s.audio_rows == 100);
    lj_analysis::library::Library::open_dir(&dir)
        .clear()
        .unwrap();
    service.analysis_cleared();
    wait_for(&service, |s| s.loaded && s.audio_rows == 0);
    let _ = std::fs::remove_dir_all(&dir);
}
