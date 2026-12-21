// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `ForYouImpressionsTest.kt`.

use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use lj_history::files::LinesStore;
use lj_history::foryou::{ForYouImpression, ForYouImpressions};
use lj_history::types::TrackId;

#[derive(Clone, Default)]
struct InMemoryStore {
    lines: Arc<Mutex<Vec<String>>>,
    writes: Arc<AtomicUsize>,
}

impl InMemoryStore {
    fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }

    fn writes(&self) -> usize {
        self.writes.load(Ordering::SeqCst)
    }
}

impl LinesStore for InMemoryStore {
    fn read(&mut self) -> io::Result<Vec<String>> {
        Ok(self.lines())
    }

    fn write(&mut self, lines: &[String]) -> io::Result<()> {
        *self.lines.lock().unwrap() = lines.to_vec();
        self.writes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

fn impression(id: &str, day: i64) -> ForYouImpression {
    impression_in(id, day, "daypart")
}

fn impression_in(id: &str, day: i64, section: &str) -> ForYouImpression {
    ForYouImpression {
        track_id: TrackId::new(id),
        section: section.to_owned(),
        epoch_day: day,
    }
}

#[test]
fn clearing_forgets_every_offer_on_disk_and_in_memory() {
    let store = InMemoryStore::default();
    let impressions = ForYouImpressions::new(store.clone());
    impressions
        .record(&[impression("a", 10), impression("b", 10)])
        .unwrap();
    impressions.clear().unwrap();
    assert_eq!(Vec::<String>::new(), store.lines());
    assert_eq!(HashMap::new(), impressions.last_shown_days(20).unwrap());
    // A fresh instance over the same store finds nothing either, and the journal works on.
    assert_eq!(
        HashMap::new(),
        ForYouImpressions::new(store.clone())
            .last_shown_days(20)
            .unwrap()
    );
    impressions.record(&[impression("a", 12)]).unwrap();
    assert_eq!(1, store.lines().len());
    // Clearing a journal never read in this process empties the file all the same.
    let cold = ForYouImpressions::new(store.clone());
    cold.clear().unwrap();
    assert_eq!(Vec::<String>::new(), store.lines());
}

#[test]
fn records_once_per_track_and_day() {
    let store = InMemoryStore::default();
    let impressions = ForYouImpressions::new(store.clone());
    impressions
        .record(&[impression("a", 10), impression("b", 10)])
        .unwrap();
    // The page rebuilds many times a day; the second record of the same offers is a no-op
    // that must not even touch the disk.
    impressions
        .record(&[impression("a", 10), impression("b", 10)])
        .unwrap();
    assert_eq!(1, store.writes());
    impressions.record(&[impression("a", 11)]).unwrap();
    assert_eq!(3, store.lines().len());
}

#[test]
fn last_shown_excludes_today_on_purpose() {
    let impressions = ForYouImpressions::new(InMemoryStore::default());
    impressions
        .record(&[
            impression("old", 8),
            impression("old", 9),
            impression("today", 10),
        ])
        .unwrap();
    let shown = impressions.last_shown_days(10).unwrap();
    // Same-day offers never cool anything — the page must stay stable within its day.
    assert_eq!(HashMap::from([(TrackId::new("old"), 9i64)]), shown);
}

#[test]
fn bounds_the_file_by_dropping_the_oldest() {
    let store = InMemoryStore::default();
    let impressions = ForYouImpressions::new(store.clone());
    // Well past the bound, one offer per day.
    let offers: Vec<ForYouImpression> = (0..12_500i64)
        .map(|it| impression(&format!("t{it}"), it))
        .collect();
    impressions.record(&offers).unwrap();
    assert!(store.lines().len() <= 12_000);
    let shown = impressions.last_shown_days(13_000).unwrap();
    assert!(
        !shown.contains_key(&TrackId::new("t0")),
        "oldest lines must be the ones dropped"
    );
    assert!(shown.contains_key(&TrackId::new("t12499")));
}

#[test]
fn survives_its_own_serialization_and_foreign_junk() {
    let store = InMemoryStore::default();
    *store.lines.lock().unwrap() = vec!["garbage".to_owned(), "v9|zz|x|1".to_owned()];
    let impressions = ForYouImpressions::new(store.clone());
    impressions
        .record(&[impression_in("трек|с|разделителями", 12, "wildcard")])
        .unwrap();
    let reloaded = ForYouImpressions::new(store.clone());
    let shown = reloaded.last_shown_days(13).unwrap();
    assert_eq!(
        HashMap::from([(TrackId::new("трек|с|разделителями"), 12i64)]),
        shown
    );
}

#[test]
fn shown_days_are_grouped_by_section_and_exclude_today() {
    let impressions = ForYouImpressions::new(InMemoryStore::default());
    impressions
        .record(&[
            impression_in("a", 9, "never-played"),
            impression_in("a", 7, "never-played"),
            impression_in("a", 9, "hero"),
            impression_in("collection:p1", 8, "worth-revisiting"),
            impression_in("a", 10, "never-played"),
        ])
        .unwrap();
    let shown = impressions.shown_days_by_section(10).unwrap();
    assert_eq!(
        Some(&vec![7i64, 9]),
        shown.get("never-played").and_then(|it| it.get("a"))
    );
    assert_eq!(
        Some(&vec![9i64]),
        shown.get("hero").and_then(|it| it.get("a"))
    );
    assert_eq!(
        Some(&vec![8i64]),
        shown
            .get("worth-revisiting")
            .and_then(|it| it.get("collection:p1"))
    );
}

#[derive(Clone, Default)]
struct AppendingStore {
    lines: Arc<Mutex<Vec<String>>>,
    writes: Arc<AtomicUsize>,
    appends: Arc<AtomicUsize>,
}

impl LinesStore for AppendingStore {
    fn read(&mut self) -> io::Result<Vec<String>> {
        Ok(self.lines.lock().unwrap().clone())
    }

    fn write(&mut self, lines: &[String]) -> io::Result<()> {
        *self.lines.lock().unwrap() = lines.to_vec();
        self.writes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn append(&mut self, lines: &[String]) -> io::Result<()> {
        self.lines.lock().unwrap().extend_from_slice(lines);
        self.appends.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[test]
fn appends_after_the_first_rewrite_instead_of_rewriting_every_time() {
    let store = AppendingStore::default();
    let impressions = ForYouImpressions::new(store.clone());
    impressions.record(&[impression("a", 10)]).unwrap();
    impressions.record(&[impression("b", 10)]).unwrap();
    impressions.record(&[impression("c", 11)]).unwrap();
    assert_eq!(1, store.writes.load(Ordering::SeqCst));
    assert_eq!(2, store.appends.load(Ordering::SeqCst));
    assert_eq!(
        3,
        ForYouImpressions::new(store.clone())
            .last_shown_days(12)
            .unwrap()
            .len()
    );
}

/// Another writer (the player clearing the listening history) empties the file: the journal
/// keeps showing its old offers until it is told to read again, and then shows none, writing
/// nothing itself.
#[test]
fn a_reload_after_another_writer_cleared_the_file_shows_no_old_offer() {
    let dir = std::env::temp_dir().join(format!("lj-history-foryou-reload-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("foryou_impressions.txt");
    let journal = ForYouImpressions::new(lj_history::files::LinesFile::new(path.clone()));
    journal.record(&[impression("a", 10)]).unwrap();
    assert_eq!(journal.last_shown_days(11).unwrap().len(), 1);
    lj_history::files::LinesFile::new(path.clone())
        .write(&[])
        .unwrap();
    journal.reload();
    assert!(journal.last_shown_days(11).unwrap().is_empty());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
    // A later offer starts from the emptied file.
    journal.record(&[impression("b", 12)]).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap().trim_end(),
        "v1|62|daypart|12"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
