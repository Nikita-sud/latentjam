// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Lines this build cannot read, and the fields of a newer format it does not know, survive every
//! rewrite of the listening log and of `favorite_times.txt`: a downgrade, a backup from a newer
//! phone or a hand-edited line never loses what was there.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use lj_history::favorite_times::FavoriteTimes;
use lj_history::files::{FileHistoryStore, MemoryLinesStore};
use lj_history::{ListenEvent, ListeningHistory, MemoryHistoryStore, TrackId};

fn listen(id: &str, started_at: i64) -> ListenEvent {
    ListenEvent::new(id, started_at, 60_000, Some(200_000), false, false)
        .with_shuffle_mode("OFF")
        .with_listened_ms(60_000)
}

/// A v7 line: the fourteen fields of v5, no place this build can read, and one it does not know.
fn newer_line(id_hex: &str, started_at: i64) -> String {
    format!("v7|{id_hex}|{started_at}|60000|200000|1|0|4f4646|60000|USER_PICK||||1|tail-a|tail-b")
}

const GARBAGE: &str = "garbage|line";
const FUTURE: &str = "v9|future|format|x|x|x|x|x";

fn memory(lines: Vec<String>) -> MemoryHistoryStore {
    MemoryHistoryStore::new(lines)
}

#[test]
fn lines_this_build_cannot_read_survive_a_merge_and_go_first() {
    let store = memory(vec![
        listen("a", 1_000).serialize(),
        GARBAGE.to_owned(),
        listen("b", 2_000).serialize(),
        FUTURE.to_owned(),
    ]);
    let history = ListeningHistory::new(store.clone());
    assert_eq!(2, history.all_events().unwrap().len());
    let added = Arc::new(listen("c", 3_000));
    history
        .merge(&[added], usize::MAX, |existing, imported| {
            Some(existing.iter().chain(imported).cloned().collect())
        })
        .unwrap();
    assert_eq!(
        vec![
            GARBAGE.to_owned(),
            FUTURE.to_owned(),
            listen("a", 1_000).serialize(),
            listen("b", 2_000).serialize(),
            listen("c", 3_000).serialize(),
        ],
        store.snapshot()
    );
    // Read again, the kept lines are still no listens and are kept again.
    let again = ListeningHistory::new(store.clone());
    assert_eq!(3, again.all_events().unwrap().len());
    again.replace(vec![listen("z", 9_000)]).unwrap();
    assert_eq!(
        vec![
            GARBAGE.to_owned(),
            FUTURE.to_owned(),
            listen("z", 9_000).serialize()
        ],
        store.snapshot()
    );
}

#[test]
fn a_move_of_listens_keeps_the_unread_lines() {
    let store = memory(vec![
        GARBAGE.to_owned(),
        listen("a", 1_000).serialize(),
        listen("b", 2_000).serialize(),
    ]);
    let history = ListeningHistory::new(store.clone());
    let from: HashSet<TrackId> = [TrackId::new("a")].into_iter().collect();
    assert_eq!(1, history.move_listens(&from, &TrackId::new("b")).unwrap());
    assert_eq!(
        vec![
            GARBAGE.to_owned(),
            listen("b", 1_000).serialize(),
            listen("b", 2_000).serialize(),
        ],
        store.snapshot()
    );
}

#[test]
fn a_newer_line_is_written_back_verbatim_while_its_listen_is_unchanged() {
    let newer = newer_line("61", 1_000);
    let store = memory(vec![newer.clone(), listen("b", 2_000).serialize()]);
    let history = ListeningHistory::new(store.clone());
    assert_eq!(2, history.all_events().unwrap().len());
    // Kept as it is (the same shared listen) ...
    history
        .merge(&[Arc::new(listen("c", 3_000))], usize::MAX, |e, i| {
            Some(e.iter().chain(i).cloned().collect())
        })
        .unwrap();
    assert_eq!(newer, store.snapshot()[0]);
    // ... or built again equal to what was read.
    history
        .merge(&[], usize::MAX, |existing, _| {
            Some(existing.iter().map(|e| Arc::new((**e).clone())).collect())
        })
        .unwrap();
    assert_eq!(newer, store.snapshot()[0]);
    assert_eq!(3, store.snapshot().len());
    // A fresh read sees the line as before.
    let again = ListeningHistory::new(store.clone());
    assert_eq!(
        TrackId::new("a"),
        again.all_events().unwrap()[0].track_id,
        "the known fields are read from it again"
    );
}

#[test]
fn a_newer_line_stands_for_its_listen_brought_back_without_the_place_it_was_left_at() {
    let newer = "v7|61|1000|60000|200000|1|0|4f4646|60000|USER_PICK||||1|40000|tail".to_owned();
    let store = memory(vec![newer.clone()]);
    let history = ListeningHistory::new(store.clone());
    let read = history.all_events().unwrap();
    assert_eq!(Some(40_000), read[0].left_at_ms);
    // As a backup holds it.
    let without = ListenEvent {
        left_at_ms: None,
        ..(*read[0]).clone()
    };
    history.replace(vec![without]).unwrap();
    assert_eq!(vec![newer], store.snapshot());
    // Another place is another listen's.
    let elsewhere = ListenEvent {
        left_at_ms: Some(30_000),
        ..(*read[0]).clone()
    };
    history.reload();
    history.replace(vec![elsewhere.clone()]).unwrap();
    assert_eq!(vec![elsewhere.serialize()], store.snapshot());
}

#[test]
fn a_moved_newer_listen_keeps_its_unknown_fields_and_changes_only_its_track() {
    let store = memory(vec![
        newer_line("61", 1_000),
        listen("b", 2_000).serialize(),
    ]);
    let history = ListeningHistory::new(store.clone());
    let from: HashSet<TrackId> = [TrackId::new("a")].into_iter().collect();
    assert_eq!(1, history.move_listens(&from, &TrackId::new("b")).unwrap());
    assert_eq!(newer_line("62", 1_000), store.snapshot()[0]);
    // Moved back by a rewrite that builds the listen anew (the duplicates merge's undo).
    let from: HashSet<TrackId> = [TrackId::new("b")].into_iter().collect();
    history
        .merge(&[], usize::MAX, |existing, _| {
            Some(
                existing
                    .iter()
                    .map(|e| {
                        if e.started_at_ms == 1_000 && from.contains(&e.track_id) {
                            Arc::new(ListenEvent {
                                track_id: TrackId::new("a"),
                                ..(**e).clone()
                            })
                        } else {
                            Arc::clone(e)
                        }
                    })
                    .collect(),
            )
        })
        .unwrap();
    assert_eq!(newer_line("61", 1_000), store.snapshot()[0]);
}

#[test]
fn a_newer_listen_the_operation_removes_is_gone_and_a_changed_one_is_written_anew() {
    let store = memory(vec![
        newer_line("61", 1_000),
        newer_line("62", 2_000),
        listen("c", 3_000).serialize(),
    ]);
    let history = ListeningHistory::new(store.clone());
    history
        .merge(&[], usize::MAX, |existing, _| {
            Some(
                existing
                    .iter()
                    .filter(|e| e.track_id != TrackId::new("a"))
                    .map(|e| {
                        if e.track_id == TrackId::new("b") {
                            Arc::new(ListenEvent {
                                played_ms: 1,
                                ..(**e).clone()
                            })
                        } else {
                            Arc::clone(e)
                        }
                    })
                    .collect(),
            )
        })
        .unwrap();
    let lines = store.snapshot();
    assert_eq!(2, lines.len());
    assert!(lines[0].starts_with("v5|62|2000|1|"), "{}", lines[0]);
}

#[test]
fn recording_after_a_rewrite_appends_after_everything_kept() {
    let store = memory(vec![GARBAGE.to_owned(), newer_line("61", 1_000)]);
    let history = ListeningHistory::new(store.clone());
    history.replace(vec![listen("b", 2_000)]).unwrap();
    history.record(listen("c", 3_000)).unwrap();
    assert_eq!(
        vec![
            GARBAGE.to_owned(),
            listen("b", 2_000).serialize(),
            listen("c", 3_000).serialize(),
        ],
        store.snapshot()
    );
    history.reload();
    assert_eq!(2, history.all_events().unwrap().len());
}

#[test]
fn clearing_the_history_removes_the_kept_lines_too() {
    let store = memory(vec![GARBAGE.to_owned(), newer_line("61", 1_000)]);
    let history = ListeningHistory::new(store.clone());
    history.clear().unwrap();
    history.record(listen("c", 3_000)).unwrap();
    assert_eq!(vec![listen("c", 3_000).serialize()], store.snapshot());
}

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TestDir(PathBuf);

impl TestDir {
    fn new(test: &str) -> Self {
        let unique = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "lj-history-kept-lines-{}-{test}-{unique}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        TestDir(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_torn_tail_is_kept_as_a_whole_line_and_appending_still_works() {
    let dir = TestDir::new("torn");
    let path = dir.0.join("listening_history.log");
    let torn = "v3|61|5000|12";
    fs::write(&path, format!("{}\n{torn}", listen("a", 1_000).serialize())).unwrap();
    let history = ListeningHistory::new(FileHistoryStore::new(&path));
    // Appended after the fragment, on a line of its own.
    history.record(listen("b", 2_000)).unwrap();
    assert_eq!(
        format!(
            "{}\n{torn}\n{}\n",
            listen("a", 1_000).serialize(),
            listen("b", 2_000).serialize()
        ),
        fs::read_to_string(&path).unwrap()
    );
    // A rewrite keeps the fragment, first and whole.
    let from: HashSet<TrackId> = [TrackId::new("a")].into_iter().collect();
    history.move_listens(&from, &TrackId::new("c")).unwrap();
    history.record(listen("d", 3_000)).unwrap();
    assert_eq!(
        format!(
            "{torn}\n{}\n{}\n{}\n",
            listen("c", 1_000).serialize(),
            listen("b", 2_000).serialize(),
            listen("d", 3_000).serialize()
        ),
        fs::read_to_string(&path).unwrap()
    );
    let again = ListeningHistory::new(FileHistoryStore::new(&path));
    assert_eq!(3, again.all_events().unwrap().len());
}

#[test]
fn heart_times_this_build_cannot_read_are_written_back() {
    let store = MemoryLinesStore::new(vec![
        "ft1|61|10".to_owned(),
        "ft2|62|20|something new".to_owned(),
        "ft1|zz|30".to_owned(),
        "ft1|63|thirty".to_owned(),
        String::new(),
    ]);
    let times = FavoriteTimes::new(store.clone());
    assert_eq!(1, times.all().len());
    times.update(&[TrackId::new("d")], &[], 40);
    assert_eq!(
        vec![
            "ft1|61|10".to_owned(),
            "ft1|64|40".to_owned(),
            "ft2|62|20|something new".to_owned(),
            "ft1|zz|30".to_owned(),
            "ft1|63|thirty".to_owned(),
        ],
        store.snapshot()
    );
    times.move_times(&[TrackId::new("a")], &TrackId::new("d"));
    times.update(&[], &[TrackId::new("a")], 50);
    assert_eq!(
        vec![
            "ft1|64|10".to_owned(),
            "ft2|62|20|something new".to_owned(),
            "ft1|zz|30".to_owned(),
            "ft1|63|thirty".to_owned(),
        ],
        store.snapshot()
    );
    times.clear();
    assert!(store.snapshot().is_empty());
}
