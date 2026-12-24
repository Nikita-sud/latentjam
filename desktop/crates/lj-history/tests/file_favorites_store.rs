// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `FileFavoritesStoreTest.kt` (Android) and `IosFileFavoritesStoreTest.kt`: bulk hearts
//! through the file the app keeps them in, read back the way a cold start reads them. Both run
//! against `LinesFile` (the Android file semantics); the iOS tests' fixed Application Support path
//! becomes a fresh temporary directory per test.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use lj_history::favorites::Favorites;
use lj_history::files::{read_lines, LinesFile};
use lj_history::types::TrackId;

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// A fresh directory, removed when dropped (also when the test fails).
struct TempDir(PathBuf);

impl TempDir {
    fn new(test: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "lj-history-favorites-store-{}-{test}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    fn file(&self) -> PathBuf {
        self.0.join("favorites.txt")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn store(file: &Path) -> LinesFile {
    LinesFile::new(file)
}

fn id(value: &str) -> TrackId {
    TrackId::new(value)
}

#[test]
fn a_bulk_add_survives_a_reload_in_its_order() {
    let dir = TempDir::new("a_bulk_add_survives_a_reload_in_its_order");
    let file = dir.file();
    fs::write(&file, "old1\nold2").unwrap();
    let added: Vec<TrackId> = (1..=400).map(|it| id(&format!("t{it}"))).collect();

    let mut batch = added.clone();
    batch.push(id("old2"));
    let change = Favorites::new(store(&file)).add_all(&batch).unwrap();

    let reloaded = Favorites::new(store(&file)).all().unwrap();
    let mut expected = added.clone();
    expected.extend([id("old1"), id("old2")]);
    assert_eq!(expected, reloaded);
    assert_eq!(change.after, reloaded);
    assert_eq!(402, read_lines(&file).unwrap().len());
}

#[test]
fn undo_restores_the_file_exactly() {
    let dir = TempDir::new("undo_restores_the_file_exactly");
    let file = dir.file();
    fs::write(&file, "old1\nold2").unwrap();
    let favorites = Favorites::new(store(&file));
    let change = favorites.add_all(&[id("new")]).unwrap();

    assert!(favorites
        .replace_if_unchanged(&change.after, &change.before)
        .unwrap());

    assert_eq!("old1\nold2", fs::read_to_string(&file).unwrap());
    assert_eq!(
        vec![id("old1"), id("old2")],
        Favorites::new(store(&file)).all().unwrap()
    );
}

#[test]
fn a_bulk_remove_survives_a_reload() {
    let dir = TempDir::new("a_bulk_remove_survives_a_reload");
    let file = dir.file();
    fs::write(&file, "a\nb\nc").unwrap();
    Favorites::new(store(&file))
        .remove_all(&[id("a"), id("c")])
        .unwrap();

    assert_eq!(vec![id("b")], Favorites::new(store(&file)).all().unwrap());
}

// From IosFileFavoritesStoreTest.kt: each test starts without the file and leaves none behind.

#[test]
fn a_bulk_add_survives_a_reload_in_its_order_and_undo_restores_it() {
    let dir = TempDir::new("a_bulk_add_survives_a_reload_in_its_order_and_undo_restores_it");
    let file = dir.file();
    let first = Favorites::new(store(&file));
    first.toggle(&id("old")).unwrap();
    let added: Vec<TrackId> = (1..=400).map(|it| id(&format!("t{it}"))).collect();

    let mut batch = added.clone();
    batch.push(id("old"));
    let change = first.add_all(&batch).unwrap();

    let mut expected = added.clone();
    expected.push(id("old"));
    assert_eq!(expected, Favorites::new(store(&file)).all().unwrap());

    assert!(first
        .replace_if_unchanged(&change.after, &change.before)
        .unwrap());
    assert_eq!(vec![id("old")], Favorites::new(store(&file)).all().unwrap());
}

#[test]
fn ios_a_bulk_remove_survives_a_reload() {
    let dir = TempDir::new("ios_a_bulk_remove_survives_a_reload");
    let file = dir.file();
    let favorites = Favorites::new(store(&file));
    favorites.add_all(&[id("a"), id("b"), id("c")]).unwrap();

    favorites.remove_all(&[id("a"), id("c")]).unwrap();

    assert_eq!(vec![id("b")], Favorites::new(store(&file)).all().unwrap());
}

/// A file name may hold a line break (Linux, macOS): it stays one heart, before and after a
/// restart.
#[test]
fn an_id_with_a_line_break_stays_one_heart() {
    use lj_history::favorites::Favorites;
    use lj_history::files::LinesFile;
    use lj_history::types::TrackId;
    let dir = std::env::temp_dir().join(format!("lj-history-heart-break-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let open = || Favorites::new(LinesFile::new(dir.join("favorites.txt")));
    let ids = ["/m/a\nb.mp3", "/m/c\rd.mp3", "/m/%250A", "/m/e.mp3"].map(TrackId::new);
    open().add_all(&ids).unwrap();
    assert_eq!(open().all().unwrap(), ids);
    let _ = std::fs::remove_dir_all(&dir);
}
