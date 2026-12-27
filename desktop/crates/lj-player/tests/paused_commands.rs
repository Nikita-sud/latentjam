// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A paused player whose stream is suspended keeps it suspended through every command that does
//! not ask for sound: the change is made and published, and the thread that drives the player
//! has nothing left to wait for. Only Play resumes the stream, from where the commands left it.
//! The output renders only when the test asks and the clock is the test's: nothing here depends
//! on the machine's speed, and nothing is heard.

mod common;

use std::sync::atomic::Ordering;

use common::*;
use lj_player::{Command, PlayerState, QueueRow, RepeatMode, SleepRequest, SleepTimerState};

fn state(rig: &mut Rig) -> PlayerState {
    rig.core.publish_now().clone()
}

/// A file whose right channel counts frames (mod 16 384) under a steady left one at 0.5.
fn counting_file(dir: &std::path::Path, name: &str, seconds: f64) -> lj_player::TrackDescriptor {
    let n = (seconds * f64::from(RATE)) as usize;
    let frames: Frames = (0..n).map(|i| [16_384, (i % 16_384) as i16]).collect();
    let path = dir.join(format!("{name}.wav"));
    write_wav(&path, RATE, &frames);
    track(&path, name, (seconds * 1000.0) as i64)
}

fn level_file(
    dir: &std::path::Path,
    name: &str,
    value: i16,
    seconds: f64,
) -> lj_player::TrackDescriptor {
    let path = dir.join(format!("{name}.wav"));
    write_wav(&path, RATE, &level(value, seconds, RATE));
    track(&path, name, (seconds * 1000.0) as i64)
}

/// Plays `tracks` for a second, pauses, and lets the pause fade, go quiet and settle in the
/// listening history (the test's clock moves with the samples): the stream is suspended.
fn pause_and_rest(rig: &mut Rig, tracks: Vec<lj_player::TrackDescriptor>) {
    rig.send(Command::PlayTracks { tracks, index: 0 });
    rig.run_ms(1_000);
    rig.send(Command::Pause);
    rig.run_ms(2_000);
    assert!(rig.device.paused.load(Ordering::SeqCst), "suspended");
    assert_eq!(rig.device.suspends.load(Ordering::SeqCst), 1);
    assert!(rig.core.idle());
    assert_eq!(rig.core.idle_wait_ms(), None, "nothing waits on the clock");
}

/// The thread's view after a command: the stream still suspended and not resumed since, nothing
/// sounding, nothing waiting on the clock. Its loop (`Player::start`) then blocks on its channel
/// with no timeout: one wake for the command, none after it, except that a changed setting is
/// saved once it has rested for a second.
fn assert_rests(rig: &mut Rig, resumes: u64, what: &str) {
    assert_eq!(
        rig.device.resumes.load(Ordering::SeqCst),
        resumes,
        "{what}: the stream was resumed"
    );
    assert!(rig.device.paused.load(Ordering::SeqCst), "{what}: running");
    assert!(rig.core.idle(), "{what}: not idle");
    if let Some(ms) = rig.core.idle_wait_ms() {
        assert!((1..=1_000).contains(&ms), "{what}: a timer of {ms} ms");
        rig.clock.fetch_add(ms, Ordering::SeqCst);
        rig.core.tick();
    }
    assert_eq!(rig.core.idle_wait_ms(), None, "{what}: a timer is set");
    assert!(rig.device.paused.load(Ordering::SeqCst), "{what}: running");
    assert!(!state(rig).playing, "{what}: playing");
}

#[test]
fn no_command_at_rest_resumes_the_stream_and_play_goes_on_from_where_they_left_it() {
    let dir = temp_dir("paused-commands");
    let count = counting_file(&dir, "count", 8.0);
    let two = level_file(&dir, "two", 6554, 8.0);
    let three = level_file(&dir, "three", 9830, 8.0);
    let appended = level_file(&dir, "appended", 3277, 8.0);
    let next = level_file(&dir, "next", 3277, 8.0);
    let mut rig = Rig::new(config(Some(dir.join("data"))));
    pause_and_rest(&mut rig, vec![count.clone(), two.clone(), three.clone()]);
    let resumes = rig.device.resumes.load(Ordering::SeqCst);
    let opened = rig.device.opened.lock().unwrap().len();

    let eq = {
        let mut eq = state(&mut rig).equalizer;
        eq.enabled = true;
        eq.levels[0] = 300;
        eq
    };
    let commands = vec![
        Command::Wake,
        Command::SetVolume(0.3),
        Command::SetRepeat(RepeatMode::All),
        Command::CycleRepeat,
        Command::SetRepeat(RepeatMode::Off),
        Command::SetShuffle(true),
        Command::SetShuffle(false),
        Command::ToggleShuffle,
        Command::ToggleShuffle,
        Command::SetCrossfadeSeconds(3),
        Command::SetAdaptiveCrossfade(true),
        Command::SetAdaptiveCrossfade(false),
        Command::SetCrossfadeSeconds(0),
        Command::SetEqualizerCurve(eq),
        Command::SetOutputLevel {
            millibels: -300,
            route: None,
        },
        Command::SetHistoryEnabled(true),
        Command::SetSmartQueueLength(20),
        Command::InvalidateSmartFuture,
        Command::ReplanSmartFrom(count.id.clone()),
        Command::NextStartFrom {
            source: Some(lj_player::QueueSource::of(
                lj_player::QueueSourceKind::ForYou,
            )),
            surface: None,
        },
        Command::NextStartFrom {
            source: None,
            surface: None,
        },
        Command::AddToQueue(vec![appended.clone()]),
        Command::PlayNext(vec![next.clone()]),
        Command::MoveQueueItem {
            from: QueueRow::now(2),
            to: 3,
        },
        Command::RemoveQueueItem(QueueRow::now(4)),
        Command::RemoveQueueItem(QueueRow::now(1)),
        Command::Next,
        Command::Previous,
        Command::SleepTimer(SleepRequest::Cancel),
        Command::SeekTo(2_000),
        Command::SeekTo(7_000),
        Command::SeekTo(5_000),
    ];
    for command in commands {
        let what = format!("{command:?}").chars().take(60).collect::<String>();
        let seek = match command {
            Command::SeekTo(ms) => Some(ms),
            _ => None,
        };
        rig.send(command);
        if let Some(ms) = seek {
            // Published by the command itself: no tick follows at rest to do it later.
            assert_eq!(rig.core.state().position_ms, ms, "{what}: not published");
        }
        assert_rests(&mut rig, resumes, &what);
        // A position read changes nothing either.
        let _ = state(&mut rig);
        assert_rests(&mut rig, resumes, "a position read");
    }
    // Each change was made and published while the stream slept.
    let s = state(&mut rig);
    assert_eq!(s.volume, 0.3);
    assert_eq!(s.repeat, RepeatMode::Off);
    assert_eq!(s.crossfade_seconds, 0);
    assert!(!s.adaptive_crossfade);
    assert!(s.equalizer.enabled);
    assert_eq!(s.equalizer.levels[0], 300);
    assert_eq!(s.equalizer.preamp, -300);
    assert_eq!(s.sleep_timer, SleepTimerState::Off);
    let ids: Vec<_> = s.queue.iter().map(|t| t.id.clone()).collect();
    // [count, next, two, three, appended] → row 2 after row 3 → the last row and row 1 out.
    assert_eq!(ids, [count.id.clone(), three.id.clone(), two.id.clone()]);
    assert_eq!(s.queue_index, 0);
    assert_eq!(s.position_ms, 5_000);
    // Not even the device was opened again.
    assert_eq!(rig.device.opened.lock().unwrap().len(), opened);
    // The time the commands took (the test's clock does not move by itself): nothing happens.
    rig.out.clear();
    rig.run_ms(3_000);
    assert!(rig.out.iter().all(|&v| v == 0.0));
    assert_rests(&mut rig, resumes, "after the commands");

    // Play: the one command that resumes the stream.
    rig.send(Command::Play);
    assert_eq!(rig.device.resumes.load(Ordering::SeqCst), resumes + 1);
    assert!(!rig.device.paused.load(Ordering::SeqCst));
    rig.out.clear();
    rig.run_ms(1_000);
    let s = state(&mut rig);
    assert!(s.playing);
    assert!(
        (s.position_ms - 6_000).abs() <= 60,
        "position {}",
        s.position_ms
    );
    // In from silence (no click), up to the volume set while paused (0.5 at 0.3, through the
    // curve and the level set meanwhile, both of which only shape it).
    let left: Vec<f32> = rig.out.iter().step_by(2).copied().collect();
    assert!(left[0].abs() < 0.01, "the first frame: {}", left[0]);
    let steady = &left[24_000..];
    let top = steady.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!(top > 0.05 && top < 0.2, "played at {top}");
    // The frames heard count on from 5.000 s: the right channel over the left is the frame.
    let target = 5 * 48_000i64;
    let mut checked = 0;
    let rise = left.iter().position(|v| *v > 0.1).expect("sound comes");
    for (k, f) in rig.out[rise * 2..].chunks(2).enumerate().take(20_000) {
        if f[0] > 0.1 {
            let heard = ((f[1] / f[0]) * 16_384.0).round() as i64 % 16_384;
            let expected = (target + (rise + k) as i64) % 16_384;
            let diff = (heard - expected).rem_euclid(16_384);
            assert!(
                diff.min(16_384 - diff) <= 1_100,
                "frame {k}: heard {heard}, expected {expected}"
            );
            checked += 1;
        }
    }
    assert!(checked > 15_000, "{checked}");

    // Stop at rest resumes nothing either.
    rig.send(Command::Pause);
    rig.run_ms(2_000);
    let resumes = rig.device.resumes.load(Ordering::SeqCst);
    rig.send(Command::Stop);
    assert_rests(&mut rig, resumes, "Stop");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The track queued behind the playing one survives changes at rest: a seek near the end, then
/// Play, runs into the next track sample after sample, or through the crossfade set while paused.
#[test]
fn the_next_track_follows_on_gaplessly_or_through_a_crossfade_set_at_rest() {
    let dir = temp_dir("paused-seam");
    let one = level_file(&dir, "one", 3277, 6.0);
    let two = level_file(&dir, "two", 6554, 6.0);
    for crossfade in [0, 1] {
        let mut rig = Rig::new(config(None));
        pause_and_rest(&mut rig, vec![one.clone(), two.clone()]);
        let resumes = rig.device.resumes.load(Ordering::SeqCst);
        rig.send(Command::SetRepeat(RepeatMode::All));
        rig.send(Command::SetCrossfadeSeconds(2));
        rig.send(Command::SetRepeat(RepeatMode::Off));
        rig.send(Command::SetCrossfadeSeconds(crossfade));
        rig.send(Command::SeekTo(3_000));
        rig.send(Command::SeekTo(4_000));
        assert_rests(&mut rig, resumes, "the changes");
        rig.send(Command::Play);
        rig.out.clear();
        rig.run_ms(3_000);
        let s = state(&mut rig);
        assert_eq!(s.queue_index, 1, "crossfade {crossfade}");
        let left: Vec<f32> = rig.out.iter().step_by(2).copied().collect();
        assert!(left[0].abs() < 0.01);
        // From the end of the fade-in on, never silence: 0.1, then 0.2.
        let rise = left.iter().position(|v| (*v - 0.1).abs() < 0.001).unwrap();
        assert!(left[rise..].iter().all(|v| *v > 0.09), "a gap");
        assert!((left.last().unwrap() - 0.2).abs() < 0.001);
        let between = left[rise..]
            .iter()
            .filter(|v| (**v - 0.1).abs() > 0.002 && (**v - 0.2).abs() > 0.002)
            .count();
        if crossfade == 0 {
            assert_eq!(between, 0, "a blend at a gapless seam");
        } else {
            assert!(between > 30_000, "{between} frames of blend");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The sleep timer set at rest keeps no stream running and still pauses the music it ends.
#[test]
fn the_sleep_timer_set_at_rest_still_fires() {
    let dir = temp_dir("paused-sleep");
    let one = level_file(&dir, "one", 3277, 20.0);
    let mut rig = Rig::new(config(None));
    pause_and_rest(&mut rig, vec![one]);
    let resumes = rig.device.resumes.load(Ordering::SeqCst);
    rig.send(Command::SleepTimer(SleepRequest::Minutes(1)));
    assert_eq!(
        rig.device.resumes.load(Ordering::SeqCst),
        resumes,
        "the timer resumed the stream"
    );
    // The countdown is the one thing the thread waits for: it wakes when it is due, not before.
    let wait = rig.core.idle_wait_ms().expect("the countdown");
    assert!(wait > 0 && wait <= 60_000, "{wait}");
    rig.send(Command::Play);
    rig.run_ms(500);
    assert!(state(&mut rig).playing);
    // A minute later on the clock (the music meanwhile is not needed), the timer pauses.
    rig.clock.fetch_add(60_000, Ordering::SeqCst);
    rig.core.tick();
    rig.run_ms(2_000);
    let s = state(&mut rig);
    assert!(!s.playing, "the timer did not fire");
    assert!(rig.device.paused.load(Ordering::SeqCst));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A sleep timer that ran out while the computer slept, the music paused: the next Play goes on.
#[test]
fn a_sleep_timer_that_ran_out_at_rest_lets_the_next_play_go_on() {
    let dir = temp_dir("paused-sleep-over");
    let one = level_file(&dir, "one", 3277, 20.0);
    let mut rig = Rig::new(config(None));
    rig.send(Command::PlayTracks {
        tracks: vec![one],
        index: 0,
    });
    rig.run_ms(1_000);
    rig.send(Command::SleepTimer(SleepRequest::Minutes(1)));
    rig.send(Command::Pause);
    rig.run_ms(2_000);
    assert!(matches!(
        state(&mut rig).sleep_timer,
        SleepTimerState::Countdown { .. }
    ));
    // The clock goes on, and no tick comes.
    rig.clock.fetch_add(600_000, Ordering::SeqCst);
    rig.send(Command::Play);
    rig.run_ms(500);
    let s = state(&mut rig);
    assert!(s.playing, "the timer stopped the new Play");
    assert_eq!(s.sleep_timer, SleepTimerState::Off);
    let _ = std::fs::remove_dir_all(&dir);
}
