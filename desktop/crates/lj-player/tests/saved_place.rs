// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The place in the queue is saved apart from the queue: what is written when, what a start finds
//! after a crash between any two writes, and what a version that knows only `playback.json` finds.

mod common;

use std::path::{Path, PathBuf};

use common::*;
use lj_player::persist::{self, Place, SavedPlayback, FILE_NAME, PLACE_FILE_NAME};
use lj_player::{Command, QueueRow, RepeatMode, ShuffleMode, TrackDescriptor};

fn songs(dir: &Path, names: &[&str], seconds: f64) -> Vec<TrackDescriptor> {
    names
        .iter()
        .map(|name| {
            let path = dir.join(format!("{name}.wav"));
            write_wav(&path, RATE, &level(3_000, seconds, RATE));
            track(&path, name, (seconds * 1000.0) as i64)
        })
        .collect()
}

/// The two files as they are on the disk (`None`: not there).
type Files = (Option<Vec<u8>>, Option<Vec<u8>>);

fn files(data: &Path) -> Files {
    (
        std::fs::read(data.join(FILE_NAME)).ok(),
        std::fs::read(data.join(PLACE_FILE_NAME)).ok(),
    )
}

fn put(data: &Path, files: &Files) {
    std::fs::create_dir_all(data).unwrap();
    for (name, bytes) in [(FILE_NAME, &files.0), (PLACE_FILE_NAME, &files.1)] {
        let path = data.join(name);
        let _ = std::fs::remove_file(&path);
        if let Some(bytes) = bytes {
            std::fs::write(path, bytes).unwrap();
        }
    }
}

/// What a version that knows only the big file reads of it.
fn big(data: &Path) -> SavedPlayback {
    serde_json::from_slice(&std::fs::read(data.join(FILE_NAME)).unwrap()).unwrap()
}

fn small(data: &Path) -> Place {
    serde_json::from_slice(&std::fs::read(data.join(PLACE_FILE_NAME)).unwrap()).unwrap()
}

/// What a start finds: the queue's titles, the row, the position, the volume.
type Found = (Vec<String>, i32, i64, f32);

fn found(rig: &mut Rig) -> Found {
    if !rig.core.is_shut_down() {
        rig.core.publish_now();
    }
    let s = rig.core.state();
    let titles = s.queue.iter().filter_map(|t| t.title.clone()).collect();
    (titles, s.queue_index, s.position_ms, s.volume)
}

fn start(data: &Path) -> Found {
    found(&mut Rig::new(config(Some(data.to_path_buf()))))
}

#[test]
fn only_the_place_is_written_while_only_it_moves_and_quitting_joins_them() {
    let dir = temp_dir("place-apart");
    let data = dir.join("data");
    let mut rig = Rig::new(config(Some(data.clone())));
    let tracks = songs(&dir, &["a", "b"], 25.0);
    rig.send(Command::PlayTracks { tracks, index: 0 });
    let whole = files(&data).0.expect("a new queue is saved at once");
    rig.run_ms(12_000);
    assert_eq!(files(&data).0.as_ref(), Some(&whole), "playing");
    assert_eq!((small(&data).index, small(&data).position_ms), (0, 10_000));
    rig.send(Command::Next);
    rig.run_ms(600);
    assert_eq!((small(&data).index, small(&data).position_ms), (1, 0));
    rig.run_ms(3_000);
    rig.send(Command::Pause);
    let paused = found(&mut rig);
    assert!(paused.2 > 3_000, "{paused:?}");
    assert_eq!(small(&data).position_ms, paused.2, "paused, exactly");
    assert_eq!(files(&data).0.as_ref(), Some(&whole), "paused");
    // Killed now, the next start is at the pause; a version that reads only the big file finds
    // the queue whole, at the place it was written with.
    let killed = dir.join("killed");
    put(&killed, &files(&data));
    assert_eq!(start(&killed), paused);
    assert_eq!((big(&data).queue.len(), big(&data).index), (2, 0));

    rig.send(Command::Shutdown);
    assert_eq!((big(&data).index, big(&data).position_ms), (1, paused.2));
    drop(rig);
    assert_eq!(start(&data), paused);
    // A start and a quit with nothing done write nothing.
    let before = files(&data);
    let mut rig = Rig::new(config(Some(data.clone())));
    rig.send(Command::Shutdown);
    assert_eq!(files(&data), before);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file opened from outside, at the start or while music plays, that is no music: the queue
/// there is stays, and the listener is told. Beside one that plays it is passed over.
#[test]
fn an_opened_file_that_will_not_play_takes_no_queue_away() {
    let dir = temp_dir("place-opened");
    let data = dir.join("data");
    let tracks = songs(&dir, &["a", "b"], 20.0);
    let mut rig = Rig::new(config(Some(data.clone())));
    rig.send(Command::PlayTracks { tracks, index: 1 });
    rig.run_ms(3_000);
    rig.send(Command::Shutdown);
    let saved = found(&mut rig);
    drop(rig);
    assert_eq!((saved.0.len(), saved.1), (2, 1));

    let words = dir.join("words.mp3");
    std::fs::write(&words, b"only words, no music at all").unwrap();
    let mut rig = Rig::new(config(Some(data.clone())));
    rig.send(Command::OpenFiles(vec![words.clone()]));
    assert_eq!(found(&mut rig), saved);
    let s = rig.core.state();
    assert_eq!((s.playing, s.failed_songs), (false, 1));
    assert!(s.last_error.is_some());
    rig.send(Command::Play);
    let heard = rig.run_ms(1_000);
    assert!(heard.iter().any(|s| *s > 0.05), "the saved queue plays");
    rig.send(Command::OpenFiles(vec![words.clone()]));
    assert!(rig.core.publish_now().playing, "the music goes on");
    rig.send(Command::Shutdown);
    drop(rig);
    assert_eq!(start(&data).0, saved.0);

    let mut rig = Rig::new(config(Some(data)));
    let good = dir.join("a.wav");
    rig.send(Command::OpenFiles(vec![words, good]));
    rig.run_ms(500);
    let s = rig.core.publish_now();
    assert_eq!((s.playing, s.queue.len(), s.queue_index), (true, 2, 1));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The two files are each replaced whole, so a crash leaves one of the versions each ever had.
/// Every pair of versions is tried, those no crash can leave (a file put back from a copy) too:
/// a start finds the big file's queue, at a place that was written for that very file.
#[test]
fn any_two_versions_of_the_files_give_a_place_of_the_queue_that_is_there() {
    let dir = temp_dir("place-crash");
    let data = dir.join("data");
    let mut rig = Rig::new(config(Some(data.clone())));
    let mut written: Vec<(Files, Found)> = Vec::new();
    let note = |rig: &mut Rig, written: &mut Vec<(Files, Found)>| {
        let now = files(&data);
        if written.last().is_none_or(|(last, _)| *last != now) {
            written.push((now, found(rig)));
        }
    };
    let first = songs(&dir, &["a", "b", "c"], 12.0);
    let second = songs(&dir, &["d", "e"], 12.0);
    let script = vec![
        Command::PlayTracks {
            tracks: first,
            index: 1,
        },
        Command::SeekTo(7_000),
        Command::Pause,
        Command::Next,
        Command::SeekTo(4_000),
        Command::SetVolume(0.5),
        Command::RemoveQueueItem(QueueRow::now(0)),
        Command::SeekTo(5_000),
        Command::PlayTracks {
            tracks: second,
            index: 1,
        },
        Command::Pause,
        Command::SeekTo(6_000),
        Command::PlayAt(QueueRow::now(0)),
        Command::Stop,
        Command::Shutdown,
    ];
    for command in script {
        rig.send(command);
        note(&mut rig, &mut written);
        for _ in 0..80 {
            rig.render_block();
            note(&mut rig, &mut written);
        }
    }
    drop(rig);
    assert!(written.len() >= 12, "{}", written.len());

    let copy = dir.join("copy");
    let mut joined = 0;
    for ((whole, _), _) in &written {
        let Some(whole) = whole else { continue };
        let own: SavedPlayback = serde_json::from_slice(whole).unwrap();
        let titles: Vec<String> = own.queue.iter().filter_map(|t| t.title.clone()).collect();
        for ((_, place), _) in &written {
            put(&copy, &(Some(whole.clone()), place.clone()));
            let at = place
                .as_ref()
                .map(|p| serde_json::from_slice::<Place>(p).unwrap())
                .filter(|p| p.stamp == own.stamp)
                .map_or((own.index, own.position_ms), |p| {
                    joined += 1;
                    (p.index, p.position_ms)
                });
            let (queue, index, position_ms, _) = start(&copy);
            assert_eq!(queue, titles);
            assert_eq!((index, position_ms), at);
        }
    }
    assert!(joined >= 6, "{joined}");
    // Killed right after each write, in order: what was playing then, to the 10 s.
    for (files, (queue, index, position_ms, _)) in &written {
        put(&copy, files);
        // A write that never finished lies beside them.
        std::fs::write(
            copy.join(format!(".{PLACE_FILE_NAME}.1.0.ljtmp")),
            b"{\"ver",
        )
        .unwrap();
        let (found, row, at, _) = start(&copy);
        assert_eq!((&found, row), (queue, *index));
        assert!((0..10_000).contains(&(position_ms - at)), "{at}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_place_that_does_not_belong_or_does_not_read_is_ignored() {
    let dir = temp_dir("place-ignored");
    let tracks = songs(&dir, &["a", "b"], 20.0);
    let saved = SavedPlayback {
        queue: tracks.iter().map(persist::SavedTrack::from).collect(),
        index: 0,
        position_ms: 3_000,
        stamp: "one".into(),
        ..SavedPlayback::default()
    };
    let at = |saved: &SavedPlayback, place: &str| -> (PathBuf, (i32, i64)) {
        let data = temp_dir("place-one");
        let whole = serde_json::to_vec(saved).unwrap();
        put(&data, &(Some(whole), Some(place.into())));
        let (_, index, position_ms, _) = start(&data);
        (data, (index, position_ms))
    };
    let good = r#"{"version":1,"stamp":"one","index":1,"position_ms":9000}"#;
    assert_eq!(at(&saved, good).1, (1, 9_000));
    for place in [
        r#"{"version":1,"stamp":"two","index":1,"position_ms":9000}"#,
        r#"{"version":1,"index":1,"position_ms":9000}"#,
        r#"{"version":2,"stamp":"one","index":1,"position_ms":9000}"#,
        r#"{"version":1,"stamp":"one","index":2,"position_ms":9000}"#,
        r#"{"version":1,"stamp":"one","index":-1,"position_ms":9000}"#,
        r#"{"version":1,"stamp":"one","index":1,"position_ms":-1}"#,
        "{}",
    ] {
        let (data, found) = at(&saved, place);
        assert_eq!(found, (0, 3_000), "{place}");
        let _ = std::fs::remove_dir_all(&data);
    }
    // Damaged: kept aside, like every stored file that does not parse.
    let (data, found) = at(&saved, r#"{"version":1,"sta"#);
    assert_eq!(found, (0, 3_000));
    assert!(data.join(format!("{PLACE_FILE_NAME}.bad")).exists());
    assert!(!data.join(PLACE_FILE_NAME).exists());

    // A file of a version before the stamp, or written by one since: its own place, whatever a
    // place file says, and the first move after that gives it a stamp.
    let old = SavedPlayback {
        stamp: String::new(),
        ..saved
    };
    let unnamed = r#"{"version":1,"stamp":"","index":1,"position_ms":9000}"#;
    for place in [good, unnamed] {
        let (data, found) = at(&old, place);
        assert_eq!(found, (0, 3_000), "{place}");
        let mut rig = Rig::new(config(Some(data.clone())));
        rig.send(Command::SeekTo(5_000));
        assert_eq!(big(&data).position_ms, 5_000);
        assert!(!big(&data).stamp.is_empty());
        rig.send(Command::SeekTo(6_000));
        assert_eq!(big(&data).position_ms, 5_000);
        assert_eq!(small(&data).position_ms, 6_000);
        drop(rig);
        assert_eq!(start(&data).2, 6_000);
        let _ = std::fs::remove_dir_all(&data);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A slider dragged across: one write when it has rested, and none of its last value lost by
/// quitting, or by going away without quitting, before that.
#[test]
fn a_setting_is_written_once_it_rests_and_never_lost() {
    let dir = temp_dir("place-slider");
    let data = dir.join("data");
    let mut rig = Rig::new(config(Some(data.clone())));
    let tracks = songs(&dir, &["a"], 30.0);
    rig.send(Command::PlayTracks { tracks, index: 0 });
    rig.send(Command::Pause);
    rig.run_ms(2_000);
    let drag = |rig: &mut Rig, to: f32| {
        let before = files(&data).0;
        for step in 1..=100 {
            rig.clock.fetch_add(30, std::sync::atomic::Ordering::SeqCst);
            rig.send(Command::SetVolume(to * step as f32 / 100.0));
            assert_eq!(files(&data).0, before, "step {step}");
        }
    };
    drag(&mut rig, 0.8);
    assert_eq!(rig.core.idle_wait_ms(), Some(1_000));
    rig.clock
        .fetch_add(1_000, std::sync::atomic::Ordering::SeqCst);
    rig.core.tick();
    assert_eq!(big(&data).volume, 0.8);
    assert_eq!(rig.core.idle_wait_ms(), None, "at rest again");
    // Back where it was before it rested: nothing to write.
    let before = files(&data);
    rig.send(Command::SetVolume(0.3));
    rig.send(Command::SetVolume(0.8));
    assert_eq!(rig.core.idle_wait_ms(), None);
    assert_eq!(files(&data), before);

    drag(&mut rig, 0.6);
    rig.send(Command::Shutdown);
    assert_eq!(big(&data).volume, 0.6);
    drop(rig);
    let mut rig = Rig::new(config(Some(data.clone())));
    drag(&mut rig, 0.4);
    drop(rig);
    assert_eq!(start(&data).3, 0.4);

    // A changed queue takes a resting setting with it, at once.
    let mut rig = Rig::new(config(Some(data.clone())));
    rig.send(Command::SetRepeat(RepeatMode::All));
    assert_eq!(big(&data).repeat, "OFF");
    let again = songs(&dir, &["b"], 1.0);
    rig.send(Command::AddToQueue(vec![again[0].clone()]));
    assert_eq!(
        (big(&data).repeat.as_str(), big(&data).queue.len()),
        ("ALL", 2)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A disk that takes no write: the music plays on, no write is tried on every state, and once it
/// takes them again everything is there.
#[cfg(unix)]
#[test]
fn a_disk_that_refuses_writes_is_tried_again_and_catches_up() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("place-readonly");
    let data = dir.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let mode = |m| std::fs::set_permissions(&data, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    if std::fs::write(data.join("probe"), b"").is_ok() {
        // Root writes anywhere.
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    let mut rig = Rig::new(config(Some(data.clone())));
    let tracks = songs(&dir, &["a"], 40.0);
    rig.send(Command::PlayTracks { tracks, index: 0 });
    rig.send(Command::SetVolume(0.5));
    rig.run_ms(5_000);
    assert!(rig.core.publish_now().playing);
    assert_eq!(files(&data), (None, None));
    mode(0o755);
    rig.run_ms(4_000);
    assert_eq!(files(&data), (None, None), "not before the retry");
    rig.run_ms(3_000);
    assert_eq!((big(&data).queue.len(), big(&data).volume), (1, 0.5));

    // Refused for the place alone, and still refused at rest: no timer keeps the thread awake.
    mode(0o555);
    rig.run_ms(10_000);
    rig.send(Command::Pause);
    rig.run_ms(5_000);
    rig.send(Command::SetVolume(0.7));
    rig.clock
        .fetch_add(20_000, std::sync::atomic::Ordering::SeqCst);
    rig.core.tick();
    assert_eq!(rig.core.idle_wait_ms(), None);
    let paused = found(&mut rig);
    mode(0o755);
    rig.send(Command::Shutdown);
    drop(rig);
    assert_eq!(start(&data), paused);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A write that fails once, as when another program holds the file: what the listener does at
/// rest right after is saved at once, not put off to a next state that never comes.
#[cfg(unix)]
#[test]
fn a_pause_just_after_a_failed_write_is_saved() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("place-failed-once");
    let data = dir.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let mode = |m| std::fs::set_permissions(&data, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    if std::fs::write(data.join("probe"), b"").is_ok() {
        // Root writes anywhere.
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    let mut rig = Rig::new(config(Some(data.clone())));
    let tracks = songs(&dir, &["a"], 40.0);
    rig.send(Command::PlayTracks { tracks, index: 0 });
    mode(0o755);
    rig.run_ms(3_000);
    rig.send(Command::Pause);
    rig.run_ms(3_000);
    let paused = found(&mut rig);
    assert!(paused.2 > 2_900, "{paused:?}");
    let killed = dir.join("killed");
    put(&killed, &files(&data));
    assert_eq!(start(&killed), paused);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A place file that nothing can be written over (here a folder of its name): the place goes
/// into the big file, as before there were two.
#[test]
fn a_place_file_that_cannot_be_replaced_does_not_lose_the_place() {
    let dir = temp_dir("place-in-the-way");
    let data = dir.join("data");
    std::fs::create_dir_all(data.join(PLACE_FILE_NAME).join("in the way")).unwrap();
    let mut rig = Rig::new(config(Some(data.clone())));
    let tracks = songs(&dir, &["a"], 40.0);
    rig.send(Command::PlayTracks { tracks, index: 0 });
    rig.run_ms(12_000);
    assert_eq!(big(&data).position_ms, 10_000);
    rig.send(Command::Pause);
    let paused = found(&mut rig);
    assert_eq!(big(&data).position_ms, paused.2);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The clock set back by an hour, as when another system on the computer or the network has
/// another idea of the time: the position goes on in the window and in the saved place, a setting
/// is saved, and the stream is suspended at rest.
#[test]
fn a_clock_set_back_holds_nothing_up() {
    use std::sync::atomic::Ordering;
    let dir = temp_dir("place-clock");
    let data = dir.join("data");
    let mut rig = Rig::new(config(Some(data.clone())));
    let tracks = songs(&dir, &["a"], 60.0);
    rig.send(Command::PlayTracks { tracks, index: 0 });
    rig.run_ms(5_000);
    let back = |rig: &Rig| rig.clock.fetch_sub(3_600_000, Ordering::SeqCst);
    back(&rig);
    rig.run_ms(16_000);
    let told = rig.core.state().position_ms;
    assert!(told > 20_000, "the window says {told}");
    assert_eq!(small(&data).position_ms, 20_000);
    rig.send(Command::SetVolume(0.5));
    back(&rig);
    rig.run_ms(1_500);
    assert_eq!(big(&data).volume, 0.5);
    rig.send(Command::Pause);
    rig.run_ms(300);
    back(&rig);
    rig.run_ms(2_000);
    assert!(rig.device.paused.load(Ordering::SeqCst), "never at rest");
    assert_eq!(rig.core.idle_wait_ms(), None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Deleted songs that only the order shuffle off returns to still held leave the saved file too.
#[test]
fn a_deleted_song_outside_the_queue_is_forgotten_on_the_disk() {
    let dir = temp_dir("place-deleted");
    let data = dir.join("data");
    let mut rig = Rig::new(config(Some(data.clone())));
    let tracks = songs(&dir, &["a", "b", "c"], 5.0);
    let gone = tracks[2].id.clone();
    rig.send(Command::SetSmartAvailable(true));
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    rig.send(Command::PlayTracks { tracks, index: 0 });
    let listed = |data: &Path| -> (usize, Vec<String>) {
        let saved = big(data);
        let titles = saved.source_queue.iter().filter_map(|t| t.title.clone());
        (saved.queue.len(), titles.collect())
    };
    assert_eq!(listed(&data).1, ["a", "b", "c"]);
    rig.send(Command::RemoveTracks([gone].into()));
    assert_eq!(listed(&data), (1, vec!["a".to_string(), "b".to_string()]));
    let _ = std::fs::remove_dir_all(&dir);
}
