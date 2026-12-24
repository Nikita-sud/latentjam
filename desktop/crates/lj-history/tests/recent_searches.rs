// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `RecentSearchesTest.kt`.
//!
//! Not ported: `aChangeCancelledDuringItsWriteLeavesTheListAndItsFileAgreeing` cancels the calling
//! coroutine while the store's write is suspended; a synchronous Rust call cannot be cancelled
//! between its write and its return.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use lj_history::files::{LinesStore, MemoryLinesStore};
use lj_history::recent_searches::{decode, encode, RecentSearches, DEFAULT_LIMIT};

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| s.to_string()).collect()
}

fn fake_store() -> MemoryLinesStore {
    MemoryLinesStore::new(Vec::new())
}

#[test]
fn newest_first_and_deduplicated_case_insensitively() {
    let searches = RecentSearches::new(fake_store());
    searches.record("peggy").unwrap();
    searches.record("aria").unwrap();
    searches.record("PEGGY").unwrap();
    assert_eq!(
        strings(&["PEGGY", "aria"]),
        searches.recent(DEFAULT_LIMIT).unwrap()
    );
}

#[test]
fn blank_queries_are_ignored() {
    let searches = RecentSearches::new(fake_store());
    searches.record("   ").unwrap();
    searches.record("").unwrap();
    assert!(searches.recent(DEFAULT_LIMIT).unwrap().is_empty());
}

#[test]
fn queries_are_trimmed() {
    let searches = RecentSearches::new(fake_store());
    searches.record("  modern  ").unwrap();
    assert_eq!(
        strings(&["modern"]),
        searches.recent(DEFAULT_LIMIT).unwrap()
    );
}

#[test]
fn cap_is_enforced_dropping_oldest() {
    let searches = RecentSearches::with_cap(fake_store(), 3);
    for it in ["a", "b", "c", "d"] {
        searches.record(it).unwrap();
    }
    assert_eq!(
        strings(&["d", "c", "b"]),
        searches.recent(DEFAULT_LIMIT).unwrap()
    );
}

#[test]
fn a_merge_keeps_this_devices_searches_ahead_of_the_imported_ones() {
    let searches = RecentSearches::with_cap(fake_store(), 3);
    searches.record("older here").unwrap();
    searches.record("newest here").unwrap();

    searches
        .merge(&strings(&[
            "from a backup",
            "Newest Here",
            "another from a backup",
        ]))
        .unwrap();

    // What was typed on this device is the more recent; the imported fill what room is left.
    assert_eq!(
        strings(&["newest here", "older here", "from a backup"]),
        searches.recent(i32::MAX as usize).unwrap()
    );
}

#[test]
fn remove_forgets_one_query() {
    let searches = RecentSearches::new(fake_store());
    searches.record("aria").unwrap();
    searches.record("modern").unwrap();
    searches.remove("ARIA").unwrap();
    assert_eq!(
        strings(&["modern"]),
        searches.recent(DEFAULT_LIMIT).unwrap()
    );
}

#[test]
fn survives_reload_through_the_store() {
    let store = fake_store();
    RecentSearches::new(store.clone()).record("nunta").unwrap();
    assert_eq!(
        strings(&["nunta"]),
        RecentSearches::new(store).recent(DEFAULT_LIMIT).unwrap()
    );
}

#[test]
fn clear_empties_the_list() {
    let store = fake_store();
    let searches = RecentSearches::new(store.clone());
    searches.record("aria").unwrap();
    searches.clear().unwrap();
    assert!(searches.recent(DEFAULT_LIMIT).unwrap().is_empty());
    assert!(store.snapshot().is_empty());
}

/// Reads `aria`; refuses writes while `fail_writes` is set.
struct FailingWrites {
    fail_writes: Arc<AtomicBool>,
}

impl LinesStore for FailingWrites {
    fn read(&mut self) -> io::Result<Vec<String>> {
        Ok(strings(&["aria"]))
    }

    fn write(&mut self, _queries: &[String]) -> io::Result<()> {
        if self.fail_writes.load(Ordering::SeqCst) {
            Err(io::Error::other("disk failure"))
        } else {
            Ok(())
        }
    }
}

#[test]
fn clear_keeps_in_memory_queries_when_persistence_fails() {
    let searches = RecentSearches::new(FailingWrites {
        fail_writes: Arc::new(AtomicBool::new(true)),
    });

    assert!(searches.clear().is_err());
    assert_eq!(strings(&["aria"]), searches.recent(DEFAULT_LIMIT).unwrap());
}

#[test]
fn failed_record_does_not_publish_an_undurable_query() {
    let fail_writes = Arc::new(AtomicBool::new(false));
    let searches = RecentSearches::new(FailingWrites {
        fail_writes: fail_writes.clone(),
    });
    assert_eq!(strings(&["aria"]), searches.recent(DEFAULT_LIMIT).unwrap());
    fail_writes.store(true, Ordering::SeqCst);

    assert!(searches.record("modern").is_err());
    assert_eq!(strings(&["aria"]), searches.recent(DEFAULT_LIMIT).unwrap());
}

/// The first read fails, later ones return `aria`.
struct FlakyRead {
    reads: Arc<AtomicUsize>,
}

impl LinesStore for FlakyRead {
    fn read(&mut self) -> io::Result<Vec<String>> {
        let reads = self.reads.fetch_add(1, Ordering::SeqCst) + 1;
        if reads == 1 {
            return Err(io::Error::other("temporary read failure"));
        }
        Ok(strings(&["aria"]))
    }

    fn write(&mut self, _queries: &[String]) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn failed_initial_read_is_retried() {
    let reads = Arc::new(AtomicUsize::new(0));
    let searches = RecentSearches::new(FlakyRead {
        reads: reads.clone(),
    });

    assert!(searches.recent(DEFAULT_LIMIT).is_err());
    assert_eq!(strings(&["aria"]), searches.recent(DEFAULT_LIMIT).unwrap());
    assert_eq!(2, reads.load(Ordering::SeqCst));
}

#[test]
fn file_codec_round_trips_newlines_unicode_and_control_characters() {
    let queries = strings(&["first line\nsecond\tline", "КИНО 🚗\u{0000}"]);

    let encoded = encode(&queries).unwrap();

    assert_eq!(queries, decode(&encoded).unwrap());
    assert!(encoded.starts_with("LATENTJAM-RECENT-SEARCHES\t1\n"));
    assert!(!encoded.contains("first line"));
}

#[test]
fn file_codec_reads_legacy_one_query_per_line_files() {
    assert_eq!(
        strings(&["aria", "modern", "КИНО"]),
        decode("aria\r\nmodern\nКИНО\n").unwrap()
    );
}

#[test]
fn file_codec_rejects_corrupt_versioned_records() {
    assert!(decode("LATENTJAM-RECENT-SEARCHES\t1\nnot-hex\n").is_err());
}

#[test]
fn a_damaged_record_loses_only_itself() {
    use lj_history::recent_searches::{encode, RecentSearchFile};
    let dir =
        std::env::temp_dir().join(format!("lj-history-damaged-search-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("recent_searches.txt");
    let text = encode(&strings(&["aria", "modern"])).unwrap() + "s7\n\nnot-hex\n";
    std::fs::write(&file, text).unwrap();
    let searches = RecentSearches::new(RecentSearchFile::new(&file));
    assert_eq!(
        strings(&["aria", "modern"]),
        searches.recent(DEFAULT_LIMIT).unwrap()
    );
    searches.record("nunta").unwrap();
    assert_eq!(
        strings(&["nunta", "aria", "modern"]),
        RecentSearches::new(RecentSearchFile::new(&file))
            .recent(DEFAULT_LIMIT)
            .unwrap()
    );
    // A later version's file is not guessed at, but it can be cleared.
    std::fs::write(&file, "LATENTJAM-RECENT-SEARCHES\t2\nx\n").unwrap();
    let searches = RecentSearches::new(RecentSearchFile::new(&file));
    assert!(searches.recent(DEFAULT_LIMIT).is_err());
    assert!(searches.record("aria").is_err());
    searches.clear().unwrap();
    assert!(searches.recent(DEFAULT_LIMIT).unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
