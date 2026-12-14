// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tests ported from `SleepTimerTest.kt`. Each Kotlin `mutableState.value = …; runCurrent()` is
//! one [`set`] (the new state goes to the fake player and to `on_state`); `advanceTimeBy(d);
//! runCurrent()` is [`Clock::advance`], which ticks the timer at each wake time up to the target.

use super::*;
use crate::model::TrackDescriptor;

/// The Kotlin test's `FakePlayback`: it keeps the player's state, and `pause` turns it off.
#[derive(Debug)]
struct FakePlayback {
    state: NowPlaying,
    pause_calls: i32,
    finishing: Vec<bool>,
}

impl SleepTimerHost for FakePlayback {
    fn pause(&mut self) {
        self.pause_calls += 1;
        self.state.is_playing = false;
    }

    fn set_finishing_current_track(&mut self, finishing: bool) {
        self.finishing.push(finishing);
    }
}

fn timer(initial: NowPlaying) -> SleepTimerController<FakePlayback> {
    SleepTimerController::new(FakePlayback {
        state: initial,
        pause_calls: 0,
        finishing: Vec::new(),
    })
}

/// The player publishes a new state.
fn set(timer: &mut SleepTimerController<FakePlayback>, change: impl FnOnce(&mut NowPlaying)) {
    let mut state = timer.host().state.clone();
    change(&mut state);
    timer.host_mut().state = state.clone();
    timer.on_state(&state);
}

/// `startAtEndOfTrack` reading the player's state now.
fn arm(timer: &mut SleepTimerController<FakePlayback>) {
    let current = timer.host().state.clone();
    timer.start_at_end_of_track(&current);
}

/// The test scheduler's clock, starting at 0.
struct Clock(i64);

impl Clock {
    fn advance(&mut self, timer: &mut SleepTimerController<FakePlayback>, by_ms: i64) {
        let target = self.0 + by_ms;
        while let Some(wake) = timer.next_wake_ms().filter(|&wake| wake <= target) {
            timer.tick(wake);
        }
        self.0 = target;
    }
}

fn track(id: &str) -> TrackDescriptor {
    TrackDescriptor::new(TrackId(id.into()))
}

fn playing(
    track: &TrackDescriptor,
    is_playing: bool,
    queue: &[&TrackDescriptor],
    queue_index: i32,
) -> NowPlaying {
    NowPlaying {
        track: Some(track.clone()),
        queue: queue.iter().map(|t| (*t).clone()).collect(),
        queue_index,
        ..NowPlaying::new(is_playing)
    }
}

fn pauses(timer: &SleepTimerController<FakePlayback>) -> i32 {
    timer.host().pause_calls
}

fn finishing(timer: &SleepTimerController<FakePlayback>) -> Vec<bool> {
    timer.host().finishing.clone()
}

#[test]
fn countdown_pauses_once_and_turns_itself_off() {
    let mut clock = Clock(0);
    let mut timer = timer(NowPlaying::new(false));

    timer.start_countdown(1, clock.0);
    assert_eq!(
        SleepTimerState::Countdown {
            remaining_minutes: 1
        },
        timer.state()
    );

    clock.advance(&mut timer, 60_000);
    assert_eq!(1, pauses(&timer));
    assert_eq!(SleepTimerState::Off, timer.state());
}

#[test]
fn replacing_countdown_prevents_old_timer_firing() {
    let mut clock = Clock(0);
    let mut timer = timer(NowPlaying::new(false));

    timer.start_countdown(1, clock.0);
    timer.start_countdown(2, clock.0);
    clock.advance(&mut timer, 60_000);
    assert_eq!(0, pauses(&timer));
    assert_eq!(
        SleepTimerState::Countdown {
            remaining_minutes: 1
        },
        timer.state()
    );

    clock.advance(&mut timer, 60_000);
    assert_eq!(1, pauses(&timer));
}

#[test]
fn end_of_track_follows_the_exact_queue_entry_and_stops_after_a_skip() {
    let (first, second) = (track("one"), track("two"));
    let mut timer = timer(playing(&first, true, &[&first, &second], 0));

    arm(&mut timer);
    assert_eq!(SleepTimerState::EndOfTrack, timer.state());

    set(&mut timer, |s| {
        s.track = Some(second.clone());
        s.queue_index = 1;
    });
    assert_eq!(1, pauses(&timer));
    assert_eq!(SleepTimerState::Off, timer.state());
}

#[test]
fn end_of_track_stops_repeat_one_when_the_playhead_wraps() {
    let looped = track("loop");
    let mut timer = timer(NowPlaying {
        repeat_mode: RepeatMode::One,
        position_ms: 118_900,
        duration_ms: 120_000,
        ..playing(&looped, true, &[&looped], 0)
    });

    arm(&mut timer);
    set(&mut timer, |s| s.position_ms = 50);

    assert_eq!(1, pauses(&timer));
    assert_eq!(SleepTimerState::Off, timer.state());
}

#[test]
fn end_of_track_survives_a_queue_edit_that_only_shifts_the_current_row() {
    let (first, second, third) = (track("one"), track("two"), track("three"));
    let mut timer = timer(playing(&third, true, &[&first, &second, &third], 2));

    arm(&mut timer);
    // The row above the playhead is removed: the same entry keeps playing at a new index.
    set(&mut timer, |s| {
        s.queue = vec![first.clone(), third.clone()];
        s.queue_index = 1;
    });

    assert_eq!(0, pauses(&timer));
    assert_eq!(SleepTimerState::EndOfTrack, timer.state());

    // A shuffle reorder around the playhead is not a skip either.
    set(&mut timer, |s| {
        s.queue = vec![third.clone(), first.clone()];
        s.queue_index = 0;
    });
    assert_eq!(0, pauses(&timer));
    assert_eq!(SleepTimerState::EndOfTrack, timer.state());

    // The track really playing out still ends the timer.
    set(&mut timer, |s| {
        s.is_playing = false;
        s.position_ms = 120_000;
        s.duration_ms = 120_000;
    });
    assert_eq!(1, pauses(&timer));
    assert_eq!(SleepTimerState::Off, timer.state());
}

#[test]
fn end_of_track_still_stops_on_a_skip_to_another_row_of_the_same_track() {
    let (dup, other) = (track("dup"), track("other"));
    let mut timer = timer(playing(&dup, true, &[&dup, &other, &dup], 2));

    arm(&mut timer);
    // With the id in the queue twice, which of its rows plays is the only identity left, so a
    // jump to the other row of the same track counts as leaving the entry.
    set(&mut timer, |s| s.queue_index = 0);

    assert_eq!(1, pauses(&timer));
    assert_eq!(SleepTimerState::Off, timer.state());
}

#[test]
fn end_of_track_stops_when_playback_moves_on_to_a_copy_queued_after_the_timer_was_set() {
    let (again, other) = (track("again"), track("other"));
    let mut timer = timer(playing(&again, true, &[&again, &other], 0));

    arm(&mut timer);
    // Play next on the playing track: the same id now sits right behind it.
    set(&mut timer, |s| {
        s.queue = vec![again.clone(), again.clone(), other.clone()]
    });
    assert_eq!(0, pauses(&timer));
    assert_eq!(SleepTimerState::EndOfTrack, timer.state());

    // The row plays out and the queue advances to the copy.
    set(&mut timer, |s| s.queue_index = 1);
    assert_eq!(1, pauses(&timer));
    assert_eq!(SleepTimerState::Off, timer.state());
}

#[test]
fn end_of_track_survives_an_edit_above_the_row_once_the_track_is_queued_twice() {
    let (first, again, other) = (track("one"), track("again"), track("other"));
    let mut timer = timer(playing(&again, true, &[&first, &again, &other], 1));

    arm(&mut timer);
    // Play next on the playing track, then the row above it is removed: the playhead's index
    // moves, but it is still the first of the track's two rows.
    set(&mut timer, |s| {
        s.queue = vec![first.clone(), again.clone(), again.clone(), other.clone()]
    });
    set(&mut timer, |s| {
        s.queue = vec![again.clone(), again.clone(), other.clone()];
        s.queue_index = 0;
    });
    assert_eq!(0, pauses(&timer));
    assert_eq!(SleepTimerState::EndOfTrack, timer.state());

    // The row plays out and the queue advances to the copy.
    set(&mut timer, |s| s.queue_index = 1);
    assert_eq!(1, pauses(&timer));
    assert_eq!(SleepTimerState::Off, timer.state());
}

#[test]
fn end_of_track_compares_a_later_copy_against_where_the_row_is_now() {
    let (first, again) = (track("one"), track("again"));
    let mut timer = timer(playing(&again, true, &[&first, &again], 1));

    arm(&mut timer);
    // The row above is removed, then the playing track is queued again behind itself.
    set(&mut timer, |s| {
        s.queue = vec![again.clone()];
        s.queue_index = 0;
    });
    set(&mut timer, |s| s.queue = vec![again.clone(), again.clone()]);
    assert_eq!(0, pauses(&timer));
    assert_eq!(SleepTimerState::EndOfTrack, timer.state());

    set(&mut timer, |s| s.queue_index = 1);
    assert_eq!(1, pauses(&timer));
    assert_eq!(SleepTimerState::Off, timer.state());
}

#[test]
fn end_of_track_holds_back_the_next_track_until_it_fires_or_is_cancelled() {
    let (first, second) = (track("one"), track("two"));
    let mut timer = timer(playing(&first, true, &[&first, &second], 0));

    arm(&mut timer);
    assert_eq!(vec![true], finishing(&timer));
    set(&mut timer, |s| {
        s.track = Some(second.clone());
        s.queue_index = 1;
    });
    assert_eq!(1, pauses(&timer));
    assert_eq!(vec![true, false], finishing(&timer));

    set(&mut timer, |s| s.is_playing = true);
    arm(&mut timer);
    timer.cancel();
    assert_eq!(vec![true, false, true, false], finishing(&timer));
    assert_eq!(1, pauses(&timer));
}

#[test]
fn rearming_end_of_track_keeps_the_hold_whichever_timer_step_lands_first() {
    let first = track("one");
    let mut timer = timer(playing(&first, true, &[&first], 0));

    arm(&mut timer);
    arm(&mut timer);
    assert_eq!(
        Some(&true),
        timer.host().finishing.last(),
        "the newer timer holds: {:?}",
        timer.host().finishing
    );
    // Replaced at once: in Kotlin the older timer never ran; here it holds and lets go first.
    arm(&mut timer);
    arm(&mut timer);
    assert_eq!(
        Some(&true),
        timer.host().finishing.last(),
        "still held: {:?}",
        timer.host().finishing
    );

    timer.cancel();
    assert_eq!(Some(&false), timer.host().finishing.last());
    timer.start_countdown(5, 0);
    assert_eq!(
        Some(&false),
        timer.host().finishing.last(),
        "a countdown holds nothing"
    );
}

#[test]
fn end_of_track_ends_where_the_player_stopped_itself_when_the_length_is_unknown() {
    let (first, second) = (track("one"), track("two"));
    let mut timer = timer(NowPlaying {
        position_ms: 10_000,
        duration_ms: 0,
        ..playing(&first, true, &[&first, &second], 0)
    });

    arm(&mut timer);
    assert_eq!(vec![true], finishing(&timer));

    // Held to its last track, the player paused itself at the end of the row. Nobody knows the
    // file's length.
    set(&mut timer, |s| {
        s.is_playing = false;
        s.position_ms = 187_000;
        s.paused_at_item_end = true;
    });
    assert_eq!(SleepTimerState::Off, timer.state());
    assert_eq!(vec![true, false], finishing(&timer));
    assert_eq!(1, pauses(&timer));

    // The next Play goes on to the next track, and nothing pauses it again.
    set(&mut timer, |s| {
        s.track = Some(second.clone());
        s.queue_index = 1;
        s.is_playing = true;
        s.position_ms = 0;
        s.paused_at_item_end = false;
    });
    assert_eq!(1, pauses(&timer));
}

#[test]
fn end_of_track_set_on_a_row_that_already_played_out_waits_for_the_row_that_plays_next() {
    let (first, second) = (track("one"), track("two"));
    // Where last night's timer left the player: stopped at the end of the row, which stays current.
    let mut timer = timer(NowPlaying {
        position_ms: 187_000,
        duration_ms: 187_000,
        paused_at_item_end: true,
        ..playing(&first, false, &[&first, &second], 0)
    });

    arm(&mut timer);
    assert_eq!(SleepTimerState::EndOfTrack, timer.state());
    // The finished row is not held to: Play has to be able to leave it.
    assert_eq!(Vec::<bool>::new(), finishing(&timer));

    // Play: the player reports playing before it has left the finished row, then the next track
    // begins.
    set(&mut timer, |s| {
        s.is_playing = true;
        s.paused_at_item_end = false;
    });
    set(&mut timer, |s| {
        s.track = Some(second.clone());
        s.queue_index = 1;
        s.position_ms = 0;
        s.duration_ms = 200_000;
    });
    // That track is the one to finish, not a reason to stop.
    assert_eq!(0, pauses(&timer));
    assert_eq!(SleepTimerState::EndOfTrack, timer.state());
    assert_eq!(vec![true], finishing(&timer));

    set(&mut timer, |s| {
        s.is_playing = false;
        s.position_ms = 200_000;
        s.paused_at_item_end = true;
    });
    assert_eq!(1, pauses(&timer));
    assert_eq!(SleepTimerState::Off, timer.state());
    assert_eq!(vec![true, false], finishing(&timer));
}

#[test]
fn end_of_track_set_on_a_played_out_row_of_unknown_length_waits_for_the_next_row_too() {
    let (first, second) = (track("one"), track("two"));
    // Nobody knows this file's length: only the player's own word says it rests at the end.
    let mut timer = timer(NowPlaying {
        position_ms: 187_000,
        duration_ms: 0,
        paused_at_item_end: true,
        ..playing(&first, false, &[&first, &second], 0)
    });

    arm(&mut timer);
    // Play withdraws that word before the row has changed: the finished row is still not the one
    // to finish.
    set(&mut timer, |s| {
        s.is_playing = true;
        s.paused_at_item_end = false;
    });
    assert_eq!(Vec::<bool>::new(), finishing(&timer));
    set(&mut timer, |s| {
        s.track = Some(second.clone());
        s.queue_index = 1;
        s.position_ms = 0;
    });
    assert_eq!(0, pauses(&timer));
    assert_eq!(SleepTimerState::EndOfTrack, timer.state());
    assert_eq!(vec![true], finishing(&timer));
}

#[test]
fn end_of_track_set_on_a_row_resting_a_second_short_of_its_stated_length_waits_for_the_next_row() {
    let (first, second) = (track("one"), track("two"));
    // After a restart only the position says where the player rests, and this file's audio ended
    // a second before its stated length.
    let mut timer = timer(NowPlaying {
        position_ms: 186_000,
        duration_ms: 187_000,
        ..playing(&first, false, &[&first, &second], 0)
    });

    arm(&mut timer);
    assert_eq!(Vec::<bool>::new(), finishing(&timer));
    set(&mut timer, |s| {
        s.track = Some(second.clone());
        s.queue_index = 1;
        s.is_playing = true;
        s.position_ms = 0;
    });
    assert_eq!(0, pauses(&timer));
    assert_eq!(SleepTimerState::EndOfTrack, timer.state());
    assert_eq!(vec![true], finishing(&timer));
}

#[test]
fn end_of_track_set_on_a_played_out_row_restored_after_a_restart_follows_a_replay_of_it() {
    let only = track("one");
    // After a restart nothing says the player stopped itself; the saved position is the length.
    let mut timer = timer(NowPlaying {
        position_ms: 187_000,
        duration_ms: 187_000,
        ..playing(&only, false, &[&only], 0)
    });

    arm(&mut timer);
    // The last row of the queue: Play starts it again from the top.
    set(&mut timer, |s| {
        s.is_playing = true;
        s.position_ms = 0;
    });
    assert_eq!(0, pauses(&timer));
    assert_eq!(SleepTimerState::EndOfTrack, timer.state());

    set(&mut timer, |s| {
        s.is_playing = false;
        s.position_ms = 187_000;
        s.paused_at_item_end = true;
    });
    assert_eq!(1, pauses(&timer));
    assert_eq!(SleepTimerState::Off, timer.state());
}

#[test]
fn a_pause_by_hand_in_a_track_of_unknown_length_keeps_the_end_of_track_timer_waiting() {
    let first = track("one");
    let mut timer = timer(NowPlaying {
        position_ms: 10_000,
        duration_ms: 0,
        ..playing(&first, true, &[&first], 0)
    });

    arm(&mut timer);
    set(&mut timer, |s| {
        s.is_playing = false;
        s.position_ms = 60_000;
    });

    assert_eq!(SleepTimerState::EndOfTrack, timer.state());
    assert_eq!(0, pauses(&timer));
}

// Extra tests for the synchronous redesign.

#[test]
fn the_countdown_refreshes_every_fifteen_seconds_and_rounds_minutes_up() {
    let mut timer = timer(NowPlaying::new(true));
    timer.start_countdown(2, 1_000);
    assert_eq!(Some(16_000), timer.next_wake_ms());
    // Before the wake time nothing is evaluated.
    timer.tick(15_999);
    assert_eq!(Some(16_000), timer.next_wake_ms());
    timer.tick(61_001);
    assert_eq!(
        SleepTimerState::Countdown {
            remaining_minutes: 1
        },
        timer.state()
    );
    assert_eq!(Some(76_001), timer.next_wake_ms());
    timer.tick(120_000);
    // 1 000 ms left: the last wait is only that long.
    assert_eq!(Some(121_000), timer.next_wake_ms());
    timer.tick(121_000);
    assert_eq!(SleepTimerState::Off, timer.state());
    assert_eq!(None, timer.next_wake_ms());
    assert_eq!(1, pauses(&timer));
}

#[test]
fn a_non_positive_countdown_cancels_and_an_idle_end_of_track_request_keeps_the_running_timer() {
    let first = track("one");
    let mut timer = timer(playing(&first, true, &[&first], 0));
    arm(&mut timer);
    timer.start_countdown(0, 0);
    assert_eq!(SleepTimerState::Off, timer.state());
    assert_eq!(vec![true, false], finishing(&timer));

    timer.start_countdown(1, 0);
    timer.start_at_end_of_track(&NowPlaying::new(false));
    assert_eq!(
        SleepTimerState::Countdown {
            remaining_minutes: 1
        },
        timer.state()
    );
}

#[test]
fn a_repeat_one_wrap_by_seek_within_the_same_start_does_not_end_the_row() {
    let looped = track("loop");
    let begun = PlaybackStart {
        sequence: 1,
        track_id: looped.id.clone(),
        cause: Some(StartCause::UserPick),
    };
    let mut timer = timer(NowPlaying {
        repeat_mode: RepeatMode::One,
        position_ms: 119_000,
        duration_ms: 120_000,
        playback_start: Some(begun.clone()),
        ..playing(&looped, true, &[&looped], 0)
    });
    arm(&mut timer);
    // A seek back to the start books no new start.
    set(&mut timer, |s| s.position_ms = 0);
    assert_eq!(0, pauses(&timer));

    // The real repeat books a new start with the Repeat cause.
    set(&mut timer, |s| s.position_ms = 119_500);
    set(&mut timer, |s| {
        s.position_ms = 10;
        s.playback_start = Some(PlaybackStart {
            sequence: 2,
            track_id: looped.id.clone(),
            cause: Some(StartCause::Repeat),
        });
    });
    assert_eq!(1, pauses(&timer));
}
