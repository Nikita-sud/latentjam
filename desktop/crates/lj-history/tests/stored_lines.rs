// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `StoredLinesTest.kt` and `StoredLinesParityTest.kt`: a private line file reads as the
//! same records on Android (`File.readLines`) and iOS (`storedLines`); here through `read_lines`
//! and the `LinesFile` store, a Windows line end included.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use lj_history::files::{read_lines, LinesFile};
use lj_history::linked::LinkedSet;
use lj_history::smart_exclusions::SmartExclusions;
use lj_history::types::TrackId;

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// A fresh file path in its own directory, removed when dropped (also when the test fails).
struct TempFile(PathBuf);

impl TempFile {
    fn new(test: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "lj-history-stored-lines-{}-{test}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        TempFile(dir.join("lines.txt"))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if let Some(dir) = self.0.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

fn read(text: &str) -> Vec<String> {
    let file = TempFile::new("read");
    fs::write(&file.0, text).unwrap();
    read_lines(&file.0).unwrap()
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| s.to_string()).collect()
}

#[test]
fn lines_the_app_wrote_read_as_before() {
    assert_eq!(strings(&["a", "b"]), read("a\nb\n"));
    assert_eq!(strings(&["a", "", "b"]), read("a\n\nb"));
    assert_eq!(Vec::<String>::new(), read(""));
}

#[test]
fn a_file_with_windows_line_ends_reads_the_same_records() {
    assert_eq!(strings(&["T:7431", "b"]), read("T:7431\r\nb\r\n"));
    assert_eq!(strings(&["a", "b"]), read("a\r\nb"));
}

#[test]
fn android_and_ios_read_the_same_records_from_one_file() {
    // The inputs of StoredLinesParityTest.kt, with the records both platforms read.
    let cases: [(&str, &[&str]); 6] = [
        ("a\nb\n", &["a", "b"]),
        ("a\nb", &["a", "b"]),
        ("a\n\nb\n", &["a", "", "b"]),
        ("a\r\nb\r\n", &["a", "b"]),
        ("T:7431\r\nA:41\r\n", &["T:7431", "A:41"]),
        ("a\r\n\r\nb", &["a", "", "b"]),
    ];
    for (text, records) in cases {
        assert_eq!(strings(records), read(text), "{text:?}");
    }
}

#[test]
fn an_exclusion_stored_with_a_windows_line_end_still_names_its_track() {
    let file = TempFile::new("exclusions");
    fs::write(&file.0, "T:7431\r\nA:41\r\n").unwrap();
    let state = SmartExclusions::new(LinesFile::new(&file.0))
        .load()
        .unwrap();
    let tracks: LinkedSet<TrackId> = [TrackId::new("t1")].into_iter().collect();
    assert_eq!(tracks, state.track_ids);
    let artists: LinkedSet<String> = ["A".to_string()].into_iter().collect();
    assert_eq!(artists, state.artists);
}
