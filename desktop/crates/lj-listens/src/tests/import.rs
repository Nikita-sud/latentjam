// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: ListenBrainzImportTest.kt (ListenBrainzImportTest).

use std::collections::HashSet;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use lj_history::{ListenEvent, ListenOrigin, ListenStart, ListeningHistory, MemoryHistoryStore};
use lj_smart::TrackDescriptor;

use super::{history, ids, input, listen, plain, stored_zip, track};
use crate::importer::{ImportError, ImportReport, Importer, MAX_HISTORY_EVENTS};

const NOW: i64 = 1_800_000_000_000;

fn tracks() -> Vec<TrackDescriptor> {
    vec![
        track("t1", "Artist", "First", Some(200_000)),
        track("t2", "Artist", "Second", Some(240_000)),
        track("t3", "Other", "Third", None),
    ]
}

fn export(lines: &[String]) -> Vec<u8> {
    lines.join("\n").into_bytes()
}

fn import_into(
    history: &ListeningHistory<MemoryHistoryStore>,
    lines: &[String],
    max: usize,
) -> ImportReport {
    let tracks = tracks();
    let hidden = HashSet::new();
    let importer = Importer {
        max_history_events: max,
        ..Importer::new(&tracks, &hidden, NOW)
    };
    importer
        .import(history, input(export(lines), 4096), |_| Ok(()))
        .unwrap()
}

fn starts(history: &ListeningHistory<MemoryHistoryStore>) -> Vec<i64> {
    history
        .all_events()
        .unwrap()
        .iter()
        .map(|e| e.started_at_ms)
        .collect()
}

#[test]
fn imports_matched_listens_in_the_import_shape_and_counts_the_rest() {
    let history = history();
    let report = import_into(
        &history,
        &[
            plain(1_700_000_000, "Artist", "First"),
            plain(1_700_000_300, "artist", "Second (Remastered)"),
            plain(1_700_000_600, "Artist", "First"),
            plain(1_700_000_900, "Other", "Third"),
            plain(1_700_001_200, "Nobody", "Unknown"),
            // The same row twice in one export is one listen.
            plain(1_700_001_500, "Artist", "Second"),
            plain(1_700_001_500, "Artist", "Second"),
            // Far in the future: a broken clock, not a listen.
            plain(1_900_000_000, "Artist", "First"),
        ],
        MAX_HISTORY_EVENTS,
    );
    assert_eq!(8, report.listens_read);
    assert_eq!(5, report.imported);
    assert_eq!(3, report.songs);
    assert_eq!(1, report.not_in_library);
    assert_eq!(1, report.already_present);
    assert_eq!(1, report.unreadable);
    assert_eq!(0, report.over_limit);

    let events = history.all_events().unwrap();
    let mut sorted = starts(&history);
    sorted.sort_unstable();
    assert_eq!(sorted, starts(&history));
    assert_eq!(
        ListenEvent::new("t1", 1_700_000_000_000, 200_000, Some(200_000), true, false),
        *events[0]
    );
    // Exactly what the rest of the app reads as an import, and the line format keeps it.
    assert!(events.iter().all(|e| e.is_imported()
        && e.origin.is_none()
        && e.listened_ms.is_none()
        && !e.skipped
        && e.shuffle_mode.is_none()));
    for e in &events {
        assert_eq!(Some((**e).clone()), ListenEvent::parse(&e.serialize()));
    }
    let unknown_length = events.iter().find(|e| e.track_id.as_str() == "t3").unwrap();
    assert_eq!(0, unknown_length.played_ms);
    assert!(!unknown_length.completed);
}

#[test]
fn importing_the_same_export_again_adds_nothing() {
    let history = history();
    let lines = [
        plain(1_700_000_000, "Artist", "First"),
        plain(1_700_000_300, "Artist", "Second"),
    ];
    assert_eq!(
        2,
        import_into(&history, &lines, MAX_HISTORY_EVENTS).imported
    );
    let before = history.all_events().unwrap();
    let again = import_into(&history, &lines, MAX_HISTORY_EVENTS);
    assert_eq!(0, again.imported);
    assert_eq!(2, again.already_present);
    assert_eq!(before, history.all_events().unwrap());
}

#[test]
fn a_listen_near_a_play_recorded_in_the_app_is_that_play() {
    let history = history();
    let in_app = ListenEvent {
        listened_ms: Some(200_000),
        origin: Some(ListenOrigin::new(Some(ListenStart::UserPick), None, None)),
        ..ListenEvent::new(
            "t1",
            1_700_000_000_000 - 90_000,
            200_000,
            Some(200_000),
            true,
            false,
        )
    };
    history.record(in_app.clone()).unwrap();
    let report = import_into(
        &history,
        &[
            // 90 s after the in-app start: the same play, scrobbled.
            plain(1_700_000_000, "Artist", "First"),
            // 10 minutes later: a new listen.
            plain(1_700_000_600, "Artist", "First"),
            // Another track at the same moment is unaffected.
            plain(1_700_000_000, "Artist", "Second"),
        ],
        MAX_HISTORY_EVENTS,
    );
    assert_eq!(2, report.imported);
    assert_eq!(1, report.already_present);
    let events = history.all_events().unwrap();
    assert_eq!(3, events.len());
    assert_eq!(in_app, *events[0]);
}

#[test]
fn a_full_history_keeps_the_newest_imported_listens() {
    let history = history();
    let lines: Vec<String> = (0..10)
        .map(|i| plain(1_700_000_000 + i * 1_000, "Artist", "First"))
        .collect();
    let report = import_into(&history, &lines, 4);
    assert_eq!(4, report.imported);
    assert_eq!(6, report.over_limit);
    assert_eq!(
        (6..10)
            .map(|i| (1_700_000_000 + i * 1_000) * 1000)
            .collect::<Vec<i64>>(),
        starts(&history)
    );
}

#[test]
fn a_listen_already_credited_to_another_copy_of_the_song_is_not_added_again() {
    let history = history();
    let album = TrackDescriptor {
        album: Some("Album".into()),
        ..track("c1", "Artist", "Song", Some(200_000))
    };
    let compilation = TrackDescriptor {
        album: Some("Hits".into()),
        ..track("c2", "Artist", "Song", Some(200_000))
    };
    let line = export(&[listen(1_700_000_000, "Artist", "Song", Some("Hits"), None)]);
    let hidden = HashSet::new();
    let first_library = [album.clone()];
    let first = Importer::new(&first_library, &hidden, NOW)
        .import(&history, input(line.clone(), 4096), |_| Ok(()))
        .unwrap();
    assert_eq!(1, first.imported);
    // The compilation joins the library; the same listen now narrows to it by release.
    let both = [album, compilation];
    let again = Importer::new(&both, &hidden, NOW)
        .import(&history, input(line, 4096), |_| Ok(()))
        .unwrap();
    assert_eq!(0, again.imported);
    assert_eq!(1, again.already_present);
    assert_eq!(
        vec!["c1"],
        history
            .all_events()
            .unwrap()
            .iter()
            .map(|e| e.track_id.as_str().to_string())
            .collect::<Vec<_>>()
    );
}

#[test]
fn the_import_leaves_room_for_later_plays_and_a_no_op_reimport_still_works() {
    let history = history();
    let lines: Vec<String> = (0..120)
        .map(|i| plain(1_700_000_000 + i * 1_000, "Artist", "First"))
        .collect();
    // 100 allowed, 1/50 of it kept free.
    assert_eq!(98, import_into(&history, &lines, 100).imported);
    // Plays recorded later may pass the bound; importing again must not then fail.
    for i in 0..5 {
        history
            .record(ListenEvent::new(
                "t2",
                NOW + i,
                1,
                Some(240_000),
                false,
                true,
            ))
            .unwrap();
    }
    let again = import_into(&history, &lines, 100);
    assert_eq!(0, again.imported);
    assert_eq!(103, history.all_events().unwrap().len());
}

#[test]
fn an_empty_library_is_reported_rather_than_importing_nothing() {
    let hidden = HashSet::new();
    let result = Importer::new(&[], &hidden, NOW).import(
        &history(),
        input(plain(1_700_000_000, "Artist", "First").into_bytes(), 4096),
        |_| Ok(()),
    );
    assert!(matches!(result, Err(ImportError::LibraryEmpty)));
}

/// A source that notes when it is closed (dropped).
struct Closing {
    inner: super::Chunked,
    closed: Arc<AtomicBool>,
}

impl Read for Closing {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        assert!(!self.closed.load(Ordering::SeqCst));
        self.inner.read(buffer)
    }
}

impl Drop for Closing {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

#[test]
fn the_source_is_closed_after_the_import() {
    let closed = Arc::new(AtomicBool::new(false));
    let source = Closing {
        inner: input(
            plain(1_700_000_000, "Artist", "First").into_bytes(),
            usize::MAX,
        ),
        closed: closed.clone(),
    };
    let tracks = tracks();
    let hidden = HashSet::new();
    Importer::new(&tracks, &hidden, NOW)
        .import(&history(), source, |_| Ok(()))
        .unwrap();
    assert!(closed.load(Ordering::SeqCst));
}

#[test]
fn a_zip_export_goes_through_the_same_entry_point() {
    let history = history();
    let first = plain(1_700_000_000, "Artist", "First");
    let second = plain(1_702_000_000, "Artist", "Second");
    let zip = stored_zip(&[
        ("user.json", "{\"user_name\": \"someone\"}"),
        ("listens/2023/11.jsonl", &first),
        ("listens/2023/12.jsonl", &second),
    ]);
    let tracks = tracks();
    let hidden = HashSet::new();
    let report = Importer::new(&tracks, &hidden, NOW)
        .import(&history, input(zip, 13), |_| Ok(()))
        .unwrap();
    assert_eq!(2, report.imported);
    assert_eq!(
        vec!["t1", "t2"],
        history
            .all_events()
            .unwrap()
            .iter()
            .map(|e| e.track_id.as_str().to_string())
            .collect::<Vec<_>>()
    );
}

#[test]
fn an_imported_listen_goes_to_the_copy_the_library_shows() {
    let history = history();
    let copies = [
        track("a", "Band", "Song", Some(200_000)),
        track("b", "Band", "Song", Some(200_000)),
    ];
    let hidden = ids(&["a"]);
    let report = Importer::new(&copies, &hidden, NOW)
        .import(
            &history,
            input(plain(1_700_000_000, "Band", "Song").into_bytes(), 4096),
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(1, report.imported);
    assert_eq!(
        vec!["b"],
        history
            .all_events()
            .unwrap()
            .iter()
            .map(|e| e.track_id.as_str().to_string())
            .collect::<Vec<_>>()
    );
}

/// A store whose every write checks that `lock` is held meanwhile (by the import's write lock).
struct Guarded {
    inner: MemoryHistoryStore,
    lock: &'static std::sync::Mutex<()>,
}

impl Guarded {
    fn check(&self) {
        assert!(
            matches!(
                self.lock.try_lock(),
                Err(std::sync::TryLockError::WouldBlock)
            ),
            "the history is written without its write lock"
        );
    }
}

impl lj_history::HistoryStore for Guarded {
    fn append(&mut self, line: &str) -> io::Result<()> {
        self.check();
        self.inner.append(line)
    }

    fn read_each(&mut self, consume: &mut dyn FnMut(&str)) -> io::Result<()> {
        self.inner.read_each(consume)
    }

    fn replace_all(&mut self, lines: &mut dyn Iterator<Item = String>) -> io::Result<()> {
        self.check();
        self.inner.replace_all(lines)
    }

    fn clear(&mut self) -> io::Result<()> {
        self.check();
        self.inner.clear()
    }
}

fn two_listens() -> Vec<u8> {
    export(&[
        plain(1_700_000_000, "Artist", "First"),
        plain(1_700_000_300, "Artist", "Second"),
    ])
}

#[test]
fn an_import_whose_write_lock_is_held_elsewhere_writes_nothing_and_says_so() {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let stored = ListenEvent::new("t3", 1_600_000_000_000, 1_000, None, false, false).serialize();
    let store = MemoryHistoryStore::new(vec![stored.clone()]);
    let lines = store.lines.clone();
    let history = ListeningHistory::new(store);
    let tracks = tracks();
    let hidden = HashSet::new();
    let asked = std::cell::Cell::new(0);
    let try_lock = || {
        asked.set(asked.get() + 1);
        LOCK.try_lock()
            .ok()
            .map(|guard| Box::new(guard) as Box<dyn std::any::Any>)
    };
    let importer = Importer {
        write_lock: &try_lock,
        ..Importer::new(&tracks, &hidden, NOW)
    };
    let (held, release) = std::sync::mpsc::channel::<()>();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let result = std::thread::scope(|scope| {
        // Another holder (a restore) holds the lock while the import comes to its write.
        scope.spawn(move || {
            let _guard = LOCK.lock().unwrap();
            go.send(()).unwrap();
            let _ = release.recv();
        });
        wait.recv().unwrap();
        let result = importer.import(&history, input(two_listens(), 4096), |_| Ok(()));
        held.send(()).unwrap();
        result
    });
    assert!(matches!(result, Err(ImportError::Busy)), "{result:?}");
    assert_eq!(1, asked.get(), "the write asked for the lock once");
    // Not a line of it: the log is as it was, on disk and in memory.
    assert_eq!(vec![stored], *lines.lock().unwrap());
    assert_eq!(1, history.all_events().unwrap().len());
    // Let go, the same import is made whole.
    let report = importer
        .import(&history, input(two_listens(), 4096), |_| Ok(()))
        .unwrap();
    assert_eq!(2, report.imported);
    assert_eq!(3, history.all_events().unwrap().len());
}

#[test]
fn an_import_writes_the_history_holding_its_write_lock_and_lets_it_go() {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let history = ListeningHistory::new(Guarded {
        inner: MemoryHistoryStore::new(Vec::new()),
        lock: &LOCK,
    });
    let tracks = tracks();
    let hidden = HashSet::new();
    let take = || {
        Some(Box::new(
            LOCK.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        ) as Box<dyn std::any::Any>)
    };
    let importer = Importer {
        write_lock: &take,
        ..Importer::new(&tracks, &hidden, NOW)
    };
    let report = importer
        .import(&history, input(two_listens(), 4096), |_| {
            // Not while the export is read.
            assert!(LOCK.try_lock().is_ok(), "held while reading");
            Ok(())
        })
        .unwrap();
    assert_eq!(2, report.imported);
    assert_eq!(2, history.all_events().unwrap().len());
    assert!(LOCK.try_lock().is_ok(), "let go after the write");
}
