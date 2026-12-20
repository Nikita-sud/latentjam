// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/ListenBrainzImport.kt (ListenBrainzImporter, ListenBrainzImportReport,
// mergedCopyRedirects).

//! Loads a ListenBrainz export or a Last.fm CSV into the listening history.
//!
//! Every matched listen is written in the shape the rest of the app reads as an import
//! (`ListenEvent::is_imported`): no origin, no listen time, not skipped, starting at `listened_at`,
//! and lasting the library track's duration (ListenBrainz's own rule, half the track or four
//! minutes, makes that the honest estimate). With a known duration it counts as completed.
//!
//! Duplicates are dropped against the log as it is when the merge runs, under the history's lock:
//! the same song (its copies grouped) at the same start, so importing the same file twice adds
//! nothing; a listen within [`IN_APP_WINDOW_MS`] of a play recorded here; and one listen submitted
//! twice (two scrobblers), within [`DOUBLE_SCROBBLE_MS`] and less than the track lasts. The
//! history keeps at most [`MAX_HISTORY_EVENTS`] listens with 1/50 of them kept free for later
//! plays; when the import would pass that, the newest listens are kept.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::{self, Read};
use std::sync::{Arc, Mutex, MutexGuard};

use lj_history::{HistoryStore, ListenEvent, ListeningHistory};
use lj_smart::text::artist_sets::{KnownArtists, NoKnownArtists};
use lj_smart::TrackDescriptor;

use crate::matcher::{ListenMatcher, Match};
use crate::reader::{self, ReadError, Stop};

/// The history's bound; local backup restores against the same one.
pub const MAX_HISTORY_EVENTS: usize = 500_000;
/// The share of the bound kept free for later plays: 1/50, so 10,000 listens at 500,000.
const PLAY_HEADROOM_DIVISOR: usize = 50;
/// A row this close to a play recorded in the app is that play, scrobbled.
pub const IN_APP_WINDOW_MS: i64 = 2 * 60_000;
/// How close two imported listens of a track may start and still be one listen submitted twice
/// (and less than the track lasts).
pub const DOUBLE_SCROBBLE_MS: i64 = 120_000;
const MINUTE_MS: i64 = 60_000;
const INDEX_BITS: u32 = 30;
const INDEX_MASK: i64 = (1 << INDEX_BITS) - 1;
const MAX_SECONDS: i64 = 1 << 33;
/// A row this far ahead of now is a clock error, not a listen.
const FUTURE_TOLERANCE_MS: i64 = 10 * 60_000;
/// The progress callback is asked every this many rows.
pub const PROGRESS_EVERY: u64 = 5_000;
const MIN_COMPACT_AT: usize = 1024;

/// What one import did (`ListenBrainzImportReport`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// Listens the export holds (rows read).
    pub listens_read: u64,
    /// Listens added to the history.
    pub imported: usize,
    /// Library songs those listens belong to.
    pub songs: usize,
    /// Listens of songs this library does not hold (or holds too ambiguously to pick one).
    pub not_in_library: u64,
    /// Listens the history already had: the same file imported again, a play recorded here, or a
    /// listen submitted twice.
    pub already_present: usize,
    /// The oldest listens left out because the history holds at most its bound.
    pub over_limit: usize,
    /// Records that could not be read as a listen, and rows dated in the future.
    pub unreadable: u64,
    /// True when the export held more rows than the reader reads.
    pub truncated: bool,
}

impl ImportReport {
    /// Listens that matched a library song: those added and those the history already had.
    pub fn matched(&self) -> u64 {
        (self.imported + self.already_present + self.over_limit) as u64
    }
}

/// Why an import failed.
#[derive(Debug)]
pub enum ImportError {
    /// Not a ZIP, JSON or Last.fm CSV file, or one that breaks off or is corrupt.
    Invalid(String),
    /// The file could not be read.
    Io(io::Error),
    /// The library holds no tracks, so nothing could match.
    LibraryEmpty,
    /// The progress callback asked to stop; nothing was written.
    Cancelled,
    /// The history could not be written.
    History(lj_history::Error),
    /// The write was refused ([`Importer::write_lock`]: a backup restore is under way in the data
    /// folder); nothing was written.
    Busy,
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImportError::Invalid(why) => write!(f, "not a listening history export: {why}"),
            ImportError::Io(e) => write!(f, "the export could not be read: {e}"),
            ImportError::LibraryEmpty => f.write_str("the library holds no tracks"),
            ImportError::Cancelled => f.write_str("the import was cancelled"),
            ImportError::History(e) => write!(f, "{e}"),
            ImportError::Busy => {
                f.write_str("a backup is being restored, so the history was not written")
            }
        }
    }
}

impl std::error::Error for ImportError {}

impl From<ReadError> for ImportError {
    fn from(e: ReadError) -> Self {
        match e {
            ReadError::Invalid(why) => ImportError::Invalid(why),
            ReadError::Io(e) => ImportError::Io(e),
            ReadError::Cancelled => ImportError::Cancelled,
        }
    }
}

impl From<lj_history::Error> for ImportError {
    fn from(e: lj_history::Error) -> Self {
        ImportError::History(e)
    }
}

/// One import or removal at a time: two would each fold against a log missing the other's rows.
static IMPORT_LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn import_lock() -> MutexGuard<'static, ()> {
    IMPORT_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Where a duplicate merge leads from a copy: `(copy, shown) -> kept`. A chain of merges stops at a
/// track that is shown (in the library and not hidden).
pub type MergedInto<'a> = &'a dyn Fn(&str, &dyn Fn(&str) -> bool) -> String;

/// For each of `tracks`, the index of the track its listens are written to: its own, or for a
/// hidden copy that a duplicate merge joined to another of `tracks`, that one's. `None` when no
/// track is redirected (`mergedCopyRedirects`).
pub fn merged_copy_redirects(
    tracks: &[TrackDescriptor],
    hidden: &HashSet<String>,
    merged_into: MergedInto<'_>,
) -> Option<Vec<usize>> {
    if hidden.is_empty() {
        return None;
    }
    let mut index_of: HashMap<&str, usize> = HashMap::with_capacity(tracks.len() * 2);
    for (index, track) in tracks.iter().enumerate() {
        index_of.insert(track.id.as_str(), index);
    }
    let shown = |id: &str| index_of.contains_key(id) && !hidden.contains(id);
    let mut redirects: Option<Vec<usize>> = None;
    for (index, track) in tracks.iter().enumerate() {
        if !hidden.contains(&track.id) {
            continue;
        }
        // Also into a kept track the listener has hidden since.
        let Some(&kept) = index_of.get(merged_into(&track.id, &shown).as_str()) else {
            continue;
        };
        if kept == index {
            continue;
        }
        redirects.get_or_insert_with(|| (0..tracks.len()).collect())[index] = kept;
    }
    redirects
}

/// Taken just before the history is written, and held until it is: a guard, or `None` when the
/// write may not happen now ([`ImportError::Busy`]). The caller's own lock, so this crate need not
/// know it: the desktop's data folder lock, refused while a backup restore is under way
/// (`lj_backup::device::lock_data_unless_restoring`).
pub type WriteLock<'a> = &'a dyn Fn() -> Option<Box<dyn std::any::Any>>;

fn no_lock() -> Option<Box<dyn std::any::Any>> {
    Some(Box::new(()))
}

/// Loads exports into a listening history (`ListenBrainzImporter`).
pub struct Importer<'a> {
    /// Every track the library knows, hidden ones too (`allKnownTracks`).
    pub library: &'a [TrackDescriptor],
    /// The ids of the tracks hidden inside the app.
    pub hidden: &'a HashSet<String>,
    /// Now, epoch milliseconds: rows more than ten minutes later are refused.
    pub now_ms: i64,
    /// The most listens the history may hold after the import.
    pub max_history_events: usize,
    /// Where a merged-away copy went; by default the id itself.
    pub merged_into: MergedInto<'a>,
    /// Held around the history's write only, never while the export is read (which can take
    /// minutes): taken after the one-import-at-a-time lock, before the history's own lock. By
    /// default nothing is taken.
    pub write_lock: WriteLock<'a>,
}

fn itself(copy: &str, _shown: &dyn Fn(&str) -> bool) -> String {
    copy.to_string()
}

impl<'a> Importer<'a> {
    pub fn new(library: &'a [TrackDescriptor], hidden: &'a HashSet<String>, now_ms: i64) -> Self {
        Importer {
            library,
            hidden,
            now_ms,
            max_history_events: MAX_HISTORY_EVENTS,
            merged_into: &itself,
            write_lock: &no_lock,
        }
    }

    /// Reads `source` (dropped, so closed, when the read ends), matches and merges. `on_progress`
    /// gets the rows read so far every [`PROGRESS_EVERY`] rows and once at the end; returning
    /// [`Stop`] cancels the import before anything is written. The write is made holding
    /// [`Importer::write_lock`]; when it is refused nothing is written ([`ImportError::Busy`]).
    pub fn import<S: HistoryStore>(
        &self,
        history: &ListeningHistory<S>,
        source: impl Read,
        on_progress: impl FnMut(u64) -> Result<(), Stop>,
    ) -> Result<ImportReport, ImportError> {
        self.import_with(history, source, Box::new(NoKnownArtists), on_progress)
    }

    /// [`Importer::import`] with an artist list ArtistSets may split credits into.
    pub fn import_with<S: HistoryStore>(
        &self,
        history: &ListeningHistory<S>,
        source: impl Read,
        known: Box<dyn KnownArtists + Send + Sync>,
        mut on_progress: impl FnMut(u64) -> Result<(), Stop>,
    ) -> Result<ImportReport, ImportError> {
        let _one_at_a_time = import_lock();
        let mut matcher = ListenMatcher::with(self.library, known, self.hidden);
        if matcher.tracks.is_empty() {
            return Err(ImportError::LibraryEmpty);
        }
        // Only a copy that is hidden, and only into a track the library has.
        let written_as = merged_copy_redirects(&matcher.tracks, self.hidden, self.merged_into);
        let latest_second = self.now_ms.saturating_add(FUTURE_TOLERANCE_MS) / 1000;
        let mut matched = PackedListens::new(self.max_history_events);
        let mut not_in_library = 0u64;
        let mut unreadable_rows = 0u64;
        let summary = reader::read(source, |row| {
            if row.listened_at_seconds > latest_second || row.listened_at_seconds >= MAX_SECONDS {
                unreadable_rows += 1;
            } else {
                match matcher.matches(&row) {
                    Match::Track(index) => {
                        let index = written_as.as_ref().map_or(index, |w| w[index]);
                        matched.add(row.listened_at_seconds, index);
                    }
                    Match::None | Match::Ambiguous => not_in_library += 1,
                }
            }
            let read = matched.added + not_in_library + unreadable_rows;
            if read.is_multiple_of(PROGRESS_EVERY) {
                on_progress(read)?;
            }
            Ok(())
        })?;
        on_progress(summary.rows).map_err(|Stop| ImportError::Cancelled)?;
        let candidates = matched.finish();
        let mut report = ImportReport {
            listens_read: summary.rows,
            imported: 0,
            songs: 0,
            not_in_library,
            already_present: matched.duplicates as usize,
            over_limit: matched.trimmed as usize,
            unreadable: summary.unreadable + unreadable_rows,
            truncated: summary.truncated,
        };
        if !candidates.is_empty() {
            // Last, before the write: nothing of the import is written unless it is held.
            let _write = (self.write_lock)().ok_or(ImportError::Busy)?;
            let max = self.max_history_events;
            // The history may call this again on a log another writer changed meanwhile: each
            // call counts from the read's own figures, so only the last call's counts stand.
            let (read_present, read_over_limit) = (report.already_present, report.over_limit);
            history.merge(&[], max, |existing, _| {
                let fold = fold(
                    existing,
                    &candidates,
                    &matcher.tracks,
                    &matcher.groups,
                    summary.minute_precision,
                    written_as.as_deref(),
                    max,
                );
                report.imported = fold.added.len();
                report.songs = fold.songs;
                report.already_present = read_present + fold.already_present;
                report.over_limit = read_over_limit + fold.over_limit;
                if fold.added.is_empty() {
                    return None;
                }
                let mut merged: Vec<Arc<ListenEvent>> = existing.to_vec();
                merged.extend(fold.added.into_iter().map(Arc::new));
                // A stable sort: a listen recorded here keeps its place before an import at the
                // same millisecond.
                merged.sort_by_key(|e| e.started_at_ms);
                Some(merged)
            })?;
        }
        Ok(report)
    }
}

struct Fold {
    added: Vec<ListenEvent>,
    songs: usize,
    already_present: usize,
    over_limit: usize,
}

fn unpack_index(packed: i64) -> usize {
    (packed & INDEX_MASK) as usize
}

fn unpack_seconds(packed: i64) -> i64 {
    ((packed as u64) >> INDEX_BITS) as i64
}

/// Whether a sorted list holds a value within `window` of `target`.
fn any_within(sorted: &[i64], target: i64, window: i64) -> bool {
    let low = sorted.partition_point(|&v| v < target - window);
    low < sorted.len() && sorted[low] <= target + window
}

/// How close two imported listens of `track` may start and still be one listen submitted twice:
/// [`DOUBLE_SCROBBLE_MS`], and less than the track lasts.
fn double_scrobble_window(track: &TrackDescriptor) -> i64 {
    match track.duration_ms.filter(|&d| d > 0) {
        Some(duration) => DOUBLE_SCROBBLE_MS.min(duration - 1),
        None => DOUBLE_SCROBBLE_MS,
    }
}

/// Pure and quick: it runs under the history's lock.
fn fold(
    existing: &[Arc<ListenEvent>],
    candidates: &[i64],
    tracks: &[TrackDescriptor],
    groups: &[usize],
    minute_precision: bool,
    written_as: Option<&[usize]>,
    max_history_events: usize,
) -> Fold {
    let mut index_by_id: HashMap<&str, usize> = HashMap::with_capacity(tracks.len() * 2);
    for (index, track) in tracks.iter().enumerate() {
        index_by_id.insert(track.id.as_str(), index);
    }
    // Per song (its copies grouped): every start, the starts of plays recorded in the app, and the
    // starts of imported listens.
    let mut all_starts: HashMap<usize, Vec<i64>> = HashMap::new();
    let mut in_app_starts: HashMap<usize, Vec<i64>> = HashMap::new();
    let mut imported_starts: HashMap<usize, Vec<i64>> = HashMap::new();
    for event in existing {
        let Some(&own) = index_by_id.get(event.track_id.as_str()) else {
            continue;
        };
        // A stored listen of a merged-away copy stands in its own group and in the kept track's.
        let kept = written_as.map_or(own, |w| w[own]);
        let mut in_groups = vec![groups[own]];
        if groups[kept] != groups[own] {
            in_groups.push(groups[kept]);
        }
        for group in in_groups {
            all_starts
                .entry(group)
                .or_default()
                .push(event.started_at_ms);
            if event.is_imported() {
                imported_starts
                    .entry(group)
                    .or_default()
                    .push(event.started_at_ms);
            } else {
                in_app_starts
                    .entry(group)
                    .or_default()
                    .push(event.started_at_ms);
            }
        }
    }
    for starts in all_starts
        .values_mut()
        .chain(in_app_starts.values_mut())
        .chain(imported_starts.values_mut())
    {
        starts.sort_unstable();
    }
    let mut fresh: Vec<i64> = Vec::new();
    let mut already_present = 0;
    // The last kept start per song: two scrobblers submit one listen twice a few seconds apart.
    let mut last_kept: HashMap<usize, i64> = HashMap::new();
    for &packed in candidates {
        let track = unpack_index(packed);
        let group = groups[track];
        let start_ms = unpack_seconds(packed) * 1000;
        let exact = all_starts
            .get(&group)
            .is_some_and(|s| any_within(s, start_ms, 0));
        let near_in_app = in_app_starts
            .get(&group)
            .is_some_and(|s| any_within(s, start_ms, IN_APP_WINDOW_MS));
        let window = double_scrobble_window(&tracks[track]);
        // Cut to the minute, a repeat a whole play apart can look up to 59 s closer: within the
        // export the window shrinks by that minute.
        let own_window = if minute_precision {
            (window - MINUTE_MS).max(0)
        } else {
            window
        };
        let doubled = last_kept
            .get(&group)
            .is_some_and(|&last| start_ms - last <= own_window)
            || imported_starts
                .get(&group)
                .is_some_and(|s| any_within(s, start_ms, window));
        if exact || near_in_app || doubled {
            already_present += 1;
        } else {
            fresh.push(packed);
            last_kept.insert(group, start_ms);
        }
    }
    // A little room is left for the plays recorded after the import: a log filled to the bound
    // would pass it with the next listen.
    let room = max_history_events
        .saturating_sub(max_history_events / PLAY_HEADROOM_DIVISOR)
        .saturating_sub(existing.len());
    // Candidates are in start order, so the newest are at the end.
    let kept = if fresh.len() > room {
        &fresh[fresh.len() - room..]
    } else {
        &fresh[..]
    };
    let mut songs = HashSet::new();
    let added = kept
        .iter()
        .map(|&packed| {
            let index = unpack_index(packed);
            songs.insert(index);
            let track = &tracks[index];
            let duration = track.duration_ms.filter(|&d| d > 0);
            ListenEvent::new(
                track.id.as_str(),
                unpack_seconds(packed) * 1000,
                duration.unwrap_or(0),
                duration,
                duration.is_some(),
                false,
            )
        })
        .collect();
    Fold {
        added,
        songs: songs.len(),
        already_present,
        over_limit: fresh.len() - kept.len(),
    }
}

/// Matched listens packed as `seconds << 30 | track index`: eight bytes a listen, sortable as
/// plain integers (start order, then track), with no object per row.
struct PackedListens {
    keep: usize,
    values: Vec<i64>,
    added: u64,
    /// Rows that repeated another row of the export (same track, same second).
    duplicates: u64,
    /// The oldest rows dropped while compacting, beyond what the history could keep.
    trimmed: u64,
}

impl PackedListens {
    fn new(keep: usize) -> Self {
        PackedListens {
            keep,
            values: Vec::new(),
            added: 0,
            duplicates: 0,
            trimmed: 0,
        }
    }

    fn add(&mut self, seconds: i64, index: usize) {
        self.added += 1;
        self.values.push((seconds << INDEX_BITS) | index as i64);
        // A huge export repeats listens and outgrows the history; compact before memory grows past
        // what the history could keep anyway.
        if self.values.len() >= (2 * self.keep).max(MIN_COMPACT_AT) {
            let distinct = self.finish();
            let dropped = distinct.len().saturating_sub(self.keep);
            self.trimmed += dropped as u64;
            self.values = distinct[dropped..].to_vec();
        }
    }

    /// The rows in start order without repeats.
    fn finish(&mut self) -> Vec<i64> {
        let mut sorted = std::mem::take(&mut self.values);
        sorted.sort_unstable();
        let before = sorted.len();
        sorted.dedup();
        self.duplicates += (before - sorted.len()) as u64;
        sorted
    }
}

/// Removes every imported listen (ListenBrainz or Last.fm) from the history, told by the import's
/// fingerprint ([`ListenEvent::is_imported`]); listens recorded here stay. Returns how many were
/// removed. A listen recorded by a build so old that it kept no listen time, with no origin, that
/// played exactly its track's length from a whole second, carries the same fingerprint and goes
/// too.
pub fn remove_imported<S: HistoryStore>(
    history: &ListeningHistory<S>,
) -> Result<usize, lj_history::Error> {
    let _one_at_a_time = import_lock();
    let mut removed = 0;
    history.merge(&[], usize::MAX, |existing, _| {
        let kept: Vec<Arc<ListenEvent>> = existing
            .iter()
            .filter(|e| !e.is_imported())
            .cloned()
            .collect();
        removed = existing.len() - kept.len();
        (removed > 0).then_some(kept)
    })?;
    Ok(removed)
}
