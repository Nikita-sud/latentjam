// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Another writer of the small whole-file lists behind the store's back (a backup restore, a sync
//! tool, a second copy of the program on a folder whose lock the system cannot keep): what it
//! adds or removes between the store's read and its next change is kept, a line it wrote that
//! this build cannot read survives the store's rewrite, and when nobody else wrote the store
//! neither reads the file again nor rewrites it for nothing.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use lj_history::favorite_times::FavoriteTimes;
use lj_history::favorites::Favorites;
use lj_history::files::{self, read_lines, LinesFile, LinesStore, SinceRead};
use lj_history::foryou::{ForYouImpression, ForYouImpressions};
use lj_history::kotlin::encode_hex;
use lj_history::recent_searches::{self, RecentSearchFile, RecentSearches};
use lj_history::smart_exclusions::SmartExclusions;
use lj_history::smart_presses::SmartPresses;
use lj_history::types::TrackId;

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "lj-history-other-writer-lines-{}-{}-{}",
            std::process::id(),
            name,
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The other writer replaces the file by a rename, as a restore does.
fn replaced_by_other(path: &Path, lines: &[&str]) {
    files::atomic_replace_text(path, &lines.join("\n")).unwrap();
}

/// The other writer rewrites the file in place, as a sync tool may.
fn rewritten_in_place_by_other(path: &Path, lines: &[&str]) {
    fs::write(path, lines.join("\n")).unwrap();
}

/// The other writer adds a line at the end.
fn appended_by_other(path: &Path, line: &str) {
    let separator = if files::ends_inside_a_line(path).unwrap() {
        "\n"
    } else {
        ""
    };
    let mut file = OpenOptions::new().append(true).open(path).unwrap();
    writeln!(file, "{separator}{line}").unwrap();
}

fn on_file(path: &Path) -> Vec<String> {
    read_lines(path).unwrap()
}

fn id(value: &str) -> TrackId {
    TrackId::new(value)
}

/// A [LinesFile] that counts its reads and writes.
#[derive(Clone)]
struct Counted {
    file: Arc<Mutex<LinesFile>>,
    reads: Arc<AtomicUsize>,
    writes: Arc<AtomicUsize>,
}

impl Counted {
    fn new(path: &Path) -> Self {
        Counted {
            file: Arc::new(Mutex::new(LinesFile::new(path))),
            reads: Arc::default(),
            writes: Arc::default(),
        }
    }

    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }

    fn writes(&self) -> usize {
        self.writes.load(Ordering::SeqCst)
    }
}

impl LinesStore for Counted {
    fn read(&mut self) -> io::Result<Vec<String>> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.file.lock().unwrap().read()
    }

    fn write(&mut self, lines: &[String]) -> io::Result<()> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        self.file.lock().unwrap().write(lines)
    }

    fn append(&mut self, lines: &[String]) -> io::Result<()> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        self.file.lock().unwrap().append(lines)
    }

    fn since_read(&mut self) -> io::Result<SinceRead> {
        self.file.lock().unwrap().since_read()
    }

    fn write_if_unchanged(&mut self, lines: &[String]) -> io::Result<bool> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        self.file.lock().unwrap().write_if_unchanged(lines)
    }
}

/// A [LinesFile] the other writer gets to once, just before the store's first checked write
/// lands (after the store looked whether the file changed).
struct Raced {
    file: LinesFile,
    other: Option<Vec<String>>,
}

impl LinesStore for Raced {
    fn read(&mut self) -> io::Result<Vec<String>> {
        self.file.read()
    }

    fn write(&mut self, lines: &[String]) -> io::Result<()> {
        self.file.write(lines)
    }

    fn since_read(&mut self) -> io::Result<SinceRead> {
        self.file.since_read()
    }

    fn write_if_unchanged(&mut self, lines: &[String]) -> io::Result<bool> {
        if let Some(other) = self.other.take() {
            let other: Vec<&str> = other.iter().map(String::as_str).collect();
            replaced_by_other(self.file.path(), &other);
        }
        self.file.write_if_unchanged(lines)
    }
}

// ----- the file itself -----

#[test]
fn the_file_knows_its_own_writes_and_sees_every_other_one() {
    let dir = TempDir::new("file");
    let path = dir.file("list.txt");
    let mut file = LinesFile::new(&path);
    assert_eq!(
        SinceRead::Changed,
        file.since_read().unwrap(),
        "not read yet"
    );
    assert!(file.read().unwrap().is_empty());
    assert_eq!(
        SinceRead::Unchanged,
        file.since_read().unwrap(),
        "still missing"
    );
    file.write(&["a".to_owned(), "b".to_owned()]).unwrap();
    assert_eq!(SinceRead::Unchanged, file.since_read().unwrap());
    file.append(&["c".to_owned()]).unwrap();
    assert_eq!(SinceRead::Unchanged, file.since_read().unwrap());
    assert_eq!(vec!["a", "b", "c"], file.read().unwrap());

    appended_by_other(&path, "d");
    assert_eq!(SinceRead::Changed, file.since_read().unwrap(), "an append");
    file.read().unwrap();
    replaced_by_other(&path, &["a", "b", "x"]);
    assert_eq!(SinceRead::Changed, file.since_read().unwrap(), "a rename");
    file.read().unwrap();
    // Same length, perhaps the same time: the end of the file tells.
    rewritten_in_place_by_other(&path, &["a", "b", "y"]);
    assert_eq!(SinceRead::Changed, file.since_read().unwrap(), "in place");
    file.read().unwrap();
    fs::remove_file(&path).unwrap();
    assert_eq!(SinceRead::Changed, file.since_read().unwrap(), "removed");
}

#[test]
fn a_checked_write_refuses_a_file_another_writer_changed() {
    let dir = TempDir::new("checked");
    let path = dir.file("list.txt");
    replaced_by_other(&path, &["a"]);
    let mut file = LinesFile::new(&path);
    file.read().unwrap();
    replaced_by_other(&path, &["a", "other"]);
    assert!(!file.write_if_unchanged(&["mine".to_owned()]).unwrap());
    assert_eq!(vec!["a", "other"], on_file(&path));
    file.read().unwrap();
    assert!(file.write_if_unchanged(&["mine".to_owned()]).unwrap());
    assert_eq!(vec!["mine"], on_file(&path));
}

// ----- favourites -----

#[test]
fn favourites_keep_a_heart_given_and_one_taken_by_another_writer() {
    let dir = TempDir::new("favorites");
    let path = dir.file(files::names::FAVORITES);
    replaced_by_other(&path, &["a", "b"]);
    let favorites = Favorites::new(LinesFile::new(&path));
    assert_eq!(vec![id("a"), id("b")], favorites.all().unwrap());

    replaced_by_other(&path, &["other", "a", "b"]);
    assert!(favorites.toggle(&id("c")).unwrap());
    assert_eq!(vec!["c", "other", "a", "b"], on_file(&path));

    rewritten_in_place_by_other(&path, &["c", "other", "b"]);
    favorites.add_all(&[id("d")]).unwrap();
    assert_eq!(
        vec!["d", "c", "other", "b"],
        on_file(&path),
        "a stays taken"
    );
    assert_eq!(
        vec![id("d"), id("c"), id("other"), id("b")],
        favorites.all().unwrap()
    );
}

#[test]
fn a_duplicate_merge_compares_with_the_favourites_on_disk() {
    let dir = TempDir::new("favorites-cas");
    let path = dir.file(files::names::FAVORITES);
    replaced_by_other(&path, &["a", "b"]);
    let favorites = Favorites::new(LinesFile::new(&path));
    favorites.all().unwrap();
    replaced_by_other(&path, &["new", "a", "b"]);
    assert!(!favorites
        .replace_if_unchanged(&[id("a"), id("b")], &[id("a")])
        .unwrap());
    assert_eq!(vec!["new", "a", "b"], on_file(&path));
}

#[test]
fn a_heart_written_while_the_favourites_are_saved_is_kept() {
    let dir = TempDir::new("favorites-race");
    let path = dir.file(files::names::FAVORITES);
    replaced_by_other(&path, &["a"]);
    let favorites = Favorites::new(Raced {
        file: LinesFile::new(&path),
        other: Some(vec!["other".to_owned(), "a".to_owned()]),
    });
    favorites.all().unwrap();
    assert!(favorites.toggle(&id("c")).unwrap());
    assert_eq!(vec!["c", "other", "a"], on_file(&path));
}

#[test]
fn favourites_unchanged_on_disk_are_neither_read_again_nor_rewritten() {
    let dir = TempDir::new("favorites-quiet");
    let path = dir.file(files::names::FAVORITES);
    replaced_by_other(&path, &["a", "b"]);
    let store = Counted::new(&path);
    let favorites = Favorites::new(store.clone());
    favorites.toggle(&id("c")).unwrap();
    favorites.toggle(&id("c")).unwrap();
    favorites.remove_all(&[id("a")]).unwrap();
    assert_eq!(1, store.reads());
    assert_eq!(3, store.writes());
    let before = fs::metadata(&path).unwrap();
    favorites.add_all(&[id("b")]).unwrap();
    favorites.remove_all(&[id("zz")]).unwrap();
    assert_eq!((1, 3), (store.reads(), store.writes()));
    let after = fs::metadata(&path).unwrap();
    assert_eq!(before.modified().unwrap(), after.modified().unwrap());
    assert_eq!(before.len(), after.len());
}

// ----- heart times -----

fn time_line(track: &str, at: i64) -> String {
    format!("ft1|{}|{at}", encode_hex(track))
}

#[test]
fn heart_times_keep_what_another_writer_changed_and_its_unread_lines() {
    let dir = TempDir::new("times");
    let path = dir.file(files::names::FAVORITE_TIMES);
    let times = FavoriteTimes::new(LinesFile::new(&path));
    times.update(&[id("a"), id("b")], &[], 10);
    let (a, other) = (time_line("a", 10), time_line("other", 5));
    replaced_by_other(&path, &[&a, &other, "ft9|later build"]);
    times.update(&[id("c")], &[], 20);
    assert_eq!(
        vec![
            a.clone(),
            other.clone(),
            time_line("c", 20),
            "ft9|later build".to_owned()
        ],
        on_file(&path)
    );
}

#[test]
fn heart_times_unchanged_on_disk_are_not_read_again() {
    let dir = TempDir::new("times-quiet");
    let path = dir.file(files::names::FAVORITE_TIMES);
    let store = Counted::new(&path);
    let times = FavoriteTimes::new(store.clone());
    times.update(&[id("a")], &[], 10);
    times.update(&[id("b")], &[], 20);
    times.update(&[], &[id("a")], 30);
    times.all();
    assert_eq!(1, store.reads());
    appended_by_other(&path, &time_line("x", 1));
    times.all();
    assert_eq!(2, store.reads());
}

// ----- SMART exclusions -----

#[test]
fn exclusions_keep_what_another_writer_changed_and_its_unread_lines() {
    let dir = TempDir::new("exclusions");
    let path = dir.file(files::names::SMART_EXCLUSIONS);
    let exclusions = SmartExclusions::new(LinesFile::new(&path));
    exclusions.exclude_track(&id("a")).unwrap();
    exclusions.exclude_track(&id("b")).unwrap();
    let (a, other) = (
        format!("T:{}", encode_hex("a")),
        format!("T:{}", encode_hex("other")),
    );
    // The other writer took b out, put another in, and a later build's line.
    replaced_by_other(&path, &[&a, &other, "Z:later build"]);
    exclusions.exclude_track(&id("c")).unwrap();
    let c = format!("T:{}", encode_hex("c"));
    assert_eq!(
        vec![a, c, other, "Z:later build".to_owned()],
        on_file(&path)
    );
    assert!(!exclusions.state().track_ids.contains(&id("b")));
}

#[test]
fn exclusions_unchanged_on_disk_are_not_read_again() {
    let dir = TempDir::new("exclusions-quiet");
    let path = dir.file(files::names::SMART_EXCLUSIONS);
    let store = Counted::new(&path);
    let exclusions = SmartExclusions::new(store.clone());
    exclusions.exclude_track(&id("a")).unwrap();
    exclusions.exclude_artist("Someone").unwrap();
    exclusions.load().unwrap();
    exclusions.exclude_track(&id("a")).unwrap();
    assert_eq!((1, 2), (store.reads(), store.writes()));
}

/// "Clear all exclusions" on a list read empty that another writer filled since: what it put
/// there is cleared too (the listener asked for none at all), and a list read empty that no one
/// changed is neither read again nor written.
#[test]
fn clearing_exclusions_read_empty_clears_what_another_writer_put_there() {
    let dir = TempDir::new("exclusions-clear");
    let path = dir.file(files::names::SMART_EXCLUSIONS);
    let store = Counted::new(&path);
    let exclusions = SmartExclusions::new(store.clone());
    assert!(exclusions.load().unwrap().track_ids.is_empty());
    exclusions.clear().unwrap();
    assert_eq!((1, 0), (store.reads(), store.writes()));
    replaced_by_other(
        &path,
        &[&format!("T:{}", encode_hex("theirs")), "Z:later build"],
    );
    exclusions.clear().unwrap();
    assert!(on_file(&path).is_empty(), "{:?}", on_file(&path));
    assert!(exclusions.state().track_ids.is_empty());
}

// ----- SMART presses -----

fn press_line(key: &str, count: i64) -> String {
    format!("p1|{}|{count}", encode_hex(key))
}

#[test]
fn presses_keep_another_writers_counts_and_its_unread_lines() {
    let dir = TempDir::new("presses");
    let path = dir.file(files::names::SMART_PRESSES);
    let presses = SmartPresses::new(LinesFile::new(&path));
    assert_eq!(0, presses.next("a"));
    let a = press_line("a", 1);
    let other = press_line("other", 7);
    rewritten_in_place_by_other(&path, &[&a, &other, "p9|later build"]);
    assert_eq!(1, presses.next("a"));
    assert_eq!(
        vec![press_line("a", 2), other, "p9|later build".to_owned()],
        on_file(&path)
    );
    assert_eq!(7, presses.next("other"));
}

#[test]
fn presses_unchanged_on_disk_are_not_read_again() {
    let dir = TempDir::new("presses-quiet");
    let path = dir.file(files::names::SMART_PRESSES);
    let store = Counted::new(&path);
    let presses = SmartPresses::new(store.clone());
    for _ in 0..3 {
        presses.next("a");
    }
    presses.peek("a");
    assert_eq!((1, 3), (store.reads(), store.writes()));
}

// ----- For You impressions -----

fn offer(track: &str, day: i64) -> ForYouImpression {
    ForYouImpression {
        track_id: id(track),
        section: "hero".to_owned(),
        epoch_day: day,
    }
}

fn offer_line(track: &str, day: i64) -> String {
    format!("v1|{}|hero|{day}", encode_hex(track))
}

#[test]
fn the_first_rewrite_of_the_offers_keeps_another_writers_lines() {
    let dir = TempDir::new("foryou-first");
    let path = dir.file(files::names::FORYOU_IMPRESSIONS);
    replaced_by_other(&path, &[&offer_line("a", 1)]);
    let journal = ForYouImpressions::new(LinesFile::new(&path));
    journal.last_shown_days(100).unwrap();
    let a = offer_line("a", 1);
    let other = offer_line("other", 2);
    replaced_by_other(&path, &[&a, &other, "v9|later build"]);
    journal.record(&[offer("b", 3)]).unwrap();
    assert_eq!(
        vec![a, other, offer_line("b", 3), "v9|later build".to_owned()],
        on_file(&path)
    );
}

#[test]
fn an_append_after_another_writer_is_not_undone_by_the_next_trim() {
    let dir = TempDir::new("foryou-trim");
    let path = dir.file(files::names::FORYOU_IMPRESSIONS);
    let journal = ForYouImpressions::new(LinesFile::new(&path));
    journal.record(&[offer("a", 1)]).unwrap();
    appended_by_other(&path, "v9|later build");
    appended_by_other(&path, &offer_line("other", 2));
    journal.record(&[offer("b", 3)]).unwrap();
    assert_eq!(
        vec![
            offer_line("a", 1),
            "v9|later build".to_owned(),
            offer_line("other", 2),
            offer_line("b", 3)
        ],
        on_file(&path)
    );
    // The other writer's offer counts, and a day already on file is not written twice.
    journal.record(&[offer("other", 2)]).unwrap();
    assert_eq!(4, on_file(&path).len());
    // Enough offers for the trim, a whole rewrite.
    let many: Vec<ForYouImpression> = (0..14_000).map(|n| offer(&format!("t{n}"), 10)).collect();
    journal.record(&many).unwrap();
    let lines = on_file(&path);
    assert_eq!(12_001, lines.len());
    assert_eq!(Some(&"v9|later build".to_owned()), lines.last());
}

#[test]
fn offers_unchanged_on_disk_are_not_read_again() {
    let dir = TempDir::new("foryou-quiet");
    let path = dir.file(files::names::FORYOU_IMPRESSIONS);
    let store = Counted::new(&path);
    let journal = ForYouImpressions::new(store.clone());
    journal.record(&[offer("a", 1)]).unwrap();
    journal.record(&[offer("b", 1)]).unwrap();
    journal.record(&[offer("b", 1)]).unwrap();
    assert_eq!((1, 2), (store.reads(), store.writes()));
}

// ----- recent searches -----

fn searches_on(path: &Path) -> Vec<String> {
    recent_searches::decode(&fs::read_to_string(path).unwrap()).unwrap()
}

fn searches_written_by_other(path: &Path, queries: &[&str]) {
    let queries: Vec<String> = queries.iter().map(|q| q.to_string()).collect();
    files::atomic_replace_text(path, &recent_searches::encode(&queries).unwrap()).unwrap();
}

#[test]
fn recent_searches_keep_what_another_writer_changed() {
    let dir = TempDir::new("searches");
    let path = dir.file(files::names::RECENT_SEARCHES);
    let searches = RecentSearches::new(RecentSearchFile::new(&path));
    searches.record("a").unwrap();
    searches.record("b").unwrap();
    searches_written_by_other(&path, &["other", "a"]);
    searches.record("c").unwrap();
    assert_eq!(vec!["c", "other", "a"], searches_on(&path));
    assert_eq!(vec!["c", "other", "a"], searches.recent(8).unwrap());
}

#[test]
fn recent_searches_another_writer_damaged_are_not_written_over() {
    let dir = TempDir::new("searches-damaged");
    let path = dir.file(files::names::RECENT_SEARCHES);
    let searches = RecentSearches::new(RecentSearchFile::new(&path));
    searches.record("a").unwrap();
    let damaged = "LATENTJAM-RECENT-SEARCHES\t1\nnot a record\n";
    fs::write(&path, damaged).unwrap();
    assert!(searches.record("b").is_err());
    assert_eq!(damaged, fs::read_to_string(&path).unwrap());
}

#[test]
fn recent_searches_unchanged_on_disk_are_not_read_again() {
    let dir = TempDir::new("searches-quiet");
    let path = dir.file(files::names::RECENT_SEARCHES);
    let reads = Arc::new(AtomicUsize::new(0));
    struct CountedSearches(RecentSearchFile, Arc<AtomicUsize>);
    impl LinesStore for CountedSearches {
        fn read(&mut self) -> io::Result<Vec<String>> {
            self.1.fetch_add(1, Ordering::SeqCst);
            self.0.read()
        }
        fn write(&mut self, lines: &[String]) -> io::Result<()> {
            self.0.write(lines)
        }
        fn since_read(&mut self) -> io::Result<SinceRead> {
            self.0.since_read()
        }
        fn write_if_unchanged(&mut self, lines: &[String]) -> io::Result<bool> {
            self.0.write_if_unchanged(lines)
        }
    }
    let searches =
        RecentSearches::new(CountedSearches(RecentSearchFile::new(&path), reads.clone()));
    searches.record("a").unwrap();
    searches.record("b").unwrap();
    searches.remove("a").unwrap();
    assert_eq!(1, reads.load(Ordering::SeqCst));
    assert_eq!(vec!["b"], searches_on(&path));
}
