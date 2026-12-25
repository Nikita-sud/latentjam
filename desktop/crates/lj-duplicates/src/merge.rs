// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Merging a duplicate group into the copy that stays (`mergeDuplicateGroup`,
//! TrackDuplicates.kt:875–936, and `performDuplicateMerge`, DuplicateMergeAction.kt:50–105).
//!
//! A merge rewrites every playlist row and heart of the copies that go to the kept copy, each by
//! compare-and-swap so that an edit made meanwhile stops the merge instead of being overwritten;
//! then it gives the kept copies their listens, for all groups in one rewrite of the log, which
//! holds every listen there is; then the copies are hidden, or, with the phone's
//! "Delete the other files from the device", their files are handed to [`MergeHooks::delete`]
//! (the window moves them to the Trash). Nothing here deletes a file or writes into one.
//!
//! The phone has no undo for a merge. The desktop keeps a [`MergeJournal`] of what each step
//! changed, and [`undo_merge`] reverses it, again by compare-and-swap: a list edited since the
//! merge keeps its edit. Showing the hidden copies again is the caller's, as it hid them.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io;
use std::sync::Arc;

use lj_history::favorite_times::{FavoriteTimes, TimeBefore, TimesMove};
use lj_history::favorites::Favorites;
use lj_history::files::LinesStore;
use lj_history::smart_exclusions::SmartExclusions;
use lj_history::{HistoryStore, ListenEvent, ListeningHistory};
use lj_library::{DefaultPlaylists, Playlist, PlaylistStore, TrackDescriptor, TrackId};

type HistoryId = lj_history::TrackId;

/// The playlists as a merge uses them (`Playlists`' two calls).
pub trait MergePlaylists {
    fn all(&self) -> io::Result<Vec<Playlist>>;
    fn replace_tracks_if_unchanged(
        &self,
        id: &str,
        expected: &[TrackId],
        replacement: &[TrackId],
        expected_added_order: Option<&[TrackId]>,
        replacement_added_order: Option<&[TrackId]>,
    ) -> io::Result<bool>;
}

impl<S: PlaylistStore> MergePlaylists for DefaultPlaylists<S> {
    fn all(&self) -> io::Result<Vec<Playlist>> {
        DefaultPlaylists::all(self)
    }

    fn replace_tracks_if_unchanged(
        &self,
        id: &str,
        expected: &[TrackId],
        replacement: &[TrackId],
        expected_added_order: Option<&[TrackId]>,
        replacement_added_order: Option<&[TrackId]>,
    ) -> io::Result<bool> {
        DefaultPlaylists::replace_tracks_if_unchanged(
            self,
            id,
            expected,
            replacement,
            expected_added_order,
            replacement_added_order,
        )
    }
}

/// The favourites as a merge uses them.
pub trait MergeFavorites {
    fn all(&self) -> io::Result<Vec<HistoryId>>;
    fn replace_if_unchanged(
        &self,
        expected: &[HistoryId],
        replacement: &[HistoryId],
    ) -> io::Result<bool>;
    /// The heart times of `hearted` copies go to `survivor`, before the favourites are rewritten
    /// (`favoriteTimes?.move(heartedDuplicates, survivor.id)`); nothing without heart times.
    /// Gives what changed, for the undo.
    fn move_heart_times(&self, _hearted: &[HistoryId], _survivor: &HistoryId) -> Option<TimesMove> {
        None
    }

    /// Undoes one [`move_heart_times`](Self::move_heart_times); whether all of it was put back.
    fn put_back_heart_times(&self, _moved: &TimesMove) -> bool {
        true
    }
}

impl<S: LinesStore> MergeFavorites for Favorites<S> {
    fn all(&self) -> io::Result<Vec<HistoryId>> {
        Favorites::all(self)
    }

    fn replace_if_unchanged(
        &self,
        expected: &[HistoryId],
        replacement: &[HistoryId],
    ) -> io::Result<bool> {
        Favorites::replace_if_unchanged(self, expected, replacement)
    }
}

/// The favourites with their heart times: a merge gives the kept copy the hearted copies' times
/// (`mergeDuplicateGroup`'s `favoriteTimes`, TrackDuplicates.kt:924-928).
pub struct TimedFavorites<'a, S: LinesStore, T: LinesStore> {
    pub favorites: &'a Favorites<S>,
    pub times: &'a FavoriteTimes<T>,
}

impl<S: LinesStore, T: LinesStore> MergeFavorites for TimedFavorites<'_, S, T> {
    fn all(&self) -> io::Result<Vec<HistoryId>> {
        self.favorites.all()
    }

    fn replace_if_unchanged(
        &self,
        expected: &[HistoryId],
        replacement: &[HistoryId],
    ) -> io::Result<bool> {
        self.favorites.replace_if_unchanged(expected, replacement)
    }

    fn move_heart_times(&self, hearted: &[HistoryId], survivor: &HistoryId) -> Option<TimesMove> {
        self.times.move_times(hearted, survivor)
    }

    fn put_back_heart_times(&self, moved: &TimesMove) -> bool {
        self.times.put_back(moved)
    }
}

/// A rewrite of the whole log: the new log, or `None` when nothing changes.
pub type LogRewrite<'a> = dyn FnMut(&[Arc<ListenEvent>]) -> Option<Vec<Arc<ListenEvent>>> + 'a;

/// The listening history as a merge uses it: one indivisible rewrite of the log, `None` from
/// `rewrite` meaning nothing changes (`ListeningHistory.merge`).
pub trait MergeHistory {
    fn rewrite(&self, rewrite: &mut LogRewrite<'_>) -> lj_history::Result<()>;
}

impl<S: HistoryStore> MergeHistory for ListeningHistory<S> {
    fn rewrite(&self, rewrite: &mut LogRewrite<'_>) -> lj_history::Result<()> {
        self.merge(&[], usize::MAX, |existing, _| rewrite(existing))
            .map(|_| ())
    }
}

/// Why a merge or its undo stopped.
#[derive(Debug)]
pub enum MergeError {
    /// A list changed under the merge (Kotlin's `check` message).
    Changed(&'static str),
    Io(io::Error),
    History(lj_history::Error),
    /// The copies could not be hidden.
    Hide(String),
    /// Deleting files was asked for, and a copy that goes is no file this can delete
    /// (`require(canDeleteDuplicateFiles)`): nothing was changed.
    Undeletable,
    /// The copies' files could not be deleted; their references had moved.
    Delete(String),
    /// Where the copies went, or their "not in SMART" marks, could not be written; their
    /// references had moved.
    Record(String),
}

impl fmt::Display for MergeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MergeError::Changed(what) => f.write_str(what),
            MergeError::Io(e) => write!(f, "{e}"),
            MergeError::History(e) => write!(f, "{e}"),
            MergeError::Hide(e) => write!(f, "the copies could not be hidden: {e}"),
            MergeError::Undeletable => {
                f.write_str("Some duplicate copies cannot be deleted from this source")
            }
            MergeError::Delete(e) => write!(f, "the copies' files could not be deleted: {e}"),
            MergeError::Record(e) => write!(f, "the merge could not be recorded: {e}"),
        }
    }
}

impl std::error::Error for MergeError {}

impl From<io::Error> for MergeError {
    fn from(e: io::Error) -> Self {
        MergeError::Io(e)
    }
}

impl From<lj_history::Error> for MergeError {
    fn from(e: lj_history::Error) -> Self {
        MergeError::History(e)
    }
}

/// One membership list after merging `duplicates` into `survivor` (`mergedMembership`): every
/// duplicate becomes the survivor, later repeats collapse, the order is otherwise kept. `None`:
/// the list never named the group and needs no write.
pub fn merged_membership(
    current: &[String],
    duplicates: &HashSet<String>,
    survivor: &str,
) -> Option<Vec<String>> {
    if !current.iter().any(|id| duplicates.contains(id)) {
        return None;
    }
    let mut seen: HashSet<&str> = HashSet::new();
    let rewritten: Vec<String> = current
        .iter()
        .map(|id| {
            if duplicates.contains(id) {
                survivor
            } else {
                id.as_str()
            }
        })
        .filter(|id| seen.insert(id))
        .map(str::to_owned)
        .collect();
    (rewritten != current).then_some(rewritten)
}

/// One playlist as a merge found it and left it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistEdit {
    pub id: String,
    pub before_tracks: Vec<String>,
    pub before_added: Vec<String>,
    pub after_tracks: Vec<String>,
    pub after_added: Vec<String>,
}

/// One listen a merge gave the kept copy: from the copy that was played to the track that has it
/// in the end, also when that copy's kept track went into another one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MovedListen {
    pub from: String,
    pub to: String,
    pub started_at_ms: i64,
    pub played_ms: i64,
}

/// What a merge changed, step by step, for its undo (the desktop's own).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergeJournal {
    pub playlists: Vec<PlaylistEdit>,
    /// The favourites before and after each group's rewrite.
    pub favorites: Vec<(Vec<String>, Vec<String>)>,
    pub listens: Vec<MovedListen>,
    /// The copies that were hidden.
    pub hidden: Vec<String>,
    /// Each copy whose references moved, with the track that took them, oldest first.
    pub merged: Vec<(String, String)>,
    /// The kept tracks that took a copy's "not in SMART" mark.
    pub excluded: Vec<String>,
    /// Each group's move of heart times, as the times were before it.
    pub heart_times: Vec<TimesMove>,
}

impl MergeJournal {
    pub fn is_empty(&self) -> bool {
        *self == MergeJournal::default()
    }
}

fn library_ids(ids: &[String]) -> Vec<TrackId> {
    ids.iter().cloned().map(TrackId).collect()
}

fn history_ids(ids: &[String]) -> Vec<HistoryId> {
    ids.iter().map(HistoryId::new).collect()
}

/// The copies of a group that go into `survivor`.
fn copies_into(group: &[TrackDescriptor], survivor: &str) -> HashSet<String> {
    group
        .iter()
        .filter(|t| t.id.0 != survivor)
        .map(|t| t.id.0.clone())
        .collect()
}

/// Where the listens of each copy of `groups` (its copies, its kept track) end up when the groups
/// are merged one after the other: a kept track that a later group puts into another one passes
/// them on, and a copy named by two groups went with the first.
fn last_tracks(groups: &[(HashSet<String>, &str)]) -> HashMap<String, HistoryId> {
    let mut to: HashMap<String, HistoryId> = HashMap::new();
    // From the last group back: what is known of a kept track then is what comes after its group.
    for (copies, survivor) in groups.iter().rev() {
        let last = to
            .get(*survivor)
            .cloned()
            .unwrap_or_else(|| HistoryId::new(survivor));
        for copy in copies {
            to.insert(copy.clone(), last.clone());
        }
    }
    to.retain(|copy, last| copy.as_str() != last.as_str());
    to
}

/// Gives every listen of each track `to` names to the track it names, in one rewrite, noting each
/// in `journal`; how many moved.
fn move_listens(
    history: &dyn MergeHistory,
    to: &HashMap<String, HistoryId>,
    journal: &mut MergeJournal,
) -> Result<usize, MergeError> {
    if to.is_empty() {
        return Ok(0);
    }
    let mut moved: Vec<MovedListen> = Vec::new();
    history.rewrite(&mut |existing| {
        // Counted afresh on every call: an implementation may run this more than once.
        moved.clear();
        let mut out = Vec::with_capacity(existing.len());
        for event in existing {
            if let Some(target) = to.get(event.track_id.as_str()) {
                moved.push(MovedListen {
                    from: event.track_id.as_str().to_owned(),
                    to: target.as_str().to_owned(),
                    started_at_ms: event.started_at_ms,
                    played_ms: event.played_ms,
                });
                out.push(Arc::new(ListenEvent {
                    track_id: target.clone(),
                    ..(**event).clone()
                }));
            } else {
                out.push(Arc::clone(event));
            }
        }
        (!moved.is_empty()).then_some(out)
    })?;
    let count = moved.len();
    journal.listens.extend(moved);
    Ok(count)
}

/// Rewrites all durable references of `group` to `survivor` before any copy is retired
/// (`mergeDuplicateGroup`). A playlist or favourites edit made meanwhile stops the merge;
/// playlists rewritten before it stay valid, as every copy is still shown. `on_hide` is told each
/// copy that goes once its references are safe. Returns how many listens moved.
pub fn merge_duplicate_group(
    group: &[TrackDescriptor],
    survivor: &str,
    playlists: &dyn MergePlaylists,
    favorites: &dyn MergeFavorites,
    history: &dyn MergeHistory,
    journal: &mut MergeJournal,
    on_hide: &mut dyn FnMut(&TrackDescriptor) -> Result<(), String>,
) -> Result<usize, MergeError> {
    let duplicates = copies_into(group, survivor);
    merge_lists(&duplicates, survivor, playlists, favorites, journal)?;
    let moved = move_listens(history, &last_tracks(&[(duplicates, survivor)]), journal)?;
    for loser in group.iter().filter(|t| t.id.0 != survivor) {
        on_hide(loser).map_err(MergeError::Hide)?;
    }
    Ok(moved)
}

/// The first part of a group's merge: every playlist row and heart of `duplicates` goes to
/// `survivor`.
fn merge_lists(
    duplicates: &HashSet<String>,
    survivor: &str,
    playlists: &dyn MergePlaylists,
    favorites: &dyn MergeFavorites,
    journal: &mut MergeJournal,
) -> Result<(), MergeError> {
    for playlist in playlists.all()? {
        let Some(replacement) = merged_membership(&playlist.track_ids, duplicates, survivor) else {
            continue;
        };
        let added = &playlist.added_track_ids;
        let replacement_added =
            merged_membership(added, duplicates, survivor).unwrap_or_else(|| added.clone());
        let swapped = playlists.replace_tracks_if_unchanged(
            &playlist.id,
            &library_ids(&playlist.track_ids),
            &library_ids(&replacement),
            Some(&library_ids(added)),
            Some(&library_ids(&replacement_added)),
        )?;
        if !swapped {
            return Err(MergeError::Changed(
                "Playlist changed during duplicate merge",
            ));
        }
        journal.playlists.push(PlaylistEdit {
            id: playlist.id.clone(),
            before_tracks: playlist.track_ids.clone(),
            before_added: added.clone(),
            after_tracks: replacement,
            after_added: replacement_added,
        });
    }

    let current: Vec<String> = favorites
        .all()?
        .iter()
        .map(|id| id.as_str().to_owned())
        .collect();
    if let Some(replacement) = merged_membership(&current, duplicates, survivor) {
        let hearted: Vec<String> = current
            .iter()
            .filter(|id| duplicates.contains(*id))
            .cloned()
            .collect();
        if !hearted.is_empty() {
            // Journalled before the favourites' swap: a swap refused still leaves the times moved.
            if let Some(moved) =
                favorites.move_heart_times(&history_ids(&hearted), &HistoryId::new(survivor))
            {
                journal.heart_times.push(moved);
            }
        }
        if !favorites.replace_if_unchanged(&history_ids(&current), &history_ids(&replacement))? {
            return Err(MergeError::Changed(
                "Favorites changed during duplicate merge",
            ));
        }
        journal.favorites.push((current, replacement));
    }
    Ok(())
}

/// What a whole merge tells its caller, in the phone's order (`performDuplicateMerge`'s
/// callbacks): the copies to hide, once, after every group's references are safe; then, even
/// after a failure, the copies whose references moved (best effort), that listens moved, and that
/// the data changed.
pub struct MergeHooks<'a> {
    #[allow(clippy::type_complexity)]
    pub hide: Box<dyn FnMut(&[TrackDescriptor]) -> Result<(), String> + 'a>,
    /// `deleteFiles`: the copies that go are not hidden; their files are handed here, last of
    /// all, once their references are safe and told (`onDeleteTracks`). `None`: they are hidden.
    #[allow(clippy::type_complexity)]
    pub delete: Option<Box<dyn FnMut(&[TrackDescriptor]) -> Result<(), String> + 'a>>,
    /// Whether a copy's file can be deleted (`canDeleteTrack`); by default, one with a file.
    pub can_delete: Box<dyn Fn(&TrackDescriptor) -> bool + 'a>,
    #[allow(clippy::type_complexity)]
    pub copies_merged: Box<dyn FnMut(&[(String, String)]) -> Result<(), String> + 'a>,
    pub listens_moved: Box<dyn FnMut() + 'a>,
    pub data_changed: Box<dyn FnMut() -> Result<(), String> + 'a>,
}

impl Default for MergeHooks<'_> {
    fn default() -> Self {
        MergeHooks {
            hide: Box::new(|_| Ok(())),
            delete: None,
            can_delete: Box::new(has_file),
            copies_merged: Box::new(|_| Ok(())),
            listens_moved: Box::new(|| {}),
            data_changed: Box::new(|| Ok(())),
        }
    }
}

/// What a whole merge did, and why it stopped if it did. The journal holds what was changed
/// either way, so a failed merge can be undone as far as it went.
#[derive(Debug, Default)]
pub struct MergeOutcome {
    pub journal: MergeJournal,
    pub listens_moved: usize,
    pub error: Option<MergeError>,
}

/// `canDeleteTrack` with no source of the desktop's own to rule out: a track with a file.
pub fn has_file(t: &TrackDescriptor) -> bool {
    t.audio_uri.as_deref().is_some_and(|u| !u.trim().is_empty())
}

/// The copies a merge would take away, each once (`duplicateCopiesToRemove`).
pub fn duplicate_copies_to_remove(
    merges: &[(crate::DuplicateGroup, String)],
) -> Vec<TrackDescriptor> {
    let mut seen = HashSet::new();
    merges
        .iter()
        .flat_map(|(group, survivor)| {
            group
                .copies
                .iter()
                .filter(move |c| c.track.id.0 != *survivor)
                .map(|c| c.track.clone())
        })
        .filter(|t| seen.insert(t.id.0.clone()))
        .collect()
}

/// Whether "Delete the other files" can be offered (`canDeleteDuplicateFiles`): there are copies
/// to take away, and `can_delete` says yes to each.
pub fn can_delete_duplicate_files(
    merges: &[(crate::DuplicateGroup, String)],
    can_delete: &dyn Fn(&TrackDescriptor) -> bool,
) -> bool {
    let copies = duplicate_copies_to_remove(merges);
    !copies.is_empty() && copies.iter().all(can_delete)
}

/// Merges every group into its chosen survivor, then hides the copies that go in one call, or,
/// with [`MergeHooks::delete`], hands their files over after everything else
/// (`performDuplicateMerge`).
///
/// The playlists and hearts of every group move first, then the listens of all of them in one
/// rewrite of the log: the caller holds up the player's own writes meanwhile, and a rewrite for
/// each group would hold them for minutes. A group that stops the merge leaves the groups before
/// it merged, their listens too. A log that cannot be written leaves every copy unmerged and
/// shown, only its rows and hearts moved; the journal has them for the undo, and running the
/// merge again does the rest.
pub fn perform_duplicate_merge(
    merges: &[(crate::DuplicateGroup, String)],
    playlists: &dyn MergePlaylists,
    favorites: &dyn MergeFavorites,
    history: &dyn MergeHistory,
    hooks: MergeHooks<'_>,
) -> MergeOutcome {
    let groups: Vec<(Vec<TrackDescriptor>, String)> = merges
        .iter()
        .map(|(group, survivor)| {
            let tracks = group.copies.iter().map(|c| c.track.clone()).collect();
            (tracks, survivor.clone())
        })
        .collect();
    perform_merge_of(&groups, playlists, favorites, history, hooks)
}

/// [`perform_duplicate_merge`] over groups given as their tracks, each with the id of the one
/// that stays (as a record of a merge under way gives them, `crate::pending`).
pub fn perform_merge_of(
    groups: &[(Vec<TrackDescriptor>, String)],
    playlists: &dyn MergePlaylists,
    favorites: &dyn MergeFavorites,
    history: &dyn MergeHistory,
    hooks: MergeHooks<'_>,
) -> MergeOutcome {
    let MergeHooks {
        mut hide,
        mut delete,
        can_delete,
        mut copies_merged,
        mut listens_moved,
        mut data_changed,
    } = hooks;
    let mut outcome = MergeOutcome::default();
    if delete.is_some() {
        let mut seen = HashSet::new();
        let copies: Vec<&TrackDescriptor> = groups
            .iter()
            .flat_map(|(tracks, survivor)| tracks.iter().filter(move |t| t.id.0 != *survivor))
            .filter(|t| seen.insert(t.id.0.clone()))
            .collect();
        if copies.is_empty() || !copies.iter().all(|t| can_delete(t)) {
            outcome.error = Some(MergeError::Undeletable);
            return outcome;
        }
    }
    let mut failure: Option<MergeError> = None;
    // The groups whose rows and hearts moved.
    let mut done: Vec<(HashSet<String>, &str)> = Vec::new();
    for (tracks, survivor) in groups {
        let copies = copies_into(tracks, survivor);
        let journal = &mut outcome.journal;
        if let Err(e) = merge_lists(&copies, survivor, playlists, favorites, journal) {
            failure = Some(e);
            break;
        }
        done.push((copies, survivor.as_str()));
    }
    let mut losers: Vec<TrackDescriptor> = Vec::new();
    // Also when a later group failed: what has moved so far moves whole.
    match move_listens(history, &last_tracks(&done), &mut outcome.journal) {
        Ok(moved) => {
            outcome.listens_moved = moved;
            for (tracks, survivor) in &groups[..done.len()] {
                for t in tracks.iter().filter(|t| t.id.0 != *survivor) {
                    outcome
                        .journal
                        .merged
                        .push((t.id.0.clone(), survivor.clone()));
                    losers.push(t.clone());
                }
            }
        }
        Err(e) => {
            failure.get_or_insert(e);
        }
    }
    let mut seen: HashSet<String> = HashSet::new();
    losers.retain(|t| seen.insert(t.id.0.clone()));
    if failure.is_none() && !losers.is_empty() && delete.is_none() {
        match hide(&losers) {
            Ok(()) => outcome.journal.hidden = losers.iter().map(|t| t.id.0.clone()).collect(),
            Err(e) => failure = Some(MergeError::Hide(e)),
        }
    }
    let mut pairs_seen: HashSet<(String, String)> = HashSet::new();
    outcome
        .journal
        .merged
        .retain(|p| pairs_seen.insert(p.clone()));
    if !outcome.journal.merged.is_empty() {
        // Best effort: the references are moved whatever becomes of remembering where from.
        let _ = copies_merged(&outcome.journal.merged);
    }
    if outcome.listens_moved > 0 || failure.is_some() {
        listens_moved();
    }
    if let Err(e) = data_changed() {
        failure.get_or_insert(MergeError::Hide(e));
    }
    // The files last: after the references moved and were told.
    if let Some(delete) = delete.as_mut() {
        if failure.is_none() && !losers.is_empty() {
            if let Err(e) = delete(&losers) {
                failure = Some(MergeError::Delete(e));
            }
        }
    }
    outcome.error = failure;
    outcome
}

/// The journal of a whole merge narrowed to the copies not in `gone` (the desktop's own): its
/// undo puts back every other copy's rows, hearts, heart times and listens, and leaves the gone
/// copies' on the track that took them, as if the gone copies had been merged first, on their
/// own, and the rest after with this journal. The window merges every copy before it moves a
/// file to the Trash, and keeps the Undo of the copies whose files stayed only.
///
/// Each list's undo goes from the list as the merge left it to the list with only the gone
/// copies merged (`merged_membership` of the gone copies, group by group, over the list as the
/// merge found it: merging in two parts gives the list one merge gives, as it keeps each first
/// place). A kept track's "not in SMART" mark stays when a gone copy of it has the mark, as the
/// copy keeps its own (`excluded`). A move of heart times keeps the gone copies' part: the kept
/// track's time to go back to is the earliest of its own and theirs.
pub fn journal_without(
    journal: &MergeJournal,
    merges: &[(crate::DuplicateGroup, String)],
    gone: &HashSet<String>,
    excluded: &dyn Fn(&str) -> bool,
) -> MergeJournal {
    // Each group's gone copies with their survivor, in the merge's order.
    let parts: Vec<(HashSet<String>, &str)> = merges
        .iter()
        .map(|(group, survivor)| {
            let copies: HashSet<String> = group
                .copies
                .iter()
                .map(|c| c.track.id.0.clone())
                .filter(|id| id != survivor && gone.contains(id))
                .collect();
            (copies, survivor.as_str())
        })
        .filter(|(copies, _)| !copies.is_empty())
        .collect();
    if parts.is_empty() {
        return journal.clone();
    }
    let only_gone = |list: &[String]| -> Vec<String> {
        parts
            .iter()
            .fold(list.to_vec(), |list, (copies, survivor)| {
                merged_membership(&list, copies, survivor).unwrap_or(list)
            })
    };

    let mut out = MergeJournal::default();
    // A list the merge rewrote more than once: as it found it first, as it left it last.
    let mut lists: Vec<PlaylistEdit> = Vec::new();
    for edit in &journal.playlists {
        match lists.iter_mut().find(|e| e.id == edit.id) {
            Some(e) => {
                e.after_tracks = edit.after_tracks.clone();
                e.after_added = edit.after_added.clone();
            }
            None => lists.push(edit.clone()),
        }
    }
    for mut edit in lists {
        edit.before_tracks = only_gone(&edit.before_tracks);
        edit.before_added = only_gone(&edit.before_added);
        if edit.before_tracks != edit.after_tracks || edit.before_added != edit.after_added {
            out.playlists.push(edit);
        }
    }
    if let (Some((first, _)), Some((_, last))) =
        (journal.favorites.first(), journal.favorites.last())
    {
        let before = only_gone(first);
        if before != *last {
            out.favorites.push((before, last.clone()));
        }
    }
    out.listens = journal
        .listens
        .iter()
        .filter(|m| !gone.contains(&m.from))
        .cloned()
        .collect();
    out.hidden = journal
        .hidden
        .iter()
        .filter(|id| !gone.contains(*id))
        .cloned()
        .collect();
    out.merged = journal
        .merged
        .iter()
        .filter(|(copy, _)| !gone.contains(copy))
        .cloned()
        .collect();
    out.excluded = journal
        .excluded
        .iter()
        .filter(|kept| {
            !journal
                .merged
                .iter()
                .any(|(copy, to)| to == *kept && gone.contains(copy) && excluded(copy))
        })
        .cloned()
        .collect();
    for moved in &journal.heart_times {
        let (went, stay): (Vec<&TimeBefore>, Vec<&TimeBefore>) =
            moved.leaving.iter().partition(|t| gone.contains(&t.id));
        if went.is_empty() {
            out.heart_times.push(moved.clone());
            continue;
        }
        if stay.is_empty() {
            continue;
        }
        // The kept track as a move of the gone copies alone would have left it
        // (`FavoriteTimes::move_times`): the earliest time, or timeless and passed on.
        let at = std::iter::once(moved.survivor.at)
            .chain(went.iter().map(|t| t.at))
            .flatten()
            .min();
        out.heart_times.push(TimesMove {
            survivor: TimeBefore {
                at,
                moved_timeless: at.is_none(),
                ..moved.survivor.clone()
            },
            survivor_after: moved.survivor_after,
            leaving: stay.into_iter().cloned().collect(),
        });
    }
    out
}

/// A copy's "not in SMART" mark moves to the kept track (`carrySmartExclusions`); the copy keeps
/// its own. Returns the kept tracks that took a mark.
pub fn carry_smart_exclusions<S: LinesStore>(
    exclusions: &SmartExclusions<S>,
    merged: &[(String, String)],
) -> io::Result<Vec<String>> {
    let excluded = exclusions.load()?.track_ids;
    let mut taken: Vec<String> = Vec::new();
    for (copy, kept) in merged {
        let kept_id = HistoryId::new(kept);
        if excluded.contains(&HistoryId::new(copy))
            && !excluded.contains(&kept_id)
            && !taken.contains(kept)
        {
            taken.push(kept.clone());
        }
    }
    for kept in &taken {
        exclusions.exclude_track(&HistoryId::new(kept))?;
    }
    Ok(taken)
}

/// How much of a merge its undo could put back.
#[derive(Debug, Default)]
pub struct UndoReport {
    /// Lists edited since the merge, which keep their edit.
    pub kept_edits: usize,
    /// Those of them that are playlists or the favourites: rows and hearts not put back.
    pub kept_lists: usize,
    pub error: Option<MergeError>,
}

/// Reverses a merge's playlist rows, hearts and listens from its journal (the desktop's own):
/// each list only where it is still as the merge left it, each listen only where it still stands
/// under the kept copy. The heart times go back where the merge's still stand, and the "not in
/// SMART" marks the kept tracks took go too. Showing the hidden
/// copies and forgetting the record of the merge is the caller's.
///
/// Not put back: the heart changes SMART's own log noted (the undo's are noted after them, as
/// any later change), and a "not in SMART" mark a kept track took is taken off even when the
/// listener gave it the same mark since (the marks have no compare-and-swap). Play counts follow
/// the listens.
pub fn undo_merge<S: LinesStore>(
    journal: &MergeJournal,
    playlists: &dyn MergePlaylists,
    favorites: &dyn MergeFavorites,
    history: &dyn MergeHistory,
    exclusions: Option<&SmartExclusions<S>>,
) -> UndoReport {
    let mut report = UndoReport::default();
    if let Err(e) = undo_listens(&journal.listens, history) {
        report.error = Some(e);
        return report;
    }
    for (before, after) in journal.favorites.iter().rev() {
        match favorites.replace_if_unchanged(&history_ids(after), &history_ids(before)) {
            Ok(true) => {}
            Ok(false) => {
                report.kept_edits += 1;
                report.kept_lists += 1;
            }
            Err(e) => {
                report.error = Some(e.into());
                return report;
            }
        }
    }
    // The times stay with the hearts.
    let times = journal.heart_times.iter().rev();
    for moved in times.filter(|_| report.kept_lists == 0) {
        if !favorites.put_back_heart_times(moved) {
            report.kept_edits += 1;
        }
    }
    for edit in journal.playlists.iter().rev() {
        let swapped = playlists.replace_tracks_if_unchanged(
            &edit.id,
            &library_ids(&edit.after_tracks),
            &library_ids(&edit.before_tracks),
            Some(&library_ids(&edit.after_added)),
            Some(&library_ids(&edit.before_added)),
        );
        match swapped {
            Ok(true) => {}
            Ok(false) => {
                report.kept_edits += 1;
                report.kept_lists += 1;
            }
            Err(e) => {
                report.error = Some(e.into());
                return report;
            }
        }
    }
    if let Some(exclusions) = exclusions {
        for kept in &journal.excluded {
            if let Err(e) = exclusions.include_track(&HistoryId::new(kept)) {
                report.error = Some(e.into());
                return report;
            }
        }
    }
    report
}

/// Gives each moved listen back to its copy, where one with its kept track, start and length
/// still stands.
fn undo_listens(moved: &[MovedListen], history: &dyn MergeHistory) -> Result<(), MergeError> {
    if moved.is_empty() {
        return Ok(());
    }
    history.rewrite(&mut |existing| {
        let mut due: HashMap<(&str, i64, i64), Vec<&str>> = HashMap::new();
        for m in moved {
            due.entry((m.to.as_str(), m.started_at_ms, m.played_ms))
                .or_default()
                .push(m.from.as_str());
        }
        let mut changed = false;
        let out: Vec<Arc<ListenEvent>> = existing
            .iter()
            .map(|event| {
                let key = (
                    event.track_id.as_str(),
                    event.started_at_ms,
                    event.played_ms,
                );
                match due
                    .get_mut(&key)
                    .and_then(|from| (!from.is_empty()).then(|| from.remove(0)))
                {
                    Some(from) => {
                        changed = true;
                        Arc::new(ListenEvent {
                            track_id: HistoryId::new(from),
                            ..(**event).clone()
                        })
                    }
                    None => Arc::clone(event),
                }
            })
            .collect();
        changed.then_some(out)
    })?;
    Ok(())
}

#[cfg(test)]
#[path = "merge_tests.rs"]
mod tests;
