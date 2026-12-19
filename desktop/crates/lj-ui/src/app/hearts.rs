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

use std::path::Path;
use std::sync::Arc;

use lj_history::favorite_times::FavoriteTimes;
use lj_history::files::{names, LinesFile, LinesStore};
use lj_history::smart_recorder::favourite_changes;
use lj_history::types::TrackId;

pub type HeartTimes<S = LinesFile> = FavoriteTimes<S>;

/// The heart times and the last favourites seen.
pub struct Hearts<S: LinesStore = LinesFile> {
    pub times: Arc<HeartTimes<S>>,
    seen: Option<Vec<String>>,
    /// [`lj_backup::device::restore_generation`] when the times were last read: a restore that
    /// committed since (it writes `favorite_times.txt`) makes them read again before a change is
    /// written, so the copy from before it never goes over the restored times.
    generation: u64,
}

impl Hearts<LinesFile> {
    /// The times in `favorite_times.txt` of the data folder (read at the first change).
    pub fn in_dir(data: &Path) -> Self {
        Hearts::new(FavoriteTimes::new(LinesFile::new(
            data.join(names::FAVORITE_TIMES),
        )))
    }
}

impl<S: LinesStore> Hearts<S> {
    pub fn new(times: HeartTimes<S>) -> Self {
        Hearts {
            times: Arc::new(times),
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
        self.times.update(&added, &ids(&removed), now_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lj_history::files::MemoryLinesStore;

    fn list(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| (*s).to_owned()).collect()
    }

    fn times(h: &Hearts<MemoryLinesStore>) -> Vec<(String, i64)> {
        h.times
            .all()
            .iter()
            .map(|(id, at)| (id.as_str().to_owned(), *at))
            .collect()
    }

    // SmartLogRecorderTest.heartTimesAreKeptOnlyWhileHistoryIsOnAndAHeartTakenBackAlwaysLosesIts
    #[test]
    fn heart_times_are_kept_only_while_history_is_on_and_a_heart_taken_back_always_loses_its() {
        let mut h = Hearts::new(FavoriteTimes::new(MemoryLinesStore::default()));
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
        let mut h = Hearts::new(FavoriteTimes::new(store));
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
        let mut h = Hearts::new(FavoriteTimes::new(MemoryLinesStore::default()));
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
}
