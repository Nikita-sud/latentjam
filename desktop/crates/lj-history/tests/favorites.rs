// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `DefaultFavoritesTest.kt`.
//!
//! Not ported (they need Kotlin coroutine cancellation, which a synchronous Rust call does not
//! have: a thread cannot be cancelled between its write and its return, nor before or while it
//! waits for the lock):
//! * `aCancellationAfterTheWriteLandsStillPublishesItForEveryEdit`
//! * `aCallerCancelledBeforeTheWriteStartsChangesNeitherStoreNorMemory`
//! * `aCallerCancelledWhileWaitingForAnotherEditChangesNothing`

use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use lj_history::favorites::{Favorites, FavoritesChange};
use lj_history::files::LinesStore;
use lj_history::types::TrackId;

#[derive(Clone, Default)]
struct FakeStore {
    stored: Arc<Mutex<Vec<String>>>,
    writes: Arc<AtomicUsize>,
}

impl FakeStore {
    fn new(stored: &[&str]) -> Self {
        FakeStore {
            stored: Arc::new(Mutex::new(stored.iter().map(|s| s.to_string()).collect())),
            writes: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn stored(&self) -> Vec<String> {
        self.stored.lock().unwrap().clone()
    }

    fn writes(&self) -> usize {
        self.writes.load(Ordering::SeqCst)
    }
}

impl LinesStore for FakeStore {
    fn read(&mut self) -> io::Result<Vec<String>> {
        Ok(self.stored())
    }

    fn write(&mut self, lines: &[String]) -> io::Result<()> {
        *self.stored.lock().unwrap() = lines.to_vec();
        self.writes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// Shaped like the platform stores: it can pause once the list has reached the disk, until the
/// test lets it return.
struct PausingStore {
    stored: Arc<Mutex<Vec<String>>>,
    /// (landed, resume) for the next write.
    pause_next_write: Option<(Sender<()>, Receiver<()>)>,
}

impl LinesStore for PausingStore {
    fn read(&mut self) -> io::Result<Vec<String>> {
        Ok(self.stored.lock().unwrap().clone())
    }

    fn write(&mut self, lines: &[String]) -> io::Result<()> {
        *self.stored.lock().unwrap() = lines.to_vec();
        if let Some((landed, resume)) = self.pause_next_write.take() {
            landed.send(()).unwrap();
            resume.recv().unwrap();
        }
        Ok(())
    }
}

/// Reads `stored` and refuses every write.
struct FailingStore {
    stored: Vec<String>,
}

impl LinesStore for FailingStore {
    fn read(&mut self) -> io::Result<Vec<String>> {
        Ok(self.stored.clone())
    }

    fn write(&mut self, _lines: &[String]) -> io::Result<()> {
        Err(io::Error::other("disk full"))
    }
}

fn id(value: &str) -> TrackId {
    TrackId::new(value)
}

fn a() -> TrackId {
    id("a")
}

fn b() -> TrackId {
    id("b")
}

fn x() -> TrackId {
    id("x")
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| s.to_string()).collect()
}

type Edit<S> = Box<dyn Fn(&Favorites<S>) -> io::Result<()> + Sync>;

/// Every edit that writes, each starting from the stored list `a, x` and changing it.
fn edits<S: LinesStore>() -> Vec<(&'static str, Edit<S>)> {
    vec![
        ("toggle on", Box::new(|f| f.toggle(&b()).map(|_| ()))),
        ("toggle off", Box::new(|f| f.toggle(&a()).map(|_| ()))),
        (
            "addAll",
            Box::new(|f| f.add_all(&[b(), id("c")]).map(|_| ())),
        ),
        ("removeAll", Box::new(|f| f.remove_all(&[a()]).map(|_| ()))),
        ("replace", Box::new(|f| f.replace(&[b(), a()]))),
        (
            "replaceIfUnchanged",
            Box::new(|f| f.replace_if_unchanged(&[a(), x()], &[x()]).map(|_| ())),
        ),
    ]
}

#[test]
fn toggle_adds_then_removes_and_persists_each_step() {
    let store = FakeStore::default();
    let favorites = Favorites::new(store.clone());

    assert!(
        favorites.toggle(&a()).unwrap(),
        "first toggle makes it a favourite"
    );
    assert_eq!(vec![a()], favorites.all().unwrap());
    assert_eq!(strings(&["a"]), store.stored());

    assert!(!favorites.toggle(&a()).unwrap(), "second toggle removes it");
    assert_eq!(Vec::<TrackId>::new(), favorites.all().unwrap());
    assert_eq!(Vec::<String>::new(), store.stored());
    assert_eq!(2, store.writes());
}

#[test]
fn newest_favorite_comes_first() {
    let favorites = Favorites::new(FakeStore::default());
    favorites.toggle(&a()).unwrap();
    favorites.toggle(&b()).unwrap();
    assert_eq!(vec![b(), a()], favorites.all().unwrap());
}

#[test]
fn starts_from_the_persisted_list_and_answers_contains() {
    let favorites = Favorites::new(FakeStore::new(&["a", "b"]));
    assert_eq!(vec![a(), b()], favorites.all().unwrap());
    assert!(favorites.contains(&a()).unwrap());
    assert!(!favorites.contains(&id("missing")).unwrap());
}

#[test]
fn replace_overwrites_and_deduplicates() {
    let store = FakeStore::new(&["old"]);
    let favorites = Favorites::new(store.clone());
    favorites.replace(&[a(), b(), a()]).unwrap();
    assert_eq!(vec![a(), b()], favorites.all().unwrap());
    assert_eq!(strings(&["a", "b"]), store.stored());
}

#[test]
fn compare_and_set_preserves_a_newer_favorite_edit() {
    let store = FakeStore::new(&["a"]);
    let favorites = Favorites::new(store.clone());
    let snapshot = favorites.all().unwrap();
    favorites.toggle(&b()).unwrap();

    assert!(!favorites
        .replace_if_unchanged(&snapshot, &[id("replacement")])
        .unwrap());
    assert_eq!(vec![b(), a()], favorites.all().unwrap());
    assert_eq!(strings(&["b", "a"]), store.stored());
}

#[test]
fn add_all_hearts_the_new_ones_as_the_newest_in_the_given_order_with_one_write() {
    let store = FakeStore::new(&["a", "b"]);
    let favorites = Favorites::new(store.clone());
    let x = id("x");
    let y = id("y");
    let z = id("z");

    // b is already a favourite and keeps its place; y repeats and counts once.
    let change = favorites
        .add_all(&[x.clone(), b(), y.clone(), z.clone(), y.clone()])
        .unwrap();

    assert_eq!(
        vec![x.clone(), y.clone(), z.clone(), a(), b()],
        favorites.all().unwrap()
    );
    assert_eq!(strings(&["x", "y", "z", "a", "b"]), store.stored());
    assert_eq!(1, store.writes(), "one durable write for the whole batch");
    assert_eq!(
        FavoritesChange {
            before: vec![a(), b()],
            after: vec![x, y, z, a(), b()],
        },
        change
    );
    assert_eq!(3, change.added_count());
    assert!(change.changed());
}

#[test]
fn add_all_of_favourites_only_writes_nothing() {
    let store = FakeStore::new(&["a", "b"]);
    let favorites = Favorites::new(store.clone());

    let change = favorites.add_all(&[b(), a(), b()]).unwrap();

    assert!(!change.changed());
    assert_eq!(0, change.added_count());
    assert_eq!(vec![a(), b()], favorites.all().unwrap());
    assert_eq!(0, store.writes());
    assert!(!favorites.add_all(&[]).unwrap().changed());
    assert_eq!(0, store.writes());
}

#[test]
fn a_bulk_heart_is_a_favourite_like_a_toggled_one() {
    let favorites = Favorites::new(FakeStore::default());
    favorites.add_all(&[a()]).unwrap();
    assert!(favorites.contains(&a()).unwrap());
    // The single heart treats it as hearted: the next toggle removes it.
    assert!(!favorites.toggle(&a()).unwrap());
    assert_eq!(Vec::<TrackId>::new(), favorites.all().unwrap());
}

#[test]
fn undo_of_add_all_restores_the_exact_previous_list() {
    let store = FakeStore::new(&["a", "b"]);
    let favorites = Favorites::new(store.clone());
    let mut ids: Vec<TrackId> = (1..=400).map(|it| id(&format!("t{it}"))).collect();
    ids.push(b());
    let change = favorites.add_all(&ids).unwrap();
    assert_eq!(402, favorites.all().unwrap().len());

    assert!(favorites
        .replace_if_unchanged(&change.after, &change.before)
        .unwrap());

    assert_eq!(vec![a(), b()], favorites.all().unwrap());
    assert_eq!(strings(&["a", "b"]), store.stored());
    assert_eq!(2, store.writes());
}

#[test]
fn undo_of_add_all_steps_back_for_a_newer_heart() {
    let favorites = Favorites::new(FakeStore::new(&["a"]));
    let change = favorites.add_all(&[b()]).unwrap();
    let newer = id("newer");
    favorites.toggle(&newer).unwrap();

    assert!(!favorites
        .replace_if_unchanged(&change.after, &change.before)
        .unwrap());
    assert_eq!(vec![newer, b(), a()], favorites.all().unwrap());
}

#[test]
fn remove_all_takes_the_tracks_out_with_one_write_and_undo_puts_them_back_in_place() {
    let store = FakeStore::new(&["a", "x", "b", "y"]);
    let favorites = Favorites::new(store.clone());

    let change = favorites
        .remove_all(&[id("x"), id("y"), id("missing")])
        .unwrap();

    assert_eq!(vec![a(), b()], favorites.all().unwrap());
    assert_eq!(2, change.removed_count());
    assert_eq!(1, store.writes());
    assert!(!favorites.remove_all(&[id("missing")]).unwrap().changed());
    assert_eq!(1, store.writes());

    assert!(favorites
        .replace_if_unchanged(&change.after, &change.before)
        .unwrap());
    assert_eq!(strings(&["a", "x", "b", "y"]), store.stored());
}

#[test]
fn a_failed_bulk_write_leaves_the_list_as_it_was() {
    let favorites = Favorites::new(FailingStore {
        stored: strings(&["a"]),
    });

    assert!(favorites.add_all(&[b()]).is_err());
    assert!(favorites.remove_all(&[a()]).is_err());
    assert_eq!(vec![a()], favorites.all().unwrap());
}

#[test]
fn compare_and_set_publishes_the_exact_ordered_replacement() {
    let store = FakeStore::new(&["a", "b"]);
    let favorites = Favorites::new(store.clone());

    assert!(favorites
        .replace_if_unchanged(&[a(), b()], &[b(), a(), b()])
        .unwrap());
    assert_eq!(vec![b(), a()], favorites.all().unwrap());
    assert_eq!(strings(&["b", "a"]), store.stored());
}

#[test]
fn every_durable_edit_notifies_other_favorite_surfaces() {
    for (name, edit) in edits::<PausingStore>() {
        let (landed_tx, landed_rx) = channel();
        let (resume_tx, resume_rx) = channel();
        // Armed from the start: loading only reads, so the first write is the edit's.
        let favorites = Favorites::new(PausingStore {
            stored: Arc::new(Mutex::new(strings(&["a", "x"]))),
            pause_next_write: Some((landed_tx, resume_rx)),
        });
        favorites.all().unwrap();
        thread::scope(|scope| {
            let caller = scope.spawn(|| edit(&favorites));
            landed_rx.recv().unwrap();
            assert_eq!(0, favorites.revision(), "{name}: storage has not completed");
            resume_tx.send(()).unwrap();
            caller.join().unwrap().unwrap();
        });
        assert_eq!(
            1,
            favorites.revision(),
            "{name}: committed edit is observable"
        );
    }
}

#[test]
fn no_op_bulk_edits_do_not_refresh_other_favorite_surfaces() {
    let favorites = Favorites::new(FakeStore::new(&["a"]));
    favorites.add_all(&[a()]).unwrap();
    favorites.remove_all(&[b()]).unwrap();
    favorites.replace_if_unchanged(&[b()], &[a()]).unwrap();
    assert_eq!(0, favorites.revision());
}

#[test]
fn a_failed_write_of_any_edit_leaves_the_list_as_it_was() {
    for (name, edit) in edits::<FailingStore>() {
        let favorites = Favorites::new(FailingStore {
            stored: strings(&["a", "x"]),
        });

        assert!(edit(&favorites).is_err(), "{name}");
        assert_eq!(
            0,
            favorites.revision(),
            "{name}: failed writes publish no change"
        );
        assert_eq!(vec![a(), x()], favorites.all().unwrap(), "{name}");
    }
}

#[test]
fn a_heart_stored_twice_is_read_once_and_the_file_is_left_alone() {
    let store = FakeStore::new(&["b", "a", "b", "c", "a"]);
    let favorites = Favorites::new(store.clone());

    assert_eq!(
        vec![TrackId::new("b"), TrackId::new("a"), TrackId::new("c")],
        favorites.all().unwrap()
    );
    // Reading writes nothing; the next edit writes the list as it is held.
    assert_eq!(0, store.writes());
    assert_eq!(strings(&["b", "a", "b", "c", "a"]), store.stored());
    favorites.toggle(&TrackId::new("d")).unwrap();
    assert_eq!(strings(&["d", "b", "a", "c"]), store.stored());
}
