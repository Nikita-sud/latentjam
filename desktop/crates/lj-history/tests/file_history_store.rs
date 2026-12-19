// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `IosFileHistoryStoreTest.kt` against the desktop file stores, which follow the Android
//! file semantics: lines split at `\n`, `\r` and `\r\n`, malformed UTF-8 read as U+FFFD, and a torn
//! tail ended with `\n` before the next append. Each test owns a fresh directory under the system
//! temporary directory instead of the app's Application Support directory.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use lj_history::files::{names, FileHistoryStore, LinesFile, LinesStore};
use lj_history::{ListenEvent, ListeningHistory, TrackId};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// A directory of its own for one test, removed when dropped.
struct TestDir(PathBuf);

impl TestDir {
    fn new(test: &str) -> Self {
        let unique = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "lj-history-file-store-{}-{test}-{unique}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        TestDir(path)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn seed(&self, name: &str, bytes: &[u8]) {
        fs::write(self.path(name), bytes).unwrap();
    }

    fn seed_text(&self, name: &str, text: &str) {
        self.seed(name, text.as_bytes());
    }

    fn bytes_at(&self, name: &str) -> Vec<u8> {
        fs::read(self.path(name))
            .unwrap_or_else(|e| panic!("no file at {}: {e}", self.path(name).display()))
    }

    fn exists(&self, name: &str) -> bool {
        self.path(name).exists()
    }

    fn history_store(&self) -> FileHistoryStore {
        FileHistoryStore::in_directory(&self.0)
    }

    fn lines_file(&self, name: &str) -> LinesFile {
        LinesFile::new(self.path(name))
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// Hand-encoded fixtures, as in ListeningHistoryTest: hex("42") = 3432,
// hex("4343") = 34333433, hex("SMART") = 534d415254.
const FIRST_LINE: &str = "v3|3432|1|2||1|0|534d415254|2";
const RECORDED_LINE: &str = "v3|34333433|7|8||1|0|534d415254|9";

/// The event of [FIRST_LINE] without listenedMs: what a legacy event looks like. The optional
/// field is written empty (the number or nothing), not as a zero.
const FIRST_LINE_WITHOUT_LISTENED_MS: &str = "v3|3432|1|2||1|0|534d415254|";

const LOG: &str = names::LISTENING_HISTORY;

/// A line holding two bytes that can never appear in UTF-8: no app writer can produce it.
fn damaged_line() -> Vec<u8> {
    let mut bytes = b"v3|".to_vec();
    bytes.extend_from_slice(&[0xFF, 0xFE]);
    bytes.extend_from_slice(b"\n");
    bytes
}

/// Serializes to [RECORDED_LINE].
fn bare_event() -> ListenEvent {
    ListenEvent::new("4343", 7, 8, None, true, false)
        .with_shuffle_mode("SMART")
        .with_listened_ms(9)
}

fn concat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

#[test]
fn one_invalid_stretch_of_bytes_does_not_hide_the_intact_events_or_block_later_writes() {
    let dir = TestDir::new("one_invalid_stretch");
    let intact = format!("{FIRST_LINE}\n");
    // Damage the middle of the log while both neighbours stay perfectly parseable.
    dir.seed(
        LOG,
        &concat(&[intact.as_bytes(), &damaged_line(), intact.as_bytes()]),
    );

    let history = ListeningHistory::new(dir.history_store());
    // Both intact lines sit around the damage, so both are counted.
    assert_eq!(
        Some(2),
        history
            .stats()
            .unwrap()
            .get(&TrackId::new("42"))
            .map(|s| s.plays)
    );

    // Recording used to be impossible as well: the load threw before the append.
    history.record(bare_event()).unwrap();
    assert_eq!(
        Some(1),
        history
            .stats()
            .unwrap()
            .get(&TrackId::new("4343"))
            .map(|s| s.plays)
    );

    let recorded = format!("{RECORDED_LINE}\n");
    let expected = concat(&[
        intact.as_bytes(),
        &damaged_line(),
        intact.as_bytes(),
        recorded.as_bytes(),
    ]);
    assert_eq!(expected, dir.bytes_at(LOG));
}

#[test]
fn a_file_holding_nothing_but_damaged_bytes_still_loads_as_empty() {
    let dir = TestDir::new("only_damaged");
    dir.seed(LOG, &concat(&[&damaged_line(), &[0x80, 0x81]]));

    let history = ListeningHistory::new(dir.history_store());
    assert!(history.all_events().unwrap().is_empty());
}

#[test]
fn clear_removes_a_file_it_cannot_decode_and_keeps_working_afterwards() {
    let dir = TestDir::new("clear_damaged");
    dir.seed(LOG, &damaged_line());

    let history = ListeningHistory::new(dir.history_store());
    history.clear().unwrap();
    assert!(!dir.exists(LOG), "a damaged log must not survive a clear");

    // The next record starts a clean log.
    history.record(bare_event()).unwrap();
    assert_eq!(format!("{RECORDED_LINE}\n").into_bytes(), dir.bytes_at(LOG));
}

#[test]
fn a_listen_after_a_torn_tail_starts_on_a_line_of_its_own() {
    let dir = TestDir::new("torn_tail");
    // What a write cut short (a full disk, a power cut) leaves: a fragment with no line feed.
    let torn = "v3|3432|1|2";
    dir.seed_text(LOG, &format!("{FIRST_LINE}\n{torn}"));

    let history = ListeningHistory::new(dir.history_store());
    history.record(bare_event()).unwrap();

    // The fragment is closed first: glued to it, the new listen would be refused with it.
    assert_eq!(
        format!("{FIRST_LINE}\n{torn}\n{RECORDED_LINE}\n").into_bytes(),
        dir.bytes_at(LOG)
    );
    assert_eq!(
        Some(1),
        ListeningHistory::new(dir.history_store())
            .stats()
            .unwrap()
            .get(&TrackId::new("4343"))
            .map(|s| s.plays)
    );
}

#[test]
fn for_you_offers_after_a_torn_tail_start_on_a_line_of_their_own() {
    let dir = TestDir::new("foryou_torn_tail");
    dir.seed_text(names::FORYOU_IMPRESSIONS, "first\ntor");

    dir.lines_file(names::FORYOU_IMPRESSIONS)
        .append(&["second".to_owned(), "third".to_owned()])
        .unwrap();

    assert_eq!(
        vec!["first", "tor", "second", "third"],
        dir.lines_file(names::FORYOU_IMPRESSIONS).read().unwrap()
    );
}

#[test]
fn replace_rewrites_a_log_it_cannot_decode() {
    let dir = TestDir::new("replace_damaged");
    dir.seed(LOG, &damaged_line());

    ListeningHistory::new(dir.history_store())
        .replace(vec![
            ListenEvent::new("42", 1, 2, None, true, false).with_shuffle_mode("SMART")
        ])
        .unwrap();

    // The replacement carries no listenedMs, so its line ends with an empty last field. The
    // damaged line is no listen but is kept, first and as it was read (each byte that is not UTF-8
    // read as U+FFFD); the phone drops it here.
    assert_eq!(
        format!("v3|\u{FFFD}\u{FFFD}\n{FIRST_LINE_WITHOUT_LISTENED_MS}\n").into_bytes(),
        dir.bytes_at(LOG)
    );
}

#[test]
fn every_line_store_reads_past_an_undecodable_line() {
    let dir = TestDir::new("every_line_store");
    // One damaged line and one intact line. Each byte that can never appear in UTF-8 becomes its
    // own U+FFFD, and the damaged line still arrives instead of failing the whole read.
    let bytes = concat(&[&[0xFF, 0xFE], b"\nsmart\n"]);
    let damaged = "\u{FFFD}\u{FFFD}";

    dir.seed(names::SMART_EXCLUSIONS, &bytes);
    assert_eq!(
        vec![damaged, "smart"],
        dir.lines_file(names::SMART_EXCLUSIONS).read().unwrap()
    );

    dir.seed(names::FORYOU_IMPRESSIONS, &bytes);
    assert_eq!(
        vec![damaged, "smart"],
        dir.lines_file(names::FORYOU_IMPRESSIONS).read().unwrap()
    );

    dir.seed(names::FAVORITES, &bytes);
    assert_eq!(
        vec![damaged, "smart"],
        dir.lines_file(names::FAVORITES).read().unwrap()
    );
}
