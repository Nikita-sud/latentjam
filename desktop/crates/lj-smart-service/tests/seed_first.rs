// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! SMART started from a song that is not analysed yet: the song is asked for first and the queue
//! is planned from its sound. Mostly with an analysis the test answers by hand; the last test runs
//! the analysis process with the models of the repository on songs it writes itself.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lj_analysis::identity::{audio_vector_identity, text_vector_identity, token_of};
use lj_analysis::library::{Library, Stores};
use lj_analysis::store::{Snapshot, StoredRow};
use lj_app_analysis::{Analysis, Config, FirstReply, FirstRows, State};
use lj_player::{Command, SmartAnswer, SmartRequest, TrackDescriptor as Row, TrackId};
use lj_smart::engine::QueueLabel;
use lj_smart_service::descriptor::smart_descriptor;
use lj_smart_service::{ServiceConfig, SmartService, SmartSettings, PLANNED_START_WAIT, SEED_WAIT};

const LONG: Duration = Duration::from_secs(60);

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("lj-seed-first-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn library(n: usize) -> Vec<lj_core::Track> {
    (0..n)
        .map(|i| lj_core::Track {
            id: lj_core::TrackId(format!("t{i}")),
            path: PathBuf::from(format!("/stand/t{i}.flac")),
            title: format!("Song {i}"),
            artists: vec![format!("Artist {}", i % 12)],
            credit: None,
            album: None,
            album_artist: None,
            track_number: None,
            disc_number: None,
            year: Some(1990 + (i % 30) as i32),
            original_year: None,
            genre: Some(["Rock", "Jazz", "Folk"][i % 3].to_string()),
            duration_ms: 180_000,
            file_size: 3_000_000,
            mtime_ms: 1_700_000_000_000,
            added_ms: 0,
        })
        .collect()
}

/// A fixed pseudo-random vector.
fn vector(i: usize, dim: usize) -> Vec<f32> {
    let mut x = (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (0..dim)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 40) as f32 / (1u64 << 23) as f32 - 1.0
        })
        .collect()
}

const AUDIO: usize = lj_smart::snapshot::AUDIO_DIM;
const TEXT: usize = lj_smart::snapshot::TEXT_DIM;

/// The rows of every track of `tracks` as the analysis writes them, the sound of those `heard`.
fn write_rows(dir: &Path, tracks: &[lj_core::Track], heard: impl Fn(usize) -> bool) {
    let row = |id: &str, vector: Vec<f32>, identity: String| StoredRow {
        id: id.to_string(),
        vector,
        identity: Some(token_of(&identity)),
    };
    let (mut audio, mut text) = (Vec::new(), Vec::new());
    for (i, t) in tracks.iter().enumerate() {
        let d = smart_descriptor(t);
        let identity = audio_vector_identity(
            d.audio_uri.as_deref(),
            d.duration_ms,
            d.source_revision.as_deref(),
        );
        if heard(i) {
            audio.push(row(&d.id, vector(i, AUDIO), identity));
        }
        let words = lj_analysis::text::metadata_string(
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
        text.push(row(
            &d.id,
            vector(i + 1000, TEXT),
            text_vector_identity(&words),
        ));
    }
    let snapshot = |rows| Snapshot {
        rows,
        failed: Vec::new(),
    };
    let mut stores = Stores::in_dir(dir);
    let version = lj_analysis::audio::AUDIO_MODEL_VERSION;
    stores
        .audio
        .save_snapshot(version, &snapshot(audio))
        .unwrap();
    let version = lj_smart::engine::TEXT_INDEX_VERSION;
    stores.text.save_snapshot(version, &snapshot(text)).unwrap();
}

/// The analysis the test answers by hand.
struct Rig {
    service: SmartService,
    player: Receiver<Command>,
    asked: Receiver<(lj_core::Track, FirstReply)>,
    _dir: Scratch,
    tracks: Vec<lj_core::Track>,
}

/// 100 songs, all but 7, 8 and 9 analysed.
fn rig(name: &str) -> Rig {
    let dir = Scratch::new(name);
    let tracks = library(100);
    write_rows(&dir.0, &tracks, |i| !(7..10).contains(&i));
    rig_over(dir, tracks)
}

fn rig_over(dir: Scratch, tracks: Vec<lj_core::Track>) -> Rig {
    let (service, player) = start(&dir.0);
    let (tx, asked) = mpsc::channel();
    service.connect_analysis(Arc::new(move |t, reply| drop(tx.send((t, reply)))));
    service.set_library(tracks.clone().into(), HashSet::new(), true);
    until("the engine", || service.status().loaded);
    Rig {
        service,
        player,
        asked,
        _dir: dir,
        tracks,
    }
}

fn start(dir: &Path) -> (SmartService, Receiver<Command>) {
    let service = SmartService::start(ServiceConfig {
        clock: Some(Arc::new(|| 1_797_336_000_000)),
        zone: Some(Arc::new(|_ms: i64| 0)),
        ..ServiceConfig::new(dir.to_path_buf())
    });
    let (tx, rx): (Sender<Command>, _) = mpsc::channel();
    service.connect(tx);
    (service, rx)
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + LONG;
    while !done() {
        assert!(Instant::now() < end, "waiting for {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn send(service: &SmartService, token: u64, seed: &str, queued: &[&str]) {
    service.planner().plan(SmartRequest {
        token,
        seed: Row::new(TrackId(seed.to_string())),
        recent_ids: Vec::new(),
        queued: queued.iter().map(|q| TrackId(q.to_string())).collect(),
        removed: HashSet::new(),
        pool: None,
        may_continue: false,
        taken: None,
    });
}

fn answer(player: &Receiver<Command>, token: u64) -> SmartAnswer {
    loop {
        match player.recv_timeout(LONG).expect("an answer") {
            Command::SmartAnswer(a) if a.token == token => return a,
            _ => {}
        }
    }
}

/// The rows of track `i` as the analysis tells them.
fn rows(i: usize) -> FirstRows {
    FirstRows {
        audio: vector(i, AUDIO),
        text: None,
        sem_text: None,
    }
}

impl Rig {
    fn press(&self, token: u64, seed: &str) {
        send(&self.service, token, seed, &[seed]);
    }

    fn label(&self) -> Option<QueueLabel> {
        self.service.status().last_label
    }

    fn asked(&self) -> (lj_core::Track, FirstReply) {
        self.asked.recv_timeout(LONG).expect("the song asked for")
    }

    fn not_asked(&self) {
        assert!(self.asked.try_recv().is_err(), "asked for");
    }

    /// The next song the player is told to plan from again, within `wait`.
    fn replanned(&self, wait: Duration) -> Option<String> {
        let end = Instant::now() + wait;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.player.recv_timeout(left) {
                Ok(Command::ReplanSmartFrom(id)) => return Some(id.0),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
    }
}

#[test]
fn the_song_is_analysed_first_and_the_queue_is_the_one_its_stored_row_gives() {
    let r = rig("sound");
    r.press(1, "t7");
    let (track, reply) = r.asked();
    assert_eq!(track, r.tracks[7]);
    assert!(r
        .player
        .try_iter()
        .all(|c| !matches!(c, Command::SmartAnswer(_))));
    reply(Some(rows(7)));
    let first = answer(&r.player, 1);
    assert_eq!(r.label(), Some(QueueLabel::AudioGeometry));
    // The rest of the plan, and a second press, ask nothing.
    r.press(2, "t7");
    answer(&r.player, 2);
    r.not_asked();
    drop(r);

    // The same song with its row in the store from the start.
    let dir = Scratch::new("sound-stored");
    let tracks = library(100);
    write_rows(&dir.0, &tracks, |i| !(8..10).contains(&i));
    let stored = rig_over(dir, tracks);
    stored.press(1, "t7");
    assert_eq!(answer(&stored.player, 1), first);
    stored.not_asked();
}

#[test]
fn a_song_that_cannot_be_analysed_is_planned_from_its_tags_at_once() {
    let r = rig("refused");
    r.press(1, "t7");
    r.asked().1(None);
    let begun = Instant::now();
    assert!(answer(&r.player, 1).track.is_some());
    assert!(begun.elapsed() < SEED_WAIT);
    assert_eq!(r.label(), Some(QueueLabel::MetadataSeedUnanalysed));
    assert_eq!(r.replanned(Duration::from_millis(200)), None);
}

/// Without the rows a plan by sound needs, the song's own changes nothing: no wait. The same for a
/// song outside the library, and with SMART off.
#[test]
fn nothing_is_asked_where_the_sound_would_not_be_used() {
    let dir = Scratch::new("few");
    let tracks = library(100);
    write_rows(&dir.0, &tracks, |i| i < 5);
    let r = rig_over(dir, tracks);
    r.press(1, "t7");
    answer(&r.player, 1);
    r.not_asked();
    drop(r);
    let r = rig("unknown");
    r.press(1, "ext:abc");
    answer(&r.player, 1);
    r.press(2, "elsewhere");
    answer(&r.player, 2);
    r.service.set_settings(SmartSettings {
        enabled: false,
        ..SmartSettings::default()
    });
    r.press(3, "t7");
    assert!(answer(&r.player, 3).track.is_none());
    r.not_asked();
}

#[test]
fn a_late_song_replans_the_queue_that_was_planned_without_it() {
    let r = rig("late");
    let begun = Instant::now();
    r.press(1, "t7");
    let (_, reply) = r.asked();
    assert!(answer(&r.player, 1).track.is_some());
    assert!(begun.elapsed() >= SEED_WAIT);
    assert_eq!(r.label(), Some(QueueLabel::MetadataSeedUnanalysed));
    // No press waits for it again.
    let begun = Instant::now();
    r.press(2, "t7");
    answer(&r.player, 2);
    assert!(begun.elapsed() < SEED_WAIT);
    r.not_asked();
    reply(Some(rows(7)));
    assert_eq!(r.replanned(LONG).as_deref(), Some("t7"));
    r.press(3, "t7");
    assert_eq!(answer(&r.player, 3).plan_position, Some(1));
    assert_eq!(r.label(), Some(QueueLabel::AudioGeometry));
    r.not_asked();
}

#[test]
fn the_last_of_several_presses_wins() {
    let r = rig("presses");
    r.press(1, "t7");
    let (_, seven) = r.asked();
    r.press(2, "t8");
    let (track, eight) = r.asked();
    assert_eq!(track.id.0, "t8", "the wait for t7 ended");
    // t7 comes after all: its queue is gone.
    seven(Some(rows(7)));
    // The same press once more (the library was published again): one wait, one question.
    r.press(3, "t8");
    std::thread::sleep(Duration::from_millis(50));
    r.not_asked();
    eight(Some(rows(8)));
    assert_eq!(answer(&r.player, 3).plan_position, Some(1));
    assert_eq!(r.label(), Some(QueueLabel::AudioGeometry));
    assert_eq!(r.replanned(Duration::from_millis(200)), None);
}

#[test]
fn off_a_rebuild_and_the_end_do_not_wait_for_the_song() {
    let ends: [fn(&SmartService); 3] = [
        |s| {
            s.set_settings(SmartSettings {
                enabled: false,
                ..SmartSettings::default()
            })
        },
        |s| s.analysis_cleared(),
        |s| s.shutdown(),
    ];
    for end in ends {
        let r = rig("ends");
        r.press(1, "t7");
        let (_, _reply) = r.asked();
        let begun = Instant::now();
        end(&r.service);
        answer(&r.player, 1);
        assert!(begun.elapsed() < SEED_WAIT / 2, "{:?}", begun.elapsed());
    }
}

/// A start that plays only once it is planned waits less; a top-up of the queue that plays
/// meanwhile does not end its wait.
#[test]
fn a_planned_start_waits_for_the_song_too() {
    let r = rig("start");
    std::thread::scope(|scope| {
        let plan = scope.spawn(|| r.service.plan_queue("t7", 10));
        let (_, reply) = r.asked();
        r.press(1, "t0");
        std::thread::sleep(Duration::from_millis(50));
        reply(Some(rows(7)));
        let plan = plan.join().unwrap().expect("a plan");
        assert_eq!(plan.label, Some(QueueLabel::AudioGeometry));
        answer(&r.player, 1);
    });
    let begun = Instant::now();
    let plan = r.service.plan_queue("t8", 10).expect("a plan");
    assert_eq!(plan.label, Some(QueueLabel::MetadataSeedUnanalysed));
    assert!(begun.elapsed() >= PLANNED_START_WAIT);
    assert_eq!(r.asked().0.id.0, "t8");
}

/// A queue that goes on from tags asks for a song when it is planned, not for every row.
#[test]
fn a_long_queue_asks_for_one_song_in_twelve_rows() {
    let dir = Scratch::new("storm");
    let tracks = library(300);
    write_rows(&dir.0, &tracks, |i| i < 80);
    let r = rig_over(dir, tracks);
    let mut queue = vec!["t200".to_string()];
    let mut asked = 0;
    for token in 0..36 {
        let seed = queue.last().unwrap().clone();
        let from = queue.len().saturating_sub(11);
        r.service.planner().plan(SmartRequest {
            token,
            seed: Row::new(TrackId(seed)),
            recent_ids: queue[from..queue.len() - 1]
                .iter()
                .map(|q| TrackId(q.clone()))
                .collect(),
            queued: queue.iter().map(|q| TrackId(q.clone())).collect(),
            removed: HashSet::new(),
            pool: None,
            may_continue: false,
            taken: token.checked_sub(1),
        });
        let next = loop {
            if let Ok((_, reply)) = r.asked.try_recv() {
                asked += 1;
                reply(None);
            }
            match r.player.recv_timeout(Duration::from_millis(5)) {
                Ok(Command::SmartAnswer(a)) => break a.track.expect("a row"),
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(e) => panic!("{e}"),
            }
        };
        queue.push(next.id.0);
    }
    assert!((1..=3).contains(&asked), "{asked}");
}

// ----- with the analysis process and the models -----

const WORKER_ENV: &str = "LJ_SEED_FIRST_WORKER";

/// Not a test of its own: the analysis process of the test below.
#[test]
fn worker_entry() {
    if std::env::var_os(WORKER_ENV).is_some() {
        lj_app_analysis::worker_main();
    }
}

/// A song of `seconds`: a few tones that differ by `i`, 16-bit mono WAV.
fn write_song(path: &Path, i: usize, seconds: usize) {
    const RATE: usize = 22_050;
    let samples = (0..RATE * seconds).flat_map(|n| {
        let t = n as f32 / RATE as f32;
        let tone = |f: f32| (t * f * std::f32::consts::TAU).sin();
        let beat = if (t * (1.0 + i as f32 * 0.3)).fract() < 0.5 {
            1.0
        } else {
            0.3
        };
        let v = beat * (tone(110.0 + 37.0 * i as f32) + 0.5 * tone(440.0 + 91.0 * i as f32));
        ((v * 9_000.0) as i16).to_le_bytes()
    });
    let data: Vec<u8> = samples.collect();
    let mut out = Vec::with_capacity(data.len() + 44);
    out.extend(b"RIFF");
    out.extend((36 + data.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    out.extend((RATE as u32).to_le_bytes());
    out.extend((RATE as u32 * 2).to_le_bytes());
    out.extend(b"\x02\0\x10\0data");
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    std::fs::write(path, out).unwrap();
}

fn analysis(data: &Path) -> Arc<Analysis> {
    let exe = std::env::current_exe().unwrap();
    let build = lj_app_analysis::protocol::build_identity(Some(&exe));
    let args = ["worker_entry", "--exact", "--nocapture"].map(String::from);
    let envs = [
        (WORKER_ENV, "1".to_string()),
        (lj_app_analysis::protocol::APP_BUILD_ENV, build),
    ];
    let envs = envs.map(|(k, v)| (k.to_string(), v));
    Arc::new(Analysis::start(Config {
        models_dir: Some(lj_analysis::assets::models_dir()),
        backend: Box::new(lj_app_analysis::backend::ChildBackend::new(
            exe,
            args.into(),
            envs.into(),
        )),
        workers: 2,
        power: Box::new(|| None),
        ..Config::for_app(data.to_path_buf())
    }))
}

#[test]
fn the_analysis_process_gives_the_row_a_pass_writes() {
    let music = Scratch::new("real-music");
    let names = ["a", "b", "c", "seed"];
    let real: Vec<lj_core::Track> = (names.iter().enumerate())
        .map(|(i, n)| {
            let path = music.0.join(format!("{n}.wav"));
            write_song(&path, i, 40);
            lj_core::Track {
                id: lj_core::track_key(&path),
                file_size: std::fs::metadata(&path).unwrap().len(),
                duration_ms: 40_000,
                path,
                ..library(20 + i).pop().unwrap()
            }
        })
        .collect();
    let seed = real[3].clone();

    // A pass over all four.
    let by_pass = Scratch::new("real-pass");
    let a = analysis(&by_pass.0);
    a.set_library(real.clone().into(), [], true);
    until("the pass", || a.status().state == State::Done);
    assert_eq!(a.status().done, 4);
    a.shutdown();

    // SMART from the seed, over a library whose other songs are analysed.
    let dir = Scratch::new("real-first");
    let mut tracks = library(100);
    write_rows(&dir.0, &tracks, |_| true);
    tracks.push(seed.clone());
    let a = analysis(&dir.0);
    let (service, player) = start(&dir.0);
    let first = Arc::clone(&a);
    service.connect_analysis(Arc::new(move |t, reply| first.analyse_first(t, reply)));
    service.set_library(tracks.into(), HashSet::new(), true);
    until("the engine", || service.status().loaded);
    let id = seed.id.0.as_str();
    // A slow machine (a debug build) may take longer than SMART waits: then it is told late.
    send(&service, 1, id, &[id]);
    answer(&player, 1);
    if service.status().last_label != Some(QueueLabel::AudioGeometry) {
        until("the late row", || {
            player
                .try_iter()
                .any(|c| matches!(c, Command::ReplanSmartFrom(_)))
        });
        send(&service, 2, id, &[id]);
        answer(&player, 2);
    }
    assert_eq!(service.status().last_label, Some(QueueLabel::AudioGeometry));
    // A file that is not there (a drive taken out): refused, and not tried again.
    let missing = library(200).pop().unwrap();
    for _ in 0..2 {
        let (tx, rx) = mpsc::channel();
        let reply = Box::new(move |rows| drop(tx.send(rows)));
        a.analyse_first(missing.clone(), reply);
        assert_eq!(rx.recv_timeout(LONG).unwrap(), None);
    }
    service.shutdown();
    a.shutdown();

    let (pass, first) = (Library::open_dir(&by_pass.0), Library::open_dir(&dir.0));
    // Not the bits: every opening and saving of the store brings its rows to unit length again,
    // which moves the last ones, and how many there were depends on when the processes ended. In
    // 5,000 rounds a value moved by 8e-7 of itself at most.
    let same = |a: Option<Vec<f32>>, b: Option<Vec<f32>>| {
        let (a, b) = (a.expect("a row"), b.expect("a row"));
        assert_eq!(a.len(), b.len());
        for (a, b) in a.iter().zip(&b) {
            assert!((a - b).abs() <= 1e-6 * a.abs(), "{a} {b}");
        }
    };
    same(first.audio_vector(id), pass.audio_vector(id));
    same(first.text_vector(id), pass.text_vector(id));
    same(
        first.semantic_text_vector(id),
        pass.semantic_text_vector(id),
    );
    assert_eq!(first.energy(id), pass.energy(id));
    assert_eq!(first.counts()[0], 101, "the other rows are still there");
}
