// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A listen in progress when the program is killed (the phone's ListenCheckpoint.kt), by real
//! play: it is written at the next start, once, and never when the listener cleared the history
//! or switched it off. No sound device is opened.

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use common::*;
use lj_history::ListenEvent;
use lj_player::history::CHECKPOINT_FILE;
use lj_player::{Command, QueueSource};

/// A long track costs little at this rate.
const LOW_RATE: u32 = 8_000;

/// A data folder with a queue of one track of 100 s and one of 1 s, playing from a playlist.
fn playing(name: &str) -> (PathBuf, PathBuf, Rig) {
    let dir = temp_dir(name);
    let data = dir.join("data");
    let mut rig = Rig::new(config(Some(data.clone())));
    begin(&dir, &mut rig);
    (dir, data, rig)
}

fn begin(dir: &Path, rig: &mut Rig) {
    let tracks = [("long", 100), ("short", 1)].map(|(title, seconds)| {
        let path = dir.join(format!("{title}.flac"));
        write_flac(&path, LOW_RATE, &level(3277, seconds as f64, LOW_RATE));
        track(&path, title, seconds * 1_000)
    });
    rig.send(Command::NextStartFrom {
        source: Some(QueueSource::playlist("p-7", "Evening")),
        surface: None,
    });
    rig.send(Command::PlayTracks {
        tracks: tracks.to_vec(),
        index: 0,
    });
}

fn events(rig: &Rig) -> Vec<Arc<ListenEvent>> {
    rig.core.history().unwrap().history().all_events().unwrap()
}

fn noted(data: &Path) -> bool {
    data.join(CHECKPOINT_FILE).exists()
}

#[test]
fn a_killed_programs_listen_is_written_at_the_next_start_and_goes_on_without_a_second_twice() {
    let (dir, data, mut rig) = playing("checkpoint-killed");
    rig.run_ms(29_000);
    assert!(!noted(&data), "nothing is noted before half a minute");
    rig.run_ms(36_000);
    assert!(noted(&data));
    assert!(events(&rig).is_empty());
    let now = rig.clock.load(Ordering::SeqCst);
    drop(rig);

    let mut rig = Rig::new(config(Some(data.clone())));
    rig.clock.store(now + 60_000, Ordering::SeqCst);
    assert!(!noted(&data));
    let first = events(&rig);
    assert_eq!(first.len(), 1);
    let first = &first[0];
    assert!((59_000..=65_500).contains(&first.played_ms), "{first:?}");
    let parent = first.origin.as_ref().and_then(|o| o.parent_id.as_deref());
    assert_eq!(parent, Some("playlist:p-7"));

    rig.send(Command::Play);
    rig.run_ms(100_000 - first.played_ms + 7_000);
    let all = events(&rig);
    let long: Vec<_> = (all.iter())
        .filter(|e| e.track_id == first.track_id)
        .collect();
    assert_eq!(long.len(), 2, "{all:?}");
    let heard: i64 = long.iter().filter_map(|e| e.listened_ms).sum();
    assert!((90_000..=100_600).contains(&heard), "{heard} ms: {all:?}");
    rig.send(Command::Shutdown);
    drop(rig);

    let rig = Rig::new(config(Some(data)));
    assert_eq!(events(&rig).len(), all.len(), "a restart adds nothing");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The saved place can lie before the end of the listen just written (here a step back; else the
/// place is saved every few seconds): what is heard again until there is not counted again.
#[test]
fn the_part_replayed_after_a_kill_is_not_counted_twice() {
    let (dir, data, mut rig) = playing("checkpoint-replay");
    rig.run_ms(58_000);
    rig.send(Command::SeekTo(50_000));
    rig.run_ms(4_500);
    let now = rig.clock.load(Ordering::SeqCst);
    drop(rig);
    let mut rig = Rig::new(config(Some(data)));
    rig.clock.store(now + 60_000, Ordering::SeqCst);
    let first = events(&rig).remove(0);
    let place = rig.core.publish_now().position_ms;
    assert!(place + 5_000 < first.played_ms, "{place} {first:?}");
    rig.send(Command::Play);
    rig.run_ms(101_000 - place);
    let all = events(&rig);
    let second = (all.iter())
        .find(|e| e.track_id == first.track_id && e.started_at_ms != first.started_at_ms)
        .unwrap();
    let rest = 100_000 - first.played_ms;
    let heard = second.listened_ms.unwrap();
    assert!((rest - 2_000..=rest + 600).contains(&heard), "{all:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_quit_a_pause_and_a_track_that_ends_leave_no_note() {
    let (dir, data, mut rig) = playing("checkpoint-clean");
    rig.run_ms(35_000);
    let note = std::fs::read(data.join(CHECKPOINT_FILE)).unwrap();
    rig.send(Command::Pause);
    rig.run_ms(5_000);
    assert!(!noted(&data), "a settled pause has written the listen");
    assert_eq!(events(&rig).len(), 1);
    rig.run_ms(60_000);
    assert!(!noted(&data), "nothing is noted at rest");
    rig.send(Command::Play);
    rig.run_ms(35_000);
    assert!(noted(&data));
    rig.send(Command::Next);
    rig.run_ms(300);
    assert!(!noted(&data));
    assert_eq!(events(&rig).len(), 2);
    rig.send(Command::Shutdown);
    assert!(!noted(&data));
    let count = events(&rig).len();
    drop(rig);

    // Killed between writing the listen and removing its note: it is in the log already.
    std::fs::write(data.join(CHECKPOINT_FILE), note).unwrap();
    let rig = Rig::new(config(Some(data.clone())));
    assert_eq!(events(&rig).len(), count);
    assert!(!noted(&data));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_cleared_or_switched_off_history_has_no_note() {
    for off in [false, true] {
        let (dir, data, mut rig) = playing(&format!("checkpoint-forget-{off}"));
        rig.run_ms(35_000);
        assert!(noted(&data));
        rig.send(match off {
            true => Command::SetHistoryEnabled(false),
            false => Command::ClearHistory(1),
        });
        assert!(!noted(&data));
        rig.run_ms(40_000);
        assert!(!noted(&data), "the play under way is not counted");
        drop(rig);
        let rig = Rig::new(config(Some(data)));
        assert!(events(&rig).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A folder that could not be locked may have a second copy of the program at work in it.
#[test]
fn in_a_shared_folder_nothing_is_noted_and_anothers_note_is_left_alone() {
    let (dir, data, mut rig) = playing("checkpoint-shared");
    rig.run_ms(35_000);
    let note = std::fs::read(data.join(CHECKPOINT_FILE)).unwrap();
    let mut shared = config(Some(data.clone()));
    shared.data_dir_is_shared = true;
    let mut other = Rig::new(shared);
    begin(&dir, &mut other);
    other.run_ms(35_000);
    assert!(events(&other).is_empty());
    assert_eq!(std::fs::read(data.join(CHECKPOINT_FILE)).unwrap(), note);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A note this build cannot read is set aside, not thrown away, and the next listens are noted.
#[test]
fn a_damaged_note_is_kept_aside() {
    let dir = temp_dir("checkpoint-damaged");
    let data = dir.join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join(CHECKPOINT_FILE), "what is this\n").unwrap();
    let mut rig = Rig::new(config(Some(data.clone())));
    assert!(events(&rig).is_empty());
    let kept = std::fs::read_to_string(data.join(format!("{CHECKPOINT_FILE}.bad"))).unwrap();
    assert_eq!(kept, "what is this\n");
    begin(&dir, &mut rig);
    rig.run_ms(35_000);
    assert!(noted(&data));
    let _ = std::fs::remove_dir_all(&dir);
}
