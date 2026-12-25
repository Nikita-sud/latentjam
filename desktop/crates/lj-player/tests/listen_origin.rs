// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What a listen's line says of where it came from, by real play: the collection the queue was
//! started from, the place the listener picked it, and whether their habits changed SMART's pick.
//! No sound device is opened.

mod common;

use std::path::Path;

use common::*;
use lj_history::ListenStart;
use lj_player::{
    Command, PickSurface, QueueRow, QueueSource, QueueSourceKind, RepeatMode, ShuffleMode,
    SmartAnswer, SmartPlanner, SmartRequest, TrackDescriptor,
};

fn tracks(dir: &Path, n: usize) -> Vec<TrackDescriptor> {
    (0..n)
        .map(|i| {
            let path = dir.join(format!("t{i}.flac"));
            write_flac(&path, RATE, &level(3277, 1.0, RATE));
            track(&path, &format!("t{i}"), 1_000)
        })
        .collect()
}

/// Answers every request with the next of its tracks.
struct Next(Vec<TrackDescriptor>, std::sync::mpsc::Sender<SmartAnswer>);

impl SmartPlanner for Next {
    fn plan(&mut self, request: SmartRequest) {
        let answer = match self.0.is_empty() {
            true => SmartAnswer::nothing(request.token),
            false => SmartAnswer {
                track: Some(self.0.remove(0)),
                plan_position: Some(1),
                personal_changed: Some(self.0.len() == 1),
                ..SmartAnswer::nothing(request.token)
            },
        };
        self.1.send(answer).unwrap();
    }
}

fn playlist() -> Option<QueueSource> {
    Some(QueueSource::playlist("p-7", "Evening"))
}

fn start(rig: &mut Rig, source: Option<QueueSource>, tracks: &[TrackDescriptor]) {
    rig.send(Command::NextStartFrom {
        source,
        surface: None,
    });
    rig.send(Command::PlayTracks {
        tracks: tracks.to_vec(),
        index: 0,
    });
}

/// Ends the listen in progress; each listen of the log as (track, parent).
fn listens(rig: &mut Rig) -> Vec<(String, Option<String>)> {
    rig.send(Command::Pause);
    rig.run_ms(1_200);
    let events = rig.core.history().unwrap().history().all_events().unwrap();
    events
        .iter()
        .map(|e| {
            let parent = e.origin.as_ref().and_then(|o| o.parent_id.as_deref());
            (
                e.track_id.as_str().trim_start_matches("id:").to_string(),
                parent.map(str::to_string),
            )
        })
        .collect()
}

fn of(parent: Option<&str>, tracks: &[&str]) -> Vec<(String, Option<String>)> {
    tracks
        .iter()
        .map(|t| (t.to_string(), parent.map(str::to_string)))
        .collect()
}

/// As on the phone the parent is the queue's, whatever comes into it later: a track put in with
/// Play next, SMART's own, the next round under repeat, a blend from one track into the next. A
/// start that names no place, and a queue built by hand from nothing, have none.
#[test]
fn every_listen_of_a_queue_names_the_collection_it_was_started_from() {
    let dir = temp_dir("origin-parent");
    let all = tracks(&dir, 6);
    let mut rig = Rig::new(config(Some(dir.join("data"))));
    start(&mut rig, playlist(), &all[..2]);
    rig.send(Command::PlayNext(vec![all[2].clone()]));
    rig.send(Command::SetRepeat(RepeatMode::All));
    rig.run_ms(3_500);
    let mut want = of(Some("playlist:p-7"), &["t0", "t2", "t1", "t0"]);
    assert_eq!(listens(&mut rig), want);

    rig.send(Command::SetRepeat(RepeatMode::Off));
    rig.send(Command::SetCrossfadeSeconds(1));
    let album = QueueSource::album("a|b", "B");
    start(&mut rig, Some(album), &all[3..5]);
    rig.run_ms(1_700);
    want.extend(of(Some("album:a|b"), &["t3", "t4"]));
    assert_eq!(listens(&mut rig), want);
    rig.send(Command::SetCrossfadeSeconds(0));

    let library = QueueSource::of(QueueSourceKind::Tracks);
    start(&mut rig, Some(library), &all[5..]);
    rig.run_ms(500);
    want.extend(of(None, &["t5"]));
    assert_eq!(listens(&mut rig), want);

    start(&mut rig, playlist(), &all[..1]);
    rig.send(Command::RemoveQueueItem(QueueRow::now(0)));
    rig.send(Command::AddToQueue(vec![all[1].clone()]));
    rig.send(Command::Play);
    rig.run_ms(500);
    want = listens(&mut rig);
    assert_eq!(want.last(), of(None, &["t1"]).last());
    rig.send(Command::Shutdown);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A song crossfaded into the next was heard to its end; one left with Next was not.
#[test]
fn a_song_that_ends_under_the_next_one_is_a_whole_listen() {
    let dir = temp_dir("origin-overlap");
    let songs: Vec<TrackDescriptor> = (0..3)
        .map(|i| {
            let path = dir.join(format!("t{i}.flac"));
            write_flac(&path, RATE, &level(3277, 3.0, RATE));
            track(&path, &format!("t{i}"), 3_000)
        })
        .collect();
    let mut rig = Rig::new(config(Some(dir.join("data"))));
    rig.send(Command::SetCrossfadeSeconds(1));
    start(&mut rig, None, &songs);
    rig.run_ms(3_200);
    rig.send(Command::Next);
    rig.run_ms(300);
    listens(&mut rig);
    let events = rig.core.history().unwrap().history().all_events().unwrap();
    let heard: Vec<_> = (events.iter())
        .map(|e| (e.track_id.as_str(), e.completed, e.skipped))
        .collect();
    let want = [
        ("id:t0", true, false),
        ("id:t1", false, true),
        ("id:t2", false, true),
    ];
    assert_eq!(heard, want);
    let first = &events[0];
    let whole = 2_900..=3_000;
    assert!(whole.contains(&first.played_ms), "{first:?}");
    // The second the two sounded together is counted once, for the one that came in.
    let alone = 1_900..=2_100;
    assert!(alone.contains(&first.listened_ms.unwrap()), "{first:?}");
    let listened: i64 = events.iter().filter_map(|e| e.listened_ms).sum();
    assert!(listened <= 3_600, "{events:?}");
    assert_eq!(first.left_at_ms, None);
    rig.send(Command::Shutdown);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn smarts_own_tracks_keep_the_collection_the_queue_was_started_from() {
    let dir = temp_dir("origin-smart");
    let all = tracks(&dir, 3);
    let mut rig = Rig::new(config(Some(dir.join("data"))));
    let (tx, answers) = std::sync::mpsc::channel();
    (rig.core).set_smart_planner(Box::new(Next(all[1..].to_vec(), tx)));
    rig.send(Command::SetSmartAvailable(true));
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    start(&mut rig, playlist(), &all);
    while let Ok(answer) = answers.try_recv() {
        rig.send(Command::SmartAnswer(answer));
    }
    rig.run_ms(2_500);
    assert_eq!(
        listens(&mut rig),
        of(Some("playlist:p-7"), &["t0", "t1", "t2"])
    );
    rig.send(Command::Shutdown);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The pick surface of each listen of the log, and what it says of SMART's pick.
fn picks(rig: &mut Rig) -> Vec<(String, Option<PickSurface>, Option<bool>)> {
    rig.send(Command::Pause);
    rig.run_ms(1_200);
    let events = rig.core.history().unwrap().history().all_events().unwrap();
    events
        .iter()
        .map(|e| {
            let origin = e.origin.clone().unwrap_or_default();
            (
                e.track_id.as_str().trim_start_matches("id:").to_string(),
                origin.pick_surface,
                origin.personal_changed,
            )
        })
        .collect()
}

/// `PersonalSignals`: only a track the listener picked says where; the one that follows it by
/// itself, and one Next went to, do not. A row of the queue is its own place, and an opened file
/// the library holds came from outside.
#[test]
fn a_picked_track_says_where_it_was_picked() {
    let dir = temp_dir("origin-surface");
    let all = tracks(&dir, 3);
    let mut rig = Rig::new(config(Some(dir.join("data"))));
    rig.send(Command::NextStartFrom {
        source: Some(QueueSource::named(QueueSourceKind::Search, "rain")),
        surface: Some(PickSurface::Search),
    });
    rig.send(Command::PlayTracks {
        tracks: all.clone(),
        index: 0,
    });
    rig.run_ms(1_300);
    rig.send(Command::Next);
    rig.run_ms(700);
    rig.send(Command::PlayAt(QueueRow::now(0)));
    rig.run_ms(700);
    // A start of no known place takes none from the ones before.
    rig.send(Command::PlayTracks {
        tracks: all.clone(),
        index: 1,
    });
    rig.run_ms(700);
    let path = std::path::PathBuf::from(all[2].audio_uri.clone().unwrap());
    let held = lj_core::Track::from_tags(path.clone(), Default::default(), 0, 0);
    let held_id = held.id.0.clone();
    rig.send(Command::SetLibrary(vec![held].into()));
    rig.send(Command::OpenFiles(vec![path]));
    rig.run_ms(700);
    let want = [
        ("t0", Some(PickSurface::Search)),
        ("t1", None),
        ("t2", None),
        ("t0", Some(PickSurface::Queue)),
        ("t1", None),
        (held_id.as_str(), Some(PickSurface::External)),
    ]
    .map(|(t, s)| (t.to_string(), s, None));
    assert_eq!(picks(&mut rig), want);
    rig.send(Command::Shutdown);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file or a folder dropped on the window that holds no music starts nothing: the queue that
/// stays is still the playlist's, and so are its listens.
#[test]
fn a_file_that_will_not_play_leaves_the_queue_its_collection() {
    let dir = temp_dir("origin-words");
    let all = tracks(&dir, 2);
    let mut rig = Rig::new(config(Some(dir.join("data"))));
    start(&mut rig, playlist(), &all);
    rig.run_ms(300);
    let words = dir.join("words.mp3");
    std::fs::write(&words, b"only words, no music at all").unwrap();
    let empty = dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let starts = rig.core.publish_now().user_starts;
    for path in [words, empty] {
        rig.send(Command::OpenFiles(vec![path]));
        let now = rig.core.publish_now();
        assert_eq!(now.source.as_deref(), playlist().as_ref());
        assert_eq!(now.user_starts, starts);
    }
    rig.run_ms(2_500);
    assert_eq!(listens(&mut rig), of(Some("playlist:p-7"), &["t0", "t1"]));
    rig.send(Command::Shutdown);
    let _ = std::fs::remove_dir_all(&dir);
}

/// SMART's picks say whether the listener's habits changed them; a planned row the listener then
/// picked in the queue is theirs, and says nothing of it.
#[test]
fn smarts_picks_say_whether_habits_changed_them() {
    let dir = temp_dir("origin-changed");
    let all = tracks(&dir, 3);
    let mut rig = Rig::new(config(Some(dir.join("data"))));
    let (tx, answers) = std::sync::mpsc::channel();
    (rig.core).set_smart_planner(Box::new(Next(all[1..].to_vec(), tx)));
    rig.send(Command::SetSmartAvailable(true));
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    start(&mut rig, playlist(), &all);
    while let Ok(answer) = answers.try_recv() {
        rig.send(Command::SmartAnswer(answer));
    }
    rig.run_ms(2_500);
    rig.send(Command::PlayAt(QueueRow::now(1)));
    rig.run_ms(700);
    let want = [
        ("t0", None, None),
        ("t1", None, Some(true)),
        ("t2", None, Some(false)),
        ("t1", Some(PickSurface::Queue), None),
    ]
    .map(|(t, s, c)| (t.to_string(), s, c));
    assert_eq!(picks(&mut rig), want);
    rig.send(Command::Shutdown);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The queue comes back after a restart with what it was started from (`savedQueueSource`), so
/// the rest of it still names its collection; a file written before says nothing, and loads.
#[test]
fn what_the_queue_was_started_from_survives_a_restart() {
    let dir = temp_dir("origin-restart");
    let data = dir.join("data");
    let all = tracks(&dir, 2);
    let mut rig = Rig::new(config(Some(data.clone())));
    start(&mut rig, playlist(), &all);
    rig.run_ms(700);
    rig.send(Command::Shutdown);

    let mut rig = Rig::new(config(Some(data.clone())));
    let state = rig.core.publish_now().clone();
    assert_eq!(state.source.as_deref(), playlist().as_ref());
    rig.send(Command::Play);
    rig.run_ms(1_400);
    let want = of(Some("playlist:p-7"), &["t0", "t0", "t1"]);
    assert_eq!(listens(&mut rig), want);
    rig.send(Command::Shutdown);

    let file = data.join(lj_player::persist::FILE_NAME);
    let mut old: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    for field in ["source_kind", "source_name", "source_reference"] {
        assert!(old.as_object_mut().unwrap().remove(field).is_some());
    }
    std::fs::write(&file, serde_json::to_vec(&old).unwrap()).unwrap();
    let mut rig = Rig::new(config(Some(data)));
    let state = rig.core.publish_now().clone();
    assert_eq!((state.queue.len(), state.source), (2, None));
    rig.send(Command::Shutdown);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A song added to the saved queue before the first Play after a start is one the listener queued.
#[test]
fn a_song_queued_before_the_first_play_was_queued_by_hand() {
    let dir = temp_dir("origin-queued");
    let data = dir.join("data");
    let all = tracks(&dir, 2);
    let mut rig = Rig::new(config(Some(data.clone())));
    start(&mut rig, None, &all[..1]);
    rig.send(Command::Pause);
    rig.send(Command::Shutdown);

    let mut rig = Rig::new(config(Some(data)));
    rig.send(Command::AddToQueue(vec![all[1].clone()]));
    rig.send(Command::Play);
    rig.run_ms(2_600);
    listens(&mut rig);
    let events = rig.core.history().unwrap().history().all_events().unwrap();
    let last = events.last().unwrap();
    assert_eq!(last.track_id.as_str(), "id:t1");
    let how = last.origin.as_ref().and_then(|o| o.start);
    assert_eq!(how, Some(ListenStart::Queued));
    rig.send(Command::Shutdown);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A song the listener queued, dropped by a switch to SMART before the first Play, is SMART's own
/// when SMART comes to choose it.
#[test]
fn a_song_dropped_from_the_saved_queue_is_no_longer_queued_by_hand() {
    let dir = temp_dir("origin-dropped");
    let data = dir.join("data");
    let all = tracks(&dir, 2);
    let mut rig = Rig::new(config(Some(data.clone())));
    start(&mut rig, None, &all[..1]);
    rig.send(Command::Pause);
    rig.send(Command::Shutdown);

    let mut rig = Rig::new(config(Some(data)));
    let (tx, answers) = std::sync::mpsc::channel();
    // SMART is asked anew when Play builds the queue: it chooses the same song.
    let picks = vec![all[1].clone(); 2];
    (rig.core).set_smart_planner(Box::new(Next(picks, tx)));
    rig.send(Command::SetSmartAvailable(true));
    rig.send(Command::AddToQueue(vec![all[1].clone()]));
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    rig.send(Command::Play);
    for _ in 0..13 {
        rig.run_ms(200);
        while let Ok(answer) = answers.try_recv() {
            rig.send(Command::SmartAnswer(answer));
        }
    }
    listens(&mut rig);
    let events = rig.core.history().unwrap().history().all_events().unwrap();
    let last = events.last().unwrap();
    assert_eq!(last.track_id.as_str(), "id:t1");
    let how = last.origin.as_ref().and_then(|o| o.start);
    assert_ne!(how, Some(ListenStart::Queued));
    rig.send(Command::Shutdown);
    let _ = std::fs::remove_dir_all(&dir);
}

/// "Remember searches" off: the words of a search are shown while it plays, and are in no file;
/// switched off later, they leave the file.
#[test]
fn a_searchs_words_are_saved_only_while_searches_are_remembered() {
    let dir = temp_dir("origin-search");
    let data = dir.join("data");
    let all = tracks(&dir, 1);
    let search = || Some(QueueSource::named(QueueSourceKind::Search, "secret words"));
    let saved = || std::fs::read_to_string(data.join(lj_player::persist::FILE_NAME)).unwrap();

    let mut rig = Rig::new(config(Some(data.clone())));
    rig.send(Command::SetRememberSearches(false));
    start(&mut rig, search(), &all);
    let state = rig.core.publish_now().clone();
    assert_eq!(state.source.as_deref(), search().as_ref());
    assert!(!saved().contains("secret words"));
    assert!(saved().contains("SEARCH"));

    rig.send(Command::SetRememberSearches(true));
    start(&mut rig, search(), &all);
    assert!(saved().contains("secret words"));
    rig.send(Command::Pause);
    rig.send(Command::SetRememberSearches(false));
    rig.run_ms(3_000);
    assert!(!saved().contains("secret words"));
    rig.send(Command::Shutdown);
    let _ = std::fs::remove_dir_all(&dir);
}
