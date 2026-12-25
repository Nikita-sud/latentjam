// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The sound device going away and coming back, and a queue whose files are not there: what the
//! listener had set up is still so afterwards. Nothing is heard, and the clock is the test's.

mod common;

use std::path::Path;
use std::sync::atomic::Ordering;

use common::*;
use lj_core::OutputEvent;
use lj_player::{
    Command, PlayerState, QueueRow, RepeatMode, SleepRequest, SleepTimerState, TrackDescriptor,
};

const L1: i16 = 3277;
const L2: i16 = 6554;

fn song(dir: &Path, name: &str, value: i16, seconds: f64) -> TrackDescriptor {
    let path = dir.join(format!("{name}.wav"));
    write_wav(&path, RATE, &level(value, seconds, RATE));
    track(&path, name, (seconds * 1000.0) as i64)
}

fn state(rig: &mut Rig) -> PlayerState {
    rig.core.publish_now().clone()
}

fn play(rig: &mut Rig, tracks: &[TrackDescriptor], index: usize) {
    rig.send(Command::PlayTracks {
        tracks: tracks.to_vec(),
        index,
    });
}

fn reopen(rig: &mut Rig) {
    let mut events = rig.device.events.lock().unwrap();
    events.push_back(OutputEvent::Reopen);
    drop(events);
    rig.core.tick();
}

/// Each listen of the log: its track and how it began.
fn listens(rig: &mut Rig) -> Vec<(String, Option<String>)> {
    rig.send(Command::Pause);
    rig.run_ms(1_500);
    let events = rig.core.history().unwrap().history().all_events().unwrap();
    (events.iter())
        .map(|e| {
            let id = e.track_id.as_str().trim_start_matches("id:").to_string();
            let start = e.origin.as_ref().and_then(|o| o.start);
            (id, start.map(|s| format!("{s:?}")))
        })
        .collect()
}

#[test]
fn a_sleep_timer_set_for_the_end_of_the_track_holds_through_a_new_device() {
    let dir = temp_dir("away-sleep");
    let all = [song(&dir, "a", L1, 3.0), song(&dir, "b", L2, 3.0)];
    let mut rig = Rig::new(config(None));
    rig.send(Command::SetCrossfadeSeconds(1));
    play(&mut rig, &all, 0);
    rig.run_ms(500);
    rig.send(Command::SleepTimer(SleepRequest::EndOfTrack));
    reopen(&mut rig);
    let heard = rig.run_ms(4_000);
    assert_eq!(level_sequence(&heard, 480, 5), [0.1], "b began");
    let s = state(&mut rig);
    assert_eq!((s.playing, s.queue_index), (false, 0));
    assert_eq!(s.sleep_timer, SleepTimerState::Off);
}

#[test]
fn a_sleep_timer_is_taken_while_no_device_is_open() {
    let dir = temp_dir("away-timer");
    let data = dir.join("data");
    let all = [song(&dir, "a", L1, 3.0), song(&dir, "b", L2, 3.0)];
    let mut rig = Rig::new(config(Some(data.clone())));
    play(&mut rig, &all, 0);
    rig.run_ms(500);
    rig.send(Command::Shutdown);

    // Come back paused, the device not opened yet.
    let mut rig = Rig::new(config(Some(data)));
    rig.send(Command::SleepTimer(SleepRequest::EndOfTrack));
    assert_eq!(state(&mut rig).sleep_timer, SleepTimerState::EndOfTrack);
    rig.send(Command::Play);
    let heard = rig.run_ms(5_000);
    assert_eq!(level_sequence(&heard, 480, 5), [0.1], "b began");
    assert_eq!(state(&mut rig).sleep_timer, SleepTimerState::Off);
}

#[test]
fn a_countdown_that_ends_with_no_device_leaves_it_silent_when_it_comes_back() {
    let dir = temp_dir("away-countdown");
    let mut rig = Rig::new(config(None));
    play(&mut rig, &[song(&dir, "a", L1, 30.0)], 0);
    rig.run_ms(500);
    rig.send(Command::SleepTimer(SleepRequest::Minutes(1)));
    rig.device.fail_open.store(true, Ordering::SeqCst);
    reopen(&mut rig);
    rig.run_ms(61_000);
    assert_eq!(state(&mut rig).sleep_timer, SleepTimerState::Off);
    rig.device.fail_open.store(false, Ordering::SeqCst);
    let heard = rig.run_ms(5_000);
    assert!(heard.iter().all(|s| *s == 0.0), "it sounds again");
    assert!(!state(&mut rig).playing);
}

#[test]
fn play_at_the_end_of_the_queue_works_after_a_new_device() {
    let dir = temp_dir("away-end");
    let mut rig = Rig::new(config(None));
    play(&mut rig, &[song(&dir, "a", L1, 1.0)], 0);
    rig.run_ms(1_500);
    let ended = state(&mut rig);
    assert!(!ended.playing);
    reopen(&mut rig);
    let after = state(&mut rig);
    assert_eq!(
        (after.playing, after.queue_index, after.position_ms),
        (false, 0, ended.position_ms)
    );
    rig.send(Command::Play);
    let heard = rig.run_ms(500);
    assert_eq!(level_sequence(&heard, 480, 5), [0.1]);
    assert!(state(&mut rig).playing);
}

/// The play that a new device interrupts is one listen, with its cause; the next round of the
/// same song is another.
#[test]
fn a_new_device_neither_adds_nor_loses_a_listen() {
    let dir = temp_dir("away-listen");
    let mut rig = Rig::new(config(Some(dir.join("data"))));
    rig.send(Command::SetRepeat(RepeatMode::One));
    play(&mut rig, &[song(&dir, "a", L1, 2.0)], 0);
    rig.run_ms(700);
    reopen(&mut rig);
    rig.run_ms(2_500);
    let of = |cause: &str| ("a".to_string(), Some(cause.to_string()));
    assert_eq!(listens(&mut rig), [of("UserPick"), of("Repeat")]);
}

/// Next at rest, a new device, then Play: the listen still knows it was Next.
#[test]
fn a_choice_made_at_rest_keeps_its_cause_through_a_new_device() {
    let dir = temp_dir("away-cause");
    let all = [song(&dir, "a", L1, 3.0), song(&dir, "b", L2, 3.0)];
    for device in [false, true] {
        let mut rig = Rig::new(config(Some(dir.join(format!("data-{device}")))));
        play(&mut rig, &all, 0);
        rig.run_ms(700);
        rig.send(Command::Pause);
        rig.run_ms(2_000);
        rig.send(Command::Next);
        if device {
            reopen(&mut rig);
        }
        rig.send(Command::Play);
        rig.run_ms(1_000);
        let of = |id: &str, cause: &str| (id.to_string(), Some(cause.to_string()));
        assert_eq!(
            listens(&mut rig),
            [of("a", "UserPick"), of("b", "SkipNext")],
            "device {device}"
        );
    }
}

#[test]
fn a_queue_on_a_drive_that_is_away_keeps_its_place() {
    let dir = temp_dir("away-drive");
    let (data, drive, away) = (dir.join("data"), dir.join("drive"), dir.join("away"));
    std::fs::create_dir_all(&drive).unwrap();
    let all = [
        song(&drive, "a", L1, 5.0),
        song(&drive, "b", L2, 5.0),
        song(&drive, "c", L1, 5.0),
    ];
    let mut rig = Rig::new(config(Some(data.clone())));
    play(&mut rig, &all, 1);
    rig.run_ms(2_000);
    rig.send(Command::Pause);
    rig.run_ms(1_000);
    let place = state(&mut rig);
    assert!(place.position_ms > 1_500);
    rig.send(Command::Shutdown);
    drop(rig);
    std::fs::rename(&drive, &away).unwrap();

    for command in [Command::Play, Command::Next] {
        let mut rig = Rig::new(config(Some(data.clone())));
        rig.send(command);
        rig.run_ms(1_000);
        let s = state(&mut rig);
        assert!(!s.playing);
        assert!(s.last_error.is_some());
        assert_eq!(s.track.as_ref().and_then(|t| t.title.as_deref()), Some("b"));
        assert_eq!((s.queue_index, s.position_ms), (1, place.position_ms));
        rig.send(Command::Shutdown);
    }

    std::fs::rename(&away, &drive).unwrap();
    let mut rig = Rig::new(config(Some(data)));
    let s = state(&mut rig);
    assert_eq!((s.queue_index, s.position_ms), (1, place.position_ms));
    rig.send(Command::Play);
    let heard = rig.run_ms(1_000);
    assert_eq!(level_sequence(&heard, 480, 5), [0.2]);
}

/// "Continue" from silence: the song's beginning is not heard before the moment it goes on from.
#[test]
fn a_start_at_a_moment_of_the_song_begins_there() {
    let dir = temp_dir("away-continue");
    let mut frames = level(L2, 1.0, RATE);
    frames.extend(level(L1, 4.0, RATE));
    let path = dir.join("song.wav");
    write_wav(&path, RATE, &frames);
    let song = track(&path, "song", 5_000);
    let mut found = Vec::new();
    for open_before in [false, true] {
        let mut rig = Rig::new(config(Some(dir.join(format!("data-{open_before}")))));
        if open_before {
            play(&mut rig, std::slice::from_ref(&song), 0);
            rig.send(Command::Stop);
            rig.run_ms(1_000);
        }
        rig.send(Command::PlayPlanned {
            tracks: vec![song.clone()],
            index: 0,
            positions: Default::default(),
            resume_at_ms: Some(2_000),
            unless_started_since: None,
            smart_mode: false,
        });
        let heard = rig.run_ms(1_000);
        let loudest = heard.iter().copied().fold(0.0, f32::max);
        assert!((2_900..=3_100).contains(&state(&mut rig).position_ms));
        let (_, cause) = listens(&mut rig).pop().unwrap();
        found.push((open_before, loudest < 0.11, cause));
    }
    // (Open before, the beginning not heard, how the listen began.)
    let cause = || Some("UserPick".to_string());
    assert_eq!(found, [(false, true, cause()), (true, true, cause())]);
}

/// A stream that dies while a pause fades never says it is silent.
#[test]
fn a_stream_that_dies_under_a_pause_lets_the_player_rest() {
    let dir = temp_dir("away-dead");
    let mut rig = Rig::new(config(None));
    play(&mut rig, &[song(&dir, "a", L1, 30.0)], 0);
    rig.run_ms(500);
    rig.core.handle(Command::Pause);
    *rig.device.callback.lock().unwrap() = None;
    rig.run_ms(5_000);
    assert!(rig.core.idle(), "ticks for ever");
}

/// A command that comes just after a seam, before the player has heard of it, is no jump back to
/// the start of the song that ended.
#[test]
fn a_command_just_after_a_seam_makes_no_second_listen_of_the_song_before() {
    for crossfade in [0, 1] {
        let dir = temp_dir("away-seam");
        let all = [song(&dir, "a", L1, 40.0), song(&dir, "b", L2, 6.0)];
        let mut rig = Rig::new(config(Some(dir.join("data"))));
        rig.send(Command::SetCrossfadeSeconds(crossfade));
        play(&mut rig, &all, 0);
        let seam = 40_000 - i64::from(crossfade) * 1_000;
        rig.run_ms(seam - 150);
        // The seam passes, 300 ms in all, and no tick comes.
        let mut out = vec![0f32; RATE as usize * 3 / 10 * 2];
        rig.device.callback.lock().unwrap().as_mut().unwrap()(&mut out);
        rig.clock.fetch_add(300, Ordering::SeqCst);
        rig.core.handle(Command::SetVolume(0.9));
        rig.run_ms(1_000);
        let log: Vec<String> = listens(&mut rig).into_iter().map(|l| l.0).collect();
        assert_eq!(log, ["a", "b"], "crossfade {crossfade}");
    }
}

/// A queue emptied by hand, then another device: the next listen still has its cause.
#[test]
fn an_empty_queue_and_a_new_device_do_not_lose_how_the_next_song_began() {
    for (n, (away, next)) in [(false, false), (false, true), (true, false)]
        .into_iter()
        .enumerate()
    {
        let dir = temp_dir(&format!("away-empty-{n}"));
        let all = [
            song(&dir, "a", L1, 3.0),
            song(&dir, "b", L2, 3.0),
            song(&dir, "c", L1, 3.0),
        ];
        let mut rig = Rig::new(config(Some(dir.join("data"))));
        play(&mut rig, &all[..2], 0);
        rig.run_ms(6_500);
        let empty = |rig: &mut Rig| {
            for _ in 0..2 {
                rig.send(Command::RemoveQueueItem(QueueRow::now(0)));
            }
            assert!(state(rig).queue.is_empty());
        };
        if away {
            rig.device.fail_open.store(true, Ordering::SeqCst);
            reopen(&mut rig);
            empty(&mut rig);
            rig.device.fail_open.store(false, Ordering::SeqCst);
        } else {
            empty(&mut rig);
            reopen(&mut rig);
        }
        if next {
            rig.send(Command::Next);
        }
        play(&mut rig, &all[2..], 0);
        rig.run_ms(2_500);
        let last = listens(&mut rig).pop().unwrap();
        assert_eq!(last.1.as_deref(), Some("UserPick"), "case {n}, {}", last.0);
    }
}
