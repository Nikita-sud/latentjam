// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `FavoriteTimesTest.kt`. Kotlin's `move` is `move_times` here; the simulated
//! `OutOfMemoryError` of a failing read is an `io::Error`.

use std::io;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;

use lj_history::favorite_times::FavoriteTimes;
use lj_history::files::{LinesStore, MemoryLinesStore};
use lj_history::linked::LinkedMap;
use lj_history::smart_log::{parse, serialize_favorite, SmartFavoriteEvent, SmartLogLine};
use lj_history::types::TrackId;

fn id(value: &str) -> TrackId {
    TrackId::new(value)
}

fn times_of(entries: &[(&str, i64)]) -> LinkedMap<TrackId, i64> {
    entries.iter().map(|(k, v)| (id(k), *v)).collect()
}

fn memory(lines: &[&str]) -> MemoryLinesStore {
    MemoryLinesStore::new(lines.iter().map(|s| s.to_string()).collect())
}

#[test]
fn hearts_keep_their_time_and_reload_from_the_file() {
    let store = MemoryLinesStore::default();
    let times = FavoriteTimes::new(store.clone());
    times.update(&[id("a"), id("b|é")], &[], 10);
    times.update(&[id("c")], &[id("a")], 20);
    assert_eq!(times_of(&[("b|é", 10), ("c", 20)]), times.all());
    assert_eq!(
        times_of(&[("b|é", 10), ("c", 20)]),
        FavoriteTimes::new(store).all()
    );
    assert_eq!(
        LinkedMap::new(),
        FavoriteTimes::new(memory(&["ft1|zz|1", "junk", "ft1|61|x"])).all()
    );
}

/// A store whose read always fails and whose writes land in [target].
struct Unreadable {
    target: MemoryLinesStore,
}

impl LinesStore for Unreadable {
    fn read(&mut self) -> io::Result<Vec<String>> {
        Err(io::Error::other("unreadable"))
    }

    fn write(&mut self, lines: &[String]) -> io::Result<()> {
        self.target.write(lines)
    }
}

#[test]
fn clearing_forgets_every_time_in_memory_and_in_the_file() {
    let store = MemoryLinesStore::default();
    let times = FavoriteTimes::new(store.clone());
    times.update(&[id("a"), id("b")], &[], 10);
    times.clear();
    assert_eq!(LinkedMap::new(), times.all());
    assert_eq!(Vec::<String>::new(), store.snapshot());
    assert_eq!(LinkedMap::new(), FavoriteTimes::new(store.clone()).all());
    // A heart given after the clear is timed again.
    times.update(&[id("c")], &[], 30);
    assert_eq!(
        times_of(&[("c", 30)]),
        FavoriteTimes::new(store.clone()).all()
    );
    // A file that could not be read is cleared all the same.
    let unread = FavoriteTimes::new(Unreadable {
        target: store.clone(),
    });
    unread.clear();
    assert_eq!(Vec::<String>::new(), store.snapshot());
}

/// Fails the first `fail_reads` reads, then reads [good]; writes land in [good].
struct FailingReads {
    fail_reads: Arc<AtomicI32>,
    good: MemoryLinesStore,
}

impl LinesStore for FailingReads {
    fn read(&mut self) -> io::Result<Vec<String>> {
        if self.fail_reads.fetch_sub(1, Ordering::SeqCst) > 0 {
            Err(io::Error::other("simulated"))
        } else {
            self.good.read()
        }
    }

    fn write(&mut self, lines: &[String]) -> io::Result<()> {
        self.good.write(lines)
    }
}

#[test]
fn a_read_that_throws_never_writes_over_the_stored_times() {
    let good = MemoryLinesStore::default();
    FavoriteTimes::new(good.clone()).update(&[id("a")], &[], 10);
    let stored = good.snapshot();
    let times = FavoriteTimes::new(FailingReads {
        fail_reads: Arc::new(AtomicI32::new(1)),
        good: good.clone(),
    });
    times.update(&[id("b")], &[], 20);
    assert_eq!(stored, good.snapshot());
    times.update(&[id("c")], &[], 30);
    assert_eq!(
        times_of(&[("a", 10), ("c", 30)]),
        FavoriteTimes::new(good).all()
    );
}

#[test]
fn heart_events_round_trip_in_the_smart_log() {
    let e = SmartFavoriteEvent {
        at_ms: 7,
        track: "0011223344556677".to_owned(),
        favourite: true,
    };
    assert_eq!(
        Some(SmartLogLine::Favorite(e.clone())),
        parse(&serialize_favorite(&e))
    );
    let off = SmartFavoriteEvent {
        favourite: false,
        ..e
    };
    assert_eq!(
        Some(SmartLogLine::Favorite(off.clone())),
        parse(&serialize_favorite(&off))
    );
}

#[test]
fn moving_a_favorite_preserves_its_heart_timestamp_and_keeps_timeless_hearts_timeless() {
    let store = MemoryLinesStore::default();
    let times = FavoriteTimes::new(store.clone());
    times.update(&[id("old_timed")], &[], 1_000);

    // Move a timed favourite: observer update later sees added=[new_timed], removed=[old_timed] at t=9_999.
    times.move_times(&[id("old_timed")], &id("new_timed"));
    times.update(&[id("new_timed")], &[id("old_timed")], 9_999);
    assert_eq!(times_of(&[("new_timed", 1_000)]), times.all());
    assert_eq!(
        times_of(&[("new_timed", 1_000)]),
        FavoriteTimes::new(store.clone()).all()
    );

    // Move a legacy timeless favourite (not in FavoriteTimes): observer update must not stamp it with nowMs.
    times.move_times(&[id("old_timeless")], &id("new_timeless"));
    times.update(&[id("new_timeless")], &[id("old_timeless")], 9_999);
    assert_eq!(times_of(&[("new_timed", 1_000)]), times.all());

    // If later unhearted and hearted anew, it gets the new timestamp normally.
    times.update(&[], &[id("new_timeless")], 10_000);
    times.update(&[id("new_timeless")], &[], 12_345);
    assert_eq!(
        times_of(&[("new_timed", 1_000), ("new_timeless", 12_345)]),
        times.all()
    );
}

#[test]
fn a_reload_reads_the_file_again_so_a_restored_file_is_not_written_over() {
    let store = memory(&["ft1|61|10"]);
    let times = FavoriteTimes::new(store.clone());
    assert_eq!(times_of(&[("a", 10)]), times.all());
    // Another writer (a backup restore) replaces the file while the copy above is held.
    store
        .clone()
        .write(&["ft1|62|5".to_string(), "ft9|later".to_string()])
        .unwrap();
    times.reload();
    times.update(&[id("c")], &[], 30);
    assert_eq!(times_of(&[("b", 5), ("c", 30)]), times.all());
    assert_eq!(
        vec!["ft1|62|5", "ft1|63|30", "ft9|later"],
        store.clone().read().unwrap()
    );
}

/// What a duplicate merge right after a restore did: the restore rewrote the times (it moved no
/// heart, so the window had no reason to read them again), and the merge's move of a time was
/// written from the copy read before the restore, over the restored times.
#[test]
fn a_change_without_a_reload_still_starts_from_the_file_as_it_is_now() {
    let store = memory(&["ft1|61|10", "ft1|62|20"]);
    let times = FavoriteTimes::new(store.clone());
    assert_eq!(times_of(&[("a", 10), ("b", 20)]), times.all());
    store
        .clone()
        .write(&[
            "ft1|61|1".to_string(),
            "ft1|62|2".to_string(),
            "ft9|later".to_string(),
        ])
        .unwrap();
    times.move_times(&[id("b")], &id("c")).unwrap();
    assert_eq!(
        vec!["ft1|61|1", "ft1|63|2", "ft9|later"],
        store.clone().read().unwrap()
    );
    // Two stores over one file, changing it in turn: each change keeps the other's.
    let other = FavoriteTimes::new(store.clone());
    times.update(&[id("d")], &[], 40);
    other.update(&[id("e")], &[id("a")], 50);
    times.update(&[id("f")], &[], 60);
    assert_eq!(
        times_of(&[("c", 2), ("d", 40), ("e", 50), ("f", 60)]),
        FavoriteTimes::new(store.clone()).all()
    );
    assert_eq!(times.all(), other.all());
}

#[test]
fn the_lines_read_and_written_as_the_store_does() {
    let lines = ["ft1|61|10", "", "garbage", "ft1|62|20", "ft1|61|30"];
    let (times, unread) =
        lj_history::favorite_times::read_lines(lines.iter().map(|l| l.to_string()));
    assert_eq!(times_of(&[("a", 30), ("b", 20)]), times);
    assert_eq!(vec!["garbage"], unread);
    assert_eq!(
        vec!["ft1|61|30", "ft1|62|20", "garbage"],
        lj_history::favorite_times::write_lines(&times, &unread)
    );
}
