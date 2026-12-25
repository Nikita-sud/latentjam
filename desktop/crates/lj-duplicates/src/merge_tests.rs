// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: composeApp/src/commonTest/.../app/TrackDuplicatesTest.kt (DuplicateMergeTest,
// MergedMembershipTest) and DuplicateMergeActionTest.kt, with the same expectations, five of the
// seven tests of deleting files among them. Not ported, because the desktop has no such path:
// the three of coroutine cancellation, and the two of deleting files that are about a page left
// under a running merge (leavingDuringFinalRefreshCannotOpenANativeDeletePrompt,
// aMergeThePageWasLeftUnderMovesEverythingAndAsksToDeleteNothing): a desktop merge runs to its
// end on a thread of its own, and its question was the window's own dialog, not a system prompt
// that could open over another page. The undo tests at the end are the desktop's own.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io;

use lj_history::files::MemoryLinesStore;
use lj_history::{ListenEvent, ListeningHistory, MemoryHistoryStore};
use lj_library::{Playlist, PlaylistStore};

use super::*;
use crate::describe_duplicate_group;

#[derive(Default)]
struct PlaylistMemory(Vec<String>);

impl PlaylistStore for PlaylistMemory {
    fn read(&mut self) -> io::Result<Vec<String>> {
        Ok(self.0.clone())
    }
    fn write(&mut self, lines: &[String]) -> io::Result<()> {
        self.0 = lines.to_vec();
        Ok(())
    }
}

type Playlists = DefaultPlaylists<PlaylistMemory>;
type Hearts = Favorites<MemoryLinesStore>;
type History = ListeningHistory<MemoryHistoryStore>;

fn playlists() -> Playlists {
    DefaultPlaylists::new(PlaylistMemory::default())
}

fn hearts(ids: &[&str]) -> Hearts {
    let f = Favorites::new(MemoryLinesStore::default());
    f.replace(&ids.iter().map(HistoryId::new).collect::<Vec<_>>())
        .unwrap();
    f
}

fn hearted(f: &dyn MergeFavorites) -> Vec<String> {
    f.all()
        .unwrap()
        .iter()
        .map(|i| i.as_str().to_owned())
        .collect()
}

fn listen(id: &str, started: i64, completed: bool) -> ListenEvent {
    ListenEvent::new(
        HistoryId::new(id),
        started,
        if completed { 200_000 } else { 10_000 },
        Some(200_000),
        completed,
        !completed,
    )
}

fn history_of(events: &[ListenEvent]) -> History {
    let h = ListeningHistory::new(MemoryHistoryStore::default());
    for e in events {
        h.record(e.clone()).unwrap();
    }
    h
}

fn track_ids(h: &History) -> Vec<String> {
    h.all_events()
        .unwrap()
        .iter()
        .map(|e| e.track_id.as_str().to_owned())
        .collect()
}

fn stat_keys(h: &History) -> HashSet<String> {
    h.stats()
        .unwrap()
        .iter()
        .map(|(k, _)| k.as_str().to_owned())
        .collect()
}

fn track(id: &str) -> TrackDescriptor {
    TrackDescriptor {
        title: Some(id.to_owned()),
        ..TrackDescriptor::new(id)
    }
}

fn set(ids: &[&str]) -> HashSet<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

fn strings(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

fn rows(p: &Playlists) -> Vec<String> {
    p.all().unwrap()[0].track_ids.clone()
}

struct RefusingPlaylists<'a>(&'a Playlists);

impl MergePlaylists for RefusingPlaylists<'_> {
    fn all(&self) -> io::Result<Vec<Playlist>> {
        self.0.all()
    }
    fn replace_tracks_if_unchanged(
        &self,
        _: &str,
        _: &[TrackId],
        _: &[TrackId],
        _: Option<&[TrackId]>,
        _: Option<&[TrackId]>,
    ) -> io::Result<bool> {
        Ok(false)
    }
}

struct RefusingFavorites<'a>(&'a Hearts);

impl MergeFavorites for RefusingFavorites<'_> {
    fn all(&self) -> io::Result<Vec<HistoryId>> {
        self.0.all()
    }
    fn replace_if_unchanged(&self, _: &[HistoryId], _: &[HistoryId]) -> io::Result<bool> {
        Ok(false)
    }
}

struct BrokenHistory;

impl MergeHistory for BrokenHistory {
    fn rewrite(&self, _: &mut LogRewrite<'_>) -> lj_history::Result<()> {
        Err(lj_history::Error::Io(io::Error::other("disk unavailable")))
    }
}

fn merge(
    group: &[TrackDescriptor],
    survivor: &str,
    playlists: &dyn MergePlaylists,
    favorites: &dyn MergeFavorites,
    history: &dyn MergeHistory,
    hidden: &mut Vec<String>,
) -> Result<usize, MergeError> {
    let mut journal = MergeJournal::default();
    merge_duplicate_group(
        group,
        survivor,
        playlists,
        favorites,
        history,
        &mut journal,
        &mut |t| {
            hidden.push(t.id.0.clone());
            Ok(())
        },
    )
}

// --- DuplicateMergeTest ---

#[test]
fn rejected_playlist_cas_aborts_before_favorites_or_tracks_are_removed() {
    let backing = playlists();
    backing.create("Mix", &[TrackId::new("duplicate")]).unwrap();
    let favorites = hearts(&["duplicate"]);
    let history = history_of(&[listen("duplicate", 1_000, true)]);
    let mut hidden = Vec::new();
    let failure = merge(
        &[track("survivor"), track("duplicate")],
        "survivor",
        &RefusingPlaylists(&backing),
        &favorites,
        &history,
        &mut hidden,
    );
    assert!(matches!(failure, Err(MergeError::Changed(_))));
    assert_eq!(hearted(&favorites), strings(&["duplicate"]));
    assert!(hidden.is_empty());
    assert_eq!(stat_keys(&history), set(&["duplicate"]));
}

#[test]
fn rejected_favorites_cas_aborts_before_tracks_are_removed() {
    let p = playlists();
    p.create("Mix", &[TrackId::new("duplicate")]).unwrap();
    let backing = hearts(&["duplicate"]);
    let history = history_of(&[listen("duplicate", 1_000, true)]);
    let mut hidden = Vec::new();
    let failure = merge(
        &[track("survivor"), track("duplicate")],
        "survivor",
        &p,
        &RefusingFavorites(&backing),
        &history,
        &mut hidden,
    );
    assert!(matches!(failure, Err(MergeError::Changed(_))));
    assert_eq!(rows(&p), strings(&["survivor"]));
    assert_eq!(hearted(&backing), strings(&["duplicate"]));
    assert!(hidden.is_empty());
    assert_eq!(stat_keys(&history), set(&["duplicate"]));
}

#[test]
fn a_merge_gives_the_kept_copy_the_earliest_heart_time_of_the_copies() {
    use lj_history::favorite_times::FavoriteTimes;
    let times = FavoriteTimes::new(MemoryLinesStore::default());
    times.update(&[HistoryId::new("duplicate")], &[], 200);
    times.update(&[HistoryId::new("other")], &[], 100);
    times.update(&[HistoryId::new("survivor")], &[], 300);
    let backing = hearts(&["duplicate", "other", "survivor"]);
    let history = history_of(&[]);
    let mut hidden = Vec::new();
    merge(
        &[track("survivor"), track("duplicate"), track("other")],
        "survivor",
        &playlists(),
        &TimedFavorites {
            favorites: &backing,
            times: &times,
        },
        &history,
        &mut hidden,
    )
    .unwrap();
    assert_eq!(hearted(&backing), strings(&["survivor"]));
    let kept: Vec<(String, i64)> = times
        .all()
        .iter()
        .map(|(id, at)| (id.as_str().to_owned(), *at))
        .collect();
    assert_eq!(kept, [("survivor".to_owned(), 100)]);
}

#[test]
fn a_merge_of_copies_no_one_hearted_leaves_the_heart_times_alone() {
    use lj_history::favorite_times::FavoriteTimes;
    let times = FavoriteTimes::new(MemoryLinesStore::default());
    times.update(&[HistoryId::new("elsewhere")], &[], 50);
    let backing = hearts(&["elsewhere"]);
    let mut hidden = Vec::new();
    merge(
        &[track("survivor"), track("duplicate")],
        "survivor",
        &playlists(),
        &TimedFavorites {
            favorites: &backing,
            times: &times,
        },
        &history_of(&[]),
        &mut hidden,
    )
    .unwrap();
    assert_eq!(times.all().len(), 1);
    assert_eq!(times.all().get(&HistoryId::new("elsewhere")), Some(&50));
}

#[test]
fn successful_merge_rewrites_references_before_hiding_losers() {
    let p = playlists();
    p.create(
        "Mix",
        &[
            TrackId::new("before"),
            TrackId::new("duplicate"),
            TrackId::new("survivor"),
        ],
    )
    .unwrap();
    let favorites = hearts(&["duplicate"]);
    let mut log: Vec<ListenEvent> = (0..30)
        .map(|i| listen("survivor", 1_000 + i, true))
        .collect();
    log.extend((0..15).map(|i| listen("duplicate", 5_000 + i, i < 10)));
    log.push(listen("before", 9_000, true));
    let history = history_of(&log);
    let mut hidden = Vec::new();
    let mut journal = MergeJournal::default();
    let moved = merge_duplicate_group(
        &[track("survivor"), track("duplicate")],
        "survivor",
        &p,
        &favorites,
        &history,
        &mut journal,
        &mut |loser| {
            assert_eq!(rows(&p), strings(&["before", "survivor"]));
            assert_eq!(hearted(&favorites), strings(&["survivor"]));
            assert_eq!(stat_keys(&history), set(&["survivor", "before"]));
            hidden.push(loser.id.0.clone());
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(hidden, strings(&["duplicate"]));
    assert_eq!(moved, 15);
    let stats = history.stats().unwrap();
    let kept = stats.get(&HistoryId::new("survivor")).unwrap();
    assert_eq!(kept.plays, 45);
    assert_eq!(kept.completions, 40);
    assert_eq!(kept.skips, 5);
    assert_eq!(kept.last_played_at_ms, 5_014);
    let expected: Vec<ListenEvent> = log
        .iter()
        .map(|e| {
            if e.track_id.as_str() == "duplicate" {
                ListenEvent {
                    track_id: HistoryId::new("survivor"),
                    ..e.clone()
                }
            } else {
                e.clone()
            }
        })
        .collect();
    let all: Vec<ListenEvent> = history
        .all_events()
        .unwrap()
        .iter()
        .map(|e| (**e).clone())
        .collect();
    assert_eq!(all, expected);
    assert_eq!(stats.get(&HistoryId::new("before")).unwrap().plays, 1);
}

#[test]
fn a_merge_taken_up_again_moves_no_listen_twice() {
    let p = playlists();
    let favorites = hearts(&[]);
    let history = history_of(&[
        listen("survivor", 1_000, true),
        listen("duplicate", 2_000, true),
    ]);
    let group = [track("survivor"), track("duplicate")];
    let mut journal = MergeJournal::default();
    let first = merge_duplicate_group(
        &group,
        "survivor",
        &p,
        &favorites,
        &history,
        &mut journal,
        &mut |_| Err("could not hide".into()),
    );
    assert!(matches!(first, Err(MergeError::Hide(_))));
    let after = history.all_events().unwrap();
    assert_eq!(track_ids(&history), strings(&["survivor", "survivor"]));
    let mut hidden = Vec::new();
    assert_eq!(
        merge(&group, "survivor", &p, &favorites, &history, &mut hidden).unwrap(),
        0
    );
    assert_eq!(history.all_events().unwrap(), after);
    assert_eq!(
        history
            .stats()
            .unwrap()
            .get(&HistoryId::new("survivor"))
            .unwrap()
            .plays,
        2
    );
}

#[test]
fn a_history_that_cannot_be_written_stops_the_merge_before_any_copy_goes() {
    let p = playlists();
    let favorites = hearts(&[]);
    let backing = history_of(&[listen("duplicate", 2_000, true)]);
    let mut hidden = Vec::new();
    let failure = merge(
        &[track("survivor"), track("duplicate")],
        "survivor",
        &p,
        &favorites,
        &BrokenHistory,
        &mut hidden,
    );
    assert!(matches!(failure, Err(MergeError::History(_))));
    assert!(hidden.is_empty());
    assert_eq!(stat_keys(&backing), set(&["duplicate"]));
}

// --- MergedMembershipTest ---

#[test]
fn duplicates_become_the_survivor_in_place_and_repeats_collapse() {
    assert_eq!(
        merged_membership(
            &strings(&["a", "dup1", "b", "dup2", "keep"]),
            &set(&["dup1", "dup2"]),
            "keep"
        ),
        Some(strings(&["a", "keep", "b"]))
    );
}

#[test]
fn lists_without_the_group_need_no_write() {
    assert_eq!(
        merged_membership(&strings(&["a", "b"]), &set(&["dup"]), "keep"),
        None
    );
}

#[test]
fn survivor_already_first_means_the_duplicate_row_simply_drops() {
    assert_eq!(
        merged_membership(&strings(&["keep", "a", "dup"]), &set(&["dup"]), "keep"),
        Some(strings(&["keep", "a"]))
    );
}

// --- DuplicateMergeActionTest ---

fn selection(keep: &str, other: &str) -> (crate::DuplicateGroup, String) {
    let group = describe_duplicate_group(
        &[track(keep), track(other)],
        &|_| 0,
        &HashSet::new(),
        &HashMap::new(),
    );
    (group, keep.to_owned())
}

#[test]
fn bulk_hide_runs_once_after_every_groups_references_are_safe() {
    let p = playlists();
    p.create("Mix", &[TrackId::new("2"), TrackId::new("4")])
        .unwrap();
    let favorites = hearts(&["4"]);
    let history = history_of(&[]);
    let events = RefCell::new(Vec::<String>::new());
    let outcome = perform_duplicate_merge(
        &[selection("1", "2"), selection("3", "4")],
        &p,
        &favorites,
        &history,
        MergeHooks {
            hide: Box::new(|copies| {
                assert_eq!(
                    copies.iter().map(|t| t.id.0.clone()).collect::<Vec<_>>(),
                    strings(&["2", "4"])
                );
                assert_eq!(rows(&p), strings(&["1", "3"]));
                assert_eq!(hearted(&favorites), strings(&["3"]));
                events.borrow_mut().push("hide".into());
                Ok(())
            }),
            data_changed: Box::new(|| {
                events.borrow_mut().push("publish".into());
                Ok(())
            }),
            ..MergeHooks::default()
        },
    );
    assert!(outcome.error.is_none());
    assert_eq!(*events.borrow(), strings(&["hide", "publish"]));
}

#[test]
fn partially_rewritten_memberships_are_published_after_favorites_conflict() {
    let p = playlists();
    p.create("Mix", &[TrackId::new("2")]).unwrap();
    let backing = hearts(&["2"]);
    let published = RefCell::new(false);
    let outcome = perform_duplicate_merge(
        &[selection("1", "2")],
        &p,
        &RefusingFavorites(&backing),
        &history_of(&[]),
        MergeHooks {
            hide: Box::new(|_| panic!("must keep files on conflict")),
            data_changed: Box::new(|| {
                assert_eq!(rows(&p), strings(&["1"]));
                *published.borrow_mut() = true;
                Ok(())
            }),
            ..MergeHooks::default()
        },
    );
    assert!(matches!(outcome.error, Some(MergeError::Changed(_))));
    assert!(*published.borrow());
    assert_eq!(hearted(&backing), strings(&["2"]));
}

#[test]
fn a_hide_that_fails_is_reported_after_publishing_durable_changes() {
    // The phone's cancellationIsPreservedAfterPublishingDurableChanges: there the hide is cancelled.
    let published = RefCell::new(false);
    let outcome = perform_duplicate_merge(
        &[selection("1", "2")],
        &playlists(),
        &hearts(&[]),
        &history_of(&[]),
        MergeHooks {
            hide: Box::new(|_| Err("leaving settings".into())),
            data_changed: Box::new(|| {
                *published.borrow_mut() = true;
                Ok(())
            }),
            ..MergeHooks::default()
        },
    );
    assert!(matches!(outcome.error, Some(MergeError::Hide(ref m)) if m == "leaving settings"));
    assert!(*published.borrow());
}

#[test]
fn listens_follow_the_kept_copies_before_any_copy_is_hidden() {
    let history = history_of(&[
        listen("1", 100, true),
        listen("2", 200, true),
        listen("4", 300, true),
        listen("4", 400, false),
    ]);
    let events = RefCell::new(Vec::<String>::new());
    perform_duplicate_merge(
        &[selection("1", "2"), selection("3", "4")],
        &playlists(),
        &hearts(&[]),
        &history,
        MergeHooks {
            hide: Box::new(|_| {
                assert_eq!(stat_keys(&history), set(&["1", "3"]));
                events.borrow_mut().push("hide".into());
                Ok(())
            }),
            listens_moved: Box::new(|| events.borrow_mut().push("history".into())),
            data_changed: Box::new(|| {
                events.borrow_mut().push("publish".into());
                Ok(())
            }),
            ..MergeHooks::default()
        },
    );
    assert_eq!(*events.borrow(), strings(&["hide", "history", "publish"]));
    let stats = history.stats().unwrap();
    assert_eq!(stats.get(&HistoryId::new("1")).unwrap().plays, 2);
    let third = stats.get(&HistoryId::new("3")).unwrap();
    assert_eq!(third.plays, 2);
    assert_eq!(third.skips, 1);
    let starts: Vec<i64> = history
        .all_events()
        .unwrap()
        .iter()
        .map(|e| e.started_at_ms)
        .collect();
    assert_eq!(starts, vec![100, 200, 300, 400]);
}

#[test]
fn copies_that_were_never_played_change_no_history() {
    let history = history_of(&[listen("1", 100, true), listen("9", 200, true)]);
    let before = history.all_events().unwrap();
    perform_duplicate_merge(
        &[selection("1", "2")],
        &playlists(),
        &hearts(&[]),
        &history,
        MergeHooks {
            listens_moved: Box::new(|| panic!("no listen moved")),
            ..MergeHooks::default()
        },
    );
    assert_eq!(history.all_events().unwrap(), before);
}

#[test]
fn listens_moved_before_a_later_group_failed_are_still_announced() {
    let backing = hearts(&["4"]);
    let history = history_of(&[listen("2", 200, true), listen("4", 300, true)]);
    let announced = RefCell::new(0);
    let outcome = perform_duplicate_merge(
        &[selection("1", "2"), selection("3", "4")],
        &playlists(),
        &RefusingFavorites(&backing),
        &history,
        MergeHooks {
            hide: Box::new(|_| panic!("must keep files on conflict")),
            listens_moved: Box::new(|| *announced.borrow_mut() += 1),
            ..MergeHooks::default()
        },
    );
    assert!(matches!(outcome.error, Some(MergeError::Changed(_))));
    assert_eq!(*announced.borrow(), 1);
    assert_eq!(track_ids(&history), strings(&["1", "4"]));
}

#[test]
fn every_copy_whose_references_moved_is_remembered_with_its_survivor() {
    let events = RefCell::new(Vec::<String>::new());
    let remembered = RefCell::new(Vec::<(String, String)>::new());
    perform_duplicate_merge(
        &[selection("1", "2"), selection("3", "4")],
        &playlists(),
        &hearts(&[]),
        &history_of(&[]),
        MergeHooks {
            hide: Box::new(|_| {
                events.borrow_mut().push("hide".into());
                Ok(())
            }),
            copies_merged: Box::new(|merged| {
                remembered.borrow_mut().extend_from_slice(merged);
                events.borrow_mut().push("remember".into());
                Ok(())
            }),
            data_changed: Box::new(|| {
                events.borrow_mut().push("publish".into());
                Ok(())
            }),
            ..MergeHooks::default()
        },
    );
    assert_eq!(
        *remembered.borrow(),
        vec![
            ("2".to_owned(), "1".to_owned()),
            ("4".to_owned(), "3".to_owned())
        ]
    );
    assert_eq!(*events.borrow(), strings(&["hide", "remember", "publish"]));
}

#[test]
fn copies_merged_before_a_later_group_failed_are_still_remembered() {
    let backing = hearts(&["4"]);
    let remembered = RefCell::new(Vec::<(String, String)>::new());
    let outcome = perform_duplicate_merge(
        &[selection("1", "2"), selection("3", "4")],
        &playlists(),
        &RefusingFavorites(&backing),
        &history_of(&[listen("2", 200, true)]),
        MergeHooks {
            hide: Box::new(|_| panic!("must keep files on conflict")),
            copies_merged: Box::new(|merged| {
                remembered.borrow_mut().extend_from_slice(merged);
                Ok(())
            }),
            ..MergeHooks::default()
        },
    );
    assert!(outcome.error.is_some());
    assert_eq!(*remembered.borrow(), vec![("2".to_owned(), "1".to_owned())]);
}

#[test]
fn not_in_smart_set_on_a_copy_that_went_follows_the_song_to_the_track_that_was_kept() {
    let exclusions = SmartExclusions::new(MemoryLinesStore::default());
    exclusions.exclude_track(&HistoryId::new("mp3")).unwrap();
    exclusions.exclude_track(&HistoryId::new("other")).unwrap();
    let taken = carry_smart_exclusions(
        &exclusions,
        &[
            ("mp3".to_owned(), "flac".to_owned()),
            ("live".to_owned(), "studio".to_owned()),
        ],
    )
    .unwrap();
    assert_eq!(taken, strings(&["flac"]));
    let ids: HashSet<String> = exclusions
        .load()
        .unwrap()
        .track_ids
        .iter()
        .map(|i| i.as_str().to_owned())
        .collect();
    assert_eq!(ids, set(&["mp3", "other", "flac"]));
}

// --- One rewrite of the log for all groups ---

/// A log that counts its rewrites, and refuses them while `full`.
struct CountedHistory<'a> {
    log: &'a History,
    rewrites: Cell<usize>,
    full: Cell<bool>,
}

impl<'a> CountedHistory<'a> {
    fn new(log: &'a History) -> Self {
        CountedHistory {
            log,
            rewrites: Cell::new(0),
            full: Cell::new(false),
        }
    }
}

impl MergeHistory for CountedHistory<'_> {
    fn rewrite(&self, rewrite: &mut LogRewrite<'_>) -> lj_history::Result<()> {
        self.rewrites.set(self.rewrites.get() + 1);
        if self.full.get() {
            return Err(lj_history::Error::Io(io::Error::other("disk full")));
        }
        MergeHistory::rewrite(self.log, rewrite)
    }
}

#[test]
fn the_log_is_rewritten_once_for_all_groups() {
    let log = history_of(&[
        listen("2", 100, true),
        listen("9", 200, true),
        listen("4", 300, true),
        listen("6", 400, true),
        listen("5", 500, true),
    ]);
    let before = log.all_events().unwrap();
    let history = CountedHistory::new(&log);
    let p = playlists();
    p.create("Mix", &["2", "4", "6"].map(TrackId::new)).unwrap();
    let announced = Cell::new(0);
    let outcome = perform_duplicate_merge(
        &[
            selection("1", "2"),
            selection("3", "4"),
            selection("5", "6"),
        ],
        &p,
        &hearts(&[]),
        &history,
        MergeHooks {
            hide: Box::new(|copies| {
                // Out of sight only when their listens are safe.
                assert_eq!(track_ids(&log), strings(&["1", "9", "3", "5", "5"]));
                let ids: Vec<String> = copies.iter().map(|t| t.id.0.clone()).collect();
                assert_eq!(ids, strings(&["2", "4", "6"]));
                Ok(())
            }),
            listens_moved: Box::new(|| announced.set(announced.get() + 1)),
            ..MergeHooks::default()
        },
    );
    assert!(outcome.error.is_none());
    assert_eq!(history.rewrites.get(), 1);
    assert_eq!(announced.get(), 1);
    assert_eq!(outcome.listens_moved, 3);
    assert_eq!(rows(&p), strings(&["1", "3", "5"]));

    let report = undo_merge::<MemoryLinesStore>(&outcome.journal, &p, &hearts(&[]), &history, None);
    assert!(report.error.is_none());
    assert_eq!(history.rewrites.get(), 2);
    assert_eq!(log.all_events().unwrap(), before);
    assert_eq!(rows(&p), strings(&["2", "4", "6"]));
}

#[test]
fn listens_go_through_a_kept_track_that_goes_itself_and_come_back_to_their_own_copy() {
    // 1 into 2, then 2 into 3; 4 is named by two groups and went with the first.
    let log = history_of(&[
        listen("1", 100, true),
        listen("2", 200, true),
        listen("3", 300, true),
        listen("4", 400, true),
    ]);
    let before = log.all_events().unwrap();
    let history = CountedHistory::new(&log);
    let outcome = perform_duplicate_merge(
        &[
            selection("2", "1"),
            selection("3", "2"),
            selection("5", "4"),
            selection("6", "4"),
        ],
        &playlists(),
        &hearts(&[]),
        &history,
        MergeHooks::default(),
    );
    assert!(outcome.error.is_none());
    assert_eq!(history.rewrites.get(), 1);
    assert_eq!(track_ids(&log), strings(&["3", "3", "3", "5"]));
    let moves: Vec<(&str, &str)> = (outcome.journal.listens.iter())
        .map(|m| (m.from.as_str(), m.to.as_str()))
        .collect();
    assert_eq!(moves, [("1", "3"), ("2", "3"), ("4", "5")]);
    let report = undo_merge::<MemoryLinesStore>(
        &outcome.journal,
        &playlists(),
        &hearts(&[]),
        &history,
        None,
    );
    assert!(report.error.is_none());
    assert_eq!(log.all_events().unwrap(), before);
}

#[test]
fn a_merge_whose_listens_could_not_move_hides_nothing_and_can_be_undone_or_repeated() {
    let log = history_of(&[listen("2", 100, true), listen("4", 200, true)]);
    let history = CountedHistory::new(&log);
    history.full.set(true);
    let p = playlists();
    p.create("Mix", &["2", "4"].map(TrackId::new)).unwrap();
    let favorites = hearts(&["4"]);
    let merges = [selection("1", "2"), selection("3", "4")];
    let outcome = perform_duplicate_merge(
        &merges,
        &p,
        &favorites,
        &history,
        MergeHooks {
            hide: Box::new(|_| panic!("their listens are still theirs")),
            copies_merged: Box::new(|_| panic!("no copy is merged")),
            ..MergeHooks::default()
        },
    );
    assert!(matches!(outcome.error, Some(MergeError::History(_))));
    assert_eq!(history.rewrites.get(), 1);
    assert_eq!(outcome.listens_moved, 0);
    let journal = &outcome.journal;
    assert!(journal.merged.is_empty() && journal.hidden.is_empty() && journal.listens.is_empty());
    assert_eq!(track_ids(&log), strings(&["2", "4"]));
    // The rows and hearts that moved are in the journal: the undo needs no log for them.
    assert_eq!(rows(&p), strings(&["1", "3"]));
    let report = undo_merge::<MemoryLinesStore>(journal, &p, &favorites, &history, None);
    assert!(report.error.is_none());
    assert_eq!(report.kept_edits, 0);
    assert_eq!(rows(&p), strings(&["2", "4"]));
    assert_eq!(hearted(&favorites), strings(&["4"]));

    // Made again once the log can be written, it goes through.
    history.full.set(false);
    let outcome = perform_duplicate_merge(&merges, &p, &favorites, &history, MergeHooks::default());
    assert!(outcome.error.is_none());
    assert_eq!(outcome.journal.hidden, strings(&["2", "4"]));
    assert_eq!(track_ids(&log), strings(&["1", "3"]));
}

// --- The desktop's undo ---

#[test]
fn an_undone_merge_gives_every_copy_back_its_rows_heart_and_listens() {
    let p = playlists();
    p.create(
        "Mix",
        &[TrackId::new("2"), TrackId::new("x"), TrackId::new("1")],
    )
    .unwrap();
    let favorites = hearts(&["2", "x"]);
    let history = history_of(&[
        listen("2", 100, true),
        listen("1", 200, true),
        listen("2", 300, false),
    ]);
    let exclusions = SmartExclusions::new(MemoryLinesStore::default());
    exclusions.exclude_track(&HistoryId::new("2")).unwrap();
    let rows_before = p.all().unwrap();
    let hearts_before = hearted(&favorites);
    let log_before = history.all_events().unwrap();

    let mut outcome = perform_duplicate_merge(
        &[selection("1", "2")],
        &p,
        &favorites,
        &history,
        MergeHooks::default(),
    );
    assert!(outcome.error.is_none());
    outcome.journal.excluded =
        carry_smart_exclusions(&exclusions, &outcome.journal.merged).unwrap();
    assert_eq!(rows(&p), strings(&["1", "x"]));
    assert_eq!(track_ids(&history), strings(&["1", "1", "1"]));
    assert_eq!(outcome.journal.hidden, strings(&["2"]));

    let report = undo_merge(
        &outcome.journal,
        &p,
        &favorites,
        &history,
        Some(&exclusions),
    );
    assert!(report.error.is_none());
    assert_eq!(report.kept_edits, 0);
    assert_eq!(p.all().unwrap(), rows_before);
    assert_eq!(hearted(&favorites), hearts_before);
    assert_eq!(history.all_events().unwrap(), log_before);
    let excluded: HashSet<String> = exclusions
        .load()
        .unwrap()
        .track_ids
        .iter()
        .map(|i| i.as_str().to_owned())
        .collect();
    assert_eq!(excluded, set(&["2"]));
}

#[test]
fn an_undone_merge_puts_the_heart_times_file_back_as_it_was() {
    use lj_history::favorite_times::FavoriteTimes;
    let id = HistoryId::new;
    // Two groups: a timed copy and a kept track hearted later; a copy hearted without a time
    // (a legacy heart) and a kept track not hearted at all. Other hearts around and between.
    let store = MemoryLinesStore::default();
    let times = FavoriteTimes::new(store.clone());
    times.update(&[id("a")], &[], 10);
    times.update(&[id("c1")], &[], 20);
    times.update(&[id("b")], &[], 30);
    times.update(&[id("s1")], &[], 40);
    let favorites = hearts(&["s1", "b", "c1", "c2", "a"]);
    let file_before = store.snapshot();
    let hearts_before = hearted(&favorites);
    let timed = TimedFavorites {
        favorites: &favorites,
        times: &times,
    };
    let history = history_of(&[]);
    let outcome = perform_duplicate_merge(
        &[selection("s1", "c1"), selection("s2", "c2")],
        &playlists(),
        &timed,
        &history,
        MergeHooks::default(),
    );
    assert!(outcome.error.is_none());
    assert_eq!(outcome.journal.heart_times.len(), 2);
    let all = |t: &FavoriteTimes<MemoryLinesStore>| -> Vec<(String, i64)> {
        t.all()
            .iter()
            .map(|(k, v)| (k.as_str().to_owned(), *v))
            .collect()
    };
    // The kept tracks took the earliest times; the timeless copy's survivor stays timeless.
    assert_eq!(
        all(&times),
        [("a".into(), 10), ("b".into(), 30), ("s1".into(), 20)]
    );
    // The window's observer sees the favourites change (`Hearts::observe`).
    times.update(&[id("s2")], &[id("c1"), id("c2")], 999);
    assert_eq!(all(&times).len(), 3, "a moved time is not stamped again");

    let report =
        undo_merge::<MemoryLinesStore>(&outcome.journal, &playlists(), &timed, &history, None);
    assert!(report.error.is_none());
    assert_eq!(report.kept_edits, 0);
    assert_eq!(hearted(&favorites), hearts_before);
    // ... and sees them change back: the copies hearted again, s2 no longer.
    times.update(&[id("c1"), id("c2")], &[id("s2")], 1_000);
    assert_eq!(
        store.snapshot(),
        file_before,
        "the whole file, in its order"
    );
    assert_eq!(all(&FavoriteTimes::new(store.clone())), all(&times));
}

#[test]
fn an_undo_leaves_a_heart_time_given_since_the_merge() {
    use lj_history::favorite_times::FavoriteTimes;
    let id = HistoryId::new;
    let times = FavoriteTimes::new(MemoryLinesStore::default());
    times.update(&[id("c")], &[], 20);
    let favorites = hearts(&["c"]);
    let timed = TimedFavorites {
        favorites: &favorites,
        times: &times,
    };
    let history = history_of(&[]);
    let outcome = perform_duplicate_merge(
        &[selection("s", "c")],
        &playlists(),
        &timed,
        &history,
        MergeHooks::default(),
    );
    assert!(outcome.error.is_none());
    // Since the merge, the kept track's heart was taken off and given again, later.
    times.update(&[], &[id("s")], 50);
    times.update(&[id("s")], &[], 60);
    let report =
        undo_merge::<MemoryLinesStore>(&outcome.journal, &playlists(), &timed, &history, None);
    assert_eq!((report.kept_edits, report.kept_lists), (1, 0));
    let at: Vec<(String, i64)> = times
        .all()
        .iter()
        .map(|(k, v)| (k.as_str().to_owned(), *v))
        .collect();
    // The copy's time is back in its old place, before the kept track's new one.
    assert_eq!(at, [("c".into(), 20), ("s".into(), 60)]);
}

#[test]
fn an_undo_that_leaves_the_hearts_leaves_their_times() {
    use lj_history::favorite_times::FavoriteTimes;
    let id = HistoryId::new;
    let times = FavoriteTimes::new(MemoryLinesStore::default());
    times.update(&[id("c")], &[], 20);
    let favorites = hearts(&["c"]);
    let timed = TimedFavorites {
        favorites: &favorites,
        times: &times,
    };
    let history = history_of(&[]);
    let outcome = perform_duplicate_merge(
        &[selection("s", "c")],
        &playlists(),
        &timed,
        &history,
        MergeHooks::default(),
    );
    // Another song hearted since.
    favorites.replace(&[id("s"), id("x")]).unwrap();
    let report =
        undo_merge::<MemoryLinesStore>(&outcome.journal, &playlists(), &timed, &history, None);
    assert_eq!(report.kept_lists, 1);
    assert_eq!(hearted(&favorites), strings(&["s", "x"]));
    assert_eq!(times.all().get(&id("s")), Some(&20));
}

#[test]
fn an_undo_keeps_what_the_listener_changed_since_the_merge() {
    let p = playlists();
    let created = p.create("Mix", &[TrackId::new("2")]).unwrap();
    let favorites = hearts(&["2"]);
    let history = history_of(&[listen("2", 100, true)]);
    let outcome = perform_duplicate_merge(
        &[selection("1", "2")],
        &p,
        &favorites,
        &history,
        MergeHooks::default(),
    );
    // Since the merge: a row added, the heart taken off, a new listen of the kept copy.
    p.replace_tracks_if_unchanged(
        &created.id,
        &[TrackId::new("1")],
        &[TrackId::new("1"), TrackId::new("y")],
        None,
        None,
    )
    .unwrap();
    favorites.replace(&[]).unwrap();
    history.record(listen("1", 500, true)).unwrap();

    let report = undo_merge::<MemoryLinesStore>(&outcome.journal, &p, &favorites, &history, None);
    assert!(report.error.is_none());
    assert_eq!((report.kept_edits, report.kept_lists), (2, 2));
    assert_eq!(rows(&p), strings(&["1", "y"]));
    assert!(hearted(&favorites).is_empty());
    // The moved listen goes back; the new one stays the kept copy's.
    assert_eq!(track_ids(&history), strings(&["2", "1"]));
}

fn file(id: &str) -> TrackDescriptor {
    TrackDescriptor {
        audio_uri: Some(format!("/music/{id}.mp3")),
        ..track(id)
    }
}

fn file_selection(
    keep: TrackDescriptor,
    other: TrackDescriptor,
) -> (crate::DuplicateGroup, String) {
    let id = keep.id.0.clone();
    let group = describe_duplicate_group(&[keep, other], &|_| 0, &HashSet::new(), &HashMap::new());
    (group, id)
}

#[test]
fn deletion_availability_follows_the_discarded_copies_source() {
    // A source this cannot delete from (the phone's iOS Music library): kept, it does not matter.
    let library_only = |t: &TrackDescriptor| has_file(t) && !t.id.0.starts_with("ios-media:");
    let imported = file("Imported/song");
    let music = file("ios-media:123");
    assert!(can_delete_duplicate_files(
        &[file_selection(music.clone(), imported.clone())],
        &library_only
    ));
    assert!(!can_delete_duplicate_files(
        &[file_selection(imported.clone(), music)],
        &library_only
    ));
    assert!(!can_delete_duplicate_files(&[], &library_only));
    assert!(!can_delete_duplicate_files(
        &[file_selection(imported, track("missing"))],
        &has_file
    ));
    let blank = TrackDescriptor {
        audio_uri: Some(" ".into()),
        ..track("blank")
    };
    assert!(!has_file(&blank));
}

#[test]
fn unavailable_delete_cannot_rewrite_playlists_or_favorites() {
    let p = playlists();
    p.create("Mix", &[TrackId::new("other")]).unwrap();
    let favorites = hearts(&["other"]);
    let outcome = perform_duplicate_merge(
        &[file_selection(file("keep"), track("other"))],
        &p,
        &favorites,
        &history_of(&[]),
        MergeHooks {
            hide: Box::new(|_| panic!("must not hide")),
            delete: Some(Box::new(|_| panic!("must not delete"))),
            data_changed: Box::new(|| panic!("must not mutate")),
            ..MergeHooks::default()
        },
    );
    assert!(matches!(outcome.error, Some(MergeError::Undeletable)));
    assert_eq!(rows(&p), strings(&["other"]));
    assert_eq!(hearted(&favorites), strings(&["other"]));
    assert!(outcome.journal.is_empty());
}

#[test]
fn a_delete_that_fails_is_reported_after_publishing_safe_references() {
    // The phone's nativeRequestFailureIsReportedAfterPublishingSafeReferences.
    let p = playlists();
    p.create("Mix", &[TrackId::new("2")]).unwrap();
    let favorites = hearts(&["2"]);
    let published = RefCell::new(false);
    let outcome = perform_duplicate_merge(
        &[file_selection(file("1"), file("2"))],
        &p,
        &favorites,
        &history_of(&[]),
        MergeHooks {
            hide: Box::new(|_| panic!("deletion must not hide files")),
            delete: Some(Box::new(|copies| {
                assert!(*published.borrow());
                assert_eq!(
                    copies.iter().map(|t| t.id.0.clone()).collect::<Vec<_>>(),
                    strings(&["2"])
                );
                Err("the Trash refused".into())
            })),
            data_changed: Box::new(|| {
                *published.borrow_mut() = true;
                Ok(())
            }),
            ..MergeHooks::default()
        },
    );
    assert!(matches!(outcome.error, Some(MergeError::Delete(ref m)) if m == "the Trash refused"));
    assert_eq!(rows(&p), strings(&["1"]));
    assert_eq!(hearted(&favorites), strings(&["1"]));
    assert!(outcome.journal.hidden.is_empty());
}

#[test]
fn listens_follow_the_kept_copy_before_a_file_is_deleted() {
    let history = history_of(&[listen("2", 200, true)]);
    let events = RefCell::new(Vec::<String>::new());
    let outcome = perform_duplicate_merge(
        &[file_selection(file("1"), file("2"))],
        &playlists(),
        &hearts(&[]),
        &history,
        MergeHooks {
            hide: Box::new(|_| panic!("deletion must not hide files")),
            delete: Some(Box::new(|_| {
                events.borrow_mut().push("delete".into());
                Ok(())
            })),
            listens_moved: Box::new(|| events.borrow_mut().push("history".into())),
            data_changed: Box::new(|| {
                events.borrow_mut().push("publish".into());
                Ok(())
            }),
            ..MergeHooks::default()
        },
    );
    assert!(outcome.error.is_none());
    // The delete is the last step, made after the listens were moved and announced.
    assert_eq!(*events.borrow(), strings(&["history", "publish", "delete"]));
    assert_eq!(track_ids(&history), strings(&["1"]));
}

#[test]
fn a_deleted_copy_is_remembered_before_its_file_goes() {
    let events = RefCell::new(Vec::<String>::new());
    perform_duplicate_merge(
        &[file_selection(file("1"), file("2"))],
        &playlists(),
        &hearts(&[]),
        &history_of(&[]),
        MergeHooks {
            hide: Box::new(|_| panic!("deletion must not hide files")),
            delete: Some(Box::new(|_| {
                events.borrow_mut().push("delete".into());
                Ok(())
            })),
            copies_merged: Box::new(|merged| {
                let (copy, kept) = &merged[0];
                events
                    .borrow_mut()
                    .push(format!("remember {copy} as {kept}"));
                Ok(())
            }),
            data_changed: Box::new(|| {
                events.borrow_mut().push("publish".into());
                Ok(())
            }),
            ..MergeHooks::default()
        },
    );
    assert_eq!(
        *events.borrow(),
        strings(&["remember 2 as 1", "publish", "delete"])
    );
}

// --- A merge narrowed to the copies whose files stayed (the window's Trash) ---

/// Everything a merge touches, in memory, the same each time it is made.
struct World {
    playlists: Playlists,
    favorites: Hearts,
    times_store: MemoryLinesStore,
    times: lj_history::favorite_times::FavoriteTimes<MemoryLinesStore>,
    history: History,
    exclusions: SmartExclusions<MemoryLinesStore>,
}

impl World {
    fn new() -> World {
        let id = HistoryId::new;
        let playlists = playlists();
        let ids = |xs: &[&str]| xs.iter().map(|x| TrackId::new(*x)).collect::<Vec<_>>();
        playlists
            .create("Mix", &ids(&["s1", "g2", "x", "g1", "k1", "s3", "g2"]))
            .unwrap();
        playlists.create("Two", &ids(&["g1", "s1"])).unwrap();
        playlists.create("Gone only", &ids(&["g2", "y"])).unwrap();
        let times_store = MemoryLinesStore::default();
        let times = lj_history::favorite_times::FavoriteTimes::new(times_store.clone());
        times.update(&[id("g2")], &[], 10);
        times.update(&[id("s1")], &[], 20);
        times.update(&[id("g1")], &[], 30);
        times.update(&[id("k1")], &[], 50);
        let favorites = hearts(&["g1", "s1", "x", "k1", "s3", "g2"]);
        let history = history_of(&[
            listen("g1", 100, true),
            listen("s1", 200, true),
            listen("k1", 300, false),
            listen("g2", 400, true),
            listen("s3", 500, true),
        ]);
        let exclusions = SmartExclusions::new(MemoryLinesStore::default());
        exclusions.exclude_track(&id("g1")).unwrap();
        exclusions.exclude_track(&id("s3")).unwrap();
        World {
            playlists,
            favorites,
            times_store,
            times,
            history,
            exclusions,
        }
    }

    fn merge(&self, merges: &[(crate::DuplicateGroup, String)]) -> MergeJournal {
        let timed = TimedFavorites {
            favorites: &self.favorites,
            times: &self.times,
        };
        let mut outcome = perform_duplicate_merge(
            merges,
            &self.playlists,
            &timed,
            &self.history,
            MergeHooks::default(),
        );
        assert!(outcome.error.is_none());
        outcome.journal.excluded =
            carry_smart_exclusions(&self.exclusions, &outcome.journal.merged).unwrap();
        outcome.journal
    }

    fn undo(&self, journal: &MergeJournal) -> UndoReport {
        let timed = TimedFavorites {
            favorites: &self.favorites,
            times: &self.times,
        };
        undo_merge(
            journal,
            &self.playlists,
            &timed,
            &self.history,
            Some(&self.exclusions),
        )
    }

    /// The lists (rows and the order they were added in), hearts, heart times, log and marks,
    /// to compare two worlds by. The heart times by track: a time put back goes to the place it
    /// had among the times before the whole merge, which the gone copies' times no longer hold.
    #[allow(clippy::type_complexity)]
    fn state(
        &self,
    ) -> (
        Vec<(Vec<String>, Vec<String>)>,
        Vec<String>,
        Vec<String>,
        Vec<(String, i64)>,
        Vec<String>,
    ) {
        let mut marks: Vec<String> = self
            .exclusions
            .load()
            .unwrap()
            .track_ids
            .iter()
            .map(|i| i.as_str().to_owned())
            .collect();
        marks.sort();
        (
            self.playlists
                .all()
                .unwrap()
                .into_iter()
                .map(|p| (p.track_ids, p.added_track_ids))
                .collect(),
            hearted(&self.favorites),
            {
                let mut times = self.times_store.snapshot();
                times.sort();
                times
            },
            self.history
                .all_events()
                .unwrap()
                .iter()
                .map(|e| (e.track_id.as_str().to_owned(), e.started_at_ms))
                .collect(),
            marks,
        )
    }
}

fn group_of(keep: &str, others: &[&str]) -> (crate::DuplicateGroup, String) {
    let tracks: Vec<TrackDescriptor> = std::iter::once(keep)
        .chain(others.iter().copied())
        .map(track)
        .collect();
    let group = describe_duplicate_group(&tracks, &|_| 0, &HashSet::new(), &HashMap::new());
    (group, keep.to_owned())
}

#[test]
fn undoing_the_narrowed_journal_leaves_what_a_merge_of_the_gone_copies_alone_leaves() {
    // A group whose one copy went and one stayed, a group whose copy went, one whose copy stayed.
    let merges = [
        group_of("k1", &["g1", "s1"]),
        group_of("k2", &["g2"]),
        group_of("k3", &["s3"]),
    ];
    let gone = set(&["g1", "g2"]);
    let alone = World::new();
    alone.merge(&[group_of("k1", &["g1"]), group_of("k2", &["g2"])]);

    let world = World::new();
    let before = world.state();
    let journal = world.merge(&merges);
    assert_ne!(world.state(), before);
    let marks = world.exclusions.load().unwrap().track_ids;
    let narrowed = journal_without(&journal, &merges, &gone, &|c| {
        marks.contains(&HistoryId::new(c))
    });
    assert_eq!(narrowed.hidden, strings(&["s1", "s3"]));
    assert_eq!(
        narrowed.merged,
        vec![
            ("s1".to_owned(), "k1".to_owned()),
            ("s3".to_owned(), "k3".to_owned())
        ]
    );
    assert!(narrowed.listens.iter().all(|m| !gone.contains(&m.from)));
    // The list only gone copies were in needs no undo.
    assert_eq!(narrowed.playlists.len(), 2);
    let report = world.undo(&narrowed);
    assert!(report.error.is_none());
    assert_eq!(report.kept_edits, 0);
    assert_eq!(world.state(), alone.state());
}

#[test]
fn a_journal_narrowed_by_no_gone_copy_is_the_whole_journal_and_by_every_copy_undoes_nothing() {
    let merges = [group_of("k1", &["g1", "s1"]), group_of("k2", &["g2"])];
    let world = World::new();
    let journal = world.merge(&merges);
    let marks = world.exclusions.load().unwrap().track_ids;
    let marked = |c: &str| marks.contains(&HistoryId::new(c));
    assert_eq!(
        journal_without(&journal, &merges, &HashSet::new(), &marked),
        journal
    );
    let every = journal_without(&journal, &merges, &set(&["g1", "s1", "g2"]), &marked);
    assert!(every.is_empty(), "{every:?}");
}
