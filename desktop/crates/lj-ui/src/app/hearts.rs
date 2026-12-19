// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! When each heart was given (the times half of the phone's `launchFavoriteRecorder`,
//! SmartLogRecorder.kt:236-282; its impression half is the SMART service's `log_hearts`).
//!
//! Every durable change of the favourites (a heart, a bulk edit, a duplicate merge or its undo, a
//! restore) is diffed against the last list seen. While "Save listening history" is on a new heart
//! is given the time of the change; with it off it gets none; a heart taken back loses its time
//! either way (SmartLogRecorder.kt:268-272). The first list seen is the baseline: it records
//! nothing and drops the times of tracks no longer hearted (SmartLogRecorder.kt:262-266).
//!
//! The times are one store for the whole program, as on the phone (a Koin single,
//! History.android.kt:231): a merge on its own thread moves them through the same one
//! (`favoriteTimes?.move`, TrackDuplicates.kt:924-928), and Clear listening history empties it
//! (`forgetFavoriteTimes`, App.kt:4810).

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use lj_history::favorite_times::FavoriteTimes;
use lj_history::files::{names, LinesFile, LinesStore, SinceRead};
use lj_history::smart_recorder::favourite_changes;
use lj_history::types::TrackId;

pub type HeartTimes<S = LinesFile> = FavoriteTimes<Noted<S>>;

/// The heart times' store, which also notes that a read or a write of it failed: the times only
/// log it, and the window tells the listener ([`Hearts::observe`]).
pub struct Noted<S> {
    store: S,
    failed: Arc<AtomicBool>,
}

impl<S> Noted<S> {
    pub fn new(store: S) -> Self {
        Noted {
            store,
            failed: Arc::new(AtomicBool::new(false)),
        }
    }

    fn noted<T>(&self, result: io::Result<T>) -> io::Result<T> {
        if result.is_err() {
            self.failed.store(true, Ordering::SeqCst);
        }
        result
    }
}

impl<S: LinesStore> LinesStore for Noted<S> {
    fn read(&mut self) -> io::Result<Vec<String>> {
        let r = self.store.read();
        self.noted(r)
    }

    fn write(&mut self, lines: &[String]) -> io::Result<()> {
        let r = self.store.write(lines);
        self.noted(r)
    }

    fn append(&mut self, lines: &[String]) -> io::Result<()> {
        let r = self.store.append(lines);
        self.noted(r)
    }

    fn since_read(&mut self) -> io::Result<SinceRead> {
        let r = self.store.since_read();
        self.noted(r)
    }

    fn write_if_unchanged(&mut self, lines: &[String]) -> io::Result<bool> {
        let r = self.store.write_if_unchanged(lines);
        self.noted(r)
    }
}

/// The heart times and the last favourites seen.
pub struct Hearts<S: LinesStore = LinesFile> {
    pub times: Arc<HeartTimes<S>>,
    /// Set by the times' store when a read or write of it failed.
    failed: Arc<AtomicBool>,
    /// A heart's time was not saved, and the listener was told: not told again until a time is
    /// saved again.
    told: bool,
    /// A heart's time was just not saved: for the window to tell, once.
    pub untold: bool,
    seen: Option<Vec<String>>,
    /// [`lj_backup::device::restore_generation`] when the times were last read: a restore that
    /// committed since (it writes `favorite_times.txt`) makes them read again before a change is
    /// written, so the copy from before it never goes over the restored times.
    generation: u64,
}

impl Hearts<LinesFile> {
    /// The times in `favorite_times.txt` of the data folder (read at the first change).
    pub fn in_dir(data: &Path) -> Self {
        Hearts::new(LinesFile::new(data.join(names::FAVORITE_TIMES)))
    }
}

impl<S: LinesStore> Hearts<S> {
    /// The times kept in `store`.
    pub fn new(store: S) -> Self {
        let store = Noted::new(store);
        let failed = Arc::clone(&store.failed);
        Hearts {
            times: Arc::new(FavoriteTimes::new(store)),
            failed,
            told: false,
            untold: false,
            seen: None,
            generation: lj_backup::device::restore_generation(),
        }
    }

    /// The favourites as they are now (`current`), newest first; `recording`: "Save listening
    /// history" is on.
    pub fn observe(&mut self, current: &[String], recording: bool, now_ms: i64) {
        if self.seen.as_deref() == Some(current) {
            return;
        }
        // Under the data folder's lock, as every writer of a file a restore replaces: a restore
        // cannot commit between the check and the write. A duplicate merge, which holds it for
        // long, changes no favourites the window sees until it has let go.
        let _data = lj_backup::device::lock_data();
        let generation = lj_backup::device::restore_generation();
        if generation != self.generation {
            self.generation = generation;
            self.times.reload();
        }
        let Some(before) = self.seen.replace(current.to_vec()) else {
            let hearted: std::collections::HashSet<&str> =
                current.iter().map(String::as_str).collect();
            let stale: Vec<TrackId> = self
                .times
                .all()
                .iter()
                .map(|(id, _)| id.clone())
                .filter(|id| !hearted.contains(id.as_str()))
                .collect();
            if !stale.is_empty() {
                self.times.update(&[], &stale, now_ms);
            }
            return;
        };
        let (added, removed) = favourite_changes(&before, current);
        if added.is_empty() && removed.is_empty() {
            return;
        }
        let ids = |list: &[String]| list.iter().map(TrackId::new).collect::<Vec<_>>();
        // When a song was hearted is listening data: kept only while the history is.
        let added = if recording { ids(&added) } else { Vec::new() };
        // Only this change's own failure counts: the lock keeps every other writer of the times
        // out meanwhile.
        self.failed.store(false, Ordering::SeqCst);
        self.times.update(&added, &ids(&removed), now_ms);
        if self.failed.swap(false, Ordering::SeqCst) {
            // The heart itself is in the favourites, a store of its own; only when it was given
            // is lost. A heart taken back whose time stays loses nothing: the next start drops
            // the time of a track no longer hearted.
            if !added.is_empty() && !self.told {
                self.told = true;
                self.untold = true;
            }
        } else if !added.is_empty() {
            self.told = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lj_history::files::MemoryLinesStore;

    fn list(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| (*s).to_owned()).collect()
    }

    fn times<S: LinesStore>(h: &Hearts<S>) -> Vec<(String, i64)> {
        h.times
            .all()
            .iter()
            .map(|(id, at)| (id.as_str().to_owned(), *at))
            .collect()
    }

    // SmartLogRecorderTest.heartTimesAreKeptOnlyWhileHistoryIsOnAndAHeartTakenBackAlwaysLosesIts
    #[test]
    fn heart_times_are_kept_only_while_history_is_on_and_a_heart_taken_back_always_loses_its() {
        let mut h = Hearts::new(MemoryLinesStore::default());
        h.observe(&[], true, 0);

        h.observe(&list(&["a"]), true, 100);
        assert_eq!(times(&h), [("a".to_owned(), 100)]);

        // "Save listening history" off: a heart is still a heart, but when it was given is not kept.
        h.observe(&list(&["b", "a"]), false, 200);
        assert_eq!(times(&h), [("a".to_owned(), 100)]);

        // Taking a heart back removes its time whatever the setting says.
        h.observe(&list(&["b"]), false, 300);
        assert_eq!(times(&h), []);
    }

    #[test]
    fn the_first_list_seen_records_nothing_and_drops_times_of_tracks_no_longer_hearted() {
        let store = MemoryLinesStore::default();
        FavoriteTimes::new(store.clone()).update(
            &[TrackId::new("kept"), TrackId::new("gone")],
            &[],
            10,
        );
        let mut h = Hearts::new(store);
        h.observe(&list(&["new", "kept"]), true, 500);
        assert_eq!(times(&h), [("kept".to_owned(), 10)]);
        // The next change is diffed against that baseline.
        h.observe(&list(&["later", "new", "kept"]), true, 600);
        assert_eq!(
            times(&h),
            [("kept".to_owned(), 10), ("later".to_owned(), 600)]
        );
    }

    #[test]
    fn a_merge_moved_time_is_not_stamped_again_when_the_survivor_appears() {
        let mut h = Hearts::new(MemoryLinesStore::default());
        h.observe(&[], true, 0);
        h.observe(&list(&["copy"]), true, 10);
        h.observe(&list(&["other", "copy"]), true, 50);
        // The merge moves the copy's heart time to the kept track before the favourites change.
        h.times
            .move_times(&[TrackId::new("copy")], &TrackId::new("kept"));
        h.observe(&list(&["other", "kept"]), true, 900);
        assert_eq!(
            times(&h),
            [("other".to_owned(), 50), ("kept".to_owned(), 10)]
        );
    }

    /// A store whose writes fail while `broken` is set.
    #[derive(Clone, Default)]
    struct Breaks {
        lines: MemoryLinesStore,
        broken: Arc<AtomicBool>,
    }

    impl LinesStore for Breaks {
        fn read(&mut self) -> io::Result<Vec<String>> {
            self.lines.read()
        }

        fn write(&mut self, lines: &[String]) -> io::Result<()> {
            if self.broken.load(Ordering::SeqCst) {
                return Err(io::Error::other("disk full"));
            }
            self.lines.write(lines)
        }
    }

    #[test]
    fn a_heart_whose_time_could_not_be_saved_is_told_once_until_a_time_saves_again() {
        let store = Breaks::default();
        let broken = Arc::clone(&store.broken);
        let mut h = Hearts::new(store);
        h.observe(&[], true, 0);
        broken.store(true, Ordering::SeqCst);
        h.observe(&list(&["a"]), true, 100);
        assert!(std::mem::take(&mut h.untold), "the first failure is told");
        h.observe(&list(&["b", "a"]), true, 200);
        assert!(!h.untold, "the same run of failures is told once");
        // A heart taken back whose time stays loses nothing.
        h.observe(&list(&["a"]), true, 250);
        assert!(!h.untold);
        broken.store(false, Ordering::SeqCst);
        h.observe(&list(&["c", "a"]), true, 300);
        assert!(!h.untold);
        assert_eq!(times(&h), [("c".to_owned(), 300)]);
        // Saved once again: the next failure is told again.
        broken.store(true, Ordering::SeqCst);
        h.observe(&list(&["d", "c", "a"]), true, 400);
        assert!(h.untold);
    }
}
