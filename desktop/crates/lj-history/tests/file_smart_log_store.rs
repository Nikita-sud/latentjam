// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `FileSmartLogStoreTest.kt` (androidHostTest) and `IosFileSmartLogStoreTest.kt` (iosTest)
//! against the desktop [FileSmartLogStore], which follows the Android store.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use lj_history::smart_log::{
    parse, FileSmartLogStore, SmartImpression, SmartImpressionLog, SmartLogLine, SmartLogStore,
};

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// A fresh directory for one test; removed (with everything in it) when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(test: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "lj-history-smartlog-{}-{test}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    fn log_file(&self) -> PathBuf {
        self.0.join("smart_impressions.log")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn lines(store: &mut dyn SmartLogStore) -> Vec<String> {
    let mut out = Vec::new();
    store
        .for_each_line(&mut |l| out.push(l.to_owned()))
        .unwrap();
    out
}

/// `File.appendText`: a plain append that leaves the torn fragment as it is.
fn append_raw(path: &Path, text: &str) {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

/// The Android store's rewrite file, `.<name>.tmp` beside the log.
fn temporary_of(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap().to_str().unwrap();
    path.with_file_name(format!(".{name}.tmp"))
}

fn as_impression(line: Option<SmartLogLine>) -> SmartImpression {
    match line {
        Some(SmartLogLine::Impression(i)) => i,
        other => panic!("not an impression: {other:?}"),
    }
}

fn batch_of(batch: i64) -> Vec<SmartImpression> {
    (1..=20)
        .map(|hop| SmartImpression {
            at_ms: batch * 100 + hop as i64,
            queue: format!("q.{batch}"),
            plan: 0,
            hop,
            track: "0011223344556677".to_owned(),
            rank: hop,
            score: 0.5,
            probability: 0.25,
            tie: true,
            source: "R1".to_owned(),
            model: "core".to_owned(),
        })
        .collect()
}

fn numbered_lines(count: u32) -> String {
    (1..=count).map(|it| format!("line-{it}\n")).collect()
}

fn assert_whole_line_tail(kept: &[String], last: u32) {
    assert_eq!(Some(&format!("line-{last}")), kept.last());
    let first: u32 = kept[0].strip_prefix("line-").unwrap().parse().unwrap();
    let expected: Vec<String> = (first..=last).map(|it| format!("line-{it}")).collect();
    assert_eq!(expected, kept);
}

// ---- FileSmartLogStoreTest (androidHostTest) ----

#[test]
fn appends_after_a_torn_tail_and_skips_it() {
    let dir = TempDir::new("appends_after_a_torn_tail_and_skips_it");
    let file = dir.log_file();
    let mut store = FileSmartLogStore::new(&file);
    store.append("one\ntwo\n").unwrap();
    append_raw(&file, "tor");
    assert_eq!(
        vec!["one", "two"],
        lines(&mut store),
        "a torn last line is not read"
    );
    store.append("three\n").unwrap();
    assert_eq!(
        vec!["one", "two", "tor", "three"],
        lines(&mut store),
        "the torn line is closed, not glued"
    );
}

#[test]
fn the_trim_keeps_a_whole_line_tail() {
    let dir = TempDir::new("the_trim_keeps_a_whole_line_tail");
    let file = dir.log_file();
    let mut store = FileSmartLogStore::new(&file);
    store.append(&numbered_lines(5_000)).unwrap();
    let before = store.size().unwrap();
    store.keep_tail(10_000).unwrap();
    let after = store.size().unwrap();
    assert!(after <= 10_000 && after < before);
    let kept = lines(&mut store);
    assert_whole_line_tail(&kept, 5_000);
    assert!(!temporary_of(&file).exists());
}

#[test]
fn a_multi_megabyte_log_stays_under_its_cap() {
    let dir = TempDir::new("a_multi_megabyte_log_stays_under_its_cap");
    let file = dir.log_file();
    let log = SmartImpressionLog::with_limits(FileSmartLogStore::new(&file), 1_000_000, 600_000);
    for batch in 0..400 {
        log.record_impressions(&batch_of(batch));
    }
    let length = fs::metadata(&file).unwrap().len();
    assert!(length <= 1_000_000, "size {length}");
    let mut last: Option<SmartImpression> = None;
    let mut count = 0;
    log.for_each_line(&mut |line| {
        count += 1;
        last = Some(as_impression(parse(line)));
    })
    .unwrap();
    assert_eq!("q.399", last.unwrap().queue);
    assert!(count > 1_000);
}

#[test]
fn clear_removes_the_file() {
    let dir = TempDir::new("clear_removes_the_file");
    let file = dir.log_file();
    let mut store = FileSmartLogStore::new(&file);
    store.append("x\n").unwrap();
    store.clear().unwrap();
    assert_eq!(0, store.size().unwrap());
    assert!(lines(&mut store).is_empty());
}

// ---- IosFileSmartLogStoreTest (iosTest) ----

#[test]
fn ios_appends_after_a_torn_tail_and_skips_it() {
    let dir = TempDir::new("ios_appends_after_a_torn_tail_and_skips_it");
    let path = dir.log_file();
    let mut store = FileSmartLogStore::new(&path);
    store.append("one\ntwo\n").unwrap();
    // The iOS test writes the fragment with `durableAppend(path, "tor", "test")`.
    lj_history::files::durable_append(&path, "tor").unwrap();
    assert_eq!(vec!["one", "two"], lines(&mut store));
    store.append("three\n").unwrap();
    assert_eq!(vec!["one", "two", "tor", "three"], lines(&mut store));
}

#[test]
fn ios_the_trim_keeps_a_whole_line_tail_across_chunks() {
    let dir = TempDir::new("ios_the_trim_keeps_a_whole_line_tail_across_chunks");
    let path = dir.log_file();
    let mut store = FileSmartLogStore::new(&path);
    store.append(&numbered_lines(20_000)).unwrap();
    store.keep_tail(100_000).unwrap();
    assert!(store.size().unwrap() <= 100_000);
    let kept = lines(&mut store);
    assert_whole_line_tail(&kept, 20_000);
    // The iOS store's rewrite file is `<path>.tmp`; the desktop follows Android's `.<name>.tmp`.
    // Neither may be left behind.
    assert!(!temporary_of(&path).exists());
    let mut ios_temporary = path.clone().into_os_string();
    ios_temporary.push(".tmp");
    assert!(!PathBuf::from(ios_temporary).exists());
}

#[test]
fn ios_a_log_stays_under_its_cap() {
    let dir = TempDir::new("ios_a_log_stays_under_its_cap");
    let path = dir.log_file();
    let log = SmartImpressionLog::with_limits(FileSmartLogStore::new(&path), 200_000, 120_000);
    for batch in 0..150 {
        log.record_impressions(&batch_of(batch));
    }
    let mut store = FileSmartLogStore::new(&path);
    assert!(store.size().unwrap() <= 200_000);
    let kept = lines(&mut store);
    assert_eq!("q.149", as_impression(parse(kept.last().unwrap())).queue);
    store.clear().unwrap();
    assert_eq!(0, store.size().unwrap());
}
