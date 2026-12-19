// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Library → Audio duplicates, the phone's DUPLICATES page (SettingsScreens.kt,
//! `DuplicatesSettings`) over `lj_duplicates`.
//!
//! The finder runs on a thread of its own: when the listener asks ("Find duplicates", "Try
//! again") and, once asked, again whenever the library changes; never on a timer. A merge hides
//! the copies that go after their playlist rows, hearts and listens moved to the kept one: no
//! file is deleted or written. Its snackbar's Undo puts all of it back, which the phone's cannot.
//! With "Move the other files to the Trash" every copy is merged and hidden first, as without
//! the Trash, and only then do the files go; a copy whose file went is shown again for the scan
//! to take away, a copy whose file stayed keeps the Undo (`merge_job`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use iced::Task;
use lj_backup::dismissals::Exclusions;
use lj_core::DecoderFactory;
use lj_duplicates::merge::{MergeHooks, MergeJournal};
use lj_duplicates::{
    describe_duplicate_group, find_audio_duplicates, perform_duplicate_merge, picks_after_scan,
    recommended_copy, records, sound_length_ms, undo_merge, DuplicateGroup, Gatherers,
};
use lj_history::favorites::Favorites;
use lj_history::files::{names, FileHistoryStore, LinesFile};
use lj_history::smart_exclusions::SmartExclusions;
use lj_history::ListeningHistory;
use lj_library::hidden_tracks::HiddenTracks;
use lj_library::{DefaultPlaylists, FilePlaylistStore};

use super::extra::{run_blocking, Dialog, Undo};
use super::{App, Message};
use crate::strings as s;

#[derive(Debug, Clone)]
pub enum Dp {
    /// "Find duplicates", "Try again".
    Find,
    Progress(u64, f32),
    Found(u64, Result<Arc<Vec<DuplicateGroup>>, ()>),
    /// The listener picked a copy of a group (by its key) to keep.
    Choose(String, String),
    /// "Keep selected copy" of a group: the question first.
    AskKeep(String),
    /// "Keep recommended copies": every group, each with its chosen copy.
    AskKeepAll,
    /// The question's choice: hide the other copies (`false`) or move their files to the Trash.
    DeleteFiles(bool),
    /// The question's confirm button.
    Merge,
    Merged(Arc<Merged>),
    /// "Not duplicates" on a group.
    Dismiss(String),
    Dismissed(Vec<String>, bool),
    /// "Hide this copy": the group's key and the copy.
    HideCopy(String, String),
    /// An undo ended; whether it wrote everything.
    Undone(bool),
    /// The record of merged copies was brought up to date after a library read.
    RecordChecked,
}

fn dp(d: Dp) -> Message {
    Message::Duplicates(d)
}

/// The page's state (`DuplicatesSettings`' remembered values).
#[derive(Default)]
pub struct DupState {
    /// The listener asked at least once: the finder runs again when the library changes.
    pub asked: bool,
    pub run: u64,
    /// While the finder runs: how far, 0 to 1.
    pub scanning: Option<f32>,
    pub failed: bool,
    pub groups: Vec<DuplicateGroup>,
    /// The copies the listener picked to keep, by id.
    pub picks: HashSet<String>,
    /// A merge, a verdict or an undo is being written.
    pub busy: bool,
    cancel: Option<Arc<AtomicBool>>,
}

impl DupState {
    pub fn group(&self, key: &str) -> Option<&DuplicateGroup> {
        self.groups.iter().find(|g| g.key() == key)
    }

    /// The copy of `group` that stays: the listener's pick, else the recommended one.
    pub fn survivor<'a>(&self, group: &'a DuplicateGroup) -> &'a lj_duplicates::DuplicateCopy {
        lj_duplicates::chosen_survivor(group, &self.picks)
    }
}

/// The merge question: each group with the copy that stays.
#[derive(Debug, Clone)]
pub struct Ask {
    pub merges: Vec<(DuplicateGroup, String)>,
    /// "Move the other files to the Trash" chosen: always off when the question opens (the
    /// phone's dialog starts from the safe choice every time).
    pub delete_files: bool,
    /// Every copy that goes is a file inside the library's folders (`canDeleteDuplicateFiles`):
    /// the choice is offered.
    pub can_delete: bool,
}

/// What a merge did: its journal, for Undo, and whether it went through.
#[derive(Debug)]
pub struct Merged {
    /// What Undo puts back: with the Trash, only the copies whose files stayed.
    pub journal: MergeJournal,
    pub keys: Vec<String>,
    pub ok: bool,
    /// How many copies were merged into a kept one.
    pub merged: usize,
    /// With "Move the other files to the Trash": what became of the files.
    pub deleted: Option<super::delete::Report>,
}

/// The note after a merge with "Move the other files to the Trash": how many copies were merged,
/// how many files went, and how many stayed and why (hidden instead, as without the Trash).
pub fn trash_merge_note(m: &Merged, report: &super::delete::Report) -> String {
    use crate::i18n::{fmt, tmpl};
    let bin = cfg!(windows);
    let went = report.deleted.len();
    let result = fmt(
        if bin {
            tmpl::dup_result_bin()
        } else {
            tmpl::dup_result_trash()
        },
        &[&m.merged, &went],
    );
    let mut words = Vec::new();
    if !m.ok {
        words.push(s::dup_stopped().to_string());
    }
    words.push(result);
    if m.ok {
        if report.failed > 0 {
            let refused = if bin {
                tmpl::dup_kept_bin()
            } else {
                tmpl::dup_kept_trash()
            };
            words.push(fmt(refused, &[&report.failed]));
        }
        if !report.shared.is_empty() {
            words.push(fmt(tmpl::dup_kept_same(), &[&report.shared.len()]));
        }
    }
    words.join(" ")
}

/// What a snackbar's Undo puts back.
#[derive(Clone, Debug)]
pub enum Undone {
    Merge(Box<MergeJournal>),
    Dismiss(Vec<String>),
}

/// The language's decimal separator for a size label.
pub fn megabytes(bytes: i64) -> String {
    let code = crate::i18n::lang().code();
    let language = code.split('-').next().unwrap_or(code);
    let figure =
        lj_duplicates::megabytes_label(bytes, lj_duplicates::decimal_separator_for(language));
    crate::i18n::fmt(crate::i18n::tmpl::megabytes(), &[&figure])
}

/// What the finder reads, taken on the window's thread.
struct ScanJob {
    dir: PathBuf,
    core: Arc<[lj_core::Track]>,
    tracks: Vec<lj_library::Track>,
    plays: HashMap<String, i32>,
    favorites: HashSet<String>,
    playlists: HashMap<String, usize>,
    playing: bool,
}

/// The library's stored sound rows, as SMART holds them (`map_service::load_vectors`): a row
/// made from another file than the track's is not the track's. Rows of an older model are none;
/// a store that cannot be read fails the finder ("Couldn't…", "Try again").
fn load_vectors(dir: &Path, core: &[lj_core::Track]) -> Result<HashMap<String, Vec<f32>>, ()> {
    use lj_analysis::identity::{audio_vector_identity, IdentityDigests};
    use lj_analysis::index::VectorTable;
    let descriptors: HashMap<String, lj_smart::TrackDescriptor> = core
        .iter()
        .map(|t| {
            let d = lj_smart_service::descriptor::smart_descriptor(t);
            (d.id.as_str().to_owned(), d)
        })
        .collect();
    let mut stores = lj_analysis::library::Stores::in_dir(dir);
    let mut table = VectorTable::new(lj_smart::snapshot::AUDIO_DIM, true);
    let mut digests = IdentityDigests::new();
    let loaded = stores.audio.load_rows(
        lj_smart::chain::engine_config::AUDIO_MODEL_VERSION,
        &mut |id, vector, stored| {
            let Some(t) = descriptors.get(id.as_str()) else {
                return;
            };
            if table.contains(&id) {
                return;
            }
            if let Some(stored) = &stored {
                digests.put_persisted(&id, stored);
                let now = audio_vector_identity(
                    t.audio_uri.as_deref(),
                    t.duration_ms,
                    t.source_revision.as_deref(),
                );
                if !digests.matches(&id, &now) {
                    return;
                }
            }
            let _ = table.upsert(&id, &vector);
        },
    );
    match loaded {
        Ok(Some(_)) => {}
        Ok(None) => return Ok(HashMap::new()),
        Err(e) => {
            eprintln!("[duplicates] the stored sound rows could not be read: {e}");
            return Err(());
        }
    }
    // Through the halves the index keeps, as the phone's `engine.embedding` gives them.
    Ok(descriptors
        .keys()
        .filter_map(|id| table.vector(id).map(|v| (id.clone(), v)))
        .collect())
}

/// Where a file's sound begins and ends, from a decode of the whole file.
fn measure_sound(path: &Path, duration_ms: Option<i64>) -> Option<i64> {
    let mut decoder = lj_audio::AppDecoders.open(path).ok()?;
    let format = decoder.format();
    let mut tracker = lj_playback::sound_edges::SoundSpanTracker::new(
        i32::try_from(format.sample_rate).ok()?,
        i32::from(format.channels),
    );
    let mut buffer = Vec::new();
    loop {
        let frames = decoder.read(&mut buffer).ok()?;
        if frames == 0 {
            break;
        }
        tracker.add(&buffer, frames);
    }
    sound_length_ms(tracker.finish(), duration_ms)
}

fn scan_job(
    job: ScanJob,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(f32),
) -> Result<Vec<DuplicateGroup>, ()> {
    let vectors = load_vectors(&job.dir, &job.core)?;
    let durations: HashMap<String, i64> = job
        .tracks
        .iter()
        .filter_map(|t| t.duration_ms.map(|d| (t.id.0.clone(), d)))
        .collect();
    let dismissed: Exclusions = records::dismissed(&job.dir);
    let paths: Arc<HashMap<String, (PathBuf, Option<i64>)>> = Arc::new(
        job.core
            .iter()
            .zip(&job.tracks)
            .map(|(c, t)| (t.id.0.clone(), (c.path.clone(), t.duration_ms)))
            .collect(),
    );
    let read_paths = Arc::clone(&paths);
    let sound_paths = Arc::clone(&paths);
    let playing = job.playing;
    let gather = Gatherers::new(
        Arc::new(move |id| {
            let (path, _) = read_paths.get(id)?;
            let source = lj_tags::FileSource::open(path).ok()?;
            lj_tags::track_identity_tags::read_track_recording_ids(&source)
                .ok()
                .flatten()
        }),
        Arc::new(move |id| {
            // While music plays the decoder is the player's; the finder keeps to what it knows.
            if playing {
                return None;
            }
            let (path, duration) = sound_paths.get(id)?;
            measure_sound(path, *duration)
        }),
    );
    let found = find_audio_duplicates(&vectors, &durations, &dismissed, &gather, cancel, progress)
        .map_err(|_| ())?;
    let by_id: HashMap<&str, &lj_library::Track> =
        job.tracks.iter().map(|t| (t.id.0.as_str(), t)).collect();
    let plays = |id: &str| job.plays.get(id).copied().unwrap_or(0);
    Ok(found
        .into_iter()
        .map(|ids| {
            let tracks: Vec<lj_library::TrackDescriptor> = ids
                .iter()
                .filter_map(|id| by_id.get(id.as_str()).map(|t| (***t).clone()))
                .collect();
            tracks
        })
        .filter(|tracks| tracks.len() > 1)
        .map(|tracks| describe_duplicate_group(&tracks, &plays, &job.favorites, &job.playlists))
        .collect())
}

struct MergeJob {
    dir: PathBuf,
    history: Arc<ListeningHistory<FileHistoryStore>>,
    merges: Vec<(DuplicateGroup, String)>,
    /// The program's heart times: the hearted copies' go to the kept one.
    hearts: Arc<super::hearts::HeartTimes>,
    /// "Move the other files to the Trash": where each copy's file is, the library's folders and
    /// the Trash.
    delete: Option<DeleteJob>,
    /// A test's own step, run inside the merge before each write it names; `false` refuses the
    /// write (a list changed under the merge, a log that cannot be written).
    #[cfg(test)]
    before: Option<Arc<dyn Fn(Step) -> bool + Send + Sync>>,
}

/// The writes of a merge a test can step in before.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// A playlist's rows, by compare-and-swap.
    Playlist,
    /// The hearts, by compare-and-swap.
    Favorites,
    /// A rewrite of the log (after the lists of its group).
    Log,
    /// With the Trash, after the files: the copies whose files went are shown again.
    Unhide,
}

/// The log as a merge rewrites it (and, in a test, with the test's steps before its writes).
struct Log<'a> {
    history: &'a ListeningHistory<FileHistoryStore>,
    #[cfg(test)]
    before: Option<&'a (dyn Fn(Step) -> bool + Send + Sync)>,
}

impl Log<'_> {
    /// Whether the write goes on (always, but in a test that refuses it).
    fn step(&self, _step: Step) -> bool {
        #[cfg(test)]
        if let Some(before) = self.before {
            return before(_step);
        }
        true
    }
}

impl lj_duplicates::merge::MergeHistory for Log<'_> {
    fn rewrite(
        &self,
        rewrite: &mut lj_duplicates::merge::LogRewrite<'_>,
    ) -> lj_history::Result<()> {
        if !self.step(Step::Log) {
            return Err(lj_history::Error::Io(std::io::Error::other(
                "the log cannot be written",
            )));
        }
        lj_duplicates::merge::MergeHistory::rewrite(self.history, rewrite)
    }
}

/// A list a merge writes, with the test's step (through `log`) before each write.
struct Stepped<'a, T> {
    inner: &'a T,
    log: &'a Log<'a>,
}

impl<T: lj_duplicates::merge::MergePlaylists> lj_duplicates::merge::MergePlaylists
    for Stepped<'_, T>
{
    fn all(&self) -> std::io::Result<Vec<lj_library::Playlist>> {
        self.inner.all()
    }

    fn replace_tracks_if_unchanged(
        &self,
        id: &str,
        expected: &[lj_library::TrackId],
        replacement: &[lj_library::TrackId],
        expected_added_order: Option<&[lj_library::TrackId]>,
        replacement_added_order: Option<&[lj_library::TrackId]>,
    ) -> std::io::Result<bool> {
        if !self.log.step(Step::Playlist) {
            return Ok(false);
        }
        self.inner.replace_tracks_if_unchanged(
            id,
            expected,
            replacement,
            expected_added_order,
            replacement_added_order,
        )
    }
}

impl<T: lj_duplicates::merge::MergeFavorites> lj_duplicates::merge::MergeFavorites
    for Stepped<'_, T>
{
    fn all(&self) -> std::io::Result<Vec<lj_history::TrackId>> {
        self.inner.all()
    }

    fn replace_if_unchanged(
        &self,
        expected: &[lj_history::TrackId],
        replacement: &[lj_history::TrackId],
    ) -> std::io::Result<bool> {
        if !self.log.step(Step::Favorites) {
            return Ok(false);
        }
        self.inner.replace_if_unchanged(expected, replacement)
    }

    fn move_heart_times(
        &self,
        hearted: &[lj_history::TrackId],
        survivor: &lj_history::TrackId,
    ) -> Option<lj_history::favorite_times::TimesMove> {
        self.inner.move_heart_times(hearted, survivor)
    }

    fn put_back_heart_times(&self, moved: &lj_history::favorite_times::TimesMove) -> bool {
        self.inner.put_back_heart_times(moved)
    }
}

/// Held by a merge, its undo and the duplicate finder's records for every write of the data
/// folder's files, so that a backup restore commits before all of it or after all of it, never in
/// between (`lj_backup::device`: a restore's renames are made under the same lock). The listening
/// history is read again under it: a restore committed before it may not yet have been read by
/// the player, whose copy of the log in memory is the one the merge rewrites.
///
/// Lock order, as everywhere: the data folder's lock first, then the log's own (taken inside each
/// rewrite and read, as the player's recorder takes it under the data lock to write a listen),
/// then the heart times' and the other stores' (each a leaf: none of them takes another lock). No
/// one holding the log's lock or a store's takes the data lock, so none waits for the other. The
/// Trash is asked between two holds of the lock, never under it: a slow Trash holds up no listen
/// and no list.
fn lock_for_merge(
    history: Option<&ListeningHistory<FileHistoryStore>>,
) -> std::sync::MutexGuard<'static, ()> {
    let data = lj_backup::device::lock_data();
    if let Some(history) = history {
        history.reload();
    }
    data
}

/// [`lock_for_merge`] for a merge or its undo, which write the lists the window keeps a copy of
/// (hearts, playlists, hidden tracks, exclusions): when it lets go, the restore generation has
/// moved on, still under the lock, so the window reads them again before its next change rather
/// than writing its copy from before the merge over the merged files.
struct ListsLock(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);

impl ListsLock {
    fn take(history: &ListeningHistory<FileHistoryStore>) -> ListsLock {
        ListsLock(lock_for_merge(Some(history)))
    }
}

impl Drop for ListsLock {
    fn drop(&mut self) {
        // Before the guard inside is dropped: no writer reads the number between.
        lj_backup::device::files_changed();
    }
}

struct DeleteJob {
    paths: HashMap<String, PathBuf>,
    folders: Vec<PathBuf>,
    /// The files of every track that stays: the kept copies and the rest of the library. A copy
    /// whose file one of them plays (through a link, or as another name of it) is not trashed.
    staying: Vec<PathBuf>,
    trash: super::delete::Trash,
}

fn playlists_in(dir: &Path) -> DefaultPlaylists<FilePlaylistStore> {
    DefaultPlaylists::new(FilePlaylistStore::in_dir(dir))
}

fn favorites_in(dir: &Path) -> Favorites<LinesFile> {
    Favorites::new(LinesFile::new(dir.join(names::FAVORITES)))
}

fn exclusions_in(dir: &Path) -> SmartExclusions<LinesFile> {
    SmartExclusions::new(LinesFile::new(dir.join(names::SMART_EXCLUSIONS)))
}

/// `performDuplicateMerge` with the phone's `onCopiesMerged`: the copies' "not in SMART" marks
/// follow the song, and where each copy went is remembered. The copies are hidden once every
/// group's references are safe.
fn merge_stores(
    dir: &Path,
    log: &Log<'_>,
    merges: &[(DuplicateGroup, String)],
    hearts: &super::hearts::HeartTimes,
) -> lj_duplicates::merge::MergeOutcome {
    let playlists = playlists_in(dir);
    let playlists = Stepped {
        inner: &playlists,
        log,
    };
    let favorites = favorites_in(dir);
    let favorites = lj_duplicates::merge::TimedFavorites {
        favorites: &favorites,
        times: hearts,
    };
    let favorites = Stepped {
        inner: &favorites,
        log,
    };
    let hidden = HiddenTracks::in_dir(dir);
    let exclusions = exclusions_in(dir);
    let excluded = std::cell::RefCell::new(Vec::new());
    let mut outcome = perform_duplicate_merge(
        merges,
        &playlists,
        &favorites,
        log,
        MergeHooks {
            hide: Box::new(|copies| {
                let ids: Vec<String> = copies.iter().map(|t| t.id.0.clone()).collect();
                hidden.hide(&ids).map(|_| ()).map_err(|e| e.to_string())
            }),
            copies_merged: Box::new(|merged| {
                // Each on its own: where the copies went is remembered whatever becomes of the mark.
                match lj_duplicates::carry_smart_exclusions(&exclusions, merged) {
                    Ok(taken) => *excluded.borrow_mut() = taken,
                    Err(e) => eprintln!("[duplicates] SMART exclusions not carried: {e}"),
                }
                records::remember_merges(dir, merged).map_err(|e| e.to_string())
            }),
            ..MergeHooks::default()
        },
    );
    outcome.journal.excluded = excluded.into_inner();
    if let Some(e) = &outcome.error {
        eprintln!("[duplicates] merge stopped: {e}");
    }
    outcome
}

/// A merge. With "Move the other files to the Trash" no file goes before every reference has
/// moved: first, under the data folder's lock, every copy is merged into its kept track and
/// hidden, as without the Trash; then, without the lock (a slow Trash holds up no listen and no
/// list), the files of the merged copies go to the Trash; last, under the lock again, the copies
/// whose files went are shown again, for the scan to take away (a file put back from the Trash
/// comes back as a track of its own), and the Undo keeps the copies whose files stayed: a file
/// the Trash refused, or one a kept track plays, is merged and hidden with an Undo, as without
/// the Trash. None for a copy whose file went: its file is in the Trash.
///
/// A merge that stops in its first part moves no file: what it merged has an Undo, as without
/// the Trash. A program stopped after the first part leaves a merge without the Trash, the
/// copies hidden; stopped among the files, some files in the Trash, each of a copy whose rows,
/// hearts and listens are already the kept track's and which is hidden. No reference ever points
/// at a file in the Trash, and no file is deleted for good.
fn merge_job(job: MergeJob) -> Merged {
    let MergeJob {
        dir,
        history,
        merges,
        hearts,
        delete,
        #[cfg(test)]
        before,
    } = job;
    let log = Log {
        history: &history,
        #[cfg(test)]
        before: before.as_deref(),
    };
    let keys = merges.iter().map(|(g, _)| g.key()).collect();
    let Some(d) = delete else {
        let _data = ListsLock::take(&history);
        let outcome = merge_stores(&dir, &log, &merges, &hearts);
        return Merged {
            ok: outcome.error.is_none(),
            merged: outcome.journal.merged.len(),
            journal: outcome.journal,
            keys,
            deleted: None,
        };
    };
    // Every copy that goes must have a file inside the library's folders (`canDeleteDuplicateFiles`).
    if !lj_duplicates::can_delete_duplicate_files(&merges, &|t| d.paths.contains_key(&t.id.0)) {
        eprintln!("[duplicates] a copy that goes has no file of the library's: nothing done");
        return Merged {
            ok: false,
            merged: 0,
            journal: MergeJournal::default(),
            keys,
            deleted: Some(super::delete::Report::default()),
        };
    }
    let all = {
        let _data = ListsLock::take(&history);
        merge_stores(&dir, &log, &merges, &hearts)
    };
    if all.error.is_some() {
        return Merged {
            ok: false,
            merged: all.journal.merged.len(),
            journal: all.journal,
            keys,
            deleted: Some(super::delete::Report::default()),
        };
    }
    let merged: HashSet<&str> = all.journal.merged.iter().map(|(c, _)| c.as_str()).collect();
    let targets: Vec<super::delete::Target> = lj_duplicates::duplicate_copies_to_remove(&merges)
        .iter()
        .filter(|t| merged.contains(t.id.0.as_str()))
        .filter_map(|t| {
            d.paths.get(&t.id.0).map(|p| super::delete::Target {
                id: t.id.0.clone(),
                path: p.clone(),
            })
        })
        .collect();
    let mut kept = super::delete::Kept::of(d.staying.iter().map(PathBuf::as_path));
    let report = super::delete::delete_files(&targets, &d.folders, &mut kept, &d.trash);
    let went: HashSet<String> = report.deleted.iter().cloned().collect();
    let journal = {
        let _data = ListsLock::take(&history);
        let _ = log.step(Step::Unhide);
        if !went.is_empty() {
            if let Err(e) = HiddenTracks::in_dir(&dir).unhide(&report.deleted) {
                // They stay hidden, merged, their files in the Trash.
                eprintln!("[duplicates] the copies whose files went not shown again: {e}");
            }
        }
        // A mark that cannot be read is taken to be there: the kept track keeps the mark it took.
        let marks = exclusions_in(&dir).load().map(|m| m.track_ids).ok();
        lj_duplicates::journal_without(&all.journal, &merges, &went, &|copy| {
            marks
                .as_ref()
                .is_none_or(|m| m.contains(&lj_history::TrackId::new(copy)))
        })
    };
    Merged {
        ok: true,
        merged: all.journal.merged.len(),
        journal,
        keys,
        deleted: Some(report),
    }
}

/// A merge's undo: its rows, hearts, heart times and listens back, the copies shown again, the
/// record of where they went forgotten.
fn undo_job(
    dir: &Path,
    history: &ListeningHistory<FileHistoryStore>,
    hearts: &super::hearts::HeartTimes,
    journal: &MergeJournal,
) -> bool {
    let _data = ListsLock::take(history);
    let favorites = favorites_in(dir);
    let report = undo_merge(
        journal,
        &playlists_in(dir),
        &lj_duplicates::merge::TimedFavorites {
            favorites: &favorites,
            times: hearts,
        },
        history,
        Some(&exclusions_in(dir)),
    );
    let mut ok = report.error.is_none();
    if let Some(e) = report.error {
        eprintln!("[duplicates] merge not undone: {e}");
    }
    if !journal.hidden.is_empty() {
        if let Err(e) = HiddenTracks::in_dir(dir).unhide(&journal.hidden) {
            eprintln!("[duplicates] copies not shown again: {e}");
            ok = false;
        }
    }
    let copies: HashSet<String> = journal.merged.iter().map(|(c, _)| c.clone()).collect();
    if let Err(e) = records::forget_merges(dir, &copies) {
        eprintln!("[duplicates] merge record not updated: {e}");
    }
    ok
}

impl App {
    fn history_for_duplicates(&self) -> Arc<ListeningHistory<FileHistoryStore>> {
        self.deps.player.shared_history().unwrap_or_else(|| {
            Arc::new(ListeningHistory::new(FileHistoryStore::in_directory(
                &self.deps.dirs.data,
            )))
        })
    }

    /// What the finder reads, as the window has it now.
    fn scan_job_now(&self) -> ScanJob {
        let mut playlists: HashMap<String, usize> = HashMap::new();
        for p in &self.x.stores.playlist_list {
            for id in p.track_ids.iter().collect::<HashSet<_>>() {
                *playlists.entry(id.clone()).or_default() += 1;
            }
        }
        ScanJob {
            dir: self.deps.dirs.data.clone(),
            core: self.lib.core.clone(),
            tracks: self.lib.tracks.clone(),
            plays: self.x.plays.count.clone(),
            favorites: self.x.stores.favorite_set.clone(),
            playlists,
            playing: self.ps.playing,
        }
    }

    fn merge_job_now(&self, merges: Vec<(DuplicateGroup, String)>, delete: bool) -> MergeJob {
        let delete = delete.then(|| {
            let going: Vec<String> = lj_duplicates::duplicate_copies_to_remove(&merges)
                .into_iter()
                .map(|t| t.id.0)
                .collect();
            DeleteJob {
                paths: self.copy_paths(&merges),
                folders: self.library.folders().to_vec(),
                staying: self.paths_staying(&going.iter().map(String::as_str).collect()),
                trash: Arc::clone(&self.x.delete.trash),
            }
        });
        MergeJob {
            dir: self.deps.dirs.data.clone(),
            history: self.history_for_duplicates(),
            merges,
            hearts: Arc::clone(&self.hearts.times),
            delete,
            #[cfg(test)]
            before: None,
        }
    }

    /// Where the file of each copy a merge takes away is, for those inside the library's folders.
    fn copy_paths(&self, merges: &[(DuplicateGroup, String)]) -> HashMap<String, PathBuf> {
        let going: HashSet<String> = lj_duplicates::duplicate_copies_to_remove(merges)
            .into_iter()
            .map(|t| t.id.0)
            .collect();
        let folders = self.library.folders();
        self.lib
            .core
            .iter()
            .filter(|t| going.contains(&t.id.0))
            .filter(|t| super::delete::inside_folders(&t.path, folders))
            .map(|t| (t.id.0.clone(), t.path.clone()))
            .collect()
    }

    /// Starts the finder over the library as it is now; one that was running stops.
    fn start_duplicate_scan(&mut self) -> Task<Message> {
        if let Some(old) = self.dups.cancel.take() {
            old.store(true, Ordering::Relaxed);
        }
        self.dups.asked = true;
        self.dups.run += 1;
        let run = self.dups.run;
        // Results describe one library; none stays clickable while the next is assembled.
        self.dups.groups.clear();
        self.dups.failed = false;
        self.dups.scanning = Some(0.0);
        if matches!(self.x.dialog, Some(Dialog::Duplicates(_))) {
            self.x.dialog = None;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.dups.cancel = Some(cancel.clone());
        let job = self.scan_job_now();
        let (tx, rx) = iced::futures::channel::mpsc::unbounded();
        std::thread::spawn(move || {
            let mut shown = -1i32;
            let progress_tx = tx.clone();
            let r = scan_job(job, &cancel, &mut |f| {
                // A message a percent, not one for every 128 rows.
                let percent = (f * 100.0) as i32;
                if percent != shown {
                    shown = percent;
                    let _ = progress_tx.unbounded_send(dp(Dp::Progress(run, f)));
                }
            });
            if !cancel.load(Ordering::Relaxed) {
                let _ = tx.unbounded_send(dp(Dp::Found(run, r.map(Arc::new))));
            }
        });
        Task::run(rx, |m| m)
    }

    /// After the library changed: the finder looks again if the listener asked for it.
    pub(super) fn duplicates_after_library(&mut self) -> Task<Message> {
        let mut tasks = Vec::new();
        let dir = self.deps.dirs.data.clone();
        // Hidden tracks that could not be read would show every merged copy as shown again, and
        // forget where each went: the record waits until they read.
        if self.x.stores.hidden_known && dir.join(lj_backup::merges::DUPLICATE_MERGES_FILE).exists()
        {
            // A merged copy the library shows again, with its file there, is a track of its own
            // again. Its file must be there: the library read again right after a merge moved
            // the copy's file to the Trash is built from the scan from before it, which still
            // lists the file; so is one whose drive is away.
            let shown = Arc::clone(&self.lib.core);
            let hidden = self.x.stores.hidden_set.clone();
            tasks.push(run_blocking(
                move || {
                    let paths: HashMap<&str, &Path> = shown
                        .iter()
                        .map(|t| (t.id.0.as_str(), t.path.as_path()))
                        .collect();
                    let gone = |ids: &[String]| -> HashSet<String> {
                        ids.iter()
                            .filter(|id| !paths.get(id.as_str()).is_some_and(|p| p.is_file()))
                            .cloned()
                            .collect()
                    };
                    let _data = lock_for_merge(None);
                    if let Err(e) = records::forget_shown_in(
                        &dir,
                        &mut shown.iter().map(|t| t.id.0.as_str()),
                        &hidden,
                        &gone,
                    ) {
                        eprintln!("[duplicates] merge record not updated: {e}");
                    }
                },
                |_| dp(Dp::RecordChecked),
            ));
        }
        if self.dups.asked && !self.dups.busy && self.settings.smart_enabled {
            tasks.push(self.start_duplicate_scan());
        }
        Task::batch(tasks)
    }

    fn ask_merge(&mut self, merges: Vec<(DuplicateGroup, String)>) -> Task<Message> {
        if merges.is_empty()
            || self.dups.busy
            || self.x.dialog.as_ref().is_some_and(|d| d.has_changes())
        {
            return Task::none();
        }
        self.menu = None;
        let paths = self.copy_paths(&merges);
        let can_delete =
            lj_duplicates::can_delete_duplicate_files(&merges, &|t| paths.contains_key(&t.id.0));
        self.x.dialog = Some(Dialog::Duplicates(Box::new(Ask {
            merges,
            delete_files: false,
            can_delete,
        })));
        Task::none()
    }

    /// The lists, hearts and listens read anew after a merge or its undo wrote them.
    fn reload_after_duplicates(&mut self) -> Task<Message> {
        let mut stores = super::data::Stores::reopened(&self.deps.dirs.data, &self.x.stores);
        stores.lists_revision += self.x.stores.lists_revision + 1;
        stores.exclusions_revision += self.x.stores.exclusions_revision + 1;
        self.x.stores = stores;
        self.x.stats = None;
        self.rebuild();
        Task::batch([self.rebuild_library(), self.load_plays()])
    }

    pub(super) fn undo_duplicates(&mut self, undone: Undone) -> Task<Message> {
        if self.dups.busy || self.transfer_busy() {
            return Task::none();
        }
        self.dups.busy = true;
        let dir = self.deps.dirs.data.clone();
        match undone {
            Undone::Merge(journal) => {
                self.x.stores.held = true;
                let history = self.history_for_duplicates();
                let hearts = Arc::clone(&self.hearts.times);
                run_blocking(
                    move || undo_job(&dir, &history, &hearts, &journal),
                    |ok| dp(Dp::Undone(ok)),
                )
            }
            Undone::Dismiss(ids) => run_blocking(
                move || {
                    let _data = lock_for_merge(None);
                    records::forget_dismissal(&dir, &ids).is_ok()
                },
                |ok| dp(Dp::Undone(ok)),
            ),
        }
    }

    pub(super) fn update_duplicates(&mut self, d: Dp) -> Task<Message> {
        match d {
            Dp::Find => {
                if self.dups.busy || !self.settings.smart_enabled {
                    return Task::none();
                }
                self.start_duplicate_scan()
            }
            Dp::Progress(run, f) => {
                if run == self.dups.run && self.dups.scanning.is_some() {
                    self.dups.scanning = Some(f);
                }
                Task::none()
            }
            Dp::Found(run, r) => {
                if run != self.dups.run {
                    return Task::none();
                }
                self.dups.scanning = None;
                self.dups.cancel = None;
                match r {
                    Ok(groups) => {
                        self.dups.groups = groups.as_ref().clone();
                        self.dups.picks = picks_after_scan(&self.dups.picks, &self.dups.groups);
                        Task::none()
                    }
                    Err(()) => {
                        self.dups.failed = true;
                        self.show_snack(s::manage_failed().to_string())
                    }
                }
            }
            Dp::Choose(key, id) => {
                if let Some(group) = self.dups.group(&key) {
                    self.dups.picks =
                        lj_duplicates::picks_after_choosing(&self.dups.picks, group, &id);
                }
                Task::none()
            }
            Dp::AskKeep(key) => {
                let Some(group) = self.dups.group(&key) else {
                    return Task::none();
                };
                let survivor = self.dups.survivor(group).track.id.0.clone();
                let merges = vec![(group.clone(), survivor)];
                self.ask_merge(merges)
            }
            Dp::AskKeepAll => {
                // An explicit pick still wins over the recommendation.
                let merges = self
                    .dups
                    .groups
                    .iter()
                    .map(|g| (g.clone(), self.dups.survivor(g).track.id.0.clone()))
                    .collect();
                self.ask_merge(merges)
            }
            Dp::DeleteFiles(on) => {
                if let Some(Dialog::Duplicates(ask)) = self.x.dialog.as_mut() {
                    ask.delete_files = on && ask.can_delete;
                }
                Task::none()
            }
            Dp::Merge => {
                let ask = match self.x.dialog.take() {
                    Some(Dialog::Duplicates(ask)) => ask,
                    other => {
                        self.x.dialog = other;
                        return Task::none();
                    }
                };
                if self.dups.busy || self.transfer_busy() {
                    return Task::none();
                }
                self.dups.busy = true;
                // The window's changes of the lists wait (are refused) until the merge is done.
                self.x.stores.held = true;
                let delete = ask.delete_files && ask.can_delete;
                let job = self.merge_job_now(ask.merges, delete);
                run_blocking(move || Arc::new(merge_job(job)), |m| dp(Dp::Merged(m)))
            }
            Dp::Merged(m) if m.deleted.is_some() => {
                // The files that went leave the queue and the library is read again (as after
                // Delete from device); the copies whose files stayed were hidden, with an Undo.
                self.dups.busy = false;
                if m.ok {
                    self.dups.groups.retain(|g| !m.keys.contains(&g.key()));
                }
                let report = m.deleted.clone().unwrap_or_default();
                let text = trash_merge_note(&m, &report);
                let undo = (!m.journal.is_empty())
                    .then(|| Undo::Duplicates(Undone::Merge(Box::new(m.journal.clone()))));
                let reload = self.reload_after_duplicates();
                let gone = self.let_files_go(&report);
                Task::batch([reload, gone, self.snack(text, undo)])
            }
            Dp::Merged(m) => {
                self.dups.busy = false;
                if m.ok {
                    self.dups.groups.retain(|g| !m.keys.contains(&g.key()));
                }
                let text = if m.ok {
                    s::dup_merged()
                } else {
                    s::manage_failed()
                };
                let undo = (!m.journal.is_empty())
                    .then(|| Undo::Duplicates(Undone::Merge(Box::new(m.journal.clone()))));
                let reload = self.reload_after_duplicates();
                Task::batch([reload, self.snack(text.to_string(), undo)])
            }
            Dp::Dismiss(key) => {
                let Some(ids) = self.dups.group(&key).map(DuplicateGroup::ids) else {
                    return Task::none();
                };
                if self.dups.busy {
                    return Task::none();
                }
                self.dups.busy = true;
                let dir = self.deps.dirs.data.clone();
                run_blocking(
                    move || {
                        let ok = {
                            let _data = lock_for_merge(None);
                            records::remember_dismissal(&dir, &ids).is_ok()
                        };
                        (ids, ok)
                    },
                    |(ids, ok)| dp(Dp::Dismissed(ids, ok)),
                )
            }
            Dp::Dismissed(ids, ok) => {
                self.dups.busy = false;
                if !ok {
                    return self.show_snack(s::manage_failed().to_string());
                }
                let set: HashSet<&String> = ids.iter().collect();
                self.dups
                    .groups
                    .retain(|g| g.copies.iter().any(|c| !set.contains(&c.track.id.0)));
                self.snack(
                    s::dup_dismissed().to_string(),
                    Some(Undo::Duplicates(Undone::Dismiss(ids))),
                )
            }
            Dp::HideCopy(key, id) => {
                if self.dups.busy {
                    return Task::none();
                }
                let ids = vec![id.clone()];
                if let Err(e) = self.x.stores.hide(&ids) {
                    eprintln!("[ui] hidden tracks not saved: {e}");
                    return self.show_snack(s::manage_failed().to_string());
                }
                // The group without that copy, or no group when one copy is left.
                let mut groups = std::mem::take(&mut self.dups.groups);
                groups = groups
                    .into_iter()
                    .filter_map(|g| {
                        if g.key() != key {
                            return Some(g);
                        }
                        let remaining: Vec<_> = g
                            .copies
                            .into_iter()
                            .filter(|c| c.track.id.0 != id)
                            .collect();
                        (remaining.len() > 1).then(|| {
                            let recommended = recommended_copy(&remaining);
                            DuplicateGroup::new(remaining, recommended)
                        })
                    })
                    .collect();
                self.dups.groups = groups;
                let rebuild = self.rebuild_library();
                let snack = self.snack(s::hidden(1), Some(Undo::Hide(ids)));
                Task::batch([rebuild, snack])
            }
            Dp::RecordChecked => Task::none(),
            Dp::Undone(ok) => {
                self.dups.busy = false;
                let reload = self.reload_after_duplicates();
                if ok {
                    reload
                } else {
                    Task::batch([reload, self.show_snack(s::manage_failed().to_string())])
                }
            }
        }
    }
}

#[cfg(all(test, unix))]
#[path = "duplicates_tests.rs"]
mod tests;
