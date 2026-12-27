// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Library → Audio duplicates, the phone's DUPLICATES page (SettingsScreens.kt,
//! `DuplicatesSettings`) over `lj_duplicates`.
//!
//! The finder runs on a thread of its own: when the listener asks ("Find duplicates", "Try
//! again") and, once asked, again whenever the library changes; never on a timer. A merge hides
//! the copies that go after their playlist rows, hearts and listens moved to the kept one: no
//! file is deleted or written. A group whose kept file cannot be read is left as it is. Its
//! snackbar's Undo puts all of it back, which the phone's cannot.
//! With "Move the other files to the Trash" every copy is merged and hidden first, as without
//! the Trash, and only then do the files go; a copy whose file went is shown again for the scan
//! to take away, a copy whose file stayed keeps the Undo (`merge_job`).
//!
//! Every merge writes down what it is about to do before it changes a store
//! (`lj_duplicates::pending`) and takes the record away once every store is done: one the
//! program did not see to its end, stopped or with a store that could not be written, is
//! finished at the next start ([`finish_interrupted_merge`]), or before the next merge; but only
//! over stores that still look like that merge's ([`its_stores`]), and not after its finish failed
//! [`FINISH_TRIES`] times: otherwise its record is set aside, the listener is told, and the copies
//! can be merged again from the page.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use iced::Task;
use lj_backup::dismissals::Exclusions;
use lj_backup::merges::MergeMap;
use lj_core::DecoderFactory;
use lj_duplicates::merge::{MergeError, MergeHooks, MergeJournal, MergeOutcome};
use lj_duplicates::pending::{self, CopyState, Pending, PendingMerge};
use lj_duplicates::{
    describe_duplicate_group, find_audio_duplicates, perform_merge_of, picks_after_scan,
    recommended_copy, records, sound_length_ms, undo_merge, DuplicateGroup, Gatherers,
    ReleaseParts,
};
use lj_history::favorites::Favorites;
use lj_history::files::{names, FileHistoryStore, LinesFile};
use lj_history::smart_exclusions::SmartExclusions;
use lj_history::ListeningHistory;
use lj_library::hidden_tracks::HiddenTracks;
use lj_library::{DefaultPlaylists, FilePlaylistStore};

use super::data::Plays;
use super::extra::{run_blocking, Dialog, Undo};
use super::{App, Message};
use crate::strings as s;

#[derive(Debug, Clone)]
pub enum Dp {
    /// "Find duplicates", "Try again".
    Find,
    Progress(u64, f32),
    Found(u64, Result<Arc<Found>, ()>),
    /// The listener picked a copy of a group (by its key) to keep.
    Choose(String, String),
    /// "Keep selected copy" of a group: the question first.
    AskKeep(String),
    /// "Keep recommended copies": every group whose recommended copy is the one to stay.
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
    /// The record of merged copies, brought up to date after a library read.
    RecordChecked(Arc<MergeMap>),
    /// What became of a merge left from before (at the start).
    Leftover(Leftover),
}

fn dp(d: Dp) -> Message {
    Message::Duplicates(d)
}

/// What a run of the finder says.
#[derive(Debug)]
pub struct Found {
    pub groups: Vec<DuplicateGroup>,
    pub coverage: Coverage,
}

/// How much of the library a run could compare (`DuplicateScanCoverage`): a song sits it out until
/// it is analysed, so while some are not, nobody can say that every one sounds unique.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Coverage {
    pub analysed: usize,
    pub tracks: usize,
}

impl Coverage {
    pub fn partial(self) -> bool {
        self.analysed < self.tracks
    }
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
    /// What the last finished run compared.
    pub coverage: Coverage,
    /// The analysis went on since, to so many songs: a run after that many brings nothing new.
    analysed_seen: usize,
    /// The copies the listener picked to keep, by id.
    pub picks: HashSet<String>,
    /// A merge, a verdict or an undo is being written.
    pub busy: bool,
    /// Where each merged copy went, as the record says: read with the library (so at the start,
    /// and after a restore) and after a merge or its undo.
    pub merges: Arc<MergeMap>,
    /// The merged copies whose files are being looked at after a library read.
    looking: Looking,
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

    /// What "Keep recommended copies" acts on, each group with its recommended copy
    /// (`recommendedMerges`). One where the listener picked another copy is left to its own
    /// "Keep selected copy": acting on it here would remove the pick, or the copy the button
    /// promises to keep.
    pub fn recommended_merges(&self) -> Vec<(DuplicateGroup, String)> {
        self.recommended().map(|(g, id)| (g.clone(), id)).collect()
    }

    pub fn any_recommended(&self) -> bool {
        self.recommended().next().is_some()
    }

    fn recommended(&self) -> impl Iterator<Item = (&DuplicateGroup, String)> {
        self.groups.iter().filter_map(move |g| {
            let id = &g.recommended.track.id.0;
            (self.survivor(g).track.id.0 == *id).then(|| (g, id.clone()))
        })
    }
}

/// The merge question: each group with the copy that stays.
#[derive(Debug, Clone)]
pub struct Ask {
    pub merges: Vec<(DuplicateGroup, String)>,
    /// Asked by the button for all groups, which may be down to one of them.
    pub recommended: bool,
    /// "Move the other files to the Trash" chosen: always off when the question opens (the
    /// phone's dialog starts from the safe choice every time).
    pub delete_files: bool,
    /// Every copy that goes is named inside the library's folders (`canDeleteDuplicateFiles`):
    /// the choice is offered. The merge looks at the files themselves.
    pub can_delete: bool,
    /// Why "Keep" did nothing, said in the question itself: a snackbar lies under it.
    pub error: Option<String>,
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
    /// Without the Trash: how many copies were left as they are because the file of the copy to
    /// keep could not be read (with it, the report says so).
    pub unread: usize,
    /// The merge stopped part-way and its record stays, for the next start to finish it: the
    /// record's number, which its Undo takes away with the rest.
    pub pending: Option<u64>,
    /// A merge left from before was set aside first ([`Leftover::SetAside`]): said with the rest.
    pub aside: bool,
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
    // Every group left as it is: nothing was merged, and nothing says so.
    if !m.ok || m.merged > 0 || report.unread == 0 {
        words.push(result);
    }
    if m.ok {
        if report.failed > 0 {
            let refused = if bin {
                tmpl::dup_kept_bin()
            } else {
                tmpl::dup_kept_trash()
            };
            words.push(fmt(refused, &[&report.failed]));
            words.extend(report.in_use_words());
        }
        if !report.shared.is_empty() {
            words.push(fmt(tmpl::dup_kept_same(), &[&report.shared.len()]));
        }
    }
    if report.unread > 0 {
        words.push(fmt(tmpl::dup_kept_unread(), &[&report.unread]));
    }
    words.join(" ")
}

/// A merge's words, after the line on a merge left from before that it set aside first.
fn with_aside(m: &Merged, text: String) -> String {
    if m.aside {
        format!("{}\n{text}", s::dup_set_aside())
    } else {
        text
    }
}

/// What a merge came to, in the snackbar's words.
fn merged_words(m: &Merged) -> String {
    if let Some(report) = &m.deleted {
        return with_aside(m, trash_merge_note(m, report));
    }
    let mut words = Vec::new();
    if !m.ok {
        // Stopped part-way, it is finished at the next start unless undone.
        let stopped = m.pending.is_some();
        words.push(if stopped {
            s::dup_stopped().to_string()
        } else {
            s::manage_failed().to_string()
        });
    } else if m.merged > 0 || m.unread == 0 {
        words.push(s::dup_merged().to_string());
    }
    if m.unread > 0 {
        let unread = crate::i18n::tmpl::dup_kept_unread();
        words.push(crate::i18n::fmt(unread, &[&m.unread]));
    }
    with_aside(m, words.join(" "))
}

/// What the start's finish of a merge left part-way came to, when there was one.
fn leftover_words(left: &Leftover) -> &'static str {
    match left {
        Leftover::None | Leftover::Finished(_) => s::dup_merged(),
        Leftover::Stopped => s::dup_stopped(),
        Leftover::Damaged => s::manage_failed(),
        Leftover::SetAside => s::dup_set_aside(),
    }
}

/// What a snackbar's Undo puts back.
#[derive(Clone, Debug)]
pub enum Undone {
    /// The journal, and the merge's record when it was left for the next start.
    Merge(Box<MergeJournal>, Option<u64>),
    Dismiss(Vec<String>),
}

/// A size with the language's decimal separator: "34.2 MB".
pub fn megabytes(bytes: i64) -> String {
    let figure = lj_duplicates::megabytes_label(bytes, crate::i18n::decimal_separator());
    crate::i18n::fmt(crate::i18n::tmpl::megabytes(), &[&figure])
}

/// What the finder reads, taken on the window's thread.
struct ScanJob {
    dir: PathBuf,
    core: Arc<[lj_core::Track]>,
    tracks: Vec<lj_library::Track>,
    /// The counts the window holds, for a log that cannot be read now.
    plays: Arc<Plays>,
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

fn scan_job(job: ScanJob, cancel: &AtomicBool, progress: &mut dyn FnMut(f32)) -> Result<Found, ()> {
    let vectors = load_vectors(&job.dir, &job.core)?;
    let coverage = Coverage {
        analysed: vectors.len(),
        tracks: job.core.len(),
    };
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
    let found = find_audio_duplicates(
        &vectors,
        &durations,
        &dismissed,
        &ReleaseParts::new(&job.tracks),
        &gather,
        cancel,
        progress,
    )
    .map_err(|_| ())?;
    let by_id: HashMap<&str, &lj_library::Track> =
        job.tracks.iter().map(|t| (t.id.0.as_str(), t)).collect();
    let held = job.plays.followed_by(Arc::new(Plays::read(&job.dir)));
    let plays = |id: &str| held.count.get(id).copied().unwrap_or(0);
    let groups = found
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
        .collect();
    Ok(Found { groups, coverage })
}

struct MergeJob {
    dir: PathBuf,
    history: Arc<ListeningHistory<FileHistoryStore>>,
    merges: Vec<(DuplicateGroup, String)>,
    /// The program's heart times: the hearted copies' go to the kept one.
    hearts: Arc<super::hearts::HeartTimes>,
    /// Each kept track's file, by its id: it must be there and read before a copy of it goes.
    keep: HashMap<String, PathBuf>,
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
    /// The rewrite of the log (one, after the lists of every group).
    Log,
    /// With the Trash, after the files: the copies whose files went are shown again.
    Unhide,
    /// The copies hidden, once every group's references moved.
    Hide,
    /// Where the copies went and their "not in SMART" marks, after they are hidden.
    Record,
    /// The record of the merge under way taken away, every store done (refused: kept, as by a
    /// program stopped just before).
    Settle,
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
    // The window's changes from before the merge first (it makes none while one runs).
    super::playlist_edits::wait_until_written();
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
    /// Each copy that goes, by its id.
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

/// `performDuplicateMerge` with the phone's `onCopiesMerged` over the groups of `record`: the
/// copies' "not in SMART" marks follow the song, and where each copy went is remembered. The
/// copies are hidden once every group's references are safe. Once every store is done, the
/// record is taken away; a merge that stops leaves it. Every step does only what is left to do,
/// so this is also the finish of a merge left part-way, and changes nothing over a whole one.
fn merge_stores(
    dir: &Path,
    log: &Log<'_>,
    record: &PendingMerge,
    hearts: &super::hearts::HeartTimes,
) -> MergeOutcome {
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
    // What of the copies' marks and of where they went could not be written: the record stays.
    let unrecorded: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
    let mut outcome = perform_merge_of(
        &record.tracks(),
        &playlists,
        &favorites,
        log,
        MergeHooks {
            hide: Box::new(|copies| {
                if !log.step(Step::Hide) {
                    return Err("the hidden tracks cannot be written".to_owned());
                }
                let ids: Vec<String> = copies.iter().map(|t| t.id.0.clone()).collect();
                hidden.hide(&ids).map(|_| ()).map_err(|e| e.to_string())
            }),
            copies_merged: Box::new(|merged| {
                if !log.step(Step::Record) {
                    let e = "the merge's record cannot be written".to_owned();
                    *unrecorded.borrow_mut() = Some(e.clone());
                    return Err(e);
                }
                // Each on its own: where the copies went is remembered whatever becomes of the mark.
                match lj_duplicates::carry_smart_exclusions(&exclusions, merged) {
                    Ok(taken) => *excluded.borrow_mut() = taken,
                    Err(e) => {
                        eprintln!("[duplicates] SMART exclusions not carried: {e}");
                        *unrecorded.borrow_mut() = Some(e.to_string());
                    }
                }
                records::remember_merges(dir, merged).map_err(|e| {
                    let e = e.to_string();
                    unrecorded.borrow_mut().get_or_insert_with(|| e.clone());
                    e
                })
            }),
            ..MergeHooks::default()
        },
    );
    outcome.journal.excluded = excluded.into_inner();
    if let (None, Some(e)) = (&outcome.error, unrecorded.into_inner()) {
        outcome.error = Some(MergeError::Record(e));
    }
    match &outcome.error {
        Some(e) => eprintln!("[duplicates] merge stopped: {e}"),
        // Every store is done. A record that cannot be taken away only has the next start run
        // the merge once more, which changes nothing.
        None if log.step(Step::Settle) => {
            if let Err(e) = pending::remove(dir, record.token) {
                eprintln!("[duplicates] the record of a finished merge stays: {e}");
            }
        }
        None => {}
    }
    outcome
}

/// What became of a merge left from before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Leftover {
    /// None was there.
    None,
    /// It was finished: how many copies it merged.
    Finished(usize),
    /// It could not be finished; its record stays for the next try.
    Stopped,
    /// Its record could not be read; it is kept aside (`<name>.bad`, ...), never deleted.
    Damaged,
    /// It is not finished, and its record is kept aside as a damaged one is: the stores no longer
    /// look like that merge's (a kept track is gone or hidden, or the listener changed the copies
    /// since it stopped), or its finish failed [`FINISH_TRIES`] times. What it did not reach is
    /// unchanged; the copies can be merged again from the page.
    SetAside,
}

/// How many finishes of a merge left part-way may fail before it is set aside. Each is a start
/// of the program or a merge asked for while it is left, and the listener is told each time. A
/// cause that passes (another program holding a file, a drive slow to come up, a disk that was
/// full) has passed by the second or third; three in a row mean a store that stays unwritable,
/// and every merge and every start after them would only say "stopped" again. Setting it aside
/// loses nothing: every reference it moved points at the kept track, the same song, and the rest
/// is as it was.
const FINISH_TRIES: u32 = 3;

/// What the stores hold now of each copy of `record`, in its order; `None` when one of them
/// cannot be read.
fn copies_now(
    dir: &Path,
    history: &ListeningHistory<FileHistoryStore>,
    record: &PendingMerge,
) -> Option<Vec<CopyState>> {
    let hidden = HiddenTracks::in_dir(dir).load().ok()?;
    let hearts: HashSet<String> = favorites_in(dir)
        .all()
        .ok()?
        .iter()
        .map(|t| t.as_str().to_owned())
        .collect();
    let excluded = exclusions_in(dir).load().ok()?.track_ids;
    let merges = records::merges(dir);
    let recorded: HashSet<&str> = merges.copies().collect();
    let lists = playlists_in(dir).all().ok()?;
    let events = history.all_events().ok()?;
    let mut listens: HashMap<&str, usize> = HashMap::new();
    for event in &events {
        *listens.entry(event.track_id.as_str()).or_default() += 1;
    }
    Some(
        record
            .pairs()
            .iter()
            .map(|(copy, _)| CopyState {
                hidden: hidden.contains(copy),
                hearted: hearts.contains(copy),
                excluded: excluded.contains(&lj_history::TrackId::new(copy)),
                recorded: recorded.contains(copy.as_str()),
                rows: lists
                    .iter()
                    .map(|p| p.track_ids.iter().filter(|t| *t == copy).count())
                    .sum(),
                listens: listens.get(copy.as_str()).copied().unwrap_or(0),
            })
            .collect(),
    )
}

/// The record of a merge that stopped with the program running, written again with what the
/// stores hold of its copies now: a finish later goes on only over these. Stores that cannot be
/// read are written as none, which no state is taken for.
fn note_stopped(dir: &Path, history: &ListeningHistory<FileHistoryStore>, record: &PendingMerge) {
    let stopped = PendingMerge {
        left: Some(copies_now(dir, history, record).unwrap_or_default()),
        ..record.clone()
    };
    if let Err(e) = pending::write(dir, &stopped) {
        eprintln!("[duplicates] the record of a stopped merge not brought up to date: {e}");
    }
}

/// Whether the stores still look like the merge of `record` under way.
enum Fit {
    Its,
    /// They do not, and why.
    Not(&'static str),
    /// They cannot be read now.
    Unknown,
}

/// The kept tracks of the merge left in `dir`, if there is one, whose files cannot be read now:
/// it is not finished into them ([`its_stores`]). Asked before the data folder's lock is taken: a
/// slow drive holds up no listen and no list.
fn left_unread(dir: &Path) -> HashSet<String> {
    let Ok(Pending::Merge(record)) = pending::read(dir) else {
        return HashSet::new();
    };
    record
        .groups
        .into_iter()
        .map(|(kept, _)| kept)
        .filter(|kept| {
            !lj_core::pathcodec::decode(kept).is_some_and(|p| super::delete::can_be_read(&p))
        })
        .collect()
}

/// Whether the merge of `record` is still the listener's to finish over the stores as they are.
/// Every kept track must still be in the library (its file there and read, so not one of
/// `unread`, and not hidden): references are not moved onto a track the library no longer has.
/// A merge that stopped with the program running is finished only over the copies as it left them: one shown again, hearted, put in a
/// playlist, played or marked since, or brought back by a restore, is the listener's doing,
/// which a finish would undo. A record the program stopped in is the stores as the stop left
/// them: no one could change them since.
fn its_stores(
    dir: &Path,
    history: &ListeningHistory<FileHistoryStore>,
    record: &PendingMerge,
    unread: &HashSet<String>,
) -> Fit {
    let Ok(hidden) = HiddenTracks::in_dir(dir).load() else {
        return Fit::Unknown;
    };
    for (kept, _) in &record.groups {
        if unread.contains(kept) {
            return Fit::Not("a kept track's file is not there or cannot be read");
        }
        if hidden.contains(kept) {
            return Fit::Not("a kept track is hidden");
        }
    }
    let Some(then) = &record.left else {
        return Fit::Its;
    };
    if then.is_empty() {
        return Fit::Not("what it left could not be read when it stopped");
    }
    match copies_now(dir, history, record) {
        None => Fit::Unknown,
        Some(now) if now == *then => Fit::Its,
        Some(_) => Fit::Not("its copies changed since it stopped"),
    }
}

/// The record in `dir` kept aside (`<name>.bad`, ...), never deleted: [`Leftover::SetAside`], or
/// [`Leftover::Stopped`] when it cannot be moved (it stays, never written over).
fn set_aside(dir: &Path) -> Leftover {
    match lj_core::atomic_file::keep_aside(&dir.join(pending::PENDING_MERGE_FILE), "duplicates") {
        Ok(_) => Leftover::SetAside,
        Err(_) => Leftover::Stopped,
    }
}

/// A finish of `record` that failed: counted, and the record set aside at the last try.
fn finish_failed(dir: &Path, record: &PendingMerge) -> Leftover {
    if record.tries >= FINISH_TRIES {
        eprintln!(
            "[duplicates] a merge left part-way failed to finish {} times: set aside",
            record.tries
        );
        return set_aside(dir);
    }
    Leftover::Stopped
}

/// Under the data folder's lock: finishes the merge of `record`, left part-way, if the stores
/// are still its own ([`its_stores`]); otherwise it is set aside.
fn finish_record(
    dir: &Path,
    log: &Log<'_>,
    hearts: &super::hearts::HeartTimes,
    record: PendingMerge,
    unread: &HashSet<String>,
) -> Leftover {
    let copies = record.pairs().len();
    let history = log.history;
    match its_stores(dir, history, &record, unread) {
        Fit::Its => {}
        Fit::Not(why) => {
            eprintln!("[duplicates] a merge left part-way is not finished: {why}");
            return set_aside(dir);
        }
        Fit::Unknown => {
            eprintln!(
                "[duplicates] a merge left part-way is not finished: the stores cannot be read"
            );
            let counted = PendingMerge {
                tries: record.tries + 1,
                ..record
            };
            if let Err(e) = pending::write(dir, &counted) {
                eprintln!("[duplicates] the record of a merge left part-way not counted: {e}");
            }
            return finish_failed(dir, &counted);
        }
    }
    eprintln!("[duplicates] finishing a merge left part-way ({copies} copies)");
    // Counted, and under way again: should the program stop in it, the record is one the
    // program stopped in.
    let going = PendingMerge {
        tries: record.tries + 1,
        left: None,
        ..record
    };
    if let Err(e) = pending::write(dir, &going) {
        eprintln!("[duplicates] the record of a merge left part-way not counted: {e}");
    }
    let outcome = merge_stores(dir, log, &going, hearts);
    match outcome.error {
        None => Leftover::Finished(copies),
        Some(_) => {
            note_stopped(dir, history, &going);
            finish_failed(dir, &going)
        }
    }
}

/// Under the data folder's lock: finishes the merge whose record is in `dir`, if there is one.
/// `unread`: [`left_unread`], from before the lock.
fn finish_left(
    dir: &Path,
    log: &Log<'_>,
    hearts: &super::hearts::HeartTimes,
    unread: &HashSet<String>,
) -> Leftover {
    match pending::read(dir) {
        Ok(Pending::None) => Leftover::None,
        Ok(Pending::Merge(record)) => finish_record(dir, log, hearts, record, unread),
        Ok(Pending::Damaged) => {
            // Logged by `keep_aside`; one that cannot be moved stays where it is, never written over.
            let _ = lj_core::atomic_file::keep_aside(
                &dir.join(pending::PENDING_MERGE_FILE),
                "duplicates",
            );
            Leftover::Damaged
        }
        Err(e) => {
            eprintln!("[duplicates] the record of a merge left part-way cannot be read: {e}");
            Leftover::Stopped
        }
    }
}

/// [`finish_interrupted_merge`] with the log as a merge writes it.
fn finish_logged(dir: &Path, log: &Log<'_>, hearts: &super::hearts::HeartTimes) -> Leftover {
    // No record, nothing done: one look at the folder.
    if !pending::exists(dir) {
        return Leftover::None;
    }
    let unread = left_unread(dir);
    let _data = ListsLock::take(log.history);
    finish_left(dir, log, hearts, &unread)
}

/// For the start: a duplicate merge the program did not see to its end (stopped, or a store that
/// could not be written) is finished from its record, so that every store points at the kept
/// copies, as after a merge that went through; or its record, damaged or no longer the stores'
/// ([`finish_record`]), is kept aside. Nothing is done, and nothing read, when no record is there.
pub fn finish_interrupted_merge(
    dir: &Path,
    history: &ListeningHistory<FileHistoryStore>,
    hearts: &super::hearts::HeartTimes,
) -> Leftover {
    let log = Log {
        history,
        #[cfg(test)]
        before: None,
    };
    finish_logged(dir, &log, hearts)
}

/// A merge's number, for its record: its Undo takes away its own record and no other's.
fn merge_token() -> u64 {
    use std::sync::atomic::AtomicU64;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    now ^ NEXT.fetch_add(1, Ordering::Relaxed).rotate_right(1)
}

/// What [`merge_recorded`] did: the merge's outcome; when it stopped part-way, the number of
/// the record left for the next start; and whether a merge left from before was set aside.
struct Recorded {
    outcome: MergeOutcome,
    pending: Option<u64>,
    aside: bool,
}

/// Under the data folder's lock: the stores' part of a merge of `merges`, written down first. A
/// merge left from before is finished first (or set aside, [`Leftover::SetAside`]); while its
/// record stays because it could not be finished, this one changes nothing, as its record would
/// go over that one. A record whose merge is whole but that could not be taken away is gone over.
/// A merge that stopped before it changed anything takes its record away; one that stopped after
/// writes down what the stores hold of its copies ([`note_stopped`]). `unread`: [`left_unread`],
/// from before the lock.
fn merge_recorded(
    dir: &Path,
    log: &Log<'_>,
    merges: &[(DuplicateGroup, String)],
    hearts: &super::hearts::HeartTimes,
    unread: &HashSet<String>,
) -> Recorded {
    let refused = |e: String, aside: bool| Recorded {
        outcome: MergeOutcome {
            error: Some(MergeError::Record(e)),
            ..MergeOutcome::default()
        },
        pending: None,
        aside,
    };
    let before = finish_left(dir, log, hearts, unread);
    let aside = before == Leftover::SetAside;
    let blocked = match before {
        Leftover::None | Leftover::Finished(_) => false,
        Leftover::Stopped => true,
        Leftover::Damaged | Leftover::SetAside => pending::exists(dir),
    };
    if blocked {
        return refused(
            "a merge left from before could not be finished".to_owned(),
            aside,
        );
    }
    let record = PendingMerge::of(merges, merge_token());
    if let Err(e) = pending::write(dir, &record) {
        return refused(e.to_string(), aside);
    }
    let outcome = merge_stores(dir, log, &record, hearts);
    let left = match &outcome.error {
        None => None,
        // Nothing changed: nothing to finish.
        Some(_) if outcome.journal.is_empty() => match pending::remove(dir, record.token) {
            Ok(_) => None,
            Err(e) => {
                eprintln!("[duplicates] the record of a merge that changed nothing stays: {e}");
                Some(record.token)
            }
        },
        Some(_) => Some(record.token),
    };
    if left.is_some() {
        note_stopped(dir, log.history, &record);
    }
    Recorded {
        outcome,
        pending: left,
        aside,
    }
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
/// No copy goes, hidden or to the Trash, unless the file of the track that stands for it can be
/// read, asked of the file itself and not of the library's list. It is asked first, before a store
/// changes: a group whose kept file cannot be read is left out, its files, rows and hearts as they
/// were, and the other groups go on. It is asked again right before each copy's file goes, as a
/// drive can go away meanwhile: a copy left by that is merged and hidden with an Undo, as one the
/// Trash refused.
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
        keep: kept_files,
        delete,
        #[cfg(test)]
        before,
    } = job;
    let log = Log {
        history: &history,
        #[cfg(test)]
        before: before.as_deref(),
    };
    let keys_of = |merges: &[(DuplicateGroup, String)]| -> Vec<String> {
        merges.iter().map(|(g, _)| g.key()).collect()
    };
    let unread = left_unread(&dir);
    // Every copy that goes must have a file inside the library's folders (`canDeleteDuplicateFiles`).
    let elsewhere = delete.as_ref().is_some_and(|d| {
        !lj_duplicates::can_delete_duplicate_files(&merges, &|t| d.paths.contains_key(&t.id.0))
    });
    if elsewhere {
        eprintln!("[duplicates] a copy that goes has no file of the library's: nothing done");
        return Merged {
            ok: false,
            merged: 0,
            journal: MergeJournal::default(),
            keys: keys_of(&merges),
            deleted: Some(super::delete::Report::default()),
            unread: 0,
            pending: None,
            aside: false,
        };
    }
    let stands: fn(&Path) -> bool = if delete.is_some() {
        super::delete::can_stand_for_copies
    } else {
        super::delete::can_be_read
    };
    let (merges, left_out): (Vec<_>, Vec<_>) =
        (merges.into_iter()).partition(|(_, kept)| kept_files.get(kept).is_some_and(|p| stands(p)));
    let keys = keys_of(&merges);
    let copies_left_out = lj_duplicates::duplicate_copies_to_remove(&left_out);
    if !left_out.is_empty() {
        eprintln!(
            "[duplicates] {} groups left as they are: the copy to keep cannot be read",
            left_out.len()
        );
    }
    let mut report = super::delete::Report {
        unread: copies_left_out.len(),
        ..Default::default()
    };
    if merges.is_empty() {
        return Merged {
            ok: true,
            merged: 0,
            journal: MergeJournal::default(),
            keys,
            unread: copies_left_out.len(),
            deleted: delete.is_some().then_some(report),
            pending: None,
            aside: false,
        };
    }
    let Some(d) = delete else {
        let _data = ListsLock::take(&history);
        let Recorded {
            outcome,
            pending,
            aside,
        } = merge_recorded(&dir, &log, &merges, &hearts, &unread);
        return Merged {
            ok: outcome.error.is_none(),
            merged: outcome.journal.merged.len(),
            journal: outcome.journal,
            keys,
            deleted: None,
            unread: copies_left_out.len(),
            pending,
            aside,
        };
    };
    let Recorded {
        outcome: all,
        pending,
        aside,
    } = {
        let _data = ListsLock::take(&history);
        merge_recorded(&dir, &log, &merges, &hearts, &unread)
    };
    if all.error.is_some() {
        return Merged {
            ok: false,
            merged: all.journal.merged.len(),
            journal: all.journal,
            keys,
            deleted: Some(report),
            unread: 0,
            pending,
            aside,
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
    // The copies of the groups left out are tracks that stay, too.
    for path in copies_left_out.iter().filter_map(|t| d.paths.get(&t.id.0)) {
        kept.add(path);
    }
    let keep: HashMap<String, PathBuf> = (all.journal.merged.iter())
        .filter_map(|(copy, to)| kept_files.get(to).map(|p| (copy.clone(), p.clone())))
        .collect();
    let left_out = report.unread;
    report = super::delete::delete_copies(&targets, &d.folders, &mut kept, &keep, &d.trash);
    report.unread += left_out;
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
        unread: 0,
        pending: None,
        aside,
    }
}

/// A merge's undo: its rows, hearts, heart times and listens back, the copies shown again, the
/// record of where they went forgotten. The record of a merge that stopped part-way (`pending`)
/// goes once all of it is back; an undo that could not put everything back keeps it, so that the
/// next start finishes the merge rather than leave it half undone. False when something is not
/// as it was: that, or a list the listener has changed since, which keeps the change.
fn undo_job(
    dir: &Path,
    history: &ListeningHistory<FileHistoryStore>,
    hearts: &super::hearts::HeartTimes,
    journal: &MergeJournal,
    pending: Option<u64>,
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
    if let (true, Some(token)) = (ok, pending) {
        if let Err(e) = pending::remove(dir, token) {
            // The next start finishes the merge again.
            eprintln!("[duplicates] the record of the merge undone stays: {e}");
        }
    }
    ok && report.kept_lists == 0
}

/// The merged copies whose files a check of the record is looking at now, by id; every clone is the
/// same. A look on a drive that does not answer never ends, and each library read makes a check:
/// one leaves out what another is looking at, so no more threads wait than there are such copies.
#[derive(Clone, Default)]
struct Looking(Arc<Mutex<HashSet<String>>>);

impl Looking {
    fn ids(&self) -> MutexGuard<'_, HashSet<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Those of `ids` no one else is looking at, taken until the answer is dropped.
    fn take(&self, ids: HashSet<String>) -> Taken<'_> {
        let mut looking = self.ids();
        let ids = (ids.into_iter())
            .filter(|id| looking.insert(id.clone()))
            .collect();
        Taken { looking: self, ids }
    }
}

struct Taken<'a> {
    looking: &'a Looking,
    ids: HashSet<String>,
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        let mut looking = self.looking.ids();
        for id in &self.ids {
            looking.remove(id);
        }
    }
}

/// After a library read: a merged copy the library (`shown`) shows again, with its file there, is
/// a track of its own again, and its merge is forgotten. Its file must be there: the library read
/// again right after a merge moved the copy's file to the Trash is built from the scan from before
/// it, which still lists the file; so is one whose drive is away. `tell` is given the record as it
/// is, before any file is looked at, and once more when that may have changed it.
///
/// Which copies are hidden is read here, under the data folder's lock, not taken from the window:
/// a merge (or the start's finish of one) may hide a copy and remember where it went between now
/// and then, and the window's list from before would show that copy as brought back and forget it.
/// Under the lock the file is as the last merge left it, and none hides a copy until the check is
/// done; a copy the library listed before the merge hid it is hidden on disk, so it stays merged.
///
/// The files are looked at (`is_there`) without the lock, which the player's next listen and the
/// window's next heart wait for: a drive may never answer. When a merge, an undo or a restore
/// changed the files meanwhile, what the looks saw no longer counts and it is all asked again.
fn check_record(
    dir: &Path,
    shown: &[lj_core::Track],
    looking: &Looking,
    is_there: &dyn Fn(&Path) -> bool,
    tell: &mut dyn FnMut(MergeMap),
) {
    let paths: HashMap<&str, &Path> = shown
        .iter()
        .map(|t| (t.id.0.as_str(), t.path.as_path()))
        .collect();
    // The copies whose files were seen there, and the generation of the files before the looks.
    let mut seen: Option<(u64, Vec<String>)> = None;
    loop {
        let (generation, copies) = {
            let _data = lock_for_merge(None);
            let generation = lj_backup::device::restore_generation();
            let hidden = match HiddenTracks::in_dir(dir).load() {
                Ok(hidden) => hidden,
                Err(e) => {
                    eprintln!("[duplicates] hidden tracks not read, no merge forgotten: {e}");
                    return tell(records::merges(dir));
                }
            };
            if let Some((_, there)) = seen.take().filter(|(then, _)| *then == generation) {
                let there = &mut there.iter().map(String::as_str);
                if let Err(e) = records::forget_shown_in(dir, there, &hidden) {
                    eprintln!("[duplicates] merge record not updated: {e}");
                }
                return tell(records::merges(dir));
            }
            tell(records::merges(dir));
            match records::shown_again(dir, &mut paths.keys().copied(), &hidden) {
                Ok(copies) => (generation, copies),
                Err(e) => {
                    eprintln!("[duplicates] merge record not updated: {e}");
                    return;
                }
            }
        };
        let taken = looking.take(copies);
        let there: Vec<String> = (taken.ids.iter())
            .filter(|id| paths.get(id.as_str()).is_some_and(|p| is_there(p)))
            .cloned()
            .collect();
        if there.is_empty() {
            return;
        }
        seen = Some((generation, there));
    }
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
            plays: self.x.plays.clone(),
            favorites: self.x.stores.favorite_set.clone(),
            playlists,
            playing: self.ps.playing,
        }
    }

    fn merge_job_now(&self, merges: Vec<(DuplicateGroup, String)>, delete: bool) -> MergeJob {
        let kept: HashSet<&str> = merges.iter().map(|(_, kept)| kept.as_str()).collect();
        let keep = (self.lib.core.iter())
            .filter(|t| kept.contains(t.id.0.as_str()))
            .map(|t| (t.id.0.clone(), t.path.clone()))
            .collect();
        let delete = delete.then(|| {
            let going: Vec<String> = lj_duplicates::duplicate_copies_to_remove(&merges)
                .into_iter()
                .map(|t| t.id.0)
                .collect();
            DeleteJob {
                paths: self.copy_paths(&merges),
                folders: self.library.folders().to_vec(),
                staying: self.paths_staying(&going.iter().map(String::as_str).collect()),
                trash: super::delete::until_the_end(&self.x.delete.trash, &self.deps.writing),
            }
        });
        MergeJob {
            dir: self.deps.dirs.data.clone(),
            history: self.history_for_duplicates(),
            merges,
            hearts: Arc::clone(&self.hearts.times),
            keep,
            delete,
            #[cfg(test)]
            before: None,
        }
    }

    /// Where the file of each copy a merge takes away is, for those named inside the library's
    /// folders. The disk is not asked here: a drive that is gone would hold up the window.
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
            .filter(|t| super::delete::named_inside(&t.id.0, folders))
            .map(|t| (t.id.0.clone(), t.path.clone()))
            .collect()
    }

    /// At the start: a duplicate merge left part-way by the last run is finished on a thread of
    /// its own ([`finish_interrupted_merge`]), the lists held meanwhile and read again after, and
    /// the listener told; nothing at all when no record is there.
    // Called from the start (`App::boot`), beside the read of interrupted tag saves.
    pub(super) fn finish_interrupted_merges(&mut self) -> Task<Message> {
        let dir = self.deps.dirs.data.clone();
        if self.dups.busy || !pending::exists(&dir) {
            return Task::none();
        }
        self.dups.busy = true;
        self.x.stores.held = true;
        let history = self.history_for_duplicates();
        let hearts = Arc::clone(&self.hearts.times);
        self.run_writing(
            move |_| finish_interrupted_merge(&dir, &history, &hearts),
            |left| match left {
                Leftover::None => None,
                left => Some(leftover_words(left).to_string()),
            },
            |left| dp(Dp::Leftover(left)),
        )
    }

    /// Whether the stored analysis may change under the finder although as many songs are analysed
    /// at the end as before: after a tag save a song is known again only once the analysis has
    /// looked, which it does later when it is held. Asked of the service too, whose word may still be on its way to the window.
    fn analysis_at_work(&self) -> bool {
        use lj_app_analysis::State;
        let at_work = |state: &State| {
            matches!(
                state,
                State::Syncing
                    | State::Loading
                    | State::Running
                    | State::Finishing
                    | State::Paused
                    | State::WaitingBattery
            )
        };
        at_work(&self.x.analysis.state) || at_work(&self.deps.analysis.status().state)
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
        self.dups.analysed_seen = if self.analysis_at_work() {
            0
        } else {
            self.x.analysis.done
        };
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
            let shown = Arc::clone(&self.lib.core);
            let looking = self.dups.looking.clone();
            let (tx, rx) = iced::futures::channel::mpsc::unbounded();
            std::thread::spawn(move || {
                check_record(&dir, &shown, &looking, &|p| p.is_file(), &mut |merges| {
                    let _ = tx.unbounded_send(dp(Dp::RecordChecked(Arc::new(merges))));
                });
            });
            tasks.push(Task::run(rx, |m| m));
        }
        if self.dups.asked && !self.dups.busy && self.settings.smart_enabled {
            tasks.push(self.start_duplicate_scan());
        }
        Task::batch(tasks)
    }

    /// The analysis came to its end with songs the finder had not compared: it looks once more,
    /// never at each analysed song, and not under its open question or a merge.
    pub(super) fn duplicates_after_analysis(&mut self) -> Task<Message> {
        let d = &self.dups;
        let again = d.asked
            && !d.busy
            && !d.failed
            && d.scanning.is_none()
            && d.coverage.partial()
            && self.x.analysis.state == lj_app_analysis::State::Done
            && self.x.analysis.done > d.analysed_seen
            && self.settings.smart_enabled
            && !matches!(self.x.dialog, Some(Dialog::Duplicates(_)));
        if again {
            self.start_duplicate_scan()
        } else {
            Task::none()
        }
    }

    fn ask_merge(
        &mut self,
        merges: Vec<(DuplicateGroup, String)>,
        recommended: bool,
    ) -> Task<Message> {
        if merges.is_empty() || self.x.dialog.as_ref().is_some_and(|d| d.holds_work()) {
            return Task::none();
        }
        self.menu = None;
        if self.transfer_busy() {
            return self.tell(self.busy_words().to_string());
        }
        let paths = self.copy_paths(&merges);
        let can_delete =
            lj_duplicates::can_delete_duplicate_files(&merges, &|t| paths.contains_key(&t.id.0));
        self.x.dialog = Some(Dialog::Duplicates(Box::new(Ask {
            merges,
            recommended,
            delete_files: false,
            can_delete,
            error: None,
        })));
        Task::none()
    }

    /// The lists, hearts and listens read anew after a merge or its undo wrote them.
    fn reload_after_duplicates(&mut self) -> Task<Message> {
        let mut stores = super::data::Stores::reopened(&self.deps.dirs.data, &self.x.stores);
        stores.lists_revision += self.x.stores.lists_revision + 1;
        stores.exclusions_revision += self.x.stores.exclusions_revision + 1;
        self.x.stores = stores;
        // One more small file beside those: a heart pressed next is the kept song's.
        self.dups.merges = Arc::new(records::merges(&self.deps.dirs.data));
        self.rebuild();
        Task::batch([self.rebuild_library(), self.reread_history()])
    }

    /// The Undo of the snackbar that said `said`. While something else writes the lists that
    /// snackbar comes back, its Undo with it, and says so.
    pub(super) fn undo_duplicates(&mut self, undone: Undone, said: String) -> Task<Message> {
        if self.transfer_busy() {
            let text = self.said_busy(&said);
            return self.snack(text, Some(Undo::Duplicates(undone)));
        }
        self.dups.busy = true;
        let dir = self.deps.dirs.data.clone();
        match undone {
            Undone::Merge(journal, pending) => {
                self.x.stores.held = true;
                let history = self.history_for_duplicates();
                let hearts = Arc::clone(&self.hearts.times);
                self.run_writing(
                    move |_| undo_job(&dir, &history, &hearts, &journal, pending),
                    |ok| (!ok).then(|| s::manage_failed().to_string()),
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
                    Ok(found) => {
                        self.dups.groups = found.groups.clone();
                        self.dups.coverage = found.coverage;
                        self.dups.picks = picks_after_scan(&self.dups.picks, &self.dups.groups);
                        // The analysis may have ended while this ran.
                        self.duplicates_after_analysis()
                    }
                    Err(()) => {
                        self.dups.failed = true;
                        self.tell_result(s::manage_failed().to_string())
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
                self.ask_merge(merges, false)
            }
            Dp::AskKeepAll => {
                let merges = self.dups.recommended_merges();
                self.ask_merge(merges, true)
            }
            Dp::DeleteFiles(on) => {
                if let Some(Dialog::Duplicates(ask)) = self.x.dialog.as_mut() {
                    ask.delete_files = on && ask.can_delete;
                }
                Task::none()
            }
            Dp::Merge => {
                if self.transfer_busy() {
                    // The question stays, to be answered again.
                    let words = self.busy_words();
                    if let Some(Dialog::Duplicates(ask)) = self.x.dialog.as_mut() {
                        ask.error = Some(words.to_string());
                    }
                    return Task::none();
                }
                let ask = match self.x.dialog.take() {
                    Some(Dialog::Duplicates(ask)) => ask,
                    other => {
                        self.x.dialog = other;
                        return Task::none();
                    }
                };
                self.dups.busy = true;
                // The window's changes of the lists wait (are refused) until the merge is done.
                self.x.stores.held = true;
                let delete = ask.delete_files && ask.can_delete;
                let job = self.merge_job_now(ask.merges, delete);
                self.run_writing(
                    move |_| Arc::new(merge_job(job)),
                    |m| {
                        let whole = m.ok
                            && !m.aside
                            && m.unread == 0
                            && (m.deleted.as_ref()).is_none_or(|r| r.failed == 0 && r.unread == 0);
                        (!whole).then(|| merged_words(m))
                    },
                    |m| dp(Dp::Merged(m)),
                )
            }
            Dp::Merged(m) if m.deleted.is_some() => {
                // The files that went leave the queue and the library is read again (as after
                // Delete from device); the copies whose files stayed were hidden, with an Undo.
                self.dups.busy = false;
                if m.ok {
                    self.dups.groups.retain(|g| !m.keys.contains(&g.key()));
                }
                let report = m.deleted.clone().unwrap_or_default();
                let text = merged_words(&m);
                let undo = (!m.journal.is_empty()).then(|| {
                    Undo::Duplicates(Undone::Merge(Box::new(m.journal.clone()), m.pending))
                });
                let reload = self.reload_after_duplicates();
                let gone = self.let_files_go(&report);
                Task::batch([reload, gone, self.snack(text, undo)])
            }
            Dp::Merged(m) => {
                self.dups.busy = false;
                if m.ok {
                    self.dups.groups.retain(|g| !m.keys.contains(&g.key()));
                }
                let text = merged_words(&m);
                let undo = (!m.journal.is_empty()).then(|| {
                    Undo::Duplicates(Undone::Merge(Box::new(m.journal.clone()), m.pending))
                });
                let reload = self.reload_after_duplicates();
                Task::batch([reload, self.snack(text, undo)])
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
            Dp::RecordChecked(merges) => {
                self.dups.merges = merges;
                Task::none()
            }
            Dp::Leftover(left) => {
                self.dups.busy = false;
                if left == Leftover::None {
                    self.x.stores.held = false;
                    return Task::none();
                }
                let text = leftover_words(&left);
                let reload = self.reload_after_duplicates();
                // Beside what the start said of a cut-off restore, if that still shows.
                Task::batch([reload, self.tell(text.to_string())])
            }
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

#[cfg(test)]
#[path = "duplicates_tests.rs"]
mod tests;
