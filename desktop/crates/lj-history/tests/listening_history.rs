// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `ListeningHistoryTest.kt`.
//!
//! Not ported (coroutine cancellation has no counterpart in the synchronous crate):
//! `aMergeCancelledWhileWritingLeavesOneCoherentLog` and
//! `aClearCancelledWhileTheLogIsDeletedLeavesNoListensInMemory`.

use std::collections::HashSet;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use lj_history::normalization::PLAUSIBLE_START_MS;
use lj_history::{
    Error, HistoryStore, ListenEvent, ListenOrigin, ListenStart, ListeningHistory,
    MemoryHistoryStore, PickSurface, TrackId, TrackStats,
};

fn id(value: &str) -> TrackId {
    TrackId::new(value)
}

fn event_full(
    id: &str,
    started_at: i64,
    played: i64,
    completed: bool,
    skipped: bool,
) -> ListenEvent {
    ListenEvent::new(id, started_at, played, Some(200_000), completed, skipped)
        .with_shuffle_mode("SMART")
}

/// `event(id, startedAt)` with the Kotlin defaults (played 60 s, neither completed nor skipped).
fn event(id: &str, started_at: i64) -> ListenEvent {
    event_full(id, started_at, 60_000, false, false)
}

fn event_completed(id: &str, started_at: i64) -> ListenEvent {
    event_full(id, started_at, 60_000, true, false)
}

fn event_played(id: &str, started_at: i64, played: i64) -> ListenEvent {
    event_full(id, started_at, played, false, false)
}

fn event_skipped(id: &str, started_at: i64, played: i64) -> ListenEvent {
    event_full(id, started_at, played, false, true)
}

/// One half of a playback of a 200-second track: [listened] ms heard, ending with the playhead at
/// [played].
fn half(
    id: &str,
    started_at: i64,
    listened: i64,
    played: i64,
    start: Option<ListenStart>,
    completed: bool,
) -> ListenEvent {
    ListenEvent::new(
        id,
        started_at,
        played,
        Some(200_000),
        completed,
        !completed && listened < 30_000,
    )
    .with_shuffle_mode("OFF")
    .with_listened_ms(listened)
    .with_origin(ListenOrigin::new(start, None, None))
}

fn plain(events: &[Arc<ListenEvent>]) -> Vec<ListenEvent> {
    events.iter().map(|e| (**e).clone()).collect()
}

fn ids(events: &[Arc<ListenEvent>]) -> Vec<String> {
    events
        .iter()
        .map(|e| e.track_id.as_str().to_owned())
        .collect()
}

fn store_of(lines: Vec<String>) -> MemoryHistoryStore {
    MemoryHistoryStore::new(lines)
}

fn stats_of<S: HistoryStore>(history: &ListeningHistory<S>, track: &str) -> TrackStats {
    *history.stats().unwrap().get(&id(track)).unwrap()
}

fn failure(message: &str) -> io::Error {
    io::Error::other(message.to_owned())
}

/// The transformation the app's local backup MERGE uses: union without duplicates, oldest first.
fn merge_chronologically(
    existing: &[Arc<ListenEvent>],
    imported: &[Arc<ListenEvent>],
) -> Option<Vec<Arc<ListenEvent>>> {
    let mut merged: Vec<Arc<ListenEvent>> = Vec::new();
    for event in existing.iter().chain(imported) {
        if !merged.iter().any(|e| **e == **event) {
            merged.push(Arc::clone(event));
        }
    }
    merged.sort_by_key(|e| e.started_at_ms);
    Some(merged)
}

#[test]
fn a_playback_paused_in_the_background_and_resumed_is_one_play_and_no_skip() {
    // Paused after 10 s, the app left; ten minutes later it plays on from 0:10 to the end.
    let first = half(
        "a",
        1_000_000,
        10_000,
        10_000,
        Some(ListenStart::UserPick),
        false,
    );
    let resumed = half("a", 1_600_000, 190_000, 200_000, None, true);
    assert!(first.skipped);
    let store = MemoryHistoryStore::default();
    let history = ListeningHistory::new(store.clone());
    history.record(first.clone()).unwrap();
    assert_eq!(1, stats_of(&history, "a").skips);
    history.record(resumed.clone()).unwrap();

    let expected = TrackStats {
        plays: 1,
        completions: 1,
        skips: 0,
        total_played_ms: 200_000,
        last_played_at_ms: 1_600_000,
        listens: 1,
        last_listened_at_ms: 1_600_000,
    };
    assert_eq!(expected, stats_of(&history, "a"));
    // The log keeps both lines, and a later launch counts them the same way.
    assert_eq!(2, store.snapshot().len());
    assert_eq!(vec![first, resumed], plain(&history.all_events().unwrap()));
    assert_eq!(
        expected,
        stats_of(&ListeningHistory::new(store_of(store.snapshot())), "a")
    );
    // Readers that take a line for a listen get the one listen.
    let listens = history.recent_listens(10).unwrap();
    assert_eq!(1, listens.len());
    let listen = &listens[0];
    assert_eq!(Some(200_000), listen.listened_ms);
    assert!(listen.completed);
    assert!(!listen.skipped);
    assert_eq!(
        Some(ListenStart::UserPick),
        listen.origin.as_ref().and_then(|o| o.start)
    );
    // It ends where the resumed half ended (1,600,000 + 190,000), so the track after it still
    // follows it.
    assert_eq!(1_590_000, listen.started_at_ms);
    assert_eq!(
        1_790_000,
        listen.started_at_ms + listen.listened_ms.unwrap()
    );
}

#[test]
fn a_resumed_playback_abandoned_early_stays_one_skip() {
    let first = half(
        "a",
        1_000_000,
        5_000,
        5_000,
        Some(ListenStart::AutoAdvance),
        false,
    );
    let resumed = half("a", 1_100_000, 5_000, 10_000, None, false);
    let history = ListeningHistory::new(MemoryHistoryStore::default());
    history.record(first).unwrap();
    history.record(resumed).unwrap();
    let stats = stats_of(&history, "a");
    assert_eq!(1, stats.plays);
    assert_eq!(1, stats.skips);
    assert_eq!(0, stats.listens);
    assert_eq!(0, stats.last_listened_at_ms);
    assert_eq!(10_000, stats.total_played_ms);
}

#[test]
fn a_second_play_of_the_same_track_is_still_a_second_play() {
    let history = ListeningHistory::new(MemoryHistoryStore::default());
    // Played from the top again: a start of its own, or a playhead back at the beginning.
    let pick = Some(ListenStart::UserPick);
    history
        .record(half("a", 1_000_000, 60_000, 60_000, pick, false))
        .unwrap();
    history
        .record(half("a", 1_100_000, 60_000, 60_000, pick, false))
        .unwrap();
    history
        .record(half("a", 1_200_000, 60_000, 60_000, None, false))
        .unwrap();
    // Another track between the halves: the line before is not the listen this one would continue.
    history
        .record(half(
            "b",
            1_300_000,
            40_000,
            40_000,
            Some(ListenStart::SkipNext),
            false,
        ))
        .unwrap();
    history
        .record(half("a", 1_400_000, 100_000, 160_000, None, false))
        .unwrap();
    assert_eq!(4, stats_of(&history, "a").plays);
    assert_eq!(5, history.recent_listens(10).unwrap().len());
}

#[test]
fn counters_after_a_restore_and_a_clear_follow_the_same_rule() {
    let first = half(
        "a",
        1_000_000,
        10_000,
        10_000,
        Some(ListenStart::UserPick),
        false,
    );
    let resumed = half("a", 1_600_000, 190_000, 200_000, None, true);
    let history = ListeningHistory::new(MemoryHistoryStore::default());
    history.replace(vec![first, resumed.clone()]).unwrap();
    assert_eq!(1, stats_of(&history, "a").plays);
    history.clear().unwrap();
    // The cleared log has no listen for a resumed line to continue.
    history.record(resumed).unwrap();
    assert_eq!(1, stats_of(&history, "a").plays);
    assert_eq!(1, stats_of(&history, "a").completions);
}

#[test]
fn a_loaded_log_keeps_one_id_per_song_and_every_line_in_order() {
    let lines = [event("a", 1), event("b", 2), event("a", 3)]
        .iter()
        .map(ListenEvent::serialize)
        .collect();
    let history = ListeningHistory::new(store_of(lines));
    let events = history.all_events().unwrap();
    assert_eq!(
        vec![1, 2, 3],
        events.iter().map(|e| e.started_at_ms).collect::<Vec<_>>()
    );
    assert_eq!(vec!["a", "b", "a"], ids(&events));
    assert!(Arc::ptr_eq(&events[0].track_id.0, &events[2].track_id.0));
    assert_eq!(2, stats_of(&history, "a").plays);
}

/// A store whose rewrite always fails (`replaceAll = error("disk full")`).
struct FailingRewriteStore {
    lines: Vec<String>,
}

impl HistoryStore for FailingRewriteStore {
    fn append(&mut self, line: &str) -> io::Result<()> {
        self.lines.push(line.to_owned());
        Ok(())
    }

    fn read_each(&mut self, consume: &mut dyn FnMut(&str)) -> io::Result<()> {
        self.lines.iter().for_each(|line| consume(line));
        Ok(())
    }

    fn replace_all(&mut self, _lines: &mut dyn Iterator<Item = String>) -> io::Result<()> {
        Err(failure("disk full"))
    }

    fn clear(&mut self) -> io::Result<()> {
        self.lines.clear();
        Ok(())
    }
}

#[test]
fn a_failed_rewrite_leaves_the_log_in_memory_as_it_was() {
    let store = FailingRewriteStore {
        lines: vec![event("a", 1).serialize()],
    };
    let history = ListeningHistory::new(store);
    assert!(matches!(
        history.replace(vec![event("b", 2)]),
        Err(Error::Io(_))
    ));
    assert_eq!(vec!["a"], ids(&history.all_events().unwrap()));
    assert_eq!(
        HashSet::from([id("a")]),
        history.stats().unwrap().keys().cloned().collect()
    );
}

#[test]
fn skipped_starts_are_starts_but_not_listens() {
    let history = ListeningHistory::new(MemoryHistoryStore::default());
    history.record(event_skipped("1", 1, 3_000)).unwrap();
    history.record(event_skipped("1", 2, 3_000)).unwrap();
    history.record(event_completed("1", 3)).unwrap();

    let stats = stats_of(&history, "1");
    assert_eq!(3, stats.plays);
    assert_eq!(1, stats.listens);
    assert_eq!(2, stats.skips);
}

#[test]
fn a_skipped_start_does_not_move_the_last_listen() {
    let history = ListeningHistory::new(MemoryHistoryStore::default());
    history.record(event_completed("1", 10)).unwrap();
    history.record(event_skipped("1", 20, 3_000)).unwrap();
    history.record(event_skipped("2", 30, 2_000)).unwrap();

    let stats = history.stats().unwrap();
    assert_eq!(20, stats.get(&id("1")).unwrap().last_played_at_ms);
    assert_eq!(10, stats.get(&id("1")).unwrap().last_listened_at_ms);
    assert_eq!(
        0,
        stats.get(&id("2")).unwrap().last_listened_at_ms,
        "only skipped: never listened"
    );
}

#[test]
fn the_first_listen_is_the_earliest_plausible_start_wherever_it_sits() {
    let floor = PLAUSIBLE_START_MS;
    let history = ListeningHistory::new(MemoryHistoryStore::default());
    assert_eq!(None, history.first_listen_at_ms().unwrap());
    history.record(event_completed("1", 3)).unwrap();
    assert_eq!(
        None,
        history.first_listen_at_ms().unwrap(),
        "a listen from an unset clock is not a start"
    );
    history.record(event_completed("1", floor + 500)).unwrap();
    // Merged from a backup: older, though logged later.
    history.record(event_completed("2", floor + 100)).unwrap();
    assert_eq!(Some(floor + 100), history.first_listen_at_ms().unwrap());
    // Scrobbled in 2016 and imported: the importer's fingerprint, not an unset clock.
    let scrobbled = ListenEvent::new("3", 1_451_606_400_000, 200_000, Some(200_000), true, false);
    history.record(scrobbled).unwrap();
    assert_eq!(
        Some(1_451_606_400_000),
        history.first_listen_at_ms().unwrap()
    );
}

#[test]
fn listens_are_rebuilt_from_an_existing_log() {
    let store = store_of(vec![
        event_skipped("1", 1, 3_000).serialize(),
        event_completed("1", 2).serialize(),
    ]);
    let stats = stats_of(&ListeningHistory::new(store), "1");
    assert_eq!(2, stats.plays);
    assert_eq!(1, stats.listens);
}

#[test]
fn serialization_round_trips() {
    let original = event_completed("42", 1_234);
    assert_eq!(
        Some(original.clone()),
        ListenEvent::parse(&original.serialize())
    );
    // Null duration + null mode round-trip too.
    let bare = ListenEvent::new("7", 5, 10, None, false, true);
    assert_eq!(Some(bare.clone()), ListenEvent::parse(&bare.serialize()));
    let opaque = event("folder/Earth|Wind,曲.mp3", 9).with_shuffle_mode("mode|future");
    assert_eq!(
        Some(opaque.clone()),
        ListenEvent::parse(&opaque.serialize())
    );
}

#[test]
fn legacy_v1_lines_still_load() {
    assert_eq!(
        Some(ListenEvent::new("42", 1, 2, None, true, false).with_shuffle_mode("SMART")),
        ListenEvent::parse("v1|42|1|2||1|0|SMART"),
    );
}

// Hand-encoded fixtures: hex("42") = 3432, hex("SMART") = 534d415254,
// hex("playlist:x") = 706c61796c6973743a78.
fn v4_line_with(start: &str, plan_position: &str, parent: &str) -> String {
    format!("v4|3432|1|2||1|0|534d415254|2|{start}|{plan_position}|{parent}")
}

fn v4_line() -> String {
    v4_line_with("SKIP_NEXT", "4", "706c61796c6973743a78")
}

#[test]
fn legacy_v2_and_v3_lines_load_with_an_unknown_origin() {
    assert_eq!(
        Some(ListenEvent::new("42", 1, 2, Some(3), false, true).with_shuffle_mode("SMART")),
        ListenEvent::parse("v2|3432|1|2|3|0|1|534d415254"),
    );
    let v3 = ListenEvent::parse("v3|3432|1|2|3|0|1||5").expect("v3 line");
    assert_eq!(
        ListenEvent::new("42", 1, 2, Some(3), false, true).with_listened_ms(5),
        v3,
    );
    assert!(
        v3.origin.is_none(),
        "nothing about how a legacy listen began was ever recorded"
    );
}

#[test]
fn a_v4_line_carries_the_origin_record_in_its_documented_layout() {
    let event = ListenEvent::new("42", 1, 2, None, true, false)
        .with_shuffle_mode("SMART")
        .with_listened_ms(2)
        .with_origin(ListenOrigin::new(
            Some(ListenStart::SkipNext),
            Some(4),
            Some("playlist:x"),
        ));
    assert_eq!(Some(event.clone()), ListenEvent::parse(&v4_line()));
    assert_eq!(v4_line(), event.serialize());
}

#[test]
fn origin_records_round_trip() {
    let picked = ListenEvent {
        listened_ms: Some(190_000),
        origin: Some(ListenOrigin::new(
            Some(ListenStart::UserPick),
            None,
            Some("folder:/Music/Earth|Wind/曲"),
        )),
        ..event_completed("folder/Earth|Wind,曲.mp3", 1_234)
    };
    assert_eq!(
        Some(picked.clone()),
        ListenEvent::parse(&picked.serialize())
    );
    let planned = event("7", 9).with_origin(ListenOrigin::new(
        Some(ListenStart::AutoAdvance),
        Some(12),
        None,
    ));
    assert_eq!(
        Some(planned.clone()),
        ListenEvent::parse(&planned.serialize())
    );
    // Recorded live with nothing known is still distinct from a legacy event (origin == null).
    let unknown = event("8", 10).with_origin(ListenOrigin::default());
    assert_eq!(
        Some(unknown.clone()),
        ListenEvent::parse(&unknown.serialize())
    );
}

#[test]
fn a_start_this_build_does_not_know_reads_as_unknown_without_losing_the_listen() {
    let parsed = ListenEvent::parse(&v4_line_with(
        "SOMETHING_NEWER",
        "4",
        "706c61796c6973743a78",
    ))
    .expect("listen kept");
    assert_eq!(
        Some(ListenOrigin::new(None, Some(4), Some("playlist:x"))),
        parsed.origin
    );
}

#[test]
fn a_line_from_a_newer_format_keeps_the_fields_this_build_knows() {
    // Later versions only append fields; a downgrade must not drop what a newer build recorded.
    let newer = v4_line().replacen("v4|", "v7|", 1) + "|SEARCH|1||a field from the future";
    let read = ListenEvent::parse(&newer).expect("newer line");
    let expected = ListenEvent::parse(&v4_line())
        .and_then(|e| e.origin)
        .map(|o| ListenOrigin {
            pick_surface: Some(PickSurface::Search),
            personal_changed: Some(true),
            ..o
        });
    assert_eq!(expected, read.origin);
    assert_eq!(
        v4_line().replacen("v4|", "v5|", 1) + "|SEARCH|1",
        read.serialize()
    );
    assert_eq!(
        None,
        ListenEvent::parse("v6|3432|1|2||1|0"),
        "too short to hold the fields this build reads"
    );
    assert_eq!(
        None,
        ListenEvent::parse(&v4_line().replacen("v4|", "vx|", 1)),
        "not a version"
    );
}

#[test]
fn a_pick_surface_and_the_personal_flag_round_trip_as_v5_and_older_builds_read_v4() {
    let base = ListenEvent::parse(&v4_line()).expect("v4 line");
    let event = ListenEvent {
        origin: base.origin.clone().map(|o| ListenOrigin {
            pick_surface: Some(PickSurface::ForYou),
            personal_changed: Some(false),
            ..o
        }),
        ..base.clone()
    };
    let line = event.serialize();
    assert!(line.starts_with("v5|"), "{line}");
    assert_eq!(Some(event.clone()), ListenEvent::parse(&line));
    // Without either field the line stays v4.
    assert_eq!(v4_line(), base.serialize());
    // A surface this build does not know reads as unknown; a corrupt flag drops the line.
    assert_eq!(
        None,
        ListenEvent::parse(&line.replace("|FOR_YOU|", "|SOMEWHERE_NEW|"))
            .and_then(|e| e.origin)
            .and_then(|o| o.pick_surface)
    );
    let (before_last, _) = line.rsplit_once('|').unwrap();
    assert_eq!(None, ListenEvent::parse(&format!("{before_last}|x")));
}

/// The hand-encoded v4 listen, played to 0:09.
fn played_to_nine_seconds() -> ListenEvent {
    ListenEvent {
        played_ms: 9_000,
        ..ListenEvent::parse(&v4_line()).expect("v4 line")
    }
}

#[test]
fn the_place_the_listener_went_back_to_round_trips_as_v6_behind_the_v5_fields() {
    let base = played_to_nine_seconds();
    let v4 = base.serialize();
    let event = ListenEvent {
        left_at_ms: Some(7_000),
        ..base.clone()
    };
    // What builds up to v5 read of it: the fourteen fields of v5, the last two unknown here.
    assert_eq!(v4.replacen("v4|", "v6|", 1) + "|||7000", event.serialize());
    assert_eq!(Some(event.clone()), ListenEvent::parse(&event.serialize()));
    assert_eq!(7_000, event.leaving_position_ms());
    assert_eq!(9_000, base.leaving_position_ms());

    let picked = ListenEvent {
        origin: event.origin.clone().map(|o| ListenOrigin {
            pick_surface: Some(PickSurface::Search),
            personal_changed: Some(true),
            ..o
        }),
        ..event
    };
    assert_eq!(
        v4.replacen("v4|", "v6|", 1) + "|SEARCH|1|7000",
        picked.serialize()
    );
    assert_eq!(
        Some(picked.clone()),
        ListenEvent::parse(&picked.serialize())
    );
    // A legacy listen has no origin, and gets no empty one for the sake of a place.
    let legacy = ListenEvent {
        origin: None,
        left_at_ms: Some(7_000),
        ..base
    };
    assert!(legacy.serialize().starts_with("v3|"));
    // A later line's place is read as well.
    let later = picked.serialize().replacen("v6|", "v7|", 1) + "|a field from the future";
    assert_eq!(Some(picked), ListenEvent::parse(&later));
}

#[test]
fn a_damaged_place_costs_the_place_and_not_the_listen() {
    let base = played_to_nine_seconds();
    let v5 = base.serialize().replacen("v4|", "v6|", 1) + "||";
    // Cut off before the place, empty, no number, below zero, or past the furthest point.
    for end in ["", "|", "|x", "|-1", "|9000", "|70000"] {
        let line = format!("{v5}{end}");
        assert_eq!(Some(base.clone()), ListenEvent::parse(&line), "{line}");
    }
    let (short, _) = v5.rsplit_once('|').unwrap();
    assert_eq!(None, ListenEvent::parse(short), "a v5 field is missing");
}

#[test]
fn merging_copies_keeps_the_place_of_their_listens() {
    let left = ListenEvent {
        left_at_ms: Some(60_000),
        ..event_played("copy", 1_000, 90_000).with_origin(ListenOrigin::default())
    };
    let store = store_of(vec![left.serialize()]);
    ListeningHistory::new(store.clone())
        .move_listens(&HashSet::from([id("copy")]), &id("kept"))
        .unwrap();
    assert_eq!(
        vec![ListenEvent {
            track_id: id("kept"),
            ..left
        }],
        plain(&ListeningHistory::new(store).all_events().unwrap())
    );
}

#[test]
fn malformed_origin_fields_make_a_v4_line_corrupt() {
    let parent = "706c61796c6973743a78";
    assert!(ListenEvent::parse(&v4_line()).is_some());
    assert_eq!(
        None,
        ListenEvent::parse(&v4_line_with("SKIP_NEXT", "0", parent)),
        "plan positions count from 1"
    );
    assert_eq!(
        None,
        ListenEvent::parse(&v4_line_with("SKIP_NEXT", "-2", parent))
    );
    assert_eq!(
        None,
        ListenEvent::parse(&v4_line_with("SKIP_NEXT", "x", parent))
    );
    assert_eq!(
        None,
        ListenEvent::parse(&v4_line_with("SKIP_NEXT", "4", "706")),
        "odd-length hex"
    );
    assert_eq!(
        None,
        ListenEvent::parse(&v4_line_with("SKIP_NEXT", "4", "zz"))
    );
    let line = v4_line();
    let (before_last, _) = line.rsplit_once('|').unwrap();
    assert_eq!(
        None,
        ListenEvent::parse(before_last),
        "a v4 line has twelve fields"
    );
    assert_eq!(None, ListenEvent::parse(&(v4_line() + "|")));
    assert_eq!(
        None,
        ListenEvent::parse(&v4_line().replacen("v4|", "v3|", 1)),
        "a v3 line has no origin"
    );
}

/// A store whose appends fail and which reads nothing.
struct FailingAppendStore;

impl HistoryStore for FailingAppendStore {
    fn append(&mut self, _line: &str) -> io::Result<()> {
        Err(failure("disk full"))
    }

    fn read_each(&mut self, _consume: &mut dyn FnMut(&str)) -> io::Result<()> {
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_failed_append_does_not_publish_an_in_memory_event() {
    let history = ListeningHistory::new(FailingAppendStore);

    assert!(matches!(history.record(event("x", 1)), Err(Error::Io(_))));
    assert!(history.stats().unwrap().is_empty());
}

/// A store whose appends write [leaves] of their line's bytes (all of it when longer) and then
/// fail; it counts how often the whole log is read.
struct UnsyncedAppendStore {
    lines: Vec<String>,
    left: Option<String>,
    leaves: usize,
    tail_unreadable: bool,
    whole_reads: usize,
}

impl UnsyncedAppendStore {
    fn new(leaves: usize) -> Self {
        UnsyncedAppendStore {
            lines: vec![event("a", 1).serialize()],
            left: None,
            leaves,
            tail_unreadable: false,
            whole_reads: 0,
        }
    }
}

impl HistoryStore for UnsyncedAppendStore {
    fn append(&mut self, line: &str) -> io::Result<()> {
        let left = line[..self.leaves.min(line.len())].to_owned();
        self.lines.push(left.clone());
        self.left = Some(left);
        Err(failure("not synced"))
    }

    fn read_failed_append(&mut self, consume: &mut dyn FnMut(&str)) -> io::Result<()> {
        if self.tail_unreadable {
            return Err(failure("cannot be read"));
        }
        if let Some(left) = self.left.take() {
            consume(&left);
        }
        Ok(())
    }

    fn read_each(&mut self, consume: &mut dyn FnMut(&str)) -> io::Result<()> {
        self.whole_reads += 1;
        self.lines.iter().for_each(|line| consume(line));
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        self.lines.clear();
        Ok(())
    }
}

/// A history over [store] and how many changes of it were told.
fn told_of(
    store: UnsyncedAppendStore,
) -> (ListeningHistory<UnsyncedAppendStore>, Arc<AtomicUsize>) {
    let history = ListeningHistory::new(store);
    let told = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&told);
    history.watch(Box::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
        true
    }));
    (history, told)
}

#[test]
fn an_append_that_failed_after_its_line_was_written_is_in_memory_as_in_the_log() {
    let (history, told) = told_of(UnsyncedAppendStore::new(usize::MAX));
    for (track, at) in [("b", 2), ("c", 3)] {
        let failed = history.record(event(track, at));
        assert!(matches!(failed, Err(Error::Io(e)) if e.to_string() == "not synced"));
    }
    assert_eq!(vec!["a", "b", "c"], ids(&history.all_events().unwrap()));
    assert_eq!(1, stats_of(&history, "c").plays);
    assert_eq!(2, told.load(Ordering::SeqCst));
    assert_eq!(
        1,
        history.with_store(|s| s.whole_reads),
        "only the log's end is read again"
    );
    history.reload();
    assert_eq!(vec!["a", "b", "c"], ids(&history.all_events().unwrap()));
}

#[test]
fn an_append_that_failed_part_way_leaves_no_listen_in_memory() {
    let (history, told) = told_of(UnsyncedAppendStore::new(10));
    assert!(history.record(event("b", 2)).is_err());
    assert_eq!(vec!["a"], ids(&history.all_events().unwrap()));
    assert_eq!(0, told.load(Ordering::SeqCst));
}

#[test]
fn a_failed_append_whose_log_cannot_be_read_leaves_memory_as_it_was() {
    let mut store = UnsyncedAppendStore::new(usize::MAX);
    store.tail_unreadable = true;
    let (history, told) = told_of(store);
    let failed = history.record(event("b", 2));
    assert!(matches!(failed, Err(Error::Io(e)) if e.to_string() == "not synced"));
    assert_eq!(vec!["a"], ids(&history.all_events().unwrap()));
    assert_eq!(0, told.load(Ordering::SeqCst));
}

/// A store whose reads fail while [fail] is set.
struct FlakyReadStore {
    fail: bool,
    persisted: ListenEvent,
}

impl HistoryStore for FlakyReadStore {
    fn append(&mut self, _line: &str) -> io::Result<()> {
        Ok(())
    }

    fn read_each(&mut self, consume: &mut dyn FnMut(&str)) -> io::Result<()> {
        if self.fail {
            return Err(failure("transient read"));
        }
        consume(&self.persisted.serialize());
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_failed_initial_read_is_retried() {
    let persisted = event("existing", 1);
    let store = FlakyReadStore {
        fail: true,
        persisted: persisted.clone(),
    };
    let history = ListeningHistory::new(store);

    assert!(matches!(history.stats(), Err(Error::Io(_))));
    history.with_store(|store| store.fail = false);
    assert_eq!(
        Some(1),
        history
            .stats()
            .unwrap()
            .get(&persisted.track_id)
            .map(|s| s.plays)
    );
}

#[test]
fn corrupt_lines_are_skipped_not_fatal() {
    let store = store_of(vec![
        event("1", 100).serialize(),
        "garbage|line".to_owned(),
        "v9|future|format|x|x|x|x|x".to_owned(),
        event_completed("1", 200).serialize(),
    ]);
    let history = ListeningHistory::new(store);
    let stats = history.stats().unwrap();
    assert_eq!(1, stats.len());
    assert_eq!(Some(2), stats.get(&id("1")).map(|s| s.plays));
}

#[test]
fn negative_numbers_and_invalid_flags_are_corrupt() {
    let valid = event("valid", 1).serialize();
    assert_eq!(
        None,
        ListenEvent::parse(&valid.replace("|1|60000|", "|-1|60000|"))
    );
    assert_eq!(
        None,
        ListenEvent::parse(&valid.replace("|60000|200000|", "|-1|200000|"))
    );
    assert_eq!(
        None,
        ListenEvent::parse(&valid.replace("|200000|0|", "|-1|0|"))
    );
    assert_eq!(None, ListenEvent::parse("v1|track|1|2||maybe|0|SMART"));
}

#[test]
fn stats_aggregate_across_events() {
    let history = ListeningHistory::new(MemoryHistoryStore::default());
    history.record(event_skipped("1", 100, 30_000)).unwrap();
    history
        .record(event_full("1", 200, 190_000, true, false))
        .unwrap();
    history.record(event_played("2", 300, 60_000)).unwrap();

    let stats = history.stats().unwrap();
    let one = *stats.get(&id("1")).unwrap();
    assert_eq!(2, one.plays);
    assert_eq!(1, one.completions);
    assert_eq!(1, one.skips);
    assert_eq!(220_000, one.total_played_ms);
    assert_eq!(200, one.last_played_at_ms);
    assert_eq!(Some(1), stats.get(&id("2")).map(|s| s.plays));
}

#[test]
fn stats_snapshots_stay_immutable_while_cached_aggregate_advances() {
    let history = ListeningHistory::new(MemoryHistoryStore::default());
    history.record(event_skipped("1", 100, 30_000)).unwrap();

    let first_snapshot = history.stats().unwrap();
    history
        .record(event_full("1", 200, 190_000, true, false))
        .unwrap();
    let second_snapshot = history.stats().unwrap();

    assert_eq!(1, first_snapshot.get(&id("1")).unwrap().plays);
    assert_eq!(
        30_000,
        first_snapshot.get(&id("1")).unwrap().total_played_ms
    );
    assert_eq!(2, second_snapshot.get(&id("1")).unwrap().plays);
    assert_eq!(
        220_000,
        second_snapshot.get(&id("1")).unwrap().total_played_ms
    );
}

#[test]
fn replacing_history_rebuilds_the_cached_aggregate() {
    let history = ListeningHistory::new(MemoryHistoryStore::default());
    history.record(event("old", 100)).unwrap();

    history
        .replace(vec![
            event_played("new", 200, 10_000),
            event_full("new", 300, 20_000, true, false),
        ])
        .unwrap();

    assert_eq!(
        HashSet::from([id("new")]),
        history.stats().unwrap().keys().cloned().collect()
    );
    assert_eq!(2, stats_of(&history, "new").plays);
    assert_eq!(30_000, stats_of(&history, "new").total_played_ms);
}

#[test]
fn merge_folds_imported_events_in_and_persists_the_whole_log() {
    let store = store_of(vec![event("existing", 100).serialize()]);
    let history = ListeningHistory::new(store.clone());

    let held = history
        .merge(
            &[Arc::new(event("early", 50)), Arc::new(event("middle", 200))],
            10,
            merge_chronologically,
        )
        .unwrap();

    assert_eq!(3, held, "the merge reports the log it wrote");
    assert_eq!(
        vec!["early", "existing", "middle"],
        ids(&history.all_events().unwrap()),
        "an imported listen older than the stored ones still lands in chronological position",
    );
    // The merged log is what a restart reads back, not only what this process remembers.
    assert_eq!(
        vec!["early", "existing", "middle"],
        ids(&ListeningHistory::new(store).all_events().unwrap()),
    );
}

#[test]
fn merge_refuses_to_exceed_the_event_limit_and_leaves_the_log_alone() {
    let existing = event("existing", 100);
    let store = store_of(vec![existing.serialize()]);
    let history = ListeningHistory::new(store.clone());

    assert!(matches!(
        history.merge(
            &[Arc::new(event("imported", 200))],
            1,
            merge_chronologically,
        ),
        Err(Error::TooManyEvents { .. })
    ));

    assert_eq!(
        vec![existing.clone()],
        plain(&history.all_events().unwrap()),
        "a refused merge publishes nothing"
    );
    assert_eq!(
        vec![existing.serialize()],
        store.snapshot(),
        "a refused merge writes nothing"
    );
}

/// A memory store whose first rewrite (after writing) tells [entered] and waits on [gate]; later
/// rewrites go straight through. The Kotlin fixtures' `CompletableDeferred` held inside
/// `replaceAll`.
struct GatedStore {
    backing: MemoryHistoryStore,
    write_before_waiting: bool,
    entered: Option<Sender<()>>,
    gate: Option<Receiver<()>>,
}

impl GatedStore {
    fn new(
        backing: MemoryHistoryStore,
        write_before_waiting: bool,
    ) -> (Self, Receiver<()>, Sender<()>) {
        let (entered_tx, entered_rx) = channel();
        let (gate_tx, gate_rx) = channel();
        let store = GatedStore {
            backing,
            write_before_waiting,
            entered: Some(entered_tx),
            gate: Some(gate_rx),
        };
        (store, entered_rx, gate_tx)
    }

    fn hold(&mut self) {
        if let (Some(entered), Some(gate)) = (self.entered.take(), self.gate.take()) {
            entered.send(()).unwrap();
            gate.recv().unwrap();
        }
    }
}

impl HistoryStore for GatedStore {
    fn append(&mut self, line: &str) -> io::Result<()> {
        self.backing.append(line)
    }

    fn read_each(&mut self, consume: &mut dyn FnMut(&str)) -> io::Result<()> {
        self.backing.read_each(consume)
    }

    fn replace_all(&mut self, lines: &mut dyn Iterator<Item = String>) -> io::Result<()> {
        if self.write_before_waiting {
            self.backing.replace_all(lines)?;
            self.hold();
            Ok(())
        } else {
            self.hold();
            self.backing.replace_all(lines)
        }
    }

    fn clear(&mut self) -> io::Result<()> {
        self.backing.clear()
    }
}

/// Runs [hold_lock] on one thread until the store reports it is inside its rewrite (so it holds the
/// history's lock), then [contend] on a second thread, gives the second thread time to reach the
/// lock, and only then opens the store's gate: `launch`, `runCurrent()`, `launch`, `runCurrent()`,
/// `complete` of the Kotlin test. Both threads are joined before it returns.
fn race(
    entered: Receiver<()>,
    gate: Sender<()>,
    hold_lock: impl FnOnce() + Send,
    contend: impl FnOnce() + Send,
) {
    thread::scope(|scope| {
        let holder = scope.spawn(hold_lock);
        entered
            .recv_timeout(Duration::from_secs(30))
            .expect("the first thread reaches the store's rewrite");
        let (started_tx, started_rx) = channel();
        let contender = scope.spawn(move || {
            started_tx.send(()).unwrap();
            contend();
        });
        started_rx.recv().unwrap();
        // The second thread is now about to take (or already waiting on) the history's lock.
        thread::sleep(Duration::from_millis(100));
        gate.send(()).unwrap();
        holder.join().unwrap();
        contender.join().unwrap();
    });
}

/// The window a read-then-replace pair leaves open: a listen recorded after the log was read and
/// before the replacement is written used to be overwritten by the snapshot built from that
/// earlier read. The store below waits inside the merge's write, where the recorder now waits for
/// the same lock instead of slipping between the two calls.
#[test]
fn a_listen_recorded_while_a_merge_writes_is_not_lost() {
    let existing = event("existing", 100);
    let imported = event("imported", 200);
    let late = event("late", 300);
    let backing = store_of(vec![existing.serialize()]);
    let (store, entered, gate) = GatedStore::new(backing.clone(), true);
    let history = ListeningHistory::new(store);
    // Load the log first, as the Kotlin test does.
    assert_eq!(
        vec![existing.clone()],
        plain(&history.all_events().unwrap())
    );

    let imported_events = [Arc::new(imported.clone())];
    race(
        entered,
        gate,
        || {
            history
                .merge(&imported_events, 10, merge_chronologically)
                .unwrap();
        },
        || history.record(late.clone()).unwrap(),
    );

    assert_eq!(
        vec![existing, imported, late],
        plain(&history.all_events().unwrap()),
        "the listen recorded while the merge held the lock must survive it",
    );
    assert_eq!(
        history
            .all_events()
            .unwrap()
            .iter()
            .map(|e| e.serialize())
            .collect::<Vec<_>>(),
        backing.snapshot(),
        "the written log and the in-memory log describe the same history",
    );
}

#[test]
fn stats_played_duration_saturates_instead_of_overflowing() {
    let history = ListeningHistory::new(MemoryHistoryStore::default());
    history.record(event_played("1", 100, i64::MAX)).unwrap();
    history.record(event_played("1", 200, 1)).unwrap();

    assert_eq!(
        Some(i64::MAX),
        history
            .stats()
            .unwrap()
            .get(&id("1"))
            .map(|s| s.total_played_ms)
    );
}

#[test]
fn record_persists_and_reloads_through_store() {
    let store = MemoryHistoryStore::default();
    ListeningHistory::new(store.clone())
        .record(event("9", 1))
        .unwrap();

    // Fresh instance over the same store = process restart.
    let reloaded = ListeningHistory::new(store);
    assert_eq!(
        Some(1),
        reloaded.stats().unwrap().get(&id("9")).map(|s| s.plays)
    );
    let recent = reloaded.recent_events(5).unwrap();
    assert_eq!(1, recent.len());
    assert_eq!(id("9"), recent[0].track_id);
}

#[test]
fn recent_events_newest_first() {
    let history = ListeningHistory::new(MemoryHistoryStore::default());
    history.record(event("1", 100)).unwrap();
    history.record(event("2", 200)).unwrap();
    history.record(event("3", 300)).unwrap();
    assert_eq!(vec!["3", "2"], ids(&history.recent_events(2).unwrap()));
    assert!(history.recent_events(0).unwrap().is_empty());
    assert_eq!(
        vec!["1", "2", "3"],
        ids(&history.all_events().unwrap()),
        "the full-log API is complete and chronological",
    );
}

#[test]
fn clear_removes_in_memory_and_persisted_history() {
    let store = store_of(vec![
        event("1", 100).serialize(),
        event("2", 200).serialize(),
    ]);
    let history = ListeningHistory::new(store.clone());

    history.clear().unwrap();

    assert!(history.stats().unwrap().is_empty());
    assert!(history.recent_events(10).unwrap().is_empty());
    assert!(store.snapshot().is_empty());

    // A fresh instance must also observe an empty log after a process restart.
    let reloaded = ListeningHistory::new(store);
    assert!(reloaded.stats().unwrap().is_empty());
    assert!(reloaded.recent_events(10).unwrap().is_empty());
}

#[test]
fn an_import_is_told_by_the_importers_fingerprint_alone() {
    let imported = ListenEvent::new("a", 1_700_000_000_000, 200_000, Some(200_000), true, false);
    assert!(imported.is_imported());
    // Unknown length: played 0, not completed.
    assert!(ListenEvent::new("a", 1_700_000_000_000, 0, None, false, false).is_imported());
    // An origin with every field unknown is no origin.
    assert!(imported
        .clone()
        .with_origin(ListenOrigin::default())
        .is_imported());
    // Anything the player would have written breaks it.
    assert!(!imported.clone().with_listened_ms(200_000).is_imported());
    assert!(!ListenEvent {
        started_at_ms: 1_700_000_000_123,
        ..imported.clone()
    }
    .is_imported());
    assert!(!ListenEvent {
        played_ms: 150_000,
        ..imported.clone()
    }
    .is_imported());
    assert!(!ListenEvent {
        skipped: true,
        completed: false,
        ..imported.clone()
    }
    .is_imported());
    assert!(!imported
        .clone()
        .with_origin(ListenOrigin::of_start(ListenStart::UserPick))
        .is_imported());
    assert!(!ListenEvent {
        completed: false,
        ..imported.clone()
    }
    .is_imported());
}

// Issue #40: merging duplicate copies of one recording keeps the listens of the copies that go.

#[test]
fn the_listens_of_merged_copies_become_the_kept_copys_and_nothing_else_changes() {
    let store = MemoryHistoryStore::default();
    let history = ListeningHistory::new(store.clone());
    let log = vec![
        event_completed("kept", 1_000),
        event_skipped("copy", 2_000, 20_000),
        event("other", 3_000),
        event_completed("copy2", 4_000),
        event_completed("copy", 5_000),
    ];
    for event in &log {
        history.record(event.clone()).unwrap();
    }

    assert_eq!(
        3,
        history
            .move_listens(&HashSet::from([id("copy"), id("copy2")]), &id("kept"))
            .unwrap()
    );

    // Every listen is still there, at its place, with its own time and length; only the track
    // changed.
    let expected: Vec<ListenEvent> = log
        .iter()
        .map(|e| {
            if e.track_id.as_str() == "other" {
                e.clone()
            } else {
                ListenEvent {
                    track_id: id("kept"),
                    ..e.clone()
                }
            }
        })
        .collect();
    assert_eq!(expected, plain(&history.all_events().unwrap()));
    assert_eq!(
        expected
            .iter()
            .map(ListenEvent::serialize)
            .collect::<Vec<_>>(),
        store.snapshot()
    );
    let stats = history.stats().unwrap();
    assert_eq!(
        HashSet::from([id("kept"), id("other")]),
        stats.keys().cloned().collect()
    );
    let kept = *stats.get(&id("kept")).unwrap();
    assert_eq!(4, kept.plays);
    assert_eq!(3, kept.completions);
    assert_eq!(1, kept.skips);
    assert_eq!(5_000, kept.last_played_at_ms);
    // A new process reads the same log.
    assert!(stats == ListeningHistory::new(store).stats().unwrap());
}

/// A memory store that counts its rewrites.
struct CountingStore {
    backing: MemoryHistoryStore,
    rewrites: Arc<AtomicUsize>,
}

impl HistoryStore for CountingStore {
    fn append(&mut self, line: &str) -> io::Result<()> {
        self.backing.append(line)
    }

    fn read_each(&mut self, consume: &mut dyn FnMut(&str)) -> io::Result<()> {
        self.backing.read_each(consume)
    }

    fn replace_all(&mut self, lines: &mut dyn Iterator<Item = String>) -> io::Result<()> {
        self.rewrites.fetch_add(1, Ordering::SeqCst);
        self.backing.replace_all(lines)
    }

    fn clear(&mut self) -> io::Result<()> {
        self.backing.clear()
    }
}

#[test]
fn moving_listens_again_changes_nothing_and_writes_nothing() {
    let rewrites = Arc::new(AtomicUsize::new(0));
    let store = CountingStore {
        backing: MemoryHistoryStore::default(),
        rewrites: Arc::clone(&rewrites),
    };
    let history = ListeningHistory::new(store);
    history.record(event("kept", 1_000)).unwrap();
    history.record(event("copy", 2_000)).unwrap();

    assert_eq!(
        1,
        history
            .move_listens(&HashSet::from([id("copy")]), &id("kept"))
            .unwrap()
    );
    assert_eq!(1, rewrites.load(Ordering::SeqCst));
    let after = plain(&history.all_events().unwrap());
    // A merge repeated after an interruption, a copy that was never played, the kept copy named
    // among the copies, no copies at all: none of them touches the log.
    assert_eq!(
        0,
        history
            .move_listens(&HashSet::from([id("copy")]), &id("kept"))
            .unwrap()
    );
    assert_eq!(
        0,
        history
            .move_listens(&HashSet::from([id("never-played")]), &id("kept"))
            .unwrap()
    );
    assert_eq!(
        0,
        history
            .move_listens(&HashSet::from([id("kept")]), &id("kept"))
            .unwrap()
    );
    assert_eq!(
        0,
        history.move_listens(&HashSet::new(), &id("kept")).unwrap()
    );
    assert_eq!(1, rewrites.load(Ordering::SeqCst));
    assert_eq!(after, plain(&history.all_events().unwrap()));
}

#[test]
fn listens_move_in_a_log_longer_than_a_backup_holds() {
    // Later plays are never refused, so a log can be longer than any bound a restore sets; moving
    // listens adds none and must not be refused for it.
    let lines = (0..40)
        .map(|it| event(if it % 2 == 0 { "kept" } else { "copy" }, 1_000 + it).serialize())
        .collect();
    let history = ListeningHistory::new(store_of(lines));
    assert_eq!(
        20,
        history
            .move_listens(&HashSet::from([id("copy")]), &id("kept"))
            .unwrap()
    );
    assert_eq!(40, stats_of(&history, "kept").plays);
}

#[test]
fn a_listen_recorded_while_listens_move_is_kept() {
    let backing = MemoryHistoryStore::default();
    let (store, entered, gate) = GatedStore::new(backing.clone(), false);
    let history = ListeningHistory::new(store);
    history.record(event("copy", 1_000)).unwrap();
    race(
        entered,
        gate,
        || {
            history
                .move_listens(&HashSet::from([id("copy")]), &id("kept"))
                .unwrap();
        },
        || history.record(event("other", 2_000)).unwrap(),
    );
    assert_eq!(vec!["kept", "other"], ids(&history.all_events().unwrap()));
    assert_eq!(
        vec!["kept", "other"],
        ids(&ListeningHistory::new(backing).all_events().unwrap())
    );
}

#[test]
fn every_change_of_the_log_is_told_to_its_watchers_until_they_let_go() {
    let history = ListeningHistory::new(MemoryHistoryStore::default());
    let told = Arc::new(AtomicUsize::new(0));
    let kept = Arc::new(AtomicUsize::new(0));
    {
        let told = Arc::clone(&told);
        history.watch(Box::new(move || {
            told.fetch_add(1, Ordering::SeqCst);
            true
        }));
        // A watcher that lets go after the first change.
        let kept = Arc::clone(&kept);
        history.watch(Box::new(move || {
            kept.fetch_add(1, Ordering::SeqCst) == usize::MAX
        }));
    }
    history.record(event("a", 1_000)).unwrap();
    assert_eq!(told.load(Ordering::SeqCst), 1);
    // A merge that changes nothing writes nothing and tells nothing.
    history.merge(&[], usize::MAX, |_, _| None).unwrap();
    assert_eq!(told.load(Ordering::SeqCst), 1);
    let imported = [Arc::new(event("b", 2_000))];
    history
        .merge(&imported, usize::MAX, merge_chronologically)
        .unwrap();
    history.replace(vec![event("c", 3_000)]).unwrap();
    history.reload();
    history.clear().unwrap();
    assert_eq!(told.load(Ordering::SeqCst), 5);
    assert_eq!(kept.load(Ordering::SeqCst), 1);
    // A failed write tells nothing.
    assert!(matches!(
        history.merge(&imported, 0, merge_chronologically),
        Err(Error::TooManyEvents { .. })
    ));
    assert_eq!(told.load(Ordering::SeqCst), 5);
}
