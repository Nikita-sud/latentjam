// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A second writer of the listening history behind the history's back (a second copy of the
//! program on a data folder whose lock the system cannot keep): what it adds survives every
//! rewrite, and rewrites never share a temporary file.

use std::collections::HashSet;
use std::fs;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use lj_history::files::{self, FileHistoryStore};
use lj_history::history::{HistoryStore, ListeningHistory};
use lj_history::types::{ListenEvent, TrackId};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "lj-history-other-writer-{}-{}-{}",
            std::process::id(),
            name,
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }

    fn log(&self) -> PathBuf {
        self.0.join(files::names::LISTENING_HISTORY)
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn listen(track: &str, at: i64) -> ListenEvent {
    ListenEvent::new(
        track,
        1_700_000_000_000 + at,
        60_000,
        Some(200_000),
        false,
        false,
    )
}

fn seeded(dir: &TempDir, events: &[ListenEvent]) -> ListeningHistory<FileHistoryStore> {
    let mut seed = FileHistoryStore::new(dir.log());
    for event in events {
        seed.append(&event.serialize()).unwrap();
    }
    ListeningHistory::new(FileHistoryStore::new(dir.log()))
}

/// The other copy: a store of its own on the same file.
fn other_appends(path: &Path, lines: &[String]) {
    let mut other = FileHistoryStore::new(path);
    for line in lines {
        other.append(line).unwrap();
    }
}

fn on_disk(path: &Path) -> Vec<String> {
    files::read_lines(path).unwrap()
}

fn tracks(events: &[Arc<ListenEvent>]) -> Vec<String> {
    events
        .iter()
        .map(|e| e.track_id.as_str().to_owned())
        .collect()
}

#[test]
fn listens_another_writer_appended_survive_a_merge_and_the_merge_is_computed_again() {
    let dir = TempDir::new("merge");
    let history = seeded(&dir, &[listen("a", 0), listen("copy", 1)]);
    assert_eq!(2, history.all_events().unwrap().len());
    // Behind the history's back: a listen of the copy, one of another song, and a line no build
    // here reads.
    other_appends(
        &dir.log(),
        &[
            listen("copy", 2).serialize(),
            listen("b", 3).serialize(),
            "v99|a later build's line".to_owned(),
        ],
    );
    let mut calls = 0;
    let moved = history
        .merge(&[], usize::MAX, |existing, _| {
            calls += 1;
            Some(
                existing
                    .iter()
                    .map(|e| {
                        if e.track_id.as_str() == "copy" {
                            Arc::new(ListenEvent {
                                track_id: TrackId::new("kept"),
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
    assert_eq!(
        2, calls,
        "computed once on the stale copy, again on the log as it is"
    );
    assert_eq!(4, moved);
    let expected = vec!["a", "kept", "kept", "b"];
    assert_eq!(expected, tracks(&history.all_events().unwrap()));
    let lines = on_disk(&dir.log());
    assert_eq!(
        "v99|a later build's line", lines[0],
        "the unread line is kept first"
    );
    let reloaded = ListeningHistory::new(FileHistoryStore::new(dir.log()));
    assert_eq!(expected, tracks(&reloaded.all_events().unwrap()));
    assert_eq!(vec![files::names::LISTENING_HISTORY], dir.names());
}

#[test]
fn moving_listens_counts_the_ones_another_writer_added() {
    let dir = TempDir::new("move");
    let history = seeded(&dir, &[listen("copy", 0)]);
    history.all_events().unwrap();
    other_appends(&dir.log(), &[listen("copy", 1).serialize()]);
    let from = HashSet::from([TrackId::new("copy")]);
    assert_eq!(
        2,
        history.move_listens(&from, &TrackId::new("kept")).unwrap()
    );
    let reloaded = ListeningHistory::new(FileHistoryStore::new(dir.log()));
    assert_eq!(
        vec!["kept", "kept"],
        tracks(&reloaded.all_events().unwrap())
    );
}

#[test]
fn a_replace_keeps_the_line_another_writer_added_that_this_build_cannot_read() {
    let dir = TempDir::new("replace");
    let history = seeded(&dir, &[listen("a", 0)]);
    history.all_events().unwrap();
    other_appends(&dir.log(), &["v99|later".to_owned()]);
    let told = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&told);
    history.watch(Box::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        true
    }));
    history.replace(vec![listen("r", 5)]).unwrap();
    assert_eq!(1, told.load(Ordering::SeqCst));
    assert_eq!(
        vec!["v99|later".to_owned(), listen("r", 5).serialize()],
        on_disk(&dir.log())
    );
}

#[test]
fn a_log_another_writer_replaced_is_read_again_before_the_rewrite() {
    let dir = TempDir::new("replaced");
    let history = seeded(&dir, &[listen("a", 0), listen("b", 1), listen("c", 2)]);
    history.all_events().unwrap();
    // The other copy merges its own way: one listen fewer, a new file renamed over the log.
    let other = ListeningHistory::new(FileHistoryStore::new(dir.log()));
    other
        .merge(&[], usize::MAX, |existing, _| {
            Some(existing.iter().skip(1).cloned().collect())
        })
        .unwrap();
    other.record(listen("d", 3)).unwrap();
    let mut calls = 0;
    history
        .merge(&[], usize::MAX, |existing, _| {
            calls += 1;
            let mut all = existing.to_vec();
            all.push(Arc::new(listen("e", 4)));
            Some(all)
        })
        .unwrap();
    assert_eq!(2, calls);
    let reloaded = ListeningHistory::new(FileHistoryStore::new(dir.log()));
    assert_eq!(
        vec!["b", "c", "d", "e"],
        tracks(&reloaded.all_events().unwrap())
    );
}

#[test]
fn an_edit_in_place_that_keeps_the_length_and_the_time_is_seen_at_the_end_of_the_file() {
    let dir = TempDir::new("in-place");
    let history = seeded(&dir, &[listen("aaaa", 0), listen("bbbb", 1)]);
    history.all_events().unwrap();
    let path = dir.log();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let bytes = fs::read(&path).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    // "bbbb" is hex 62626262; "cccc" 63636363: same length.
    let edited = text.replacen("62626262", "63636363", 1);
    assert_ne!(text, edited);
    let mut file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.seek(SeekFrom::Start(0)).unwrap();
    file.write_all(edited.as_bytes()).unwrap();
    // As a file system with a coarse clock would leave it.
    file.set_modified(modified).unwrap();
    drop(file);
    let mut calls = 0;
    history
        .merge(&[], usize::MAX, |existing, _| {
            calls += 1;
            Some(existing.to_vec())
        })
        .unwrap();
    assert_eq!(2, calls);
    let reloaded = ListeningHistory::new(FileHistoryStore::new(dir.log()));
    assert_eq!(
        vec!["aaaa", "cccc"],
        tracks(&reloaded.all_events().unwrap())
    );
}

#[test]
fn the_history_s_own_appends_and_rewrites_cause_no_second_read() {
    let dir = TempDir::new("own");
    let history = ListeningHistory::new(FileHistoryStore::new(dir.log()));
    for at in 0..5 {
        history.record(listen("a", at)).unwrap();
    }
    let mut calls = 0;
    for round in 0..3 {
        history
            .merge(&[], usize::MAX, |existing, _| {
                calls += 1;
                let mut all = existing.to_vec();
                all.push(Arc::new(listen("m", 10 + round)));
                Some(all)
            })
            .unwrap();
        history.record(listen("a", 20 + round)).unwrap();
    }
    history.replace(vec![listen("r", 0)]).unwrap();
    history.record(listen("r", 1)).unwrap();
    history
        .move_listens(&HashSet::from([TrackId::new("r")]), &TrackId::new("s"))
        .unwrap();
    assert_eq!(3, calls, "each merge computed once");
    assert_eq!(
        vec!["s", "s"],
        tracks(
            &ListeningHistory::new(FileHistoryStore::new(dir.log()))
                .all_events()
                .unwrap()
        )
    );
    // A torn tail ended by the next append is the history's own line too.
    let mut file = fs::OpenOptions::new().append(true).open(dir.log()).unwrap();
    file.write_all(b"v3|torn").unwrap();
    drop(file);
    let torn = ListeningHistory::new(FileHistoryStore::new(dir.log()));
    torn.all_events().unwrap();
    torn.record(listen("t", 2)).unwrap();
    let mut calls = 0;
    torn.merge(&[], usize::MAX, |existing, _| {
        calls += 1;
        Some(existing.to_vec())
    })
    .unwrap();
    assert_eq!(1, calls);
}

#[test]
fn a_log_that_keeps_changing_is_not_written_and_loses_nothing() {
    let dir = TempDir::new("keeps-changing");
    let history = seeded(&dir, &[listen("a", 0)]);
    history.all_events().unwrap();
    let path = dir.log();
    let mut calls = 0;
    let result = history.merge(&[], usize::MAX, |existing, _| {
        calls += 1;
        // Each time the other copy adds a listen before the rewrite lands.
        other_appends(&path, &[listen("other", calls).serialize()]);
        Some(
            existing
                .iter()
                .map(|e| {
                    Arc::new(ListenEvent {
                        track_id: TrackId::new("x"),
                        ..(**e).clone()
                    })
                })
                .collect(),
        )
    });
    assert!(result.is_err(), "{result:?}");
    let reloaded = ListeningHistory::new(FileHistoryStore::new(dir.log()));
    let on_disk = tracks(&reloaded.all_events().unwrap());
    assert_eq!("a", on_disk[0], "nothing was rewritten");
    assert_eq!(
        calls as usize + 1,
        on_disk.len(),
        "every listen the other copy added is there"
    );
    assert_eq!(vec![files::names::LISTENING_HISTORY], dir.names());
}

#[test]
fn two_rewrites_at_once_each_have_a_temporary_file_of_their_own() {
    let dir = TempDir::new("two-rewrites");
    let path = dir.log();
    fs::write(&path, b"old\n").unwrap();
    files::atomic_replace(&path, |outer| {
        outer.write_all(b"outer, first half\n")?;
        outer.flush()?;
        // A second rewrite of the same file starts and ends while the first is half written.
        files::atomic_replace(&path, |inner| inner.write_all(b"inner\n"))?;
        assert_eq!(b"inner\n".to_vec(), fs::read(&path).unwrap());
        outer.write_all(b"outer, second half\n")
    })
    .unwrap();
    assert_eq!(
        b"outer, first half\nouter, second half\n".to_vec(),
        fs::read(&path).unwrap(),
        "the first rewrite's file is whole: the second never wrote into it"
    );
    assert_eq!(vec![files::names::LISTENING_HISTORY], dir.names());
}

#[test]
fn a_rewrite_that_fails_midway_leaves_the_old_log_and_what_is_known_of_it() {
    let dir = TempDir::new("fails");
    let history = seeded(&dir, &[listen("a", 0), listen("b", 1)]);
    history.all_events().unwrap();
    let before = fs::read(dir.log()).unwrap();
    // A replacement too long for the limit is refused before the store is touched; a rewrite
    // whose writing fails (a full disk) leaves the old file and no temporary one.
    assert!(history
        .merge(&[], 1, |existing, _| Some(existing.to_vec()))
        .is_err());
    assert!(files::atomic_replace(&dir.log(), |w| {
        w.write_all(b"half")?;
        Err(std::io::Error::other("disk full"))
    })
    .is_err());
    assert_eq!(before, fs::read(dir.log()).unwrap());
    assert_eq!(vec![files::names::LISTENING_HISTORY], dir.names());
    // The history still knows the log as it is: the next rewrite needs no second read.
    let mut calls = 0;
    history
        .merge(&[], usize::MAX, |existing, _| {
            calls += 1;
            Some(existing.iter().rev().cloned().collect())
        })
        .unwrap();
    assert_eq!(1, calls);
}
