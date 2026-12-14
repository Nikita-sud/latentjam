// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `FileRecentSearchStoreTest.kt` against `RecentSearchFile`.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use lj_history::files::LinesStore;
use lj_history::recent_searches::RecentSearchFile;

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// A fresh directory, removed when dropped (also when the test fails).
struct TempDir(PathBuf);

impl TempDir {
    fn new(test: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "lj-history-search-store-{}-{test}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    fn file(&self) -> PathBuf {
        self.0.join("recent_searches.txt")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| s.to_string()).collect()
}

#[test]
fn newline_queries_survive_a_store_reload() {
    let dir = TempDir::new("newline_queries_survive_a_store_reload");
    let file = dir.file();
    RecentSearchFile::new(&file)
        .write(&strings(&["one\ntwo", "КИНО 🚗"]))
        .unwrap();

    assert_eq!(
        strings(&["one\ntwo", "КИНО 🚗"]),
        RecentSearchFile::new(&file).read().unwrap()
    );
    assert!(fs::read_to_string(&file)
        .unwrap()
        .starts_with("LATENTJAM-RECENT-SEARCHES\t1\n"));
}

#[test]
fn legacy_raw_line_files_remain_readable() {
    let dir = TempDir::new("legacy_raw_line_files_remain_readable");
    let file = dir.file();
    fs::write(&file, "aria\nmodern\n").unwrap();

    assert_eq!(
        strings(&["aria", "modern"]),
        RecentSearchFile::new(&file).read().unwrap()
    );
}
