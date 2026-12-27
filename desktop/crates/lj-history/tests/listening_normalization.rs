// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `ListeningNormalizationTest.kt`.

use std::collections::HashMap;
use std::sync::Arc;

use lj_history::insights::{self, ActivityScale, InsightsOptions};
use lj_history::normalization::{join_resumed, normalize, PLAUSIBLE_START_MS};
use lj_history::overview::{self, OverviewOptions};
use lj_history::{
    ListenEvent, ListenOrigin, ListenStart, LocalTimePoint, TrackDescriptor, TrackId,
};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const NOW: i64 = 100 * DAY;

/// The Kotlin test's `event(...)` with its defaults: three heard minutes, played as far as heard,
/// completed, not skipped, auto-advanced, not legacy.
struct Event {
    track: String,
    started_at_ms: i64,
    listened_ms: Option<i64>,
    played_ms: Option<i64>,
    completed: bool,
    skipped: bool,
    start: Option<ListenStart>,
    legacy: bool,
}

fn event(track: &str, started_at_ms: i64) -> Event {
    Event {
        track: track.to_owned(),
        started_at_ms,
        listened_ms: Some(3 * MINUTE),
        played_ms: None,
        completed: true,
        skipped: false,
        start: Some(ListenStart::AutoAdvance),
        legacy: false,
    }
}

impl Event {
    fn listened(mut self, listened_ms: Option<i64>) -> Self {
        self.listened_ms = listened_ms;
        self
    }

    fn played(mut self, played_ms: i64) -> Self {
        self.played_ms = Some(played_ms);
        self
    }

    fn completed(mut self, completed: bool) -> Self {
        self.completed = completed;
        self
    }

    fn skipped(mut self, skipped: bool) -> Self {
        self.skipped = skipped;
        self
    }

    fn start(mut self, start: Option<ListenStart>) -> Self {
        self.start = start;
        self
    }

    fn legacy(mut self) -> Self {
        self.legacy = true;
        self
    }

    fn build(self) -> Arc<ListenEvent> {
        Arc::new(ListenEvent {
            track_id: TrackId::new(&self.track),
            started_at_ms: self.started_at_ms,
            played_ms: self
                .played_ms
                .unwrap_or(self.listened_ms.unwrap_or(3 * MINUTE)),
            track_duration_ms: Some(200_000),
            completed: self.completed,
            skipped: self.skipped,
            shuffle_mode: None,
            listened_ms: self.listened_ms,
            origin: if self.legacy {
                None
            } else {
                Some(ListenOrigin::new(self.start, None, None))
            },
            left_at_ms: None,
        })
    }
}

fn ids(events: &[Arc<ListenEvent>]) -> Vec<String> {
    events
        .iter()
        .map(|e| e.track_id.as_str().to_owned())
        .collect()
}

/// A listen as the ListenBrainz and Last.fm import writes it: no origin, no listen time, a whole
/// second.
fn imported(track: &str, started_at_ms: i64) -> Arc<ListenEvent> {
    Arc::new(ListenEvent::new(
        track,
        started_at_ms,
        200_000,
        Some(200_000),
        true,
        false,
    ))
}

/// The Kotlin test's `utc` lambda.
fn utc(ms: i64) -> LocalTimePoint {
    LocalTimePoint {
        epoch_day: ms.div_euclid(DAY),
        hour_of_day: (ms.rem_euclid(DAY) / HOUR) as i32,
    }
}

#[test]
fn empty_and_out_of_range_logs_normalize_to_empty() {
    assert_eq!(0, normalize(&[], NOW).len());
    let result = normalize(&[event("a", -5).build(), event("b", NOW + 1).build()], NOW);
    assert_eq!(0, result.len());
    assert_eq!(None, result.log_start_ms);
}

#[test]
fn unmerged_events_are_the_stores_own_objects_in_start_order() {
    let first = event("a", 10 * DAY).build();
    let second = event("b", 5 * DAY).build();
    let result = normalize(&[Arc::clone(&first), Arc::clone(&second)], NOW);
    assert!(Arc::ptr_eq(&second, &result.events[0]));
    assert!(Arc::ptr_eq(&first, &result.events[1]));
    assert_eq!(Some(5 * DAY), result.log_start_ms);
}

#[test]
fn a_listen_from_an_unset_clock_does_not_mark_the_log_start() {
    let floor = PLAUSIBLE_START_MS;
    let unset = event("a", 3 * DAY).build();
    let first = event("b", floor + 10 * DAY).build();
    let second = event("c", floor + 11 * DAY).build();
    let result = normalize(&[first, unset, second], floor + 20 * DAY);
    // Still a listen, in start order; only the log's start ignores it.
    assert_eq!(vec!["a", "b", "c"], ids(&result.events));
    assert_eq!(Some(floor + 10 * DAY), result.log_start_ms);
}

#[test]
fn an_imported_listen_from_before2020_marks_the_log_start() {
    let floor = PLAUSIBLE_START_MS;
    // 2016-01-01: scrobbled then, imported now.
    let scrobbled = imported("a", 1_451_606_400_000);
    let unset = event("b", 3 * DAY).build();
    let here = event("c", floor + 2_000 * DAY).build();
    let result = normalize(
        &[Arc::clone(&unset), scrobbled, Arc::clone(&here)],
        floor + 2_001 * DAY,
    );
    assert_eq!(Some(1_451_606_400_000), result.log_start_ms);
    // The unset clock still marks nothing, imported or not: nothing could be scrobbled in 1970.
    let early = normalize(&[imported("d", 5 * DAY), unset, here], floor + 2_001 * DAY);
    assert_eq!(Some(floor + 2_000 * DAY), early.log_start_ms);
}

#[test]
fn the_yearly_chart_starts_with_the_imported_years() {
    let floor = PLAUSIBLE_START_MS;
    let now_ms = floor + 2_001 * DAY;
    let history = normalize(
        &[
            imported("a", 1_451_606_400_000),
            event("c", floor + 2_000 * DAY).build(),
        ],
        now_ms,
    );
    let catalog: HashMap<TrackId, TrackDescriptor> = HashMap::new();
    let period = insights::period(
        &history,
        &catalog,
        None,
        now_ms,
        &InsightsOptions::new(&utc),
    );
    assert_eq!(ActivityScale::Year, period.activity_scale);
    assert_eq!(2016, period.activity.first().unwrap().key);
    assert_eq!(1, period.activity.first().unwrap().plays);
}

#[test]
fn a_log_entirely_from_an_unset_clock_still_has_a_start() {
    let result = normalize(
        &[event("a", 7 * DAY).build(), event("b", 9 * DAY).build()],
        NOW,
    );
    assert_eq!(Some(7 * DAY), result.log_start_ms);
}

#[test]
fn exact_duplicates_keep_the_copy_that_knows_its_origin() {
    let legacy = event("a", 10 * DAY).legacy().build();
    let known = event("a", 10 * DAY)
        .start(Some(ListenStart::UserPick))
        .build();
    let other = event("b", 10 * DAY).build();
    let result = normalize(&[legacy, Arc::clone(&known), other], NOW);
    assert_eq!(vec!["a", "b"], ids(&result.events));
    assert!(Arc::ptr_eq(&known, &result.events[0]));
}

#[test]
fn a_resumed_half_joins_its_listen() {
    // Paused at 1:30 with the app in the background, resumed 20 minutes later from 1:30.
    let first = event("a", 10 * DAY)
        .listened(Some(90_000))
        .played(90_000)
        .completed(false)
        .start(Some(ListenStart::UserPick))
        .build();
    let resumed = event("a", 10 * DAY + 22 * MINUTE)
        .listened(Some(110_000))
        .played(200_000)
        .start(None)
        .build();
    let result = normalize(&[first, resumed], NOW);
    assert_eq!(1, result.len());
    let joined = &result.events[0];
    assert_eq!(Some(200_000), joined.listened_ms);
    assert_eq!(200_000, joined.played_ms);
    assert!(joined.completed);
    assert!(!joined.skipped);
    assert_eq!(
        Some(ListenStart::UserPick),
        joined.origin.as_ref().and_then(|o| o.start)
    );
}

#[test]
fn a_joined_listen_was_left_where_its_resumed_half_was() {
    let left = |event: &Arc<ListenEvent>, at: Option<i64>| {
        Arc::new(ListenEvent {
            left_at_ms: at,
            ..(**event).clone()
        })
    };
    let joined = |first: Arc<ListenEvent>, resumed: Arc<ListenEvent>| {
        let events = join_resumed(&[first, resumed]);
        assert_eq!(1, events.len());
        Arc::clone(&events[0])
    };
    let first = event("a", 10 * DAY)
        .listened(Some(90_000))
        .played(90_000)
        .completed(false)
        .build();
    // On from 1:30 to 2:00, then back to 1:00 and off.
    let resumed = event("a", 10 * DAY + 22 * MINUTE)
        .listened(Some(30_000))
        .played(120_000)
        .completed(false)
        .start(None)
        .build();
    let back = joined(Arc::clone(&first), left(&resumed, Some(60_000)));
    assert_eq!(120_000, back.played_ms);
    assert_eq!(Some(60_000), back.left_at_ms);
    // The place changes nothing else of the join.
    let without = joined(Arc::clone(&first), Arc::clone(&resumed));
    assert_eq!(None, without.left_at_ms);
    assert_eq!(without, left(&back, None));
    // Where the first half was left is over once the listener went on.
    let went_on = joined(left(&first, Some(40_000)), resumed);
    assert_eq!(None, went_on.left_at_ms);
}

#[test]
fn a_completed_listen_resumed_near_its_end_is_not_a_second_play() {
    let first = event("a", 10 * DAY)
        .listened(Some(175_000))
        .played(175_000)
        .completed(true)
        .build();
    let resumed = event("a", 10 * DAY + HOUR)
        .listened(Some(20_000))
        .played(195_000)
        .completed(true)
        .start(None)
        .build();
    let result = normalize(&[first, resumed], NOW);
    assert_eq!(1, result.len());
    assert_eq!(Some(195_000), result.events[0].listened_ms);
}

#[test]
fn a_pause_of_hours_inside_a_song_parts_the_sessions_around_it() {
    let start = 10 * DAY;
    let sessions = |pause: i64| {
        let resumed_at = start + 4 * MINUTE + pause;
        let events = [
            event("a", start).build(),
            event("b", start + 3 * MINUTE)
                .listened(Some(MINUTE))
                .played(MINUTE)
                .completed(false)
                .build(),
            event("b", resumed_at)
                .listened(Some(2 * MINUTE))
                .played(3 * MINUTE)
                .start(None)
                .build(),
            event("c", resumed_at + 2 * MINUTE).build(),
            event("d", resumed_at + 5 * MINUTE).build(),
        ];
        normalize(&events, NOW).session_ids
    };
    assert_eq!(vec![0, 0, 1, 1], sessions(3 * HOUR));
    assert_eq!(vec![0, 0, 0, 0], sessions(10 * MINUTE));
}

#[test]
fn a_restart_from_the_top_is_not_joined() {
    let first = event("a", 10 * DAY)
        .listened(Some(190_000))
        .played(190_000)
        .build();
    let restart = event("a", 10 * DAY + 10 * MINUTE)
        .listened(Some(190_000))
        .played(190_000)
        .start(None)
        .build();
    assert_eq!(2, normalize(&[first, restart], NOW).len());
}

#[test]
fn a_repeat_or_a_legacy_line_is_never_joined() {
    let first = event("a", 10 * DAY)
        .listened(Some(60_000))
        .played(60_000)
        .completed(false)
        .build();
    let repeat = event("a", 10 * DAY + 2 * MINUTE)
        .listened(Some(60_000))
        .played(120_000)
        .start(Some(ListenStart::Repeat))
        .build();
    assert_eq!(2, normalize(&[Arc::clone(&first), repeat], NOW).len());
    let legacy = event("a", 10 * DAY + 2 * MINUTE)
        .listened(Some(60_000))
        .played(120_000)
        .legacy()
        .build();
    assert_eq!(2, normalize(&[first, legacy], NOW).len());
}

#[test]
fn a_resume_after_more_than_six_hours_is_not_joined() {
    let first = event("a", 10 * DAY)
        .listened(Some(60_000))
        .played(60_000)
        .completed(false)
        .build();
    let late = event("a", 10 * DAY + 7 * HOUR)
        .listened(Some(60_000))
        .played(120_000)
        .start(None)
        .build();
    assert_eq!(2, normalize(&[first, late], NOW).len());
}

#[test]
fn chains_join_and_measure_the_gap_from_the_joined_end() {
    // Two four-hour pauses: each gap is measured from where the previous half ended.
    let first = event("a", 10 * DAY)
        .listened(Some(30_000))
        .played(30_000)
        .completed(false)
        .build();
    let second = event("a", 10 * DAY + 4 * HOUR)
        .listened(Some(30_000))
        .played(60_000)
        .completed(false)
        .start(None)
        .build();
    let third = event("a", 10 * DAY + 8 * HOUR + MINUTE)
        .listened(Some(30_000))
        .played(90_000)
        .completed(false)
        .start(None)
        .build();
    let result = normalize(&[first, second, third], NOW);
    assert_eq!(1, result.len());
    let joined = &result.events[0];
    assert_eq!(Some(90_000), joined.listened_ms);
    assert!(!joined.skipped);
}

#[test]
fn two_short_halves_are_not_a_skip_once_joined() {
    let first = event("a", 10 * DAY)
        .listened(Some(20_000))
        .played(20_000)
        .completed(false)
        .skipped(true)
        .build();
    let resumed = event("a", 10 * DAY + MINUTE)
        .listened(Some(20_000))
        .played(40_000)
        .completed(false)
        .skipped(true)
        .start(None)
        .build();
    let result = normalize(&[first, resumed], NOW);
    assert_eq!(1, result.len());
    assert!(!result.events[0].skipped);
}

#[test]
fn a_backward_seek_inside_the_resumed_half_blocks_the_join() {
    // Documented limit: replaying part of the track adds heard time without moving the furthest
    // playhead, so the resumed half no longer looks like it began where the first stopped.
    let first = event("a", 10 * DAY)
        .listened(Some(90_000))
        .played(90_000)
        .completed(false)
        .build();
    let resumed = event("a", 10 * DAY + 5 * MINUTE)
        .listened(Some(150_000))
        .played(200_000)
        .start(None)
        .build();
    assert_eq!(2, normalize(&[first, resumed], NOW).len());
}

#[test]
fn sessions_split_after_half_an_hour_measured_from_the_end() {
    let events = [
        event("a", 10 * DAY).listened(Some(3 * MINUTE)).build(),
        // 29 min after a ended
        event("b", 10 * DAY + 32 * MINUTE)
            .listened(Some(3 * MINUTE))
            .build(),
        // 35 min after b ended
        event("c", 10 * DAY + 70 * MINUTE)
            .listened(Some(3 * MINUTE))
            .build(),
    ];
    let result = normalize(&events, NOW);
    assert_eq!(vec![0, 0, 1], result.session_ids);
}

#[test]
fn an_overlap_breaks_the_session_and_is_never_joined() {
    // Two devices' logs merged: b starts a minute into a's three heard minutes.
    let a = event("a", 10 * DAY).listened(Some(3 * MINUTE)).build();
    let b = event("b", 10 * DAY + MINUTE)
        .listened(Some(3 * MINUTE))
        .build();
    let result = normalize(&[Arc::clone(&a), b], NOW);
    assert_eq!(vec![false, true], result.breaks_before);
    assert_eq!(vec![0, 1], result.session_ids);

    let again = event("a", 10 * DAY + MINUTE)
        .listened(Some(3 * MINUTE))
        .played(4 * MINUTE)
        .start(None)
        .build();
    assert_eq!(2, normalize(&[a, again], NOW).len());
}

#[test]
fn legacy_playhead_overshoot_does_not_break_sessions() {
    // Legacy lines carry no heard time; their playhead can exceed the wall time to the next start.
    let a = event("a", 10 * DAY)
        .listened(None)
        .played(10 * MINUTE)
        .legacy()
        .build();
    let b = event("b", 10 * DAY + MINUTE)
        .listened(None)
        .played(3 * MINUTE)
        .legacy()
        .build();
    let result = normalize(&[a, b], NOW);
    assert_eq!(vec![false, false], result.breaks_before);
    assert_eq!(vec![0, 0], result.session_ids);
}

#[test]
fn overview_over_a_normalized_log_without_merges_matches_the_raw_overview() {
    let events: Vec<Arc<ListenEvent>> = (0..40i64)
        .map(|index| {
            event(&format!("t{}", index % 7), 50 * DAY + index * 7 * HOUR)
                .completed(index % 3 != 0)
                .skipped(index % 5 == 0)
                .listened(Some(if index % 5 == 0 { 10_000 } else { 3 * MINUTE }))
                .start(Some(if index % 2 == 0 {
                    ListenStart::UserPick
                } else {
                    ListenStart::AutoAdvance
                }))
                .build()
        })
        .collect();
    let artist_of = |_: &TrackId| Some("x".to_owned());
    let options = OverviewOptions::new(&utc);
    let raw = overview::summarize(&events, &artist_of, Some(55 * DAY), NOW, &options);
    let normalized = overview::summarize(
        &normalize(&events, NOW).events,
        &artist_of,
        Some(55 * DAY),
        NOW,
        &options,
    );
    assert_eq!(raw, normalized);
}
