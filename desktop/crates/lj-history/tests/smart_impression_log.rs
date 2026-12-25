// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `SmartImpressionLogTest.kt`: the `SmartImpressionLogTest` and `SmartOutcomeTrackerTest`
//! classes, with the `MemorySmartLogStore` fixture.

use std::collections::HashSet;
use std::io;
use std::sync::{Arc, Mutex};

use lj_history::smart_log::{
    parse, serialize_impression, serialize_outcome, SmartImpression, SmartImpressionLog,
    SmartLogLine, SmartLogStore, SmartOutcome, SmartOutcomeKind,
};
use lj_history::smart_outcome::SmartOutcomeTracker;
use lj_history::smart_recorder::export_text;
use lj_history::{ListenEvent, ListenOrigin, ListenStart, TrackId};

#[derive(Default)]
struct MemoryInner {
    bytes: Vec<u8>,
    trims: u32,
    failing: bool,
}

/// An in-memory [SmartLogStore] with the file stores' contract (whole lines kept, the tail trimmed
/// on a line boundary). Clones share the same bytes, so a test can inspect what the log wrote.
#[derive(Clone, Default)]
struct MemorySmartLogStore {
    inner: Arc<Mutex<MemoryInner>>,
}

impl MemorySmartLogStore {
    fn new(failing: bool) -> Self {
        let store = MemorySmartLogStore::default();
        store.inner.lock().unwrap().failing = failing;
        store
    }

    fn trims(&self) -> u32 {
        self.inner.lock().unwrap().trims
    }
}

impl SmartLogStore for MemorySmartLogStore {
    fn append(&mut self, text: &str) -> io::Result<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.failing {
            return Err(io::Error::other("disk full"));
        }
        if inner.bytes.last().is_some_and(|last| *last != b'\n') {
            inner.bytes.push(b'\n');
        }
        inner.bytes.extend_from_slice(text.as_bytes());
        Ok(())
    }

    fn size(&mut self) -> io::Result<u64> {
        Ok(self.inner.lock().unwrap().bytes.len() as u64)
    }

    fn keep_tail(&mut self, max_bytes: u64) -> io::Result<()> {
        let mut inner = self.inner.lock().unwrap();
        inner.trims += 1;
        if inner.bytes.len() as u64 <= max_bytes {
            return Ok(());
        }
        let mut start = inner.bytes.len() - max_bytes as usize;
        while start < inner.bytes.len() && inner.bytes[start - 1] != b'\n' {
            start += 1;
        }
        inner.bytes.drain(..start);
        Ok(())
    }

    fn for_each_line(&mut self, line: &mut dyn FnMut(&str)) -> io::Result<()> {
        let text = String::from_utf8_lossy(&self.inner.lock().unwrap().bytes).into_owned();
        let parts: Vec<&str> = text.split('\n').collect();
        // The last part is empty after a final line feed, or a torn line: left out either way.
        for part in &parts[..parts.len() - 1] {
            line(part);
        }
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        self.inner.lock().unwrap().bytes.clear();
        Ok(())
    }
}

fn impression_with(hop: i32, track: &str, source: &str) -> SmartImpression {
    SmartImpression {
        at_ms: 1_000 + hop as i64,
        queue: "q1.3.1700".to_owned(),
        plan: 0,
        hop,
        track: track.to_owned(),
        rank: hop,
        score: 0.25 * hop as f64,
        probability: 1.0 / 3.0,
        tie: true,
        source: source.to_owned(),
        model: "core+lfm".to_owned(),
    }
}

fn impression(hop: i32) -> SmartImpression {
    impression_with(hop, "00112233aabbccdd", "R2")
}

fn as_impression(line: Option<SmartLogLine>) -> SmartImpression {
    match line {
        Some(SmartLogLine::Impression(i)) => i,
        other => panic!("not an impression: {other:?}"),
    }
}

#[allow(clippy::too_many_arguments)]
fn outcome(
    at_ms: i64,
    queue: &str,
    plan: i32,
    hop: i32,
    track: &str,
    kind: SmartOutcomeKind,
    elapsed_ms: Option<i64>,
    fraction: Option<f64>,
) -> SmartOutcome {
    SmartOutcome {
        at_ms,
        queue: queue.to_owned(),
        plan,
        hop,
        track: track.to_owned(),
        kind,
        elapsed_ms,
        fraction,
    }
}

// ---- SmartImpressionLogTest ----

#[test]
fn lines_round_trip() {
    let i = impression(2);
    assert_eq!(
        Some(SmartLogLine::Impression(i.clone())),
        parse(&serialize_impression(&i))
    );
    let ladder = SmartImpression {
        score: f64::NAN,
        probability: 1.0,
        tie: false,
        source: "ladder:repeat".to_owned(),
        ..i.clone()
    };
    let back = as_impression(parse(&serialize_impression(&ladder)));
    assert!(back.score.is_nan());
    assert_eq!(
        SmartImpression {
            score: 0.0,
            ..ladder.clone()
        },
        SmartImpression { score: 0.0, ..back }
    );
    let o = outcome(
        5,
        "q1.3.1700",
        1,
        4,
        "ff",
        SmartOutcomeKind::Skipped,
        Some(12_000),
        Some(0.05),
    );
    assert_eq!(
        Some(SmartLogLine::Outcome(o.clone())),
        parse(&serialize_outcome(&o))
    );
    let u = outcome(5, "q", 0, 1, "ff", SmartOutcomeKind::Unreached, None, None);
    assert_eq!(
        Some(SmartLogLine::Outcome(u.clone())),
        parse(&serialize_outcome(&u))
    );
    assert!(parse("si1|torn").is_none());
    assert!(parse("v4|something else").is_none());
}

#[test]
fn fields_cannot_break_a_line() {
    let line = serialize_impression(&impression_with(1, "é", "R|2\nx"));
    assert_eq!(12, line.split('|').count());
    assert!(!line.contains('\n'));
    assert_eq!("R_2_x", as_impression(parse(&line)).source);
}

#[test]
fn the_log_stays_under_its_cap_keeping_the_newest_whole_lines() {
    let mut store = MemorySmartLogStore::new(false);
    let log = SmartImpressionLog::with_limits(store.clone(), 4_000, 3_000);
    for it in 0..200 {
        log.record_impressions(&[impression(it + 1)]);
    }
    let size = store.size().unwrap();
    assert!(size <= 4_000, "size {size}");
    assert!(store.trims() > 0);
    let mut lines = Vec::new();
    log.for_each_line(&mut |l| lines.push(l.to_owned()))
        .unwrap();
    let hops: Vec<i32> = lines.iter().map(|l| as_impression(parse(l)).hop).collect();
    assert_eq!(Some(&200), hops.last(), "the newest line is kept");
    assert_eq!(
        (hops[0]..=200).collect::<Vec<_>>(),
        hops,
        "a contiguous, whole-line tail"
    );
}

#[test]
fn a_failing_store_never_throws() {
    let mut store = MemorySmartLogStore::new(true);
    let log = SmartImpressionLog::new(store.clone());
    log.record_impressions(&[impression(1)]);
    log.record_outcomes(&[outcome(
        1,
        "q",
        0,
        1,
        "t",
        SmartOutcomeKind::Played,
        None,
        None,
    )]);
    assert_eq!(0, store.size().unwrap());
}

// ---- SmartOutcomeTrackerTest ----

fn row_in(id: &str, hop: i32, queue: &str, plan: i32) -> (TrackId, SmartImpression) {
    (
        TrackId::new(id),
        SmartImpression {
            at_ms: 0,
            queue: queue.to_owned(),
            plan,
            hop,
            track: format!("k{id}"),
            rank: hop,
            score: 1.0,
            probability: 1.0,
            tie: false,
            source: "whole".to_owned(),
            model: "m".to_owned(),
        },
    )
}

fn row(id: &str, hop: i32) -> (TrackId, SmartImpression) {
    row_in(id, hop, "q", 0)
}

fn listen_of(id: &str, skipped: bool, played: i64, duration: Option<i64>) -> ListenEvent {
    ListenEvent::new(TrackId::new(id), 0, played, duration, !skipped, skipped)
        .with_listened_ms(played)
}

fn listen(id: &str, skipped: bool) -> ListenEvent {
    listen_of(id, skipped, 30_000, Some(200_000))
}

fn ids(items: &[&TrackId]) -> HashSet<TrackId> {
    items.iter().map(|id| (*id).clone()).collect()
}

fn a() -> TrackId {
    TrackId::new("a")
}

fn b() -> TrackId {
    TrackId::new("b")
}

fn c() -> TrackId {
    TrackId::new("c")
}

fn single(mut outcomes: Vec<SmartOutcome>) -> SmartOutcome {
    assert_eq!(
        1,
        outcomes.len(),
        "expected exactly one outcome: {outcomes:?}"
    );
    outcomes.remove(0)
}

#[test]
fn played_and_skipped_come_from_the_listen() {
    let (a, b) = (a(), b());
    let seed = TrackId::new("seed");
    let mut t = SmartOutcomeTracker::default();
    assert!(t.on_plan(&[row("a", 1), row("b", 2)], 0).is_empty());
    t.on_served(&a);
    assert!(t
        .on_snapshot(Some(&seed), &ids(&[&seed, &a]), false, 1)
        .is_empty());
    assert!(t
        .on_snapshot(Some(&a), &ids(&[&seed, &a]), false, 2)
        .is_empty());
    let skipped = single(t.on_listen(&listen_of("a", true, 10_000, Some(200_000)), 3, false));
    assert_eq!(SmartOutcomeKind::Skipped, skipped.kind);
    assert_eq!(Some(10_000), skipped.elapsed_ms);
    assert_eq!(Some(0.05), skipped.fraction);
    assert_eq!(1, skipped.hop);
    t.on_served(&b);
    t.on_snapshot(Some(&b), &ids(&[&a, &b]), false, 4);
    let played = single(t.on_listen(&listen_of("b", false, 200_000, Some(200_000)), 5, false));
    assert_eq!(SmartOutcomeKind::Played, played.kind);
    assert_eq!(Some(1.0), played.fraction);
    assert_eq!(0, t.open_rows());
}

fn half(start: Option<ListenStart>, started_at: i64, position: i64, heard: i64) -> ListenEvent {
    ListenEvent::new(
        a(),
        started_at,
        position,
        Some(200_000),
        false,
        heard < 30_000,
    )
    .with_listened_ms(heard)
    .with_origin(ListenOrigin::new(start, Some(1), None))
}

fn started_pick() -> SmartOutcomeTracker {
    let a = a();
    let mut t = SmartOutcomeTracker::default();
    t.on_plan(&[row("a", 1)], 0);
    t.on_served(&a);
    t.on_snapshot(Some(&a), &ids(&[&a]), false, 1);
    t
}

#[test]
fn a_pick_paused_early_and_resumed_is_judged_as_one_listen() {
    let a = a();
    let mut t = started_pick();
    // Paused 20 s in, the recorder closes the listen there: by itself that half is a skip.
    assert!(t
        .on_listen(
            &half(Some(ListenStart::AutoAdvance), 1_000, 20_000, 20_000),
            2,
            true
        )
        .is_empty());
    assert_eq!(1, t.open_rows());
    t.on_snapshot(Some(&a), &ids(&[&a]), false, 3);
    let whole = single(t.on_listen(&half(None, 600_000, 120_000, 100_000), 4, false));
    assert_eq!(SmartOutcomeKind::Played, whole.kind);
    assert_eq!(Some(120_000), whole.elapsed_ms);
    assert_eq!(Some(0.6), whole.fraction);
    assert_eq!(0, t.open_rows());
}

#[test]
fn a_pick_paused_early_and_left_for_other_music_is_a_skip() {
    let (a, b) = (a(), b());
    let mut t = started_pick();
    assert!(t
        .on_listen(
            &half(Some(ListenStart::AutoAdvance), 1_000, 20_000, 20_000),
            2,
            true
        )
        .is_empty());
    let out = single(t.on_snapshot(Some(&b), &ids(&[&a, &b]), false, 3));
    assert_eq!(SmartOutcomeKind::Skipped, out.kind);
    assert_eq!(Some(20_000), out.elapsed_ms);
    assert_eq!("ka", out.track);
    assert_eq!(0, t.open_rows());
}

#[test]
fn a_pick_paused_early_and_started_again_from_the_top_is_a_skip_and_nothing_more() {
    let mut t = started_pick();
    assert!(t
        .on_listen(
            &half(Some(ListenStart::AutoAdvance), 1_000, 20_000, 20_000),
            2,
            true
        )
        .is_empty());
    // A new start of the same track is another playback, not the rest of the paused one.
    let out = single(t.on_listen(
        &half(Some(ListenStart::UserPick), 600_000, 150_000, 150_000),
        3,
        false,
    ));
    assert_eq!(SmartOutcomeKind::Skipped, out.kind);
    assert_eq!(Some(20_000), out.elapsed_ms);
    assert_eq!(0, t.open_rows());
}

#[test]
fn a_pick_paused_after_thirty_seconds_is_played_at_once() {
    let mut t = started_pick();
    let out = single(t.on_listen(
        &half(Some(ListenStart::AutoAdvance), 1_000, 45_000, 45_000),
        2,
        true,
    ));
    assert_eq!(SmartOutcomeKind::Played, out.kind);
    assert_eq!(0, t.open_rows());
}

#[test]
fn a_new_plan_of_a_paused_pick_still_judges_its_first_half() {
    let mut t = started_pick();
    assert!(t
        .on_listen(
            &half(Some(ListenStart::AutoAdvance), 1_000, 20_000, 20_000),
            2,
            true
        )
        .is_empty());
    let out = single(t.on_plan(&[row_in("a", 1, "q2", 0)], 3));
    assert_eq!(SmartOutcomeKind::Skipped, out.kind);
    assert_eq!("q", out.queue);
}

#[test]
fn a_listen_of_a_track_that_never_started_from_the_plan_is_not_its_outcome() {
    let mut t = SmartOutcomeTracker::default();
    t.on_plan(&[row("a", 1)], 0);
    assert!(t.on_listen(&listen("a", false), 1, false).is_empty());
    assert_eq!(1, t.open_rows());
}

#[test]
fn a_served_row_taken_out_of_the_queue_is_removed() {
    let (a, c) = (a(), c());
    let mut t = SmartOutcomeTracker::default();
    t.on_plan(&[row("a", 1), row("b", 2)], 0);
    t.on_served(&a);
    // Served but not yet appended: the queue does not hold it yet, which is not a removal.
    assert!(t.on_snapshot(Some(&c), &ids(&[&c]), false, 1).is_empty());
    t.on_snapshot(Some(&c), &ids(&[&c, &a]), false, 2);
    let removed = single(t.on_snapshot(Some(&c), &ids(&[&c]), false, 3));
    assert_eq!(SmartOutcomeKind::Removed, removed.kind);
    assert_eq!("ka", removed.track);
}

#[test]
fn other_music_chosen_by_the_listener_replaces_what_waited() {
    let a = a();
    let other = TrackId::new("other");
    let mut t = SmartOutcomeTracker::default();
    t.on_plan(&[row("a", 1), row("b", 2), row("c", 3)], 0);
    t.on_served(&a);
    t.on_snapshot(Some(&a), &ids(&[&a]), false, 1);
    let out = t.on_snapshot(Some(&other), &ids(&[&other]), true, 2);
    assert_eq!(
        vec!["kb", "kc"],
        out.iter().map(|o| o.track.as_str()).collect::<Vec<_>>()
    );
    assert!(out.iter().all(|o| o.kind == SmartOutcomeKind::Replaced));
    // The track that was playing still gets its own outcome from its listen.
    assert_eq!(
        SmartOutcomeKind::Played,
        single(t.on_listen(&listen("a", false), 3, false)).kind
    );
}

#[test]
fn a_newer_plan_supersedes_what_was_never_served() {
    let a = a();
    let mut t = SmartOutcomeTracker::default();
    t.on_plan(&[row("a", 1), row("b", 2)], 0);
    t.on_served(&a);
    let out = t.on_plan(&[row_in("c", 1, "q", 1)], 1);
    assert_eq!(
        vec!["kb"],
        out.iter().map(|o| o.track.as_str()).collect::<Vec<_>>()
    );
    assert_eq!(SmartOutcomeKind::Unreached, single(out).kind);
    // A new queue drops the old queue's served rows that never started too.
    let next = t.on_plan(&[row_in("x", 1, "q2", 0)], 2);
    assert_eq!(
        HashSet::from(["ka", "kc"]),
        next.iter()
            .map(|o| o.track.as_str())
            .collect::<HashSet<_>>()
    );
}

#[test]
fn open_rows_are_bounded() {
    let mut t = SmartOutcomeTracker::new(10);
    let planned: Vec<_> = (1..=40).map(|it| row(&format!("t{it}"), it)).collect();
    t.on_plan(&planned, 0);
    assert_eq!(10, t.open_rows());
}

/// A store whose clear fails (the Kotlin test's `object : SmartLogStore by MemorySmartLogStore()`).
struct UnclearableStore(MemorySmartLogStore);

impl SmartLogStore for UnclearableStore {
    fn append(&mut self, text: &str) -> io::Result<()> {
        self.0.append(text)
    }

    fn size(&mut self) -> io::Result<u64> {
        self.0.size()
    }

    fn keep_tail(&mut self, max_bytes: u64) -> io::Result<()> {
        self.0.keep_tail(max_bytes)
    }

    fn for_each_line(&mut self, line: &mut dyn FnMut(&str)) -> io::Result<()> {
        self.0.for_each_line(line)
    }

    fn clear(&mut self) -> io::Result<()> {
        Err(io::Error::other("the file is still there"))
    }
}

#[test]
fn a_log_that_could_not_be_cleared_says_so() {
    // "Clear listening history" reported success while this log, which holds what was offered,
    // played and skipped, stayed on the device.
    let store = UnclearableStore(MemorySmartLogStore::new(false));
    assert!(SmartImpressionLog::new(store).clear().is_err());
}

/// A store whose file cannot be read past its first line.
struct HalfReadableStore(MemorySmartLogStore);

impl SmartLogStore for HalfReadableStore {
    fn append(&mut self, text: &str) -> io::Result<()> {
        self.0.append(text)
    }

    fn size(&mut self) -> io::Result<u64> {
        self.0.size()
    }

    fn keep_tail(&mut self, max_bytes: u64) -> io::Result<()> {
        self.0.keep_tail(max_bytes)
    }

    fn for_each_line(&mut self, line: &mut dyn FnMut(&str)) -> io::Result<()> {
        let mut lines = Vec::new();
        self.0.for_each_line(&mut |l| lines.push(l.to_owned()))?;
        line(&lines[0]);
        Err(io::Error::other("the drive went away"))
    }

    fn clear(&mut self) -> io::Result<()> {
        self.0.clear()
    }
}

#[test]
fn a_log_read_in_part_is_not_exported_as_the_whole() {
    let log = SmartImpressionLog::new(HalfReadableStore(MemorySmartLogStore::new(false)));
    log.record_impressions(&[impression(1), impression(2)]);
    let mut lines = 0;
    assert!(log.for_each_line(&mut |_| lines += 1).is_err());
    assert_eq!(lines, 1);
    assert!(export_text(&log).is_err());
}
