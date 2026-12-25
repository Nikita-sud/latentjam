// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `HistorySessionTrackerTest.kt`.

use lj_history::{
    HistorySessionTracker, ListenEvent, ListenOrigin, ListenStart, ListenStartSignal, Snapshot,
    TrackId,
};

fn a() -> TrackId {
    TrackId::new("a")
}

fn b() -> TrackId {
    TrackId::new("b")
}

/// `onSnapshot(trackId, positionMs, trackDurationMs, shuffleMode, nowMs)` with the Kotlin defaults.
fn snap<'a>(
    track: Option<&'a TrackId>,
    position_ms: i64,
    duration_ms: i64,
    shuffle: Option<&'a str>,
    now_ms: i64,
) -> Snapshot<'a> {
    Snapshot::new(track, position_ms, duration_ms, shuffle, now_ms)
}

fn started(sequence: i64, track: &TrackId, start: Option<ListenStart>) -> ListenStartSignal {
    ListenStartSignal::new(sequence, track.clone(), start)
}

fn origin(start: Option<ListenStart>, plan: Option<i32>, parent: Option<&str>) -> ListenOrigin {
    ListenOrigin::new(start, plan, parent)
}

#[test]
fn emits_nothing_while_same_track_plays() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    assert!(tracker
        .on_snapshot(&snap(Some(&a), 0, 200_000, Some("OFF"), 1_000))
        .is_none());
    assert!(tracker
        .on_snapshot(&snap(Some(&a), 50_000, 200_000, Some("OFF"), 51_000))
        .is_none());
}

#[test]
fn completed_when_past_threshold() {
    let (a, b) = (a(), b());
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("SMART"), 1_000));
    tracker.on_snapshot(&snap(Some(&a), 180_000, 200_000, Some("SMART"), 181_000));
    let event = tracker
        .on_snapshot(&snap(Some(&b), 0, 100_000, Some("SMART"), 182_000))
        .expect("event");
    assert_eq!(a, event.track_id);
    assert!(event.completed, "180s of 200s is past the 85% threshold");
    assert!(!event.skipped);
    assert_eq!(180_000, event.played_ms);
    assert_eq!(Some(181_000), event.listened_ms);
    assert_eq!(Some("SMART"), event.shuffle_mode.as_deref());
    assert_eq!(1_000, event.started_at_ms);
}

#[test]
fn skipped_when_abandoned_early() {
    let (a, b) = (a(), b());
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("OFF"), 1_000));
    tracker.on_snapshot(&snap(Some(&a), 8_000, 200_000, Some("OFF"), 9_000));
    let event = tracker
        .on_snapshot(&snap(Some(&b), 0, 100_000, Some("OFF"), 10_000))
        .expect("event");
    assert!(event.skipped);
    assert!(!event.completed);
}

#[test]
fn partial_listen_is_neither_completed_nor_skipped() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, None, 1_000));
    tracker.on_snapshot(&snap(Some(&a), 90_000, 200_000, None, 91_000));
    let event = tracker
        .on_snapshot(&snap(None, 0, 0, None, 92_000))
        .expect("event");
    assert!(!event.completed);
    assert!(!event.skipped);
}

#[test]
fn flush_emits_in_progress_session_once() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("ON"), 1_000));
    tracker.on_snapshot(&snap(Some(&a), 40_000, 200_000, Some("ON"), 41_000));
    let event = tracker.flush(None).expect("event");
    assert_eq!(a, event.track_id);
    assert!(
        tracker.flush(None).is_none(),
        "second flush must not duplicate"
    );
}

#[test]
fn the_session_in_progress_is_described_without_closing_it() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    assert!(tracker.in_progress(Some(1_000)).is_none());
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("ON"), 1_000));
    tracker.on_snapshot(&snap(Some(&a), 40_000, 200_000, Some("ON"), 41_000));
    // What a flush would return at this moment, the unseen moment since the last snapshot included.
    let standing = tracker.in_progress(Some(41_400)).expect("standing");
    assert_eq!(a, standing.track_id);
    assert_eq!(1_000, standing.started_at_ms);
    assert_eq!(40_000, standing.played_ms);
    assert_eq!(Some(40_400), standing.listened_ms);
    assert_eq!(Some("ON"), standing.shuffle_mode.as_deref());
    // Asking changes nothing: the same answer again, and the session goes on and ends as one listen.
    assert_eq!(Some(standing), tracker.in_progress(Some(41_400)));
    tracker.on_snapshot(&snap(Some(&a), 60_000, 200_000, Some("ON"), 61_000));
    let event = tracker.flush(Some(61_000)).expect("event");
    assert_eq!(1_000, event.started_at_ms);
    assert_eq!(Some(60_000), event.listened_ms);
    assert!(tracker.in_progress(Some(61_000)).is_none());
}

#[test]
fn unknown_duration_never_completes() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(&snap(Some(&a), 0, 0, None, 1_000));
    tracker.on_snapshot(&snap(Some(&a), 500_000, 0, None, 501_000));
    let event = tracker.flush(None).expect("event");
    assert!(!event.completed);
    assert!(event.track_duration_ms.is_none());
}

// A queue restored from a previous run parks a track in the player without anyone choosing to
// hear it now. Only actual playback may open a session: otherwise closing the app again (or
// picking something else tomorrow) would log a skip for a track the user never rejected --
// false negatives written straight into the signal SMART is evaluated against.

#[test]
fn a_paused_track_opens_no_session() {
    let (a, b) = (a(), b());
    let mut tracker = HistorySessionTracker::default();
    assert!(tracker
        .on_snapshot(&snap(Some(&a), 0, 200_000, Some("SMART"), 1_000).playing(false))
        .is_none());
    let event =
        tracker.on_snapshot(&snap(Some(&b), 0, 100_000, Some("SMART"), 500_000).playing(false));
    assert!(
        event.is_none(),
        "neither track ever played, so there is nothing to record"
    );
}

#[test]
fn the_session_opens_when_the_restored_track_finally_plays() {
    let (a, b) = (a(), b());
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("SMART"), 1_000).playing(false));
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("SMART"), 900_000).playing(true));
    tracker.on_snapshot(&snap(Some(&a), 180_000, 200_000, Some("SMART"), 1_080_000).playing(true));
    let event = tracker
        .on_snapshot(&snap(Some(&b), 0, 100_000, Some("SMART"), 1_081_000))
        .expect("event");
    assert_eq!(a, event.track_id);
    assert!(event.completed);
    assert_eq!(
        900_000, event.started_at_ms,
        "the session began at play, not at restore"
    );
}

#[test]
fn pausing_mid_track_does_not_close_the_session() {
    let (a, b) = (a(), b());
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("OFF"), 1_000));
    assert!(tracker
        .on_snapshot(&snap(Some(&a), 50_000, 200_000, Some("OFF"), 51_000).playing(false))
        .is_none());
    let event = tracker
        .on_snapshot(&snap(Some(&b), 0, 100_000, Some("OFF"), 60_000))
        .expect("event");
    assert_eq!(a, event.track_id);
    assert_eq!(50_000, event.played_ms);
}

#[test]
fn repeat_one_wrap_closes_the_first_listen_and_starts_another() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("OFF"), 1_000));
    tracker.on_snapshot(&snap(Some(&a), 190_000, 200_000, Some("OFF"), 191_000));

    let first = tracker
        .on_snapshot(&snap(Some(&a), 0, 200_000, Some("OFF"), 201_000))
        .expect("first");
    assert_eq!(a, first.track_id);
    assert!(first.completed);
    assert_eq!(190_000, first.played_ms);

    tracker.on_snapshot(&snap(Some(&a), 40_000, 200_000, Some("OFF"), 241_000));
    let second = tracker.flush(None).expect("second");
    assert_eq!(201_000, second.started_at_ms);
    assert_eq!(40_000, second.played_ms);
}

#[test]
fn ordinary_backward_seek_does_not_split_the_session() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("OFF"), 1_000));
    tracker.on_snapshot(&snap(Some(&a), 80_000, 200_000, Some("OFF"), 81_000));
    assert!(tracker
        .on_snapshot(&snap(Some(&a), 20_000, 200_000, Some("OFF"), 82_000))
        .is_none());

    let event = tracker.flush(None).expect("event");
    assert_eq!(80_000, event.played_ms);
    assert_eq!(Some(80_000), event.listened_ms);
    assert_eq!(1_000, event.started_at_ms);
}

#[test]
fn a_listen_names_the_place_the_listener_went_back_to_and_went_on_from() {
    let (a, b) = (a(), b());
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("OFF"), 1_000));
    // Ahead to 1:20, back to 0:20, on to 1:10, and off.
    tracker.on_snapshot(&snap(Some(&a), 80_000, 200_000, Some("OFF"), 2_000));
    tracker.on_snapshot(&snap(Some(&a), 20_000, 200_000, Some("OFF"), 3_000));
    tracker.on_snapshot(&snap(Some(&a), 70_000, 200_000, Some("OFF"), 53_000));
    let event = tracker
        .on_snapshot(&snap(Some(&b), 0, 100_000, Some("OFF"), 53_500))
        .expect("event");
    assert_eq!(80_000, event.played_ms);
    assert_eq!(Some(70_000), event.left_at_ms);
    assert_eq!(70_000, event.leaving_position_ms());
}

#[test]
fn a_listen_left_at_its_furthest_point_names_no_other_place() {
    let a = a();
    let place = |tracker: &HistorySessionTracker| {
        let standing = tracker.in_progress(None).expect("standing");
        standing.left_at_ms
    };
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("OFF"), 1_000));
    tracker.on_snapshot(&snap(Some(&a), 80_000, 200_000, Some("OFF"), 81_000));
    assert_eq!(None, place(&tracker));
    // The clock of a pause reads a little less.
    tracker.on_snapshot(&snap(Some(&a), 79_800, 200_000, Some("OFF"), 81_100).playing(false));
    assert_eq!(None, place(&tracker));
    // A player that lost its track reports 0.
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("OFF"), 82_000).playing(false));
    let event = tracker.flush(None).expect("event");
    assert_eq!(None, event.left_at_ms);
    assert_eq!(80_000, event.leaving_position_ms());
}

#[test]
fn going_back_changes_nothing_but_the_place() {
    let a = a();
    let listen = |back: bool| {
        let mut tracker = HistorySessionTracker::default();
        tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("OFF"), 1_000));
        tracker.on_snapshot(&snap(Some(&a), 80_000, 200_000, Some("OFF"), 81_000));
        if back {
            tracker.on_snapshot(&snap(Some(&a), 20_000, 200_000, Some("OFF"), 81_000));
        }
        tracker.flush(None).expect("event")
    };
    let went_back = listen(true);
    assert_eq!(Some(20_000), went_back.left_at_ms);
    assert_eq!(
        listen(false),
        ListenEvent {
            left_at_ms: None,
            ..went_back
        }
    );
}

#[test]
fn forward_seek_does_not_inflate_elapsed_listening_time() {
    let (a, b) = (a(), b());
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("OFF"), 1_000));
    tracker.on_snapshot(&snap(Some(&a), 180_000, 200_000, Some("OFF"), 2_000));

    let event = tracker
        .on_snapshot(&snap(Some(&b), 0, 100_000, Some("OFF"), 3_000))
        .expect("event");
    assert_eq!(
        180_000, event.played_ms,
        "furthest position still drives completion"
    );
    assert_eq!(
        Some(1_000),
        event.listened_ms,
        "the 180-second seek counts only one elapsed second"
    );
}

#[test]
fn paused_wall_time_is_not_counted() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("OFF"), 1_000));
    tracker.on_snapshot(&snap(Some(&a), 10_000, 200_000, Some("OFF"), 11_000).playing(false));
    tracker.on_snapshot(&snap(Some(&a), 10_000, 200_000, Some("OFF"), 111_000).playing(true));
    tracker.on_snapshot(&snap(Some(&a), 20_000, 200_000, Some("OFF"), 121_000).playing(true));

    let event = tracker.flush(None).expect("event");
    assert_eq!(Some(20_000), event.listened_ms);
}

#[test]
fn replay_after_backward_seek_adds_only_new_forward_listening() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("OFF"), 1_000));
    tracker.on_snapshot(&snap(Some(&a), 80_000, 200_000, Some("OFF"), 81_000));
    tracker.on_snapshot(&snap(Some(&a), 20_000, 200_000, Some("OFF"), 82_000));
    tracker.on_snapshot(&snap(Some(&a), 70_000, 200_000, Some("OFF"), 132_000));

    let event = tracker.flush(None).expect("event");
    assert_eq!(80_000, event.played_ms);
    assert_eq!(Some(130_000), event.listened_ms);
}

#[test]
fn transition_includes_at_most_one_unobserved_ticker_tail() {
    let (a, b) = (a(), b());
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("OFF"), 1_000));
    tracker.on_snapshot(&snap(Some(&a), 10_000, 200_000, Some("OFF"), 11_000));

    let event = tracker
        .on_snapshot(&snap(Some(&b), 0, 200_000, Some("OFF"), 11_500))
        .expect("event");
    assert_eq!(Some(10_500), event.listened_ms);

    tracker.on_snapshot(&snap(Some(&b), 10_000, 200_000, Some("OFF"), 21_500));
    let capped = tracker
        .on_snapshot(&snap(None, 0, 0, None, 1_000_000))
        .expect("capped");
    assert_eq!(
        Some(11_000),
        capped.listened_ms,
        "a stalled clock adds only the one-second cap"
    );
}

#[test]
fn queue_end_consumes_the_session_so_a_later_track_cannot_record_it_again() {
    let (a, b) = (a(), b());
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(&snap(Some(&a), 0, 100_000, Some("OFF"), 1_000));
    tracker.on_snapshot(&snap(Some(&a), 50_000, 100_000, Some("OFF"), 51_000));

    let ended = tracker
        .on_snapshot(&snap(None, 0, 0, None, 51_500))
        .expect("ended");
    assert_eq!(a, ended.track_id);
    assert!(tracker
        .on_snapshot(&snap(Some(&b), 0, 100_000, Some("OFF"), 60_000))
        .is_none());
}

// Origin: who chose the track and from where. The player reports how a playback instance began
// through a numbered signal, and it may show the new track a moment before that signal
// describes it, so a session binds only to a signal for its own track that no earlier session
// already claimed.

#[test]
fn the_session_records_how_its_track_started_and_where_it_came_from() {
    let (a, b) = (a(), b());
    let mut tracker = HistorySessionTracker::default();
    let auto_a = started(1, &a, Some(ListenStart::AutoAdvance));
    for (position, now) in [(0i64, 1_000i64), (90_000, 91_000)] {
        tracker.on_snapshot(
            &snap(Some(&a), position, 200_000, Some("SMART"), now)
                .start(&auto_a)
                .plan(3)
                .parent("playlist:p"),
        );
    }

    let event = tracker
        .on_snapshot(&snap(Some(&b), 0, 100_000, Some("SMART"), 92_000))
        .expect("event");
    assert_eq!(
        Some(origin(
            Some(ListenStart::AutoAdvance),
            Some(3),
            Some("playlist:p")
        )),
        event.origin,
    );
}

#[test]
fn a_start_reported_just_after_the_track_change_still_belongs_to_the_new_track() {
    let (a, b) = (a(), b());
    let mut tracker = HistorySessionTracker::default();
    let picked_a = started(1, &a, Some(ListenStart::UserPick));
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("OFF"), 1_000).start(&picked_a));
    tracker.on_snapshot(&snap(Some(&a), 60_000, 200_000, Some("OFF"), 61_000).start(&picked_a));
    // B is already current while the signal still describes A's start.
    let finished_a = tracker
        .on_snapshot(&snap(Some(&b), 0, 100_000, Some("OFF"), 62_000).start(&picked_a))
        .expect("finished a");
    let skip_b = started(2, &b, Some(ListenStart::SkipNext));
    tracker.on_snapshot(&snap(Some(&b), 500, 100_000, Some("OFF"), 62_500).start(&skip_b));

    assert_eq!(
        Some(ListenStart::UserPick),
        finished_a.origin.and_then(|o| o.start)
    );
    assert_eq!(
        Some(ListenStart::SkipNext),
        tracker
            .flush(None)
            .and_then(|e| e.origin)
            .and_then(|o| o.start)
    );
}

#[test]
fn a_repeat_does_not_inherit_the_start_of_the_play_before_it() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    let picked_a = started(1, &a, Some(ListenStart::UserPick));
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("OFF"), 1_000).start(&picked_a));
    tracker.on_snapshot(&snap(Some(&a), 190_000, 200_000, Some("OFF"), 191_000).start(&picked_a));
    // Same track, back at zero: a new listen, still showing the old signal for a moment.
    let first = tracker
        .on_snapshot(&snap(Some(&a), 0, 200_000, Some("OFF"), 201_000).start(&picked_a))
        .expect("first");
    let repeat = started(2, &a, Some(ListenStart::Repeat));
    tracker.on_snapshot(&snap(Some(&a), 1_000, 200_000, Some("OFF"), 202_000).start(&repeat));

    assert_eq!(
        Some(ListenStart::UserPick),
        first.origin.and_then(|o| o.start)
    );
    assert_eq!(
        Some(ListenStart::Repeat),
        tracker
            .flush(None)
            .and_then(|e| e.origin)
            .and_then(|o| o.start)
    );
}

#[test]
fn a_session_keeps_the_first_start_it_bound_to() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    let first = started(1, &a, Some(ListenStart::UserPick));
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("SMART"), 1_000).start(&first));
    // The player re-installed the same row mid-listen (a mode switch); nothing restarted.
    let reinstalled = started(2, &a, None);
    tracker.on_snapshot(&snap(Some(&a), 30_000, 200_000, Some("OFF"), 31_000).start(&reinstalled));

    assert_eq!(
        Some(ListenStart::UserPick),
        tracker
            .flush(None)
            .and_then(|e| e.origin)
            .and_then(|o| o.start)
    );
}

#[test]
fn selecting_the_playing_track_again_starts_a_new_listen_before_the_completion_threshold() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    let auto = started(1, &a, Some(ListenStart::AutoAdvance));
    tracker.on_snapshot(
        &snap(Some(&a), 0, 240_000, Some("SMART"), 1_000)
            .start(&auto)
            .plan(3)
            .parent("playlist:old"),
    );
    tracker.on_snapshot(&snap(Some(&a), 40_000, 240_000, Some("SMART"), 41_000).start(&auto));

    let pick = started(2, &a, Some(ListenStart::UserPick));
    let first = tracker
        .on_snapshot(
            &snap(Some(&a), 0, 240_000, Some("OFF"), 42_000)
                .start(&pick)
                .parent("album:new"),
        )
        .expect("first");
    assert_eq!(
        Some(origin(
            Some(ListenStart::AutoAdvance),
            Some(3),
            Some("playlist:old")
        )),
        first.origin
    );
    assert_eq!(40_000, first.played_ms);
    tracker.on_snapshot(&snap(Some(&a), 60_000, 240_000, Some("OFF"), 102_000).start(&pick));
    let replay = tracker.flush(None).expect("replay");
    assert_eq!(
        Some(origin(Some(ListenStart::UserPick), None, Some("album:new"))),
        replay.origin
    );
    assert_eq!(Some("OFF"), replay.shuffle_mode.as_deref());
    assert_eq!(42_000, replay.started_at_ms);
    assert_eq!(Some(60_000), replay.listened_ms);
}

#[test]
fn a_replay_signal_can_arrive_after_the_playhead_reset() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    let auto = started(1, &a, Some(ListenStart::AutoAdvance));
    tracker.on_snapshot(&snap(Some(&a), 0, 240_000, Some("SMART"), 1_000).start(&auto));
    tracker.on_snapshot(&snap(Some(&a), 40_000, 240_000, Some("SMART"), 41_000).start(&auto));
    assert!(tracker
        .on_snapshot(&snap(Some(&a), 0, 240_000, Some("OFF"), 42_000).start(&auto))
        .is_none());
    let pick = started(2, &a, Some(ListenStart::UserPick));
    assert!(tracker
        .on_snapshot(
            &snap(Some(&a), 500, 240_000, Some("OFF"), 42_500)
                .start(&pick)
                .parent("album:new")
        )
        .is_some());
    assert!(tracker
        .on_snapshot(&snap(Some(&a), 1_000, 240_000, Some("OFF"), 43_000).start(&pick))
        .is_none());
    assert_eq!(
        Some(origin(Some(ListenStart::UserPick), None, Some("album:new"))),
        tracker.flush(None).and_then(|e| e.origin)
    );
}

#[test]
fn a_repeat_signal_ahead_of_the_playhead_does_not_record_two_restarts() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    let pick = started(1, &a, Some(ListenStart::UserPick));
    tracker.on_snapshot(&snap(Some(&a), 0, 240_000, Some("OFF"), 1_000).start(&pick));
    tracker.on_snapshot(&snap(Some(&a), 239_000, 240_000, Some("OFF"), 240_000).start(&pick));
    let repeat = started(2, &a, Some(ListenStart::Repeat));
    assert!(tracker
        .on_snapshot(&snap(Some(&a), 239_000, 240_000, Some("OFF"), 240_001).start(&repeat))
        .is_none());
    assert!(tracker
        .on_snapshot(&snap(Some(&a), 0, 240_000, Some("OFF"), 241_000).start(&repeat))
        .is_some());
    assert!(tracker
        .on_snapshot(&snap(Some(&a), 1_000, 240_000, Some("OFF"), 242_000).start(&repeat))
        .is_none());
    let replay = tracker.flush(None).expect("replay");
    assert_eq!(
        Some(ListenStart::Repeat),
        replay.origin.as_ref().and_then(|o| o.start)
    );
    assert_eq!(1_000, replay.played_ms);
    assert!(!replay.completed);
}

#[test]
fn a_replay_signal_during_the_opening_seconds_does_not_count_the_same_interval_twice() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    let first_start = started(1, &a, Some(ListenStart::UserPick));
    tracker.on_snapshot(&snap(Some(&a), 0, 240_000, Some("OFF"), 0).start(&first_start));
    tracker.on_snapshot(&snap(Some(&a), 1_000, 240_000, Some("OFF"), 1_000).start(&first_start));
    // The service has announced the restart, but the controller still shows its old position.
    let replay = started(2, &a, Some(ListenStart::UserPick));
    let first = tracker
        .on_snapshot(&snap(Some(&a), 2_000, 240_000, Some("OFF"), 2_000).start(&replay))
        .expect("first");

    assert_eq!(Some(2_000), first.listened_ms);
}

#[test]
fn an_explicit_replay_with_unknown_duration_starts_a_new_listen() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    let pick = started(1, &a, Some(ListenStart::UserPick));
    tracker.on_snapshot(&snap(Some(&a), 0, 0, Some("OFF"), 1_000).start(&pick));
    tracker.on_snapshot(&snap(Some(&a), 2_000, 0, Some("OFF"), 3_000).start(&pick));
    let replay = started(2, &a, Some(ListenStart::UserPick));
    assert!(tracker
        .on_snapshot(&snap(Some(&a), 0, 0, Some("OFF"), 4_000).start(&replay))
        .is_some());
    assert_eq!(Some(4_000), tracker.flush(None).map(|e| e.started_at_ms));
}

#[test]
fn an_ordinary_seek_to_zero_keeps_its_listening_session_and_origin() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    let pick = started(1, &a, Some(ListenStart::UserPick));
    tracker.on_snapshot(&snap(Some(&a), 0, 240_000, Some("OFF"), 1_000).start(&pick));
    tracker.on_snapshot(&snap(Some(&a), 40_000, 240_000, Some("OFF"), 41_000).start(&pick));
    assert!(tracker
        .on_snapshot(&snap(Some(&a), 0, 240_000, Some("OFF"), 42_000).start(&pick))
        .is_none());
    assert_eq!(Some(1_000), tracker.flush(None).map(|e| e.started_at_ms));
}

#[test]
fn a_listen_resumed_after_a_flush_still_splits_on_the_next_selection_of_the_playing_track() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    let pick = started(1, &a, Some(ListenStart::UserPick));
    tracker.on_snapshot(
        &snap(Some(&a), 0, 240_000, Some("SMART"), 1_000)
            .start(&pick)
            .plan(3),
    );
    tracker.on_snapshot(
        &snap(Some(&a), 4_000, 240_000, Some("SMART"), 5_000)
            .playing(false)
            .start(&pick)
            .plan(3),
    );
    // The app was left while paused.
    let first_half = tracker.flush(Some(6_000)).expect("first half");
    assert_eq!(
        Some(ListenOrigin::of_start(ListenStart::UserPick)),
        first_half.origin
    );

    // Back in the app, the same playback resumes where it stopped: no new start is reported.
    assert!(tracker
        .on_snapshot(
            &snap(Some(&a), 4_000, 240_000, Some("SMART"), 60_000)
                .start(&pick)
                .plan(3)
        )
        .is_none());
    tracker.on_snapshot(
        &snap(Some(&a), 10_000, 240_000, Some("SMART"), 66_000)
            .start(&pick)
            .plan(3),
    );
    // Then the listener taps the playing row.
    let tap = started(2, &a, Some(ListenStart::UserPick));
    let resumed = tracker
        .on_snapshot(
            &snap(Some(&a), 0, 240_000, Some("SMART"), 67_000)
                .start(&tap)
                .plan(3),
        )
        .expect("selecting the playing track starts a new listen after a resume too");
    assert_eq!(60_000, resumed.started_at_ms);
    // The resumed half began nobody knows how, and SMART still did not pick it.
    assert_eq!(Some(ListenOrigin::default()), resumed.origin);

    tracker.on_snapshot(
        &snap(Some(&a), 5_000, 240_000, Some("SMART"), 72_000)
            .start(&tap)
            .plan(3),
    );
    let replay = tracker.flush(None).expect("replay");
    assert_eq!(67_000, replay.started_at_ms);
    assert_eq!(
        Some(ListenOrigin::of_start(ListenStart::UserPick)),
        replay.origin
    );
}

#[test]
fn the_same_track_picked_again_after_a_flush_is_one_listen_even_before_its_start_is_reported() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    let pick = started(1, &a, Some(ListenStart::UserPick));
    tracker.on_snapshot(&snap(Some(&a), 0, 240_000, Some("OFF"), 1_000).start(&pick));
    tracker.on_snapshot(
        &snap(Some(&a), 30_000, 240_000, Some("OFF"), 31_000)
            .playing(false)
            .start(&pick),
    );
    assert!(tracker.flush(Some(32_000)).is_some());

    // Picked again later: the player shows it from zero a moment before it reports the new start.
    assert!(tracker
        .on_snapshot(&snap(Some(&a), 0, 240_000, Some("OFF"), 90_000).start(&pick))
        .is_none());
    let again = started(2, &a, Some(ListenStart::UserPick));
    assert!(tracker
        .on_snapshot(&snap(Some(&a), 500, 240_000, Some("OFF"), 90_500).start(&again))
        .is_none());
    tracker.on_snapshot(&snap(Some(&a), 20_000, 240_000, Some("OFF"), 110_000).start(&again));

    let listen = tracker.flush(None).expect("listen");
    assert_eq!(90_000, listen.started_at_ms);
    assert_eq!(
        Some(ListenStart::UserPick),
        listen.origin.and_then(|o| o.start)
    );
}

#[test]
fn restarting_an_early_flushed_listen_does_not_invent_an_extra_listen() {
    for paused_at in [0i64, 500, 1_000] {
        let a = a();
        let mut tracker = HistorySessionTracker::default();
        let pick = started(1, &a, Some(ListenStart::UserPick));
        tracker.on_snapshot(&snap(Some(&a), 0, 240_000, Some("OFF"), 1_000).start(&pick));
        tracker.on_snapshot(
            &snap(Some(&a), paused_at, 240_000, Some("OFF"), 1_000 + paused_at)
                .playing(false)
                .start(&pick),
        );
        assert!(tracker.flush(Some(3_000)).is_some());

        // A new selection starts at zero before its new start signal reaches the controller.
        assert!(tracker
            .on_snapshot(&snap(Some(&a), 0, 240_000, Some("OFF"), 60_000).start(&pick))
            .is_none());
        let again = started(2, &a, Some(ListenStart::UserPick));
        assert!(
            tracker
                .on_snapshot(&snap(Some(&a), 500, 240_000, Some("OFF"), 60_500).start(&again))
                .is_none(),
            "a delayed start after pausing at {paused_at} must bind the already-open listen"
        );
        tracker.on_snapshot(&snap(Some(&a), 20_000, 240_000, Some("OFF"), 80_000).start(&again));

        let replay = tracker.flush(None).expect("replay");
        assert_eq!(60_000, replay.started_at_ms);
        assert_eq!(Some(20_000), replay.listened_ms);
        assert_eq!(
            Some(ListenStart::UserPick),
            replay.origin.and_then(|o| o.start)
        );
    }
}

#[test]
fn a_genuine_early_resume_still_recognizes_the_next_explicit_replay() {
    for paused_at in [0i64, 500, 1_000] {
        let a = a();
        let mut tracker = HistorySessionTracker::default();
        let pick = started(1, &a, Some(ListenStart::UserPick));
        tracker.on_snapshot(
            &snap(Some(&a), 0, 240_000, Some("SMART"), 1_000)
                .start(&pick)
                .plan(3),
        );
        tracker.on_snapshot(
            &snap(
                Some(&a),
                paused_at,
                240_000,
                Some("SMART"),
                1_000 + paused_at,
            )
            .playing(false)
            .start(&pick)
            .plan(3),
        );
        assert!(tracker.flush(Some(3_000)).is_some());

        assert!(tracker
            .on_snapshot(
                &snap(Some(&a), paused_at, 240_000, Some("SMART"), 60_000)
                    .start(&pick)
                    .plan(3)
            )
            .is_none());
        assert!(tracker
            .on_snapshot(
                &snap(Some(&a), paused_at + 2_000, 240_000, Some("SMART"), 62_000)
                    .start(&pick)
                    .plan(3)
            )
            .is_none());
        let again = started(2, &a, Some(ListenStart::UserPick));
        let resumed = tracker
            .on_snapshot(
                &snap(Some(&a), 0, 240_000, Some("SMART"), 63_000)
                    .start(&again)
                    .plan(3),
            )
            .expect("resumed");
        assert_eq!(60_000, resumed.started_at_ms);
        assert_eq!(Some(ListenOrigin::default()), resumed.origin);
        assert_eq!(
            Some(ListenOrigin::of_start(ListenStart::UserPick)),
            tracker.flush(None).and_then(|e| e.origin)
        );
    }
}

#[test]
fn leaving_twice_while_paused_preserves_the_flushed_playback_identity() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    let pick = started(1, &a, Some(ListenStart::UserPick));
    tracker.on_snapshot(
        &snap(Some(&a), 0, 240_000, Some("SMART"), 1_000)
            .start(&pick)
            .plan(3),
    );
    tracker.on_snapshot(
        &snap(Some(&a), 4_000, 240_000, Some("SMART"), 5_000)
            .playing(false)
            .start(&pick)
            .plan(3),
    );
    assert!(tracker.flush(Some(6_000)).is_some());

    // Reopen without playing, then leave again. There is no new listen to flush.
    assert!(tracker
        .on_snapshot(
            &snap(Some(&a), 4_000, 240_000, Some("SMART"), 10_000)
                .playing(false)
                .start(&pick)
                .plan(3)
        )
        .is_none());
    assert!(tracker.flush(Some(11_000)).is_none());
    assert!(tracker.flush(Some(12_000)).is_none());
    tracker.on_snapshot(
        &snap(Some(&a), 4_000, 240_000, Some("SMART"), 60_000)
            .start(&pick)
            .plan(3),
    );
    tracker.on_snapshot(
        &snap(Some(&a), 10_000, 240_000, Some("SMART"), 66_000)
            .start(&pick)
            .plan(3),
    );

    let again = started(2, &a, Some(ListenStart::UserPick));
    let resumed = tracker
        .on_snapshot(
            &snap(Some(&a), 0, 240_000, Some("SMART"), 67_000)
                .start(&again)
                .plan(3),
        )
        .expect("resumed");
    assert_eq!(60_000, resumed.started_at_ms);
    assert_eq!(Some(ListenOrigin::default()), resumed.origin);
    let replay = tracker.flush(None).expect("replay");
    assert_eq!(67_000, replay.started_at_ms);
    assert_eq!(
        Some(ListenOrigin::of_start(ListenStart::UserPick)),
        replay.origin
    );
}

#[test]
fn selecting_a_planned_queue_row_makes_the_listen_the_users_pick() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(
        &snap(Some(&a), 0, 240_000, Some("SMART"), 1_000)
            .plan(3)
            .parent("playlist:p"),
    );
    let pick = started(1, &a, Some(ListenStart::UserPick));
    tracker.on_snapshot(
        &snap(Some(&a), 500, 240_000, Some("SMART"), 1_500)
            .start(&pick)
            .plan(3),
    );
    assert_eq!(
        Some(origin(
            Some(ListenStart::UserPick),
            None,
            Some("playlist:p")
        )),
        tracker.flush(None).and_then(|e| e.origin)
    );
}

#[test]
fn an_unreported_start_is_unknown_but_the_rest_of_the_origin_is_kept() {
    let (a, b) = (a(), b());
    let mut tracker = HistorySessionTracker::default();
    let stale = started(7, &b, Some(ListenStart::UserPick));
    for (position, now) in [(0i64, 1_000i64), (50_000, 51_000)] {
        tracker.on_snapshot(
            &snap(Some(&a), position, 200_000, Some("SMART"), now)
                .start(&stale)
                .plan(2)
                .parent("album:k"),
        );
    }

    assert_eq!(
        Some(origin(None, Some(2), Some("album:k"))),
        tracker.flush(None).and_then(|e| e.origin),
    );
}

#[test]
fn the_parent_and_plan_position_are_those_of_the_moment_the_track_started() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(
        &snap(Some(&a), 0, 200_000, Some("SMART"), 1_000)
            .plan(2)
            .parent("playlist:p"),
    );
    // smartPlanPosition = null is the Snapshot default.
    tracker.on_snapshot(&snap(Some(&a), 50_000, 200_000, Some("SMART"), 51_000).parent("album:q"));

    assert_eq!(
        Some(origin(None, Some(2), Some("playlist:p"))),
        tracker.flush(None).and_then(|e| e.origin)
    );
}

#[test]
fn an_origin_the_log_could_not_reload_is_never_recorded() {
    let a = a();
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(
        &snap(Some(&a), 0, 200_000, Some("SMART"), 1_000)
            .plan(0)
            .parent(""),
    );
    tracker.on_snapshot(
        &snap(Some(&a), 50_000, 200_000, Some("SMART"), 51_000)
            .plan(0)
            .parent(""),
    );

    let event = tracker.flush(None).expect("event");
    assert_eq!(Some(ListenOrigin::default()), event.origin);
    assert_eq!(
        Some(event.clone()),
        ListenEvent::parse(&event.serialize()),
        "the recorded line must reload"
    );
}

#[test]
fn a_play_that_only_leaves_a_track_already_at_its_end_is_no_listen() {
    let (a, b) = (a(), b());
    let mut tracker = HistorySessionTracker::default();
    // The sleep timer's "end of track": the player stops by itself on the finished track and stays on it.
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("OFF"), 1_000));
    tracker.on_snapshot(&snap(Some(&a), 200_000, 200_000, Some("OFF"), 201_000));
    tracker.on_snapshot(&snap(Some(&a), 200_000, 200_000, Some("OFF"), 201_500).playing(false));
    let heard = tracker.flush(Some(202_500)).expect("heard");
    assert!(heard.completed);

    // Play, hours later: for a moment the player still shows the finished track as playing, then moves on.
    let later: i64 = 201_500 + 8 * 60 * 60 * 1000;
    assert!(tracker
        .on_snapshot(&snap(Some(&a), 200_000, 200_000, Some("OFF"), later))
        .is_none());
    assert!(
        tracker
            .on_snapshot(&snap(Some(&b), 0, 100_000, Some("OFF"), later + 300))
            .is_none(),
        "nothing of a was heard again"
    );
    // b is a listen of its own.
    tracker.on_snapshot(&snap(
        Some(&b),
        40_000,
        100_000,
        Some("OFF"),
        later + 40_300,
    ));
    assert_eq!(
        Some(b),
        tracker.flush(Some(later + 40_300)).map(|e| e.track_id)
    );
}

#[test]
fn a_track_resumed_near_its_end_and_heard_out_is_still_a_listen() {
    let (a, b) = (a(), b());
    let mut tracker = HistorySessionTracker::default();
    tracker.on_snapshot(&snap(Some(&a), 0, 200_000, Some("OFF"), 1_000));
    tracker.on_snapshot(&snap(Some(&a), 180_000, 200_000, Some("OFF"), 181_000));
    tracker.on_snapshot(&snap(Some(&a), 180_000, 200_000, Some("OFF"), 181_500).playing(false));
    assert!(tracker.flush(Some(182_500)).is_some());
    // Resumed ten seconds before the end and heard to the end: the second half is recorded (and joined by readers).
    tracker.on_snapshot(&snap(Some(&a), 190_000, 200_000, Some("OFF"), 500_000));
    tracker.on_snapshot(&snap(Some(&a), 199_000, 200_000, Some("OFF"), 509_000));
    let rest = tracker
        .on_snapshot(&snap(Some(&b), 0, 100_000, Some("OFF"), 510_000))
        .expect("rest");
    assert_eq!(a, rest.track_id);
    assert!(rest.listened_ms.unwrap_or(0) >= 9_000);
}
