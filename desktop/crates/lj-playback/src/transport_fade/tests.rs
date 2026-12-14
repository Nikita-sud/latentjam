// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Ports of `TransportFadeTest.kt` and `ManualChangeFadesTest.kt`. The coroutine tests of the
//! latter drive time explicitly: where `advanceTimeBy` let the waiting job wake at 150 ms, the
//! test calls `tick(150)`.

// The Kotlin tests' literal 0.7071 (with a tolerance) is kept as written.
#![allow(clippy::approx_constant)]

use super::*;

fn close(expected: f32, actual: f32, tolerance: f32) -> bool {
    (actual - expected).abs() <= tolerance
}

// TransportFadeTest.kt

#[test]
fn fade_out_leaves_from_full_and_arrives_at_silence() {
    assert_eq!(1.0, transport_fade_factor(0, 160, true));
    assert_eq!(0.0, transport_fade_factor(160, 160, true));
    assert_eq!(0.0, transport_fade_factor(5_000, 160, true));
}

#[test]
fn fade_in_leaves_from_silence_and_arrives_at_full() {
    assert_eq!(0.0, transport_fade_factor(0, 220, false));
    assert_eq!(1.0, transport_fade_factor(220, 220, false));
    assert_eq!(1.0, transport_fade_factor(999, 220, false));
}

#[test]
fn the_middle_is_equal_power_not_half_gain() {
    let out = transport_fade_factor(80, 160, true);
    let into = transport_fade_factor(110, 220, false);
    assert!(close(0.7071, out, 0.001));
    assert!(close(0.7071, into, 0.001));
    assert!(close(1.0, out * out + into * into, 0.001));
}

#[test]
fn a_zero_duration_is_instant_and_negative_time_is_the_start() {
    assert_eq!(0.0, transport_fade_factor(0, 0, true));
    assert_eq!(1.0, transport_fade_factor(0, 0, false));
    assert_eq!(1.0, transport_fade_factor(-50, 160, true));
    assert!(transport_fade_factor(159, 160, true) > 0.0);
}

#[test]
fn resuming_during_pause_starts_at_the_audible_gain() {
    let mut fade = TransportFadeState::new();
    fade.begin_pause(1_000);
    let audible_gain = fade.gain_at(1_080);
    assert!(close(0.7071, audible_gain, 0.001));

    fade.begin_resume(1_080, true);

    assert!(!fade.pause_pending());
    assert_eq!(audible_gain, fade.gain_at(1_080));
    assert!(fade.gain_at(1_100) > audible_gain);
    assert_eq!(1.0, fade.gain_at(1_300));
    assert!(!fade.active());
}

#[test]
fn pausing_during_resume_does_not_jump_back_to_full_volume() {
    let mut fade = TransportFadeState::new();
    fade.begin_resume(0, true);
    let audible_gain = fade.gain_at(55);

    fade.begin_pause(55);

    assert!(fade.pause_pending());
    assert_eq!(audible_gain, fade.gain_at(55));
    assert!(fade.gain_at(75) < audible_gain);
    assert_eq!(0.0, fade.gain_at(215));
}

#[test]
fn pause_intent_survives_silence_until_the_backend_actually_pauses() {
    let mut fade = TransportFadeState::new();
    fade.begin_pause(0);
    assert_eq!(0.0, fade.gain_at(200));
    assert!(!fade.active());
    assert!(fade.pause_pending());
    assert_eq!(0.0, fade.gain_at(500));

    // A second tap still means resume, even if the gain loop beat the delayed pause job.
    fade.begin_resume(500, true);
    assert_eq!(0.0, fade.gain_at(500));
    assert!(!fade.pause_pending());
    assert_eq!(1.0, fade.gain_at(720));
}

#[test]
fn replacing_or_stopping_playback_clears_the_old_envelope_and_restores_gain() {
    let mut fade = TransportFadeState::new();
    fade.begin_pause(0);
    fade.gain_at(80);

    fade.reset();

    assert!(!fade.active());
    assert!(!fade.pause_pending());
    assert_eq!(1.0, fade.gain_at(80));
    assert_eq!(1.0, fade.gain_at(5_000));
    // An in-app resume after a real pause starts from silence rather than the old midpoint.
    fade.begin_resume(5_000, true);
    assert_eq!(0.0, fade.gain_at(5_000));
    assert_eq!(1.0, fade.gain_at(5_220));
}

#[test]
fn resume_waits_for_buffered_audio_before_starting_its_ramp() {
    let mut fade = TransportFadeState::new();
    fade.begin_resume(0, false);
    assert_eq!(0.0, fade.gain_at(5_000));
    assert!(fade.active());

    fade.on_playback_started(5_000);

    assert_eq!(0.0, fade.gain_at(5_000));
    assert!(close(0.7071, fade.gain_at(5_110), 0.001));
    assert_eq!(1.0, fade.gain_at(5_220));
    assert!(!fade.active());
}

// ManualChangeFadesTest.kt

#[test]
fn a_change_leaves_holds_silence_then_arrives_over_its_own_lengths() {
    let mut fade = TransportFadeState::new();
    fade.begin_change(1_000, ManualChange::Track.out_ms());
    assert_eq!(1.0, fade.gain_at(1_000));
    assert!(close(0.7071, fade.gain_at(1_075), 0.001));
    assert_eq!(0.0, fade.gain_at(1_150));
    // Silence holds while the backend loads, however long that takes.
    assert_eq!(0.0, fade.gain_at(5_000));
    assert!(fade.change_pending());

    fade.end_change(5_000, ManualChange::Track.in_ms(), true);
    assert!(!fade.change_pending());
    assert_eq!(0.0, fade.gain_at(5_000));
    assert!(close(0.7071, fade.gain_at(5_075), 0.001));
    assert_eq!(1.0, fade.gain_at(5_150));
    assert!(!fade.active());
}

#[test]
fn a_seek_fade_is_shorter_and_a_change_mid_resume_leaves_from_the_gain_heard() {
    let mut fade = TransportFadeState::new();
    fade.begin_resume(0, true);
    let heard = fade.gain_at(110);
    fade.begin_change(110, ManualChange::Seek.out_ms());
    assert_eq!(heard, fade.gain_at(110));
    assert_eq!(0.0, fade.gain_at(170));
    fade.end_change(170, ManualChange::Seek.in_ms(), true);
    assert_eq!(1.0, fade.gain_at(270));
}

#[test]
fn the_arrival_waits_for_playback_to_start_after_the_change() {
    let mut fade = TransportFadeState::new();
    fade.begin_change(0, 60);
    fade.end_change(60, 100, false);
    assert_eq!(0.0, fade.gain_at(500));
    fade.on_playback_started(500);
    assert_eq!(1.0, fade.gain_at(600));
}

struct Rig {
    playing: bool,
    done: Vec<&'static str>,
    gains: usize,
}

impl ManualChangeHost for Rig {
    fn playing(&self) -> bool {
        self.playing
    }

    fn on_gain(&mut self) {
        self.gains += 1;
    }
}

fn rig() -> (TransportFadeState, ManualChangeFades<Rig>, Rig) {
    (
        TransportFadeState::new(),
        ManualChangeFades::new(),
        Rig {
            playing: true,
            done: Vec::new(),
            gains: 0,
        },
    )
}

#[test]
fn while_playing_a_change_waits_for_silence_and_quick_repeats_all_run_there() {
    let (mut fade, mut fades, mut host) = rig();
    fades.run(
        &mut fade,
        &mut host,
        0,
        ManualChange::Track,
        |h: &mut Rig| h.done.push("next"),
    );
    fades.tick(&mut fade, &mut host, 0);
    assert!(host.done.is_empty(), "not before the sound has left");
    fades.tick(&mut fade, &mut host, 100);
    fades.run(
        &mut fade,
        &mut host,
        100,
        ManualChange::Track,
        |h: &mut Rig| h.done.push("next"),
    );
    fades.run(
        &mut fade,
        &mut host,
        100,
        ManualChange::Seek,
        |h: &mut Rig| h.done.push("seek"),
    );
    // advanceTimeBy(60): the waiting job wakes at 150 ms, then the clock reads 160 ms.
    assert_eq!(Some(150), fades.wake_at_ms());
    fades.tick(&mut fade, &mut host, 150);
    let current_time = 160;
    assert_eq!(vec!["next", "next", "seek"], host.done);
    assert!(!fades.pending());
    // One arrival from the silence at 150 ms, over the longest of the changes made.
    assert!(fade.gain_at(current_time) < 0.15);
    assert!(fade.gain_at(150 + ManualChange::Seek.in_ms()) < 1.0);
    assert_eq!(1.0, fade.gain_at(150 + ManualChange::Track.in_ms()));
}

#[test]
fn paused_a_change_runs_at_once() {
    let (mut fade, mut fades, mut host) = rig();
    host.playing = false;
    fades.run(
        &mut fade,
        &mut host,
        0,
        ManualChange::Track,
        |h: &mut Rig| h.done.push("next"),
    );
    assert_eq!(vec!["next"], host.done);
    assert!(!fade.active());
    assert!(!fade.change_pending());
}

#[test]
fn another_command_first_runs_what_was_asked_before_it() {
    let (mut fade, mut fades, mut host) = rig();
    fades.run(
        &mut fade,
        &mut host,
        0,
        ManualChange::Track,
        |h: &mut Rig| h.done.push("next"),
    );
    fades.tick(&mut fade, &mut host, 50);
    fades.flush(&mut fade, &mut host, 50);
    host.done.push("pause");
    assert_eq!(vec!["next", "pause"], host.done);
    // No arrival: the command that took over owns the sound from the gain reached.
    assert!(fade.change_pending());
    fades.tick(&mut fade, &mut host, 1_050);
    assert_eq!(vec!["next", "pause"], host.done);
}

// Extra: the synchronous redesign's settle and the host's gain notices.

#[test]
fn settle_runs_what_waits_and_brings_the_sound_back() {
    let (mut fade, mut fades, mut host) = rig();
    fades.run(
        &mut fade,
        &mut host,
        0,
        ManualChange::Seek,
        |h: &mut Rig| h.done.push("seek"),
    );
    assert_eq!(1, host.gains, "the fade-out started");
    fades.settle(&mut fade, &mut host, 30);
    assert_eq!(vec!["seek"], host.done);
    assert!(!fade.change_pending());
    assert_eq!(2, host.gains, "the arrival started");
    assert_eq!(1.0, fade.gain_at(30 + ManualChange::Seek.in_ms()));
    // Nothing waits any more: settle, flush and tick do nothing.
    fades.settle(&mut fade, &mut host, 500);
    fades.flush(&mut fade, &mut host, 500);
    fades.tick(&mut fade, &mut host, 500);
    assert_eq!(vec!["seek"], host.done);
    assert_eq!(2, host.gains);
}
