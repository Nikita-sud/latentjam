// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The listening history, fed from the player's states as the phone feeds it
//! (`launchPlaybackHistoryRecorder`, PlaybackHistoryRecorder.kt): every state goes to the
//! [`HistorySessionTracker`] with the time read when the state was made; a finished listen is
//! written to the log. A temporary track (a file opened from outside the library) is followed
//! like any other but its listen is not written: the log names library tracks only. When a scan
//! finds that file in the library, the track is renamed ([`HistoryRecorder::rename`]) and the
//! listen in progress is written under the library's id, from its real start (the tracker keeps
//! one listen; nothing is split or restarted). A pause that holds for a second ends the sitting (`PAUSE_SETTLE_MS`), as on the
//! phone when the app is not on screen, and so do Stop and quitting. A listen of a copy a
//! duplicate merge put into another track is written under that track (`writtenAs`,
//! PlaybackHistoryRecorder.kt:76); SMART's log still hears of the row that played.
//!
//! While a local backup restore rewrites the log ([`HistoryRecorder::hold`]) a finished listen is
//! not written into it: it goes to a file of its own beside the log ([`HELD_LISTENS_FILE`]), one
//! log line per listen, appended and synced as the log is. Once the restore is over
//! ([`HistoryRecorder::release`]), and at the next start when the program was stopped before
//! that, the listens there are added to the log and the file goes. The file is in no backup and
//! no restore touches it; it exists only while it holds listens not yet in the log. A quit
//! during the restore that finds that file refusing a listen puts it in a second one beside it
//! ([`HELD_LISTENS_SPARE_FILE`]), added at the next start the same way.
//!
//! The listen in progress is noted every [`CHECKPOINT_INTERVAL_MS`] while it plays (the phone's
//! ListenCheckpoint.kt) in [`CHECKPOINT_FILE`], which goes once the listen is written, dropped or
//! over: one still there at a start is a listen a killed program never wrote, and it is written
//! then. At rest nothing is noted: a settled pause has ended the listen.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lj_backup::clearing;
use lj_history::files::{names, FileHistoryStore, LinesFile, LinesStore};
use lj_history::smart_recorder::{SmartLogRecorder, StartSeen};
use lj_history::types::{ListenEvent, ListenStart, PickSurface};
use lj_history::HistoryStore;
use lj_history::{HistorySessionTracker, ListenStartSignal, ListeningHistory, Snapshot};
use lj_playback::model::{PlaybackStart, StartCause, TrackId};
use lj_playback::temporary::is_temporary_track_id;

use crate::state::ClearOutcome;

/// A pause taken back within this is not the end of a sitting (PlaybackHistoryRecorder.kt:334).
pub const PAUSE_SETTLE_MS: i64 = 1_000;

/// A listen cut off by the program's end loses at most this much of its end
/// (`ListenCheckpoint.INTERVAL_MS`).
pub const CHECKPOINT_INTERVAL_MS: i64 = 30_000;

/// How far before the end of a listen written at the start the player may take its track up again
/// for the part between not to be heard twice (`RETURN_WINDOW_MS`).
const RETURN_WINDOW_MS: i64 = 30_000;

pub use lj_backup::clearing::{
    CHECKPOINT_FILE, CLEARED_FILES, HELD_LISTENS_FILE, HELD_LISTENS_SPARE_FILE,
};

/// What the history needs of one player state.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryView {
    pub track_id: Option<TrackId>,
    pub position_ms: i64,
    pub duration_ms: i64,
    pub playing: bool,
    pub start: Option<PlaybackStart>,
    /// "OFF", "ON" or "SMART" (the phone writes its shuffle mode's name).
    pub shuffle_mode: &'static str,
    /// The playing track's position in the SMART plan that chose it, when SMART recommended it
    /// (`smartPlanPositions[trackId]`, PlaybackHistoryRecorder.kt:230).
    pub smart_plan_position: Option<i32>,
    /// Whether the listener's habits changed that pick (`personalChanged`), when SMART said.
    pub personal_changed: Option<bool>,
    /// Where the listener made the latest start of theirs, for a listen they picked.
    pub pick_surface: Option<PickSurface>,
    /// The collection the queue was started from (`parentCollectionId`), or none.
    pub parent_id: Option<Arc<str>>,
}

/// The player's queue (shared: a new one only when it changed).
pub type Queue = Arc<[lj_playback::model::TrackDescriptor]>;

/// Turns player states into listens and writes them.
pub struct HistoryRecorder {
    tracker: HistorySessionTracker,
    history: Arc<ListeningHistory<FileHistoryStore>>,
    paused_since: Option<i64>,
    settled: bool,
    last: Option<HistoryView>,
    /// The privacy switch ("Listening history" in Settings): off, nothing is written.
    enabled: bool,
    /// After the switch is turned on (or the log is cleared) the play under way is kept out of
    /// the log: (track, its start's sequence). Another track, or this one started anew, is
    /// recorded (PlaybackHistoryGate in PlaybackHistoryRecorder.kt).
    ignored: Option<(String, Option<i64>)>,
    /// While a backup restore rewrites the log ([`HistoryRecorder::hold`]): `Some`, with the
    /// listens that finished meanwhile and could not be put in [`HELD_LISTENS_FILE`] (a full
    /// disk), written from memory once it is done.
    held: Option<Vec<ListenEvent>>,
    /// [`HELD_LISTENS_FILE`], appended to while the log is held.
    held_file: FileHistoryStore,
    /// [`HELD_LISTENS_SPARE_FILE`], appended to by a quit only.
    spare_file: FileHistoryStore,
    /// The held listens' files may hold listens not yet in the log: written to in this run, or
    /// found at the start, and not yet emptied into the log.
    held_on_disk: bool,
    /// [`lj_backup::device::restore_generation`] when the log in memory was read: a restore
    /// committed since makes it read again before the next listen is written.
    generation: u64,
    /// SMART's impression log: told of each state and finished listen while the history
    /// records (`onSnapshot` / `onListen` of PlaybackHistoryRecorder.kt).
    smart_log: Arc<SmartLogRecorder>,
    /// The queue the log last asked about, and its ids (made again only when it changes).
    smart_queue: Option<Queue>,
    smart_queue_ids: HashSet<lj_history::types::TrackId>,
    /// The listen in progress is noted in [`CHECKPOINT_FILE`]: not in a shared folder, nor over
    /// a listen found there that could not be written yet.
    notes_progress: bool,
    /// The file may be there: written in this run, or found at the start.
    noted_on_disk: bool,
    /// The listen the note is of (its track and start), and when it was last written, or first
    /// seen for one not noted yet.
    noted: Option<(lj_history::types::TrackId, i64)>,
    noted_at_ms: i64,
    /// The listen written from the note at the start: its track, and how far it was heard
    /// (`countedAtLaunch`).
    counted: Option<(TrackId, i64)>,
    /// The data folder, where the duplicate finder keeps its merges (`duplicate_merges.txt`).
    data_dir: PathBuf,
    /// Tests: the held listens' files cannot be removed (a busy file on Windows).
    #[cfg(test)]
    held_delete_fails: bool,
    /// Tests: a listen appended to the held file is written, and then not synced.
    #[cfg(test)]
    held_sync_fails: bool,
    /// Tests: [`HistoryRecorder::forget`] ends after this many of its steps, as a power cut would.
    #[cfg(test)]
    stops_after: Option<usize>,
}

/// Whether `event` is one of `counts` not yet matched: if so, it is matched now (one for one).
fn one_of(counts: &mut HashMap<ListenEvent, usize>, event: &ListenEvent) -> bool {
    match counts.get_mut(event).filter(|n| **n > 0) {
        Some(count) => {
            *count -= 1;
            true
        }
        None => false,
    }
}

/// `event` without the place it was left at. A backup does not carry the place, so a log restored
/// from one holds the listen without it.
fn without_place(event: &ListenEvent) -> ListenEvent {
    ListenEvent {
        left_at_ms: None,
        ..event.clone()
    }
}

fn listen_start(cause: Option<StartCause>) -> Option<ListenStart> {
    Some(match cause? {
        StartCause::UserPick => ListenStart::UserPick,
        StartCause::AutoAdvance => ListenStart::AutoAdvance,
        StartCause::SkipNext => ListenStart::SkipNext,
        StartCause::SkipPrevious => ListenStart::SkipPrevious,
        StartCause::Repeat => ListenStart::Repeat,
        StartCause::Queued => ListenStart::Queued,
    })
}

impl HistoryRecorder {
    /// Writes to the history file in `data_dir` (the phone's own format and name).
    ///
    /// Listens a restore held when the program was stopped (they are in [`HELD_LISTENS_FILE`])
    /// are added to the log first. The program's start finishes a restore a stop cut off before
    /// the player is made (`lj_backup::device::recover`), and the data folder's lock, taken for
    /// the adding, finishes one this run left; a restore that finished later still never
    /// replaces the log those listens went into (it holds neither the restore's bytes nor the
    /// ones before it), so they land in the log that stays.
    ///
    /// Before all that, a "Clear history" a stop cut off is finished
    /// (`lj_backup::clearing::finish_at_start`): nothing of the history is read before it.
    ///
    /// Last, the listen a killed program left in [`CHECKPOINT_FILE`] is written.
    pub fn in_directory(data_dir: &Path) -> HistoryRecorder {
        Self::open(data_dir, true)
    }

    /// As [`in_directory`](Self::in_directory), for a folder another copy of the program may be
    /// using (it could not be locked): the listen in progress is not noted, and a note there is
    /// left alone, for it may be of a listen going on in the other copy.
    pub fn in_shared_directory(data_dir: &Path) -> HistoryRecorder {
        Self::open(data_dir, false)
    }

    fn open(data_dir: &Path, notes_progress: bool) -> HistoryRecorder {
        clearing::finish_at_start(data_dir);
        let held_file = FileHistoryStore::new(data_dir.join(HELD_LISTENS_FILE));
        // One look at the folder; nothing more unless a stop left held listens.
        let spare_file = FileHistoryStore::new(data_dir.join(HELD_LISTENS_SPARE_FILE));
        let held_on_disk = std::fs::symlink_metadata(held_file.path()).is_ok()
            || std::fs::symlink_metadata(spare_file.path()).is_ok();
        let mut recorder = HistoryRecorder {
            tracker: HistorySessionTracker::default(),
            history: Arc::new(ListeningHistory::new(FileHistoryStore::in_directory(
                data_dir,
            ))),
            paused_since: None,
            settled: false,
            last: None,
            enabled: true,
            ignored: None,
            held: None,
            held_file,
            spare_file,
            held_on_disk,
            generation: lj_backup::device::restore_generation(),
            smart_log: Arc::new(SmartLogRecorder::in_directory(data_dir)),
            smart_queue: None,
            smart_queue_ids: HashSet::new(),
            notes_progress,
            noted_on_disk: std::fs::symlink_metadata(data_dir.join(CHECKPOINT_FILE)).is_ok(),
            noted: None,
            noted_at_ms: 0,
            counted: None,
            data_dir: data_dir.to_path_buf(),
            #[cfg(test)]
            held_delete_fails: false,
            #[cfg(test)]
            held_sync_fails: false,
            #[cfg(test)]
            stops_after: None,
        };
        if recorder.held_on_disk {
            let _data = lj_backup::device::lock_data();
            recorder.read_again_after_a_restore();
            recorder.add_held_listens();
        }
        if notes_progress && recorder.noted_on_disk {
            let _data = lj_backup::device::lock_data();
            recorder.read_again_after_a_restore();
            recorder.write_noted_listen();
        }
        recorder
    }

    /// Writes the listen a killed program left noted, unless it is in the log: the program can
    /// also end between writing a listen and removing its note. Called holding the data folder's
    /// lock. When the log cannot take it now, it waits with the held listens.
    fn write_noted_listen(&mut self) {
        let path = self.data_dir.join(CHECKPOINT_FILE);
        if clearing::is_to_be_cleared(&self.data_dir, CHECKPOINT_FILE) {
            return;
        }
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) => {
                eprintln!("[history] the listen in progress noted last cannot be read: {e}");
                self.notes_progress = false;
                return;
            }
        };
        // Text that is damaged is no listen of a track the library knows.
        let text = std::str::from_utf8(&bytes).ok();
        let event = text.and_then(|t| ListenEvent::parse(t.trim_end_matches(['\r', '\n'])));
        let Some(event) = event else {
            if text.is_some_and(|t| t.trim().is_empty()) {
                return self.clear_note();
            }
            match lj_core::atomic_file::keep_aside(&path, "history") {
                Ok(_) => self.noted_on_disk = false,
                Err(e) => {
                    eprintln!("[history] the damaged note stays: {e}");
                    self.notes_progress = false;
                }
            }
            return;
        };
        self.counted = Some((TrackId(event.track_id.as_str().to_owned()), event.played_ms));
        let written = self.as_written(event);
        let same = |e: &ListenEvent| {
            e.started_at_ms == written.started_at_ms && e.track_id == written.track_id
        };
        let done = if clearing::is_unfinished(&self.data_dir) {
            Err("a clearing comes first".to_string())
        } else {
            match self.history.all_events() {
                Ok(all) if all.iter().any(|e| same(e)) => Ok(()),
                Ok(_) => (self.history.record(written.clone())).map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            }
        };
        if let Err(why) = done {
            eprintln!("[history] the listen noted last waits to be written: {why}");
            if let Err(e) = self.held_file.append(&written.serialize()) {
                eprintln!("[history] nor can it be held: {e}");
                self.notes_progress = false;
                return;
            }
            self.held_on_disk = true;
        }
        self.clear_note();
    }

    /// The note goes: its listen is in the log, or is not to be.
    fn clear_note(&mut self) {
        self.noted = None;
        if !self.noted_on_disk {
            return;
        }
        match self.clear_held(&self.data_dir.join(CHECKPOINT_FILE)) {
            Ok(removed) => self.noted_on_disk = !removed,
            Err(e) => eprintln!("[history] the note of the listen in progress stays: {e}"),
        }
    }

    /// Notes the listen in progress, once it has gone on for [`CHECKPOINT_INTERVAL_MS`] and then
    /// as often; with none in progress, the note goes. Called after the log has taken a listen
    /// that ended. The phone notes a listen when its app leaves the screen as well; here that
    /// ends nothing.
    fn note_progress(&mut self, now_ms: i64) {
        if !self.notes_progress {
            return;
        }
        let standing = self
            .tracker
            .current()
            .filter(|(id, _)| self.enabled && !is_temporary_track_id(id.as_str()));
        let Some((track, started_at_ms)) = standing else {
            return self.clear_note();
        };
        let same = (self.noted.as_ref()).is_some_and(|(t, at)| t == track && *at == started_at_ms);
        if !same {
            let listen = (track.clone(), started_at_ms);
            self.clear_note();
            self.noted = Some(listen);
            self.noted_at_ms = now_ms;
            return;
        }
        // A clock set back does not hold the note up for the length of the jump.
        if (0..CHECKPOINT_INTERVAL_MS).contains(&now_ms.saturating_sub(self.noted_at_ms)) {
            return;
        }
        self.noted_at_ms = now_ms;
        let Some(event) = self.tracker.in_progress(Some(now_ms)) else {
            return;
        };
        let path = self.data_dir.join(CHECKPOINT_FILE);
        match lj_core::atomic_file::write(&path, (event.serialize() + "\n").as_bytes()) {
            Ok(()) => self.noted_on_disk = true,
            // Without it the listen is written when its track ends, as ever.
            Err(e) => eprintln!("[history] the listen in progress is not noted: {e}"),
        }
    }

    /// Whether `view` plays what the listen written at the start already holds
    /// (`replaysCounted`): its track, going on and not chosen anew, from the saved place a few
    /// seconds before that listen's end. The new listen opens where the written one stopped, so
    /// no second counts twice. Anything else that plays ends the matter; at rest nothing is
    /// decided.
    fn replays_counted(&mut self, view: &HistoryView) -> bool {
        let Some((track, until)) = &self.counted else {
            return false;
        };
        if !view.playing {
            return false;
        }
        let chosen_anew = (view.start.as_ref())
            .is_some_and(|s| Some(&s.track_id) == view.track_id.as_ref() && s.cause.is_some());
        let before = until - view.position_ms;
        if view.track_id.as_ref() == Some(track)
            && !chosen_anew
            && (1..=RETURN_WINDOW_MS).contains(&before)
        {
            return true;
        }
        self.counted = None;
        false
    }

    /// The track a listen of `id` is written under: itself, or the track a duplicate merge put it
    /// into (`DuplicateMerges.read(settings).survivorOf(id)`, AppGraph.kt:356). A merged copy that
    /// was playing, or still stands in the queue, plays on under its own id; the merges are read
    /// as the listen is written, so one made while it played counts.
    fn written_as(&self, id: &str) -> String {
        let path = self.data_dir.join(lj_backup::merges::DUPLICATE_MERGES_FILE);
        match std::fs::read(path) {
            // A damaged byte costs its own line only.
            Ok(bytes) if !bytes.is_empty() => {
                let text = String::from_utf8_lossy(&bytes);
                lj_backup::merges::decode(Some(&text)).survivor(id)
            }
            _ => id.to_owned(),
        }
    }

    /// The tracks that merged copies among `ids` were put into, those not among them.
    pub(crate) fn kept_for(&self, ids: &HashSet<TrackId>) -> Vec<TrackId> {
        let path = self.data_dir.join(lj_backup::merges::DUPLICATE_MERGES_FILE);
        let bytes = std::fs::read(path).unwrap_or_default();
        if bytes.is_empty() {
            return Vec::new();
        }
        let merges = lj_backup::merges::decode(Some(&String::from_utf8_lossy(&bytes)));
        (ids.iter())
            .map(|id| TrackId(merges.survivor(&id.0)))
            .filter(|id| !ids.contains(id))
            .collect()
    }

    /// `event` as the log takes it: under the track a duplicate merge put its own into.
    fn as_written(&self, event: ListenEvent) -> ListenEvent {
        let written = self.written_as(event.track_id.as_str());
        if written == event.track_id.as_str() {
            event
        } else {
            ListenEvent {
                track_id: lj_history::types::TrackId::new(&written),
                ..event
            }
        }
    }

    /// SMART's impression log, shared with the SMART service, which logs its plans into it.
    pub fn smart_log(&self) -> Arc<SmartLogRecorder> {
        Arc::clone(&self.smart_log)
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// The privacy switch. Off drops the listen in progress at once (nothing of it is written);
    /// on again, the play under way is not counted: recording starts with the next play.
    pub fn set_enabled(&mut self, on: bool) {
        if on == self.enabled {
            return;
        }
        self.enabled = on;
        self.smart_log.set_enabled(on);
        self.tracker = HistorySessionTracker::default();
        self.paused_since = None;
        self.settled = false;
        self.counted = None;
        self.clear_note();
        if on {
            self.ignore_play_in_progress();
        } else {
            self.ignored = None;
        }
    }

    /// "Clear history": the log, the listens a restore holds back, SMART's impression log, the
    /// heart times and the For You offers go, and the damaged copies of these files set aside
    /// (`<name>.bad`, ...), all here on the player's thread under the data folder's lock (so a
    /// quit right after it, or a window that never hears the answer, leaves none of them behind
    /// next to an emptied log); the listen in progress began before the clearing and is not
    /// written into the emptied log; the next play is recorded.
    ///
    /// Nothing that cannot be undone happens before every step that may refuse was checked:
    /// 1. each held listens' file, and the note of the listen in progress, is opened for
    ///    writing (it can then be emptied at worst), and
    ///    each damaged copy is asked whether it can be removed; one that cannot refuses the
    ///    clearing, nothing touched;
    /// 2. what is about to go is noted on the disk ([`clearing::begin`]); a folder that takes no
    ///    changes refuses here, nothing touched;
    /// 3. the log is read (a log that cannot be read refuses) and removed in one step (a log
    ///    that cannot be removed refuses, nothing touched: the held files are still whole);
    /// 4. only then the held files and the listen's note are removed (or emptied when busy),
    ///    the impression log, the
    ///    heart times and the offers are emptied, and the damaged copies are removed;
    /// 5. the clearing's own note goes.
    ///
    /// A hard stop (power, a killed process) anywhere between 2 and 5 leaves the note, and the
    /// next start clears the rest before anything reads the history. A note that cannot be
    /// written for another reason (a full disk) does not refuse the clearing, which may well be
    /// how the listener makes room: it only leaves such a stop unfinished, and as the window got
    /// no answer then, nothing was said to be cleared; what stayed can be cleared again.
    ///
    /// A step of 4 that fails all the same (a file taken by another program between its check
    /// and its clearing, a disk that fails just then) leaves that file as it was: the answer is
    /// [`ClearOutcome::Partly`], for the listener to be told and to ask again, and the note stays,
    /// so it is tried again before the next write and at the next start; no listen is lost that
    /// was not asked to go.
    pub fn forget(&mut self) -> ClearOutcome {
        let _data = lj_backup::device::lock_data();
        self.read_again_after_a_restore();
        if self.held_on_disk {
            for path in self.held_paths() {
                if let Err(e) = Self::can_be_emptied(&path) {
                    eprintln!(
                        "[history] the held listens can be neither removed nor emptied ({e}); \
                         nothing is cleared"
                    );
                    return ClearOutcome::Refused;
                }
            }
        }
        let note = self.data_dir.join(CHECKPOINT_FILE);
        if self.noted_on_disk {
            if let Err(e) = Self::can_be_emptied(&note) {
                eprintln!(
                    "[history] the note of the listen in progress can be neither removed nor \
                     emptied ({e}); nothing is cleared"
                );
                return ClearOutcome::Refused;
            }
        }
        let copies = clearing::damaged_copies(&self.data_dir);
        for path in &copies {
            if let Err(e) = clearing::can_be_removed(path) {
                eprintln!(
                    "[history] {} cannot be removed ({e}); nothing is cleared",
                    path.display()
                );
                return ClearOutcome::Refused;
            }
        }
        if let Err(e) = clearing::begin(&self.data_dir) {
            use std::io::ErrorKind::{PermissionDenied, ReadOnlyFilesystem};
            if matches!(e.kind(), PermissionDenied | ReadOnlyFilesystem) {
                eprintln!("[history] the data folder takes no changes ({e}); nothing is cleared");
                return ClearOutcome::Refused;
            }
            eprintln!("[history] the clearing could not be noted, and goes on without: {e}");
        }
        if self.stopped_after(1) {
            return ClearOutcome::Partly;
        }
        if let Err(e) = self.history.clear() {
            eprintln!("[history] the history could not be cleared: {e}");
            clearing::end(&self.data_dir);
            return ClearOutcome::Refused;
        }
        if self.stopped_after(2) {
            return ClearOutcome::Partly;
        }
        let mut complete = true;
        if self.held_on_disk {
            let mut gone = true;
            for path in self.held_paths() {
                match self.clear_held(&path) {
                    Ok(removed) => gone &= removed,
                    Err(e) => {
                        eprintln!("[history] the held listens stay: {e}");
                        gone = false;
                        complete = false;
                    }
                }
            }
            self.held_on_disk = !gone;
        }
        if let Some(held) = self.held.as_mut() {
            held.clear();
        }
        if self.noted_on_disk {
            match self.clear_held(&note) {
                Ok(removed) => self.noted_on_disk = !removed,
                Err(e) => {
                    eprintln!("[history] the note of the listen in progress stays: {e}");
                    complete = false;
                }
            }
        }
        self.noted = None;
        self.counted = None;
        self.tracker = HistorySessionTracker::default();
        self.ignore_play_in_progress();
        if self.stopped_after(3) {
            return ClearOutcome::Partly;
        }
        // The impression log goes with the history (App.kt's clear history).
        if let Err(e) = self.smart_log.forget_all() {
            eprintln!("[history] the SMART log could not be cleared: {e}");
            complete = false;
        }
        // When each song was hearted is listening data (App.kt:4810), and so is what For You
        // offered. Emptied as the window's own stores empty them; the window reads them again
        // (every change of theirs reads the file again first when another writer changed it).
        for (step, name) in [(4, names::FAVORITE_TIMES), (5, names::FORYOU_IMPRESSIONS)] {
            if self.stopped_after(step) {
                return ClearOutcome::Partly;
            }
            if let Err(e) = Self::empty_lines(&self.data_dir.join(name)) {
                eprintln!("[history] {name} could not be cleared: {e}");
                complete = false;
            }
        }
        for (path, step) in copies.iter().zip(6..) {
            if self.stopped_after(step) {
                return ClearOutcome::Partly;
            }
            let removed =
                lj_core::atomic_file::while_busy(|| lj_history::files::delete_durably(path));
            if let Err(e) = removed {
                eprintln!("[history] {} could not be removed: {e}", path.display());
                complete = false;
            }
        }
        if self.stopped_after(6 + copies.len()) {
            return ClearOutcome::Partly;
        }
        if complete {
            clearing::end(&self.data_dir);
            ClearOutcome::Cleared
        } else {
            clearing::leave(&self.data_dir);
            ClearOutcome::Partly
        }
    }

    /// Whether a test stops [`forget`](Self::forget) after its step `step`.
    #[cfg(test)]
    fn stopped_after(&self, step: usize) -> bool {
        self.stops_after == Some(step)
    }

    #[cfg(not(test))]
    fn stopped_after(&self, _step: usize) -> bool {
        false
    }

    /// Whether a held listens' file can be cleared by [`clear_held`](Self::clear_held): it is
    /// gone, or it opens for writing (so it can be emptied should it refuse to be removed).
    fn can_be_emptied(path: &Path) -> std::io::Result<()> {
        match std::fs::OpenOptions::new().write(true).open(path) {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Empties a list file of the data folder as its store does (`LinesFile`, an atomic write
    /// of no lines); a missing one holds nothing and is left missing.
    fn empty_lines(path: &Path) -> std::io::Result<()> {
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            _ => LinesFile::new(path).write(&[]),
        }
    }

    /// Clears a held listens' file for [`forget`](Self::forget): `true` when it is gone, `false`
    /// when it could only be emptied (it holds no listen; the next adding removes it).
    fn clear_held(&self, path: &Path) -> std::io::Result<bool> {
        let error = match self.delete_held(path) {
            Ok(()) => return Ok(true),
            Err(e) => e,
        };
        eprintln!("[history] the held listens could not be removed ({error}); emptied instead");
        match std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(path)
            .and_then(|file| lj_core::atomic_file::sync(&file))
        {
            Ok(()) => Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
            Err(e) => {
                eprintln!("[history] nor emptied ({e})");
                Err(error)
            }
        }
    }

    /// A local backup restore is about to rewrite the log: listens that finish are kept back
    /// instead of written, so none is written into a log being replaced. Each is kept on disk as
    /// it finishes ([`HELD_LISTENS_FILE`]), so a stop before [`release`](Self::release) loses
    /// none: the next start adds them. Nothing is written until a listen finishes.
    pub fn hold(&mut self) {
        self.held.get_or_insert_with(Vec::new);
    }

    /// A restore committed since the log in memory was read: it is read again from disk.
    fn read_again_after_a_restore(&mut self) {
        let now = lj_backup::device::restore_generation();
        if now != self.generation {
            self.generation = now;
            self.history.reload();
        }
    }

    /// The restore is over: the log is read again as it now is on disk, and the listens kept back
    /// meanwhile are written to it.
    pub fn release(&mut self) {
        let mut held = self.held.take().unwrap_or_default();
        // As every write: no restore commits between the reading of the log and the appends.
        let _data = lj_backup::device::lock_data();
        self.generation = lj_backup::device::restore_generation();
        self.history.reload();
        if self.held_on_disk {
            held = self.not_on_disk(held);
            self.add_held_listens();
        }
        for event in held {
            let recorded = self.as_written(event);
            if let Err(e) = self.history.record(recorded) {
                eprintln!("[history] a listen could not be written: {e}");
            }
        }
    }

    /// Quitting: a restore that still holds the log keeps holding it, and may still replace it
    /// (it runs on its own thread, and plans again when the log changed under it): the held
    /// files are not emptied into it. Their listens go into the log at the next start, after the
    /// restore was finished or undone. A listen held in memory only is appended to the held file
    /// again, or else to [`HELD_LISTENS_SPARE_FILE`]; one neither takes is written into the log as
    /// the last way left (a merge, or a restore that never commits, keeps it there; a replace
    /// does not).
    pub fn quit(&mut self) {
        let Some(held) = self.held.take() else {
            return;
        };
        let held = if self.held_on_disk {
            self.not_on_disk(held)
        } else {
            held
        };
        let mut refused = Vec::new();
        for event in held {
            let line = event.serialize();
            match self.held_file.append(&line) {
                Ok(()) => self.held_on_disk = true,
                Err(e) => match self.spare_file.append(&line) {
                    Ok(()) => self.held_on_disk = true,
                    Err(spare) => {
                        eprintln!("[history] a held listen is kept in no file ({e}; {spare})");
                        refused.push(event);
                    }
                },
            }
        }
        self.held = Some(Vec::new());
        if refused.is_empty() {
            return;
        }
        let _data = lj_backup::device::lock_data();
        self.read_again_after_a_restore();
        for event in refused {
            let recorded = self.as_written(event);
            if let Err(e) = self.history.record(recorded) {
                eprintln!("[history] a held listen is lost: {e}");
            }
        }
    }

    /// The held listens' files: [`HELD_LISTENS_FILE`] and [`HELD_LISTENS_SPARE_FILE`].
    fn held_paths(&self) -> [PathBuf; 2] {
        [
            self.held_file.path().to_path_buf(),
            self.spare_file.path().to_path_buf(),
        ]
    }

    /// `events` (listens held in memory) without those the held files already hold: an append
    /// that failed after its line was written (at the sync) left the listen in both. Told apart
    /// as [`add_held_listens`](Self::add_held_listens) tells them from the log's, one for one.
    /// When the file cannot be read all are kept: a listen twice rather than none.
    fn not_on_disk(&mut self, mut events: Vec<ListenEvent>) -> Vec<ListenEvent> {
        if events.is_empty() {
            return events;
        }
        let mut on_disk: HashMap<ListenEvent, usize> = HashMap::new();
        for file in [&mut self.held_file, &mut self.spare_file] {
            let read = file.read_each(&mut |line| {
                if let Some(event) = ListenEvent::parse(line) {
                    *on_disk.entry(event).or_default() += 1;
                }
            });
            if let Err(e) = read {
                eprintln!(
                    "[history] the held listens could not be read; those in memory stay: {e}"
                );
                return events;
            }
        }
        events.retain(|event| !one_of(&mut on_disk, event));
        events
    }

    /// Adds the listens of [`HELD_LISTENS_FILE`], then those of [`HELD_LISTENS_SPARE_FILE`], to
    /// the log, in their order, and removes the files; called holding the data folder's lock,
    /// with the log read as it is on disk. Safe to stop at any point: a listen of the files that
    /// the log already holds (an adding a stop cut short) is not added again, and the files go
    /// only once every listen of them is in the log. A listen of the spare file that the first
    /// holds too (an append there that failed only at its sync) is one listen.
    ///
    /// A listen is told from the log's by all its fields but the place it was left at
    /// ([`without_place`]): two listens of one track that started in the same millisecond and
    /// played as long are one. A line of a file that is no listen (a damaged one, the end of a
    /// write a stop cut off) is not lost: that file is kept aside, under `<name>.bad`, instead of
    /// removed.
    ///
    /// Not while a "Clear history" is unfinished: the files may hold listens it is still to
    /// clear, and those must not get into the log. The listens held since stay there meanwhile.
    fn add_held_listens(&mut self) {
        if clearing::is_unfinished(&self.data_dir) {
            return;
        }
        let mut read: [(Vec<ListenEvent>, usize); 2] = Default::default();
        for (file, (events, unreadable)) in [&mut self.held_file, &mut self.spare_file]
            .into_iter()
            .zip(read.iter_mut())
        {
            let done = file.read_each(&mut |line| match ListenEvent::parse(line) {
                Some(event) => events.push(event),
                None if line.trim().is_empty() => {}
                None => *unreadable += 1,
            });
            if let Err(e) = done {
                eprintln!("[history] the held listens could not be read; they stay for later: {e}");
                return;
            }
        }
        let [(mut events, unreadable), (spare, spare_unreadable)] = read;
        if !spare.is_empty() {
            let mut in_held: HashMap<ListenEvent, usize> = HashMap::new();
            for event in &events {
                *in_held.entry(event.clone()).or_default() += 1;
            }
            events.extend(spare.into_iter().filter(|e| !one_of(&mut in_held, e)));
        }
        let events: Vec<ListenEvent> = events.into_iter().map(|e| self.as_written(e)).collect();
        // The listens of the log that one of the files could be: those of its start times.
        let starts: HashSet<i64> = events.iter().map(|e| e.started_at_ms).collect();
        let mut in_log: HashMap<ListenEvent, usize> = HashMap::new();
        match self.history.all_events() {
            Ok(all) => {
                for event in all.iter().filter(|e| starts.contains(&e.started_at_ms)) {
                    *in_log.entry(without_place(event)).or_default() += 1;
                }
            }
            Err(e) => {
                eprintln!("[history] the log could not be read; the held listens stay: {e}");
                return;
            }
        }
        for event in events {
            if one_of(&mut in_log, &without_place(&event)) {
                continue;
            }
            if let Err(e) = self.history.record(event) {
                eprintln!("[history] a held listen could not be written; they stay for later: {e}");
                return;
            }
        }
        let mut all_gone = true;
        for (path, unreadable) in self.held_paths().iter().zip([unreadable, spare_unreadable]) {
            let gone = if unreadable > 0 {
                lj_core::atomic_file::keep_aside(path, "history").map(drop)
            } else {
                self.delete_held(path)
            };
            // Every listen of it is in the log: the next adding finds them there.
            if let Err(e) = gone {
                eprintln!("[history] the held listens' file stays: {e}");
                all_gone = false;
            }
        }
        if all_gone {
            self.held_on_disk = false;
        }
    }

    /// Removes a held listens' file, again while it is busy; a missing one is already gone.
    fn delete_held(&self, path: &Path) -> std::io::Result<()> {
        #[cfg(test)]
        if self.held_delete_fails {
            return Err(std::io::Error::other("held by another program (test)"));
        }
        lj_core::atomic_file::while_busy(|| lj_history::files::delete_durably(path))
    }

    fn ignore_play_in_progress(&mut self) {
        self.ignored = self.last.as_ref().and_then(|v| {
            let id = v.track_id.as_ref()?.0.clone();
            let seq = v
                .start
                .as_ref()
                .filter(|s| s.track_id.0 == id)
                .map(|s| s.sequence);
            Some((id, seq))
        });
    }

    /// The log (tests read it back).
    pub fn history(&self) -> &ListeningHistory<FileHistoryStore> {
        &self.history
    }

    /// The log, shared: SMART reads the listens this recorder writes from the same copy, so it
    /// never plans with a log older than the one on disk.
    pub fn shared_history(&self) -> Arc<ListeningHistory<FileHistoryStore>> {
        Arc::clone(&self.history)
    }

    /// One player state with the queue, at `now_ms`. Equal states in a row are one for the
    /// history; SMART's impression log sees each (a queue edit while paused changes no view).
    pub fn on_state(&mut self, view: &HistoryView, queue: &Queue, now_ms: i64) {
        self.on_state_after(view, queue, None, now_ms)
    }

    /// [`on_state`](Self::on_state) with the play that the view's came in under, and for how long
    /// the two sound together (`PlaybackSession::take_left_under`).
    pub fn on_state_after(
        &mut self,
        view: &HistoryView,
        queue: &Queue,
        left_under: Option<(i64, i64)>,
        now_ms: i64,
    ) {
        if self.enabled {
            self.smart_snapshot(view, queue, now_ms);
        }
        if self.last.as_ref() == Some(view) {
            return;
        }
        let before = self.last.replace(view.clone());
        if !self.enabled {
            return;
        }
        if let Some((id, seq)) = &self.ignored {
            let same_track = view.track_id.as_ref().is_some_and(|t| &t.0 == id);
            let started_anew = view
                .start
                .as_ref()
                .is_some_and(|s| &s.track_id.0 == id && Some(s.sequence) != *seq);
            if same_track && !started_anew {
                return;
            }
            self.ignored = None;
        }
        if view.playing {
            self.paused_since = None;
            self.settled = false;
        } else if self.paused_since.is_none() {
            self.paused_since = Some(now_ms);
        }
        // Back in the play before: the files after it broke as they began (a drive pulled out),
        // and the player returned. The seconds read of the last one before that are no listen of it,
        // still less a skip, and would stand between the two halves of the one gone back to.
        let was = before.as_ref().and_then(|view| view.start.as_ref());
        let went_back = |(was, now): (&PlaybackStart, &PlaybackStart)| now.sequence < was.sequence;
        if was.zip(view.start.as_ref()).is_some_and(went_back) {
            self.tracker.flush(None);
        }
        if let (Some(was), Some((left, ms))) = (was, left_under) {
            if was.sequence == left {
                self.tracker.sounded_on(ms, now_ms);
            }
        }
        if self.replays_counted(view) {
            return;
        }
        // Temporary tracks are followed too (their listens are dropped at the write), so one
        // that turns into a library track keeps its listen.
        let track = view
            .track_id
            .as_ref()
            .map(|id| lj_history::types::TrackId::new(&id.0));
        let signal = view.start.as_ref().map(|s| {
            ListenStartSignal::new(
                s.sequence,
                lj_history::types::TrackId::new(&s.track_id.0),
                listen_start(s.cause),
            )
            .picked_on(view.pick_surface)
        });
        let mut snapshot = Snapshot::new(
            track.as_ref(),
            view.position_ms,
            view.duration_ms,
            Some(view.shuffle_mode),
            now_ms,
        )
        .playing(view.playing)
        .personal_changed(view.personal_changed);
        if let Some(position) = view.smart_plan_position {
            snapshot = snapshot.plan(position);
        }
        if let Some(parent) = view.parent_id.as_deref() {
            snapshot = snapshot.parent(parent);
        }
        if let Some(signal) = signal.as_ref() {
            snapshot = snapshot.start(signal);
        }
        if let Some(event) = self.tracker.on_snapshot(&snapshot) {
            self.write(event, false, now_ms);
        }
        self.note_progress(now_ms);
    }

    /// The state as SMART's impression log takes it (`SmartLogRecorder.onNowPlaying`).
    fn smart_snapshot(&mut self, view: &HistoryView, queue: &Queue, now_ms: i64) {
        let current = view
            .track_id
            .as_ref()
            .map(|id| lj_history::types::TrackId::new(&id.0));
        let start = view.start.as_ref().map(|s| StartSeen {
            sequence: s.sequence,
            user_pick: s.cause == Some(StartCause::UserPick)
                && view.track_id.as_ref() == Some(&s.track_id),
        });
        let (cached, ids) = (&mut self.smart_queue, &mut self.smart_queue_ids);
        self.smart_log
            .on_now_playing(current.as_ref(), start, now_ms, || {
                if !cached.as_ref().is_some_and(|q| Arc::ptr_eq(q, queue)) {
                    *cached = Some(Arc::clone(queue));
                    *ids = queue
                        .iter()
                        .map(|t| lj_history::types::TrackId::new(&t.id.0))
                        .collect();
                }
                ids
            });
    }

    /// When [`tick`](Self::tick) has something to do: the moment a pause in progress settles.
    /// `None` when no pause waits to settle.
    pub fn next_wake_ms(&self) -> Option<i64> {
        self.paused_since
            .filter(|_| !self.settled)
            .map(|since| since.saturating_add(PAUSE_SETTLE_MS))
    }

    /// The clock was set back to `now_ms`: a pause in progress settles from now.
    pub fn clock_set_back(&mut self, now_ms: i64) {
        self.paused_since = self.paused_since.map(|since| since.min(now_ms));
    }

    /// The clock moved: a pause that has held for [`PAUSE_SETTLE_MS`] ends the sitting.
    pub fn tick(&mut self, now_ms: i64) {
        if let Some(since) = self.paused_since {
            if !self.settled && now_ms.saturating_sub(since) >= PAUSE_SETTLE_MS {
                self.settled = true;
                self.flush(now_ms);
            }
        }
    }

    /// Ends the listen in progress (Stop, quitting, a settled pause).
    pub fn flush(&mut self, now_ms: i64) {
        if !self.enabled {
            return;
        }
        if let Some(event) = self.tracker.flush(Some(now_ms)) {
            self.write(event, true, now_ms);
        }
        self.note_progress(now_ms);
    }

    /// The track `from` (a temporary track) is the library's `to` from now on: the listen in
    /// progress continues under `to`.
    pub fn rename(&mut self, from: &TrackId, to: &TrackId) {
        self.tracker.rename_current(
            &lj_history::types::TrackId::new(&from.0),
            &lj_history::types::TrackId::new(&to.0),
        );
        if let Some(last) = self.last.as_mut() {
            if last.track_id.as_ref() == Some(from) {
                last.track_id = Some(to.clone());
            }
            if let Some(start) = last.start.as_mut().filter(|s| &s.track_id == from) {
                start.track_id = to.clone();
            }
        }
        if let Some((id, _)) = self.ignored.as_mut().filter(|(id, _)| id == &from.0) {
            *id = to.0.clone();
        }
    }

    /// Writes a finished listen; `by_pause` when a flush (a settled pause, Stop, quitting)
    /// closed it. A written listen goes on to SMART's impression log.
    fn write(&mut self, event: ListenEvent, by_pause: bool, at_ms: i64) {
        if is_temporary_track_id(event.track_id.as_str()) {
            return;
        }
        if let Some(held) = self.held.as_mut() {
            // Kept on disk at once, beside the log (no restore touches that file); in memory
            // too when that fails. SMART's log hears of it now, in its order among the states.
            let kept = self.held_file.append(&event.serialize());
            #[cfg(test)]
            let kept = if self.held_sync_fails {
                Err(std::io::Error::other("not synced (test)"))
            } else {
                kept
            };
            // Also when it failed: the line may be there all the same, not synced. Whoever adds
            // the listen from memory looks in the file first.
            self.held_on_disk = true;
            if let Err(e) = kept {
                eprintln!("[history] a held listen is kept in memory too: {e}");
                held.push(event.clone());
            }
            self.smart_log.on_listen(&event, by_pause, at_ms);
            return;
        }
        // A restore never commits between its check of the log and its renames with a listen
        // landing in between (that listen would go to the file being replaced).
        let _data = lj_backup::device::lock_data();
        self.read_again_after_a_restore();
        // Held listens not yet in the log (their file could not be emptied before) come first.
        if self.held_on_disk {
            self.add_held_listens();
        }
        // Under the lock: a merge under way moves the log's listens and notes where they went
        // while it holds it, and this one goes after them.
        let recorded = self.as_written(event.clone());
        // As on the phone, a failed write costs this listen only; recording goes on. SMART's log
        // follows the queue's own ids and hears of the row that played.
        match self.history.record(recorded) {
            Ok(()) => self.smart_log.on_listen(&event, by_pause, at_ms),
            Err(e) => eprintln!("[history] a listen could not be written: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listen(id: &str, at: i64) -> ListenEvent {
        ListenEvent::new(
            lj_history::types::TrackId::new(id),
            at,
            60_000,
            Some(120_000),
            false,
            false,
        )
    }

    fn ids(recorder: &HistoryRecorder) -> Vec<String> {
        recorder
            .history()
            .all_events()
            .unwrap()
            .iter()
            .map(|e| e.track_id.as_str().to_owned())
            .collect()
    }

    /// The player's states and finished listens reach SMART's impression log: a planned row that
    /// is played to its end gets a PLAYED outcome; with the history off nothing is logged.
    #[test]
    fn a_planned_row_played_through_is_logged_as_played() {
        use lj_history::smart_log::{parse, SmartLogLine, SmartOutcomeKind};
        use lj_history::smart_recorder::SmartPlanRow;
        let dir = std::env::temp_dir().join(format!("lj-player-smartlog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut recorder = HistoryRecorder::in_directory(&dir);
        let log = recorder.smart_log();
        let row = |id: &str| SmartPlanRow {
            track_id: lj_history::types::TrackId::new(id),
            track_key: format!("key-{id}"),
            score: f64::NAN,
            probability: 1.0,
            tie: false,
            source: "chain".into(),
        };
        log.planned("q", 0, 0, "chain", &[row("a"), row("b")], 0);
        log.served(&lj_history::types::TrackId::new("a"));
        let queue: Queue = Arc::from(vec![
            lj_playback::model::TrackDescriptor::new(TrackId("a".into())),
            lj_playback::model::TrackDescriptor::new(TrackId("b".into())),
        ]);
        let view = |id: &str, pos: i64, seq: i64| HistoryView {
            track_id: Some(TrackId(id.into())),
            position_ms: pos,
            duration_ms: 100_000,
            playing: true,
            start: Some(PlaybackStart {
                sequence: seq,
                track_id: TrackId(id.into()),
                cause: Some(StartCause::AutoAdvance),
            }),
            shuffle_mode: "SMART",
            smart_plan_position: Some(1),
            personal_changed: None,
            pick_surface: None,
            parent_id: None,
        };
        recorder.on_state(&view("a", 0, 1), &queue, 1_000);
        recorder.on_state(&view("a", 99_000, 1), &queue, 100_000);
        recorder.on_state(&view("b", 0, 2), &queue, 101_000);
        let text = std::fs::read_to_string(dir.join("smart_impressions.log")).unwrap();
        let played: Vec<_> = text
            .lines()
            .filter_map(parse)
            .filter_map(|l| match l {
                SmartLogLine::Outcome(o) => Some((o.track, o.kind)),
                _ => None,
            })
            .collect();
        assert_eq!(played, [("key-a".to_string(), SmartOutcomeKind::Played)]);
        // Off: the switch stops the log too.
        recorder.set_enabled(false);
        log.planned("q2", 0, 0, "chain", &[row("c")], 2);
        let after = std::fs::read_to_string(dir.join("smart_impressions.log")).unwrap();
        assert_eq!(after, text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Port of `a listen of a merged copy still in the queue is written under the survivor`
    /// (PlaybackHistoryRecorderTest.kt:335): a is merged into c while it plays; the queue keeps a
    /// and plays it on. Its listen is c's, and SMART's log still hears of a.
    #[test]
    fn a_listen_of_a_merged_copy_still_in_the_queue_is_written_under_the_survivor() {
        use lj_history::smart_log::{parse, SmartLogLine};
        use lj_history::smart_recorder::SmartPlanRow;
        let dir = std::env::temp_dir().join(format!("lj-player-merged-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut recorder = HistoryRecorder::in_directory(&dir);
        let log = recorder.smart_log();
        let row = |id: &str| SmartPlanRow {
            track_id: lj_history::types::TrackId::new(id),
            track_key: format!("key-{id}"),
            score: f64::NAN,
            probability: 1.0,
            tie: false,
            source: "chain".into(),
        };
        log.planned("q", 0, 0, "chain", &[row("a"), row("b")], 0);
        log.served(&lj_history::types::TrackId::new("a"));
        let queue: Queue = Arc::from(vec![
            lj_playback::model::TrackDescriptor::new(TrackId("a".into())),
            lj_playback::model::TrackDescriptor::new(TrackId("b".into())),
        ]);
        let view = |id: &str, pos: i64, seq: i64| HistoryView {
            track_id: Some(TrackId(id.into())),
            position_ms: pos,
            duration_ms: 100_000,
            playing: true,
            start: Some(PlaybackStart {
                sequence: seq,
                track_id: TrackId(id.into()),
                cause: Some(StartCause::AutoAdvance),
            }),
            shuffle_mode: "SMART",
            smart_plan_position: Some(1),
            personal_changed: None,
            pick_surface: None,
            parent_id: None,
        };
        recorder.on_state(&view("a", 0, 1), &queue, 1_000);
        // Settings → Library → Audio duplicates: a goes into c while it plays.
        let merges = lj_backup::merges::remember(None, &[("a".into(), "c".into())]);
        std::fs::write(dir.join(lj_backup::merges::DUPLICATE_MERGES_FILE), merges).unwrap();
        recorder.on_state(&view("a", 90_000, 1), &queue, 91_000);
        recorder.on_state(&view("b", 0, 2), &queue, 92_000);
        recorder.on_state(&view("b", 60_000, 2), &queue, 152_000);
        recorder.on_state(&view("a", 0, 3), &queue, 153_000);

        // Under a, a track nobody can open, the listen counted in the totals and showed nowhere.
        assert_eq!(ids(&recorder), ["c", "b"]);
        let events = recorder.history().all_events().unwrap();
        assert_eq!(events[0].played_ms, 90_000);
        // What follows the queue itself (SMART's log) still hears of the row that played.
        let text = std::fs::read_to_string(dir.join("smart_impressions.log")).unwrap();
        let outcomes: Vec<_> = text
            .lines()
            .filter_map(parse)
            .filter_map(|l| match l {
                SmartLogLine::Outcome(o) => Some((o.track, o.kind)),
                _ => None,
            })
            .collect();
        assert_eq!(outcomes.first().map(|o| o.0.as_str()), Some("key-a"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A listen that ends while its track is being merged waits for the merge, and stands under
    /// the kept song.
    #[test]
    fn a_listen_that_ends_during_a_merge_is_written_under_the_survivor() {
        let dir = scratch("merging");
        let (ready, is_ready) = std::sync::mpsc::channel();
        let (go, may_go) = std::sync::mpsc::channel::<()>();
        let folder = dir.clone();
        let player = std::thread::spawn(move || {
            let mut recorder = HistoryRecorder::in_directory(&folder);
            ready.send(()).unwrap();
            may_go.recv().unwrap();
            recorder.write(listen("a", 1_000), false, 1_000);
            ids(&recorder)
        });
        is_ready.recv().unwrap();
        let data = lj_backup::device::lock_data();
        go.send(()).unwrap();
        // Time for the listen to come as far as the lock; on a slow machine it comes later, and
        // the outcome is the same.
        std::thread::sleep(std::time::Duration::from_millis(200));
        let merges = lj_backup::merges::remember(None, &[("a".into(), "c".into())]);
        std::fs::write(dir.join(lj_backup::merges::DUPLICATE_MERGES_FILE), merges).unwrap();
        drop(data);
        assert_eq!(player.join().unwrap(), ["c"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// No merges file, or one that names another copy: the listen keeps its own id.
    #[test]
    fn a_listen_of_a_track_never_merged_keeps_its_id() {
        let dir = std::env::temp_dir().join(format!("lj-player-unmerged-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut recorder = HistoryRecorder::in_directory(&dir);
        recorder.write(listen("a", 1_000), false, 1_000);
        let merges = lj_backup::merges::remember(None, &[("x".into(), "y".into())]);
        std::fs::write(dir.join(lj_backup::merges::DUPLICATE_MERGES_FILE), merges).unwrap();
        recorder.write(listen("a", 2_000), false, 2_000);
        recorder.write(listen("x", 3_000), false, 3_000);
        assert_eq!(ids(&recorder), ["a", "a", "y"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A restore replaces the log while listens finish: they wait, then go into the new log, and
    /// the copy in memory is the file's again.
    #[test]
    fn listens_held_during_a_restore_are_written_into_the_restored_log() {
        let dir = std::env::temp_dir().join(format!("lj-player-hold-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut recorder = HistoryRecorder::in_directory(&dir);
        recorder.write(listen("before", 1_000), false, 1_000);
        assert_eq!(ids(&recorder), ["before"]);

        recorder.hold();
        recorder.write(listen("during", 3_000), false, 3_000);
        // Nothing reaches the log while it is held.
        let log = dir.join("listening_history.log");
        let lines = std::fs::read_to_string(&log).unwrap();
        assert_eq!(lines.lines().count(), 1);
        // The restore writes its own log.
        let restored = ListeningHistory::new(FileHistoryStore::in_directory(&dir));
        restored.replace(vec![listen("restored", 2_000)]).unwrap();

        recorder.release();
        assert_eq!(ids(&recorder), ["restored", "during"]);
        let lines = std::fs::read_to_string(&log).unwrap();
        assert_eq!(lines.lines().count(), 2, "{lines}");
        // Released, listens are written at once again.
        recorder.write(listen("after", 4_000), false, 4_000);
        assert_eq!(ids(&recorder), ["restored", "during", "after"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A restore that committed while the log was not held (the hold had not reached the player
    /// yet): the next listen is written after the restored ones, and the copy in memory is the
    /// restored log's, not the one from before.
    #[test]
    fn a_listen_after_an_unheld_restore_reads_the_restored_log_first() {
        let dir = std::env::temp_dir().join(format!("lj-player-unheld-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut recorder = HistoryRecorder::in_directory(&dir);
        recorder.write(listen("before", 1_000), false, 1_000);
        assert_eq!(ids(&recorder), ["before"]);
        let bytes = listen("restored", 2_000).serialize() + "\n";
        let read = lj_backup::device::read_files(&dir).unwrap();
        lj_backup::device::commit(
            &dir,
            &read,
            &[("listening_history.log", bytes.into_bytes())],
            &mut |a, b| std::fs::rename(a, b),
        )
        .unwrap();
        recorder.write(listen("after", 3_000), false, 3_000);
        assert_eq!(ids(&recorder), ["restored", "after"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lj-player-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// The restore's own commit of `bytes` as the log.
    fn restore_log(dir: &Path, bytes: &str) {
        let read = lj_backup::device::read_files(dir).unwrap();
        lj_backup::device::commit(
            dir,
            &read,
            &[("listening_history.log", bytes.as_bytes().to_vec())],
            &mut |a, b| std::fs::rename(a, b),
        )
        .unwrap();
    }

    /// The program dies while a restore holds the log, after a listen finished: the restore had
    /// written its log, the player never heard it was over. The next start adds the listen after
    /// the restored ones, and its file goes.
    #[test]
    fn a_held_listen_survives_a_stop_before_the_release() {
        let dir = scratch("held-stop");
        let mut recorder = HistoryRecorder::in_directory(&dir);
        recorder.write(listen("before", 1_000), false, 1_000);
        recorder.hold();
        recorder.write(listen("during", 3_000), false, 3_000);
        restore_log(&dir, &(listen("restored", 2_000).serialize() + "\n"));
        drop(recorder);

        let recorder = HistoryRecorder::in_directory(&dir);
        assert_eq!(ids(&recorder), ["restored", "during"]);
        assert!(!dir.join(HELD_LISTENS_FILE).exists());
        // And from the file, not from a copy in memory.
        let again = HistoryRecorder::in_directory(&dir);
        assert_eq!(ids(&again), ["restored", "during"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Quitting while the restore still holds the log: the listen is not written into the log
    /// being replaced; it is there after the next start.
    #[test]
    fn quitting_during_a_hold_leaves_the_listens_for_the_next_start() {
        let dir = scratch("held-quit");
        let mut recorder = HistoryRecorder::in_directory(&dir);
        recorder.hold();
        recorder.write(listen("during", 3_000), false, 3_000);
        recorder.quit();
        assert!(!dir.join("listening_history.log").exists());
        drop(recorder);
        let recorder = HistoryRecorder::in_directory(&dir);
        assert_eq!(ids(&recorder), ["during"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Stopped after the adding wrote to the log but before the file went: no listen is added
    /// twice, and those it had not reached yet are added.
    #[test]
    fn an_adding_cut_short_adds_no_listen_twice() {
        let dir = scratch("held-twice");
        let (a, b) = (listen("a", 3_000), listen("b", 4_000));
        let held = format!("{}\n{}\n", a.serialize(), b.serialize());
        // Every listen of the file already in the log.
        let log = format!(
            "{}\n{}\n{}\n",
            listen("old", 1_000).serialize(),
            a.serialize(),
            b.serialize()
        );
        std::fs::write(dir.join("listening_history.log"), &log).unwrap();
        std::fs::write(dir.join(HELD_LISTENS_FILE), &held).unwrap();
        let recorder = HistoryRecorder::in_directory(&dir);
        assert_eq!(ids(&recorder), ["old", "a", "b"]);
        assert_eq!(
            std::fs::read_to_string(dir.join("listening_history.log")).unwrap(),
            log
        );
        assert!(!dir.join(HELD_LISTENS_FILE).exists());
        drop(recorder);

        // Only the first one in.
        let log = format!("{}\n{}\n", listen("old", 1_000).serialize(), a.serialize());
        std::fs::write(dir.join("listening_history.log"), &log).unwrap();
        std::fs::write(dir.join(HELD_LISTENS_FILE), &held).unwrap();
        let recorder = HistoryRecorder::in_directory(&dir);
        assert_eq!(ids(&recorder), ["old", "a", "b"]);
        assert!(!dir.join(HELD_LISTENS_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A held listen that is in the log already is not added again when the log was put back from
    /// a backup since, which does not carry the place the listener went back to.
    #[test]
    fn a_held_listen_restored_without_its_place_is_not_added_twice() {
        let dir = scratch("held-place");
        let plain = listen("a", 3_000).with_origin(lj_history::types::ListenOrigin::default());
        let left = ListenEvent {
            left_at_ms: Some(20_000),
            ..plain.clone()
        };
        let log = plain.serialize() + "\n";
        std::fs::write(dir.join("listening_history.log"), &log).unwrap();
        std::fs::write(dir.join(HELD_LISTENS_FILE), left.serialize() + "\n").unwrap();
        let recorder = HistoryRecorder::in_directory(&dir);
        assert_eq!(ids(&recorder), ["a"]);
        assert!(!dir.join(HELD_LISTENS_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SMART is not to add the song kept for a copy that still stands in the queue.
    #[test]
    fn the_kept_song_of_a_queued_copy_is_told() {
        let dir = scratch("kept-for");
        let recorder = HistoryRecorder::in_directory(&dir);
        let queued = |ids: &[&str]| ids.iter().map(|id| TrackId((*id).into())).collect();
        assert!(recorder.kept_for(&queued(&["a", "x"])).is_empty());
        let merges = [("a".into(), "b".into()), ("b".into(), "c".into())];
        let merges = lj_backup::merges::remember(None, &merges);
        std::fs::write(dir.join(lj_backup::merges::DUPLICATE_MERGES_FILE), merges).unwrap();
        assert_eq!(
            recorder.kept_for(&queued(&["a", "x"])),
            [TrackId("c".into())]
        );
        assert!(recorder.kept_for(&queued(&["a", "c"])).is_empty());
        assert!(recorder.kept_for(&queued(&["x"])).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A byte that is no UTF-8 costs its own line, not the whole file at every start from then on.
    #[test]
    fn a_damaged_byte_costs_only_its_own_line() {
        let dir = scratch("damaged-byte");
        let note = dir.join(CHECKPOINT_FILE);
        std::fs::write(&note, b"\xff").unwrap();
        let merges = dir.join(lj_backup::merges::DUPLICATE_MERGES_FILE);
        let good = lj_backup::merges::remember(None, &[("a".into(), "b".into())]);
        let mut bytes = good.into_bytes();
        bytes.extend(b"\nm1|\xff");
        std::fs::write(&merges, bytes).unwrap();
        let recorder = HistoryRecorder::open(&dir, true);
        assert!(recorder.notes_progress && !note.exists());
        assert_eq!(recorder.written_as("a"), "b");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A line of the held file that is no listen (damaged, or the end of an append a stop cut
    /// off) is kept aside with the file; the good ones land in the log.
    #[test]
    fn a_damaged_held_line_is_kept_aside_and_the_good_ones_land() {
        let dir = scratch("held-damaged");
        let held = format!(
            "{}\nnot a listen\n{}\n2|6",
            listen("a", 3_000).serialize(),
            listen("b", 4_000).serialize()
        );
        std::fs::write(dir.join(HELD_LISTENS_FILE), &held).unwrap();
        let recorder = HistoryRecorder::in_directory(&dir);
        assert_eq!(ids(&recorder), ["a", "b"]);
        assert!(!dir.join(HELD_LISTENS_FILE).exists());
        let kept = dir.join(format!("{HELD_LISTENS_FILE}.bad"));
        assert_eq!(std::fs::read_to_string(kept).unwrap(), held);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The restored log is kept as the restore wrote it, a line this build cannot read included:
    /// the held listens come after it.
    #[test]
    fn the_restored_log_stays_as_restored_under_the_held_listens() {
        let dir = scratch("held-restored");
        let mut recorder = HistoryRecorder::in_directory(&dir);
        recorder.hold();
        recorder.write(listen("during", 3_000), false, 3_000);
        let restored = format!(
            "{}\n9|a line of a later build\n{}\n",
            listen("r1", 1_000).serialize(),
            listen("r2", 2_000).serialize()
        );
        restore_log(&dir, &restored);
        recorder.release();
        let text = std::fs::read_to_string(dir.join("listening_history.log")).unwrap();
        assert_eq!(
            text,
            format!("{restored}{}\n", listen("during", 3_000).serialize())
        );
        assert!(!dir.join(HELD_LISTENS_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// No restore, no held file: listens go straight to the log, a hold with no listen writes
    /// nothing, and a start with no held file writes nothing either.
    #[test]
    fn nothing_is_held_on_disk_without_a_restore() {
        let dir = scratch("held-none");
        let recorder = HistoryRecorder::in_directory(&dir);
        drop(recorder);
        assert!(names_in(&dir).is_empty());
        let mut recorder = HistoryRecorder::in_directory(&dir);
        recorder.write(listen("a", 1_000), false, 1_000);
        recorder.hold();
        recorder.release();
        recorder.quit();
        recorder.write(listen("b", 2_000), false, 2_000);
        assert_eq!(names_in(&dir), ["listening_history.log"]);
        assert_eq!(ids(&recorder), ["a", "b"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SMART's log hears of a listen that finishes during a hold when it finishes, not at the
    /// release, which a stop may never reach.
    #[test]
    fn smart_hears_of_a_held_listen_at_once() {
        use lj_history::smart_log::{parse, SmartLogLine, SmartOutcomeKind};
        use lj_history::smart_recorder::SmartPlanRow;
        let dir = scratch("held-smart");
        let mut recorder = HistoryRecorder::in_directory(&dir);
        let log = recorder.smart_log();
        let row = |id: &str| SmartPlanRow {
            track_id: lj_history::types::TrackId::new(id),
            track_key: format!("key-{id}"),
            score: f64::NAN,
            probability: 1.0,
            tie: false,
            source: "chain".into(),
        };
        log.planned("q", 0, 0, "chain", &[row("a"), row("b")], 0);
        log.served(&lj_history::types::TrackId::new("a"));
        let queue: Queue = Arc::from(vec![
            lj_playback::model::TrackDescriptor::new(TrackId("a".into())),
            lj_playback::model::TrackDescriptor::new(TrackId("b".into())),
        ]);
        let view = |id: &str, pos: i64, seq: i64| HistoryView {
            track_id: Some(TrackId(id.into())),
            position_ms: pos,
            duration_ms: 100_000,
            playing: true,
            start: Some(PlaybackStart {
                sequence: seq,
                track_id: TrackId(id.into()),
                cause: Some(StartCause::AutoAdvance),
            }),
            shuffle_mode: "SMART",
            smart_plan_position: Some(1),
            personal_changed: None,
            pick_surface: None,
            parent_id: None,
        };
        recorder.on_state(&view("a", 0, 1), &queue, 1_000);
        recorder.hold();
        recorder.on_state(&view("a", 99_000, 1), &queue, 100_000);
        recorder.on_state(&view("b", 0, 2), &queue, 101_000);
        let text = std::fs::read_to_string(dir.join("smart_impressions.log")).unwrap();
        let played: Vec<_> = text
            .lines()
            .filter_map(parse)
            .filter_map(|l| match l {
                SmartLogLine::Outcome(o) => Some((o.track, o.kind)),
                _ => None,
            })
            .collect();
        assert_eq!(played, [("key-a".to_string(), SmartOutcomeKind::Played)]);
        // Told once: the release does not tell it again.
        recorder.release();
        assert_eq!(
            std::fs::read_to_string(dir.join("smart_impressions.log")).unwrap(),
            text
        );
        assert_eq!(ids(&recorder), ["a"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Clear history while a held listen's file cannot be removed (busy): the listens it holds
    /// began before the clearing and do not come back into the emptied log.
    #[test]
    fn a_cleared_history_does_not_take_back_held_listens_it_could_not_remove() {
        let dir = scratch("held-forget");
        let mut recorder = HistoryRecorder::in_directory(&dir);
        recorder.write(listen("before", 1_000), false, 1_000);
        recorder.hold();
        recorder.write(listen("during", 3_000), false, 3_000);
        recorder.held_delete_fails = true;
        assert_eq!(recorder.forget(), ClearOutcome::Cleared);
        recorder.release();
        recorder.write(listen("after", 4_000), false, 4_000);
        assert_eq!(ids(&recorder), ["after"]);
        drop(recorder);
        // Nor at the next start.
        let recorder = HistoryRecorder::in_directory(&dir);
        assert_eq!(ids(&recorder), ["after"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The held listens' file can be neither removed nor emptied: the clearing fails as a whole
    /// (the log stays), rather than emptying the log for the held listens to come back into.
    #[test]
    fn a_clearing_that_cannot_clear_the_held_listens_clears_nothing() {
        let dir = scratch("held-forget-fails");
        let mut recorder = HistoryRecorder::in_directory(&dir);
        recorder.write(listen("before", 1_000), false, 1_000);
        recorder.hold();
        // Where the file goes, a folder: no removing it as a file, no emptying it.
        std::fs::create_dir(dir.join(HELD_LISTENS_FILE)).unwrap();
        recorder.held_on_disk = true;
        assert_eq!(recorder.forget(), ClearOutcome::Refused);
        assert_eq!(ids(&recorder), ["before"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The log cannot be removed (here a folder stands where it is) while a restore holds a
    /// listen on disk: the clearing is refused, and the held listen is still there, to go into
    /// the log once the restore is over. It used to be removed before the log refused.
    #[test]
    fn a_log_that_refuses_the_clearing_keeps_the_held_listens() {
        let dir = scratch("held-forget-log-refuses");
        let mut recorder = HistoryRecorder::in_directory(&dir);
        recorder.write(listen("before", 1_000), false, 1_000);
        recorder.hold();
        recorder.write(listen("during", 3_000), false, 3_000);
        let held = std::fs::read_to_string(dir.join(HELD_LISTENS_FILE)).unwrap();
        assert!(!held.is_empty());
        let log = dir.join(names::LISTENING_HISTORY);
        std::fs::remove_file(&log).unwrap();
        std::fs::create_dir(&log).unwrap();
        std::fs::write(log.join("keep"), "x").unwrap();
        assert_eq!(recorder.forget(), ClearOutcome::Refused);
        assert_eq!(
            std::fs::read_to_string(dir.join(HELD_LISTENS_FILE)).unwrap(),
            held,
            "the held listen was dropped by a refused clearing"
        );
        // The log is a file again (empty): the restore's end adds the held listen to it.
        std::fs::remove_dir_all(&log).unwrap();
        recorder.release();
        assert_eq!(ids(&recorder), ["during"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Two held files, the first removable and the second neither removable nor emptiable: the
    /// clearing is refused before the first is touched. It used to remove the first and then
    /// fail, its listens gone with "nothing cleared" said.
    #[test]
    fn a_held_file_that_cannot_be_cleared_keeps_the_other_one_whole() {
        let dir = scratch("held-forget-second-fails");
        let mut recorder = HistoryRecorder::in_directory(&dir);
        recorder.write(listen("before", 1_000), false, 1_000);
        recorder.hold();
        recorder.write(listen("during", 3_000), false, 3_000);
        let held = std::fs::read_to_string(dir.join(HELD_LISTENS_FILE)).unwrap();
        std::fs::create_dir(dir.join(HELD_LISTENS_SPARE_FILE)).unwrap();
        assert_eq!(recorder.forget(), ClearOutcome::Refused);
        assert_eq!(ids(&recorder), ["before"]);
        assert_eq!(
            std::fs::read_to_string(dir.join(HELD_LISTENS_FILE)).ok(),
            Some(held),
            "the first held file was removed by a refused clearing"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The heart times and the For You offers go with the log on the player's side, so a window
    /// that quits before it hears the answer leaves neither next to the emptied log.
    #[test]
    fn clear_history_empties_the_heart_times_and_the_offers_too() {
        let dir = scratch("forget-hearts-offers");
        let mut recorder = HistoryRecorder::in_directory(&dir);
        recorder.write(listen("before", 1_000), false, 1_000);
        let times = dir.join(names::FAVORITE_TIMES);
        let offers = dir.join(names::FORYOU_IMPRESSIONS);
        std::fs::write(&times, "ft1|61|100").unwrap();
        std::fs::write(&offers, "v1|61|hero|20000").unwrap();
        assert_eq!(recorder.forget(), ClearOutcome::Cleared);
        assert_eq!(ids(&recorder), Vec::<String>::new());
        assert_eq!(std::fs::read_to_string(&times).unwrap(), "");
        assert_eq!(std::fs::read_to_string(&offers).unwrap(), "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SMART's impression log (or the heart times) cannot be emptied once the log is: the answer
    /// is "partly", not "cleared", and asking again once the file is free clears it.
    #[test]
    fn a_smart_log_that_cannot_be_emptied_makes_the_clearing_partial() {
        let dir = scratch("forget-smart-log-fails");
        let mut recorder = HistoryRecorder::in_directory(&dir);
        recorder.write(listen("before", 1_000), false, 1_000);
        let smart = dir.join(names::SMART_IMPRESSIONS);
        let _ = std::fs::remove_file(&smart);
        std::fs::create_dir(&smart).unwrap();
        std::fs::write(smart.join("keep"), "x").unwrap();
        assert_eq!(recorder.forget(), ClearOutcome::Partly);
        assert_eq!(ids(&recorder), Vec::<String>::new(), "the log is emptied");
        std::fs::remove_dir_all(&smart).unwrap();
        let times = dir.join(names::FAVORITE_TIMES);
        std::fs::create_dir(&times).unwrap();
        std::fs::write(times.join("keep"), "x").unwrap();
        assert_eq!(recorder.forget(), ClearOutcome::Partly);
        std::fs::remove_dir_all(&times).unwrap();
        assert_eq!(recorder.forget(), ClearOutcome::Cleared);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An append to the held file that failed at its sync after the line was written: the listen
    /// is on disk and in memory, and is written into the log once.
    #[test]
    fn a_held_listen_both_on_disk_and_in_memory_is_written_once() {
        let dir = scratch("held-dup-release");
        let mut recorder = HistoryRecorder::in_directory(&dir);
        recorder.hold();
        recorder.write(listen("a", 3_000), false, 3_000);
        recorder.held.as_mut().unwrap().push(listen("a", 3_000));
        recorder.release();
        assert_eq!(ids(&recorder), ["a"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The same at a quit during the hold: the next start adds it once.
    #[test]
    fn a_held_listen_both_on_disk_and_in_memory_is_kept_once_at_a_quit() {
        let dir = scratch("held-dup-quit");
        let mut recorder = HistoryRecorder::in_directory(&dir);
        recorder.hold();
        recorder.write(listen("a", 3_000), false, 3_000);
        recorder.held.as_mut().unwrap().push(listen("a", 3_000));
        recorder.quit();
        drop(recorder);
        let recorder = HistoryRecorder::in_directory(&dir);
        assert_eq!(ids(&recorder), ["a"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The first held listen's append fails at its sync, the line written: the listen is kept in
    /// memory too, and neither a quit nor the end of the restore writes it a second time.
    #[test]
    fn a_held_listen_written_but_not_synced_is_counted_once() {
        for quits in [true, false] {
            let dir = scratch(&format!("held-unsynced-{quits}"));
            let mut recorder = HistoryRecorder::in_directory(&dir);
            recorder.hold();
            recorder.held_sync_fails = true;
            recorder.write(listen("a", 3_000), false, 3_000);
            assert_eq!(recorder.held.as_ref().map(Vec::len), Some(1));
            if quits {
                recorder.quit();
            } else {
                recorder.release();
            }
            drop(recorder);
            let recorder = HistoryRecorder::in_directory(&dir);
            assert_eq!(ids(&recorder), ["a"], "quits: {quits}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Makes `path` refuse appends, as long as what is returned lives: the file is made read-only
    /// (Unix), or held open by another handle that shares it for reading and removing only
    /// (Windows, where a read-only file could not be removed at the next start either).
    #[cfg(unix)]
    fn refuse_appends(path: &Path) -> Option<std::fs::File> {
        let mut readonly = std::fs::metadata(path).unwrap().permissions();
        readonly.set_readonly(true);
        std::fs::set_permissions(path, readonly).unwrap();
        None
    }

    #[cfg(windows)]
    fn refuse_appends(path: &Path) -> Option<std::fs::File> {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x1;
        const FILE_SHARE_DELETE: u32 = 0x4;
        let other = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .open(path)
            .unwrap();
        Some(other)
    }

    /// Quitting while the restore still runs, one held listen in memory only (its append failed)
    /// and the held file still refusing appends: the held file is not emptied into the log the
    /// restore is about to replace. Both listens are there after the restore and the next start.
    #[cfg(any(unix, windows))]
    #[test]
    fn a_quit_during_a_hold_with_a_listen_in_memory_leaves_the_held_file_alone() {
        let dir = scratch("held-quit-memory");
        let mut recorder = HistoryRecorder::in_directory(&dir);
        recorder.hold();
        recorder.write(listen("a", 3_000), false, 3_000);
        let held = dir.join(HELD_LISTENS_FILE);
        let refusing = refuse_appends(&held);
        recorder.write(listen("b", 4_000), false, 4_000);
        assert_eq!(recorder.held.as_ref().map(Vec::len), Some(1));
        recorder.quit();
        assert!(!dir.join("listening_history.log").exists());
        drop(refusing);
        restore_log(&dir, &(listen("restored", 2_000).serialize() + "\n"));
        drop(recorder);
        let recorder = HistoryRecorder::in_directory(&dir);
        assert_eq!(ids(&recorder), ["restored", "a", "b"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Neither held file takes the listen held in memory at the quit: it is written into the log
    /// as the last way left, and the held file, still not emptied into it, stays for the next start.
    #[cfg(any(unix, windows))]
    #[test]
    fn a_quit_whose_held_files_refuse_a_listen_writes_that_one_into_the_log() {
        let dir = scratch("held-quit-refused");
        let mut recorder = HistoryRecorder::in_directory(&dir);
        recorder.hold();
        recorder.write(listen("a", 3_000), false, 3_000);
        let held = dir.join(HELD_LISTENS_FILE);
        let refusing = refuse_appends(&held);
        std::fs::create_dir(dir.join(HELD_LISTENS_SPARE_FILE)).unwrap();
        recorder.write(listen("b", 4_000), false, 4_000);
        recorder.quit();
        assert_eq!(ids(&recorder), ["b"]);
        assert_eq!(
            std::fs::read_to_string(&held).unwrap(),
            listen("a", 3_000).serialize() + "\n"
        );
        drop(refusing);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A spare file left by a quit: its listens come after the held file's, one that is in both
    /// is added once, and both files go.
    #[test]
    fn the_spare_held_file_is_added_after_the_held_one() {
        let dir = scratch("held-spare");
        let (a, b) = (listen("a", 3_000), listen("b", 4_000));
        std::fs::write(dir.join(HELD_LISTENS_FILE), a.serialize() + "\n").unwrap();
        let spare = format!("{}\n{}\n", a.serialize(), b.serialize());
        std::fs::write(dir.join(HELD_LISTENS_SPARE_FILE), spare).unwrap();
        let recorder = HistoryRecorder::in_directory(&dir);
        assert_eq!(ids(&recorder), ["a", "b"]);
        assert_eq!(names_in(&dir), ["listening_history.log"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A data folder with something in every file "Clear history" clears, two damaged copies, and
    /// what it must not touch.
    fn full_folder(name: &str) -> (PathBuf, HistoryRecorder) {
        let dir = scratch(name);
        let mut recorder = HistoryRecorder::in_directory(&dir);
        recorder.write(listen("before", 1_000), false, 1_000);
        recorder.hold();
        recorder.write(listen("during", 3_000), false, 3_000);
        for (name, text) in [
            (HELD_LISTENS_SPARE_FILE, "spare\n"),
            (CHECKPOINT_FILE, "in progress\n"),
            (names::SMART_IMPRESSIONS, "impression\n"),
            (names::FAVORITE_TIMES, "ft1|61|100"),
            (names::FORYOU_IMPRESSIONS, "v1|61|hero|20000"),
            ("listening_history.log.bad", "damaged"),
            ("favorite_times.txt.bad.2", "damaged"),
            (names::FAVORITES, "61"),
            ("favorites.txt.bad", "hearts"),
            ("listening_history.log.bad.old", "mine"),
        ] {
            std::fs::write(dir.join(name), text).unwrap();
        }
        recorder.noted_on_disk = true;
        (dir, recorder)
    }

    /// What of the history (its files, their damaged copies, the note) still holds anything.
    fn left_of_history(dir: &Path) -> Vec<String> {
        names_in(dir)
            .into_iter()
            .filter(|name| std::fs::metadata(dir.join(name)).unwrap().len() > 0)
            .filter(|name| {
                ![
                    names::FAVORITES,
                    "favorites.txt.bad",
                    "listening_history.log.bad.old",
                ]
                .contains(&name.as_str())
            })
            .collect()
    }

    /// The power goes after each step of a clearing: the next start finishes it before anything
    /// reads the history, and touches nothing else; the next listens are recorded.
    #[test]
    fn a_clearing_cut_off_after_any_step_is_finished_at_the_next_start() {
        // 1 the note, 2 the log, 3 the held listens and the one in progress, 4 SMART's log, 5 the heart times, 6 the
        // offers, 7 and 8 the two copies; the note is still there after each.
        for step in 1..=8 {
            let (dir, mut recorder) = full_folder(&format!("forget-stop-{step}"));
            recorder.stops_after = Some(step);
            recorder.forget();
            drop(recorder);
            let left = left_of_history(&dir);
            assert!(left.contains(&clearing::MARKER_FILE.to_owned()), "{step}");
            assert_eq!(
                left.len(),
                11 - step - 2 * usize::from(step > 2),
                "{step}: {left:?}"
            );

            let mut recorder = HistoryRecorder::in_directory(&dir);
            assert_eq!(ids(&recorder), Vec::<String>::new(), "{step}");
            assert_eq!(left_of_history(&dir), Vec::<String>::new(), "{step}");
            assert_eq!(clearing::take_left(&dir), None, "nothing to tell");
            for (name, text) in [
                (names::FAVORITES, "61"),
                ("favorites.txt.bad", "hearts"),
                ("listening_history.log.bad.old", "mine"),
            ] {
                assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), text);
            }
            recorder.write(listen("after", 9_000), false, 9_000);
            drop(recorder);
            assert_eq!(ids(&HistoryRecorder::in_directory(&dir)), ["after"]);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// A whole clearing leaves no note and none of the damaged copies.
    #[test]
    fn clear_history_removes_the_damaged_copies_and_its_note() {
        let (dir, mut recorder) = full_folder("forget-copies");
        assert_eq!(recorder.forget(), ClearOutcome::Cleared);
        assert_eq!(left_of_history(&dir), Vec::<String>::new());
        assert!(!dir.join("listening_history.log.bad").exists());
        assert!(!dir.join("favorite_times.txt.bad.2").exists());
        assert!(dir.join("favorites.txt.bad").exists());
        assert!(dir.join("listening_history.log.bad.old").exists());
        assert!(!dir.join(clearing::MARKER_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A refused clearing takes its note back: the next start clears nothing the listener was
    /// told is still there.
    #[test]
    fn a_refused_clearing_leaves_no_note() {
        let dir = scratch("forget-refused-note");
        let mut recorder = HistoryRecorder::in_directory(&dir);
        let log = dir.join(names::LISTENING_HISTORY);
        std::fs::create_dir(&log).unwrap();
        std::fs::write(dir.join(names::FAVORITE_TIMES), "ft1|61|100").unwrap();
        assert_eq!(recorder.forget(), ClearOutcome::Refused);
        assert_eq!(
            names_in(&dir),
            [names::FAVORITE_TIMES, names::LISTENING_HISTORY]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An earlier version, which does not know the note, ran in between and recorded a listen
    /// into the old log: that listen stays, the old ones go.
    #[test]
    fn a_listen_recorded_before_the_clearing_is_finished_is_kept() {
        let (dir, mut recorder) = full_folder("forget-older-version");
        recorder.stops_after = Some(1);
        recorder.forget();
        drop(recorder);
        ListeningHistory::new(FileHistoryStore::in_directory(&dir))
            .record(listen("since", 5_000))
            .unwrap();
        assert_eq!(ids(&HistoryRecorder::in_directory(&dir)), ["since"]);
        assert_eq!(left_of_history(&dir), [names::LISTENING_HISTORY]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A backup restored after the clearing was cut off is never cleared by its note, not even
    /// when it brings back the very listens that were to go.
    #[test]
    fn a_restored_history_is_not_cleared_by_an_old_note() {
        for restored in ["before", "other"] {
            let (dir, mut recorder) = full_folder(&format!("forget-restored-{restored}"));
            recorder.stops_after = Some(1);
            recorder.forget();
            drop(recorder);
            restore_log(&dir, &(listen(restored, 1_000).serialize() + "\n"));
            let recorder = HistoryRecorder::in_directory(&dir);
            assert_eq!(ids(&recorder), [restored]);
            assert_eq!(left_of_history(&dir), [names::LISTENING_HISTORY]);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Makes `path` in `dir` neither removable nor emptiable (nor anything in `dir` removable, on
    /// Unix), until what is returned is dropped.
    #[cfg(unix)]
    struct Stuck(PathBuf);

    #[cfg(unix)]
    impl Drop for Stuck {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
        }
    }

    #[cfg(unix)]
    fn stick(dir: &Path, _path: &Path) -> Stuck {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        Stuck(dir.to_path_buf())
    }

    #[cfg(windows)]
    fn stick(_dir: &Path, path: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x1;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)
            .unwrap()
    }

    /// The next start cannot finish the clearing either: the note stays, the program records on,
    /// the window is told once, and the held listens that were to go do not get into the log.
    /// Once the file is free, the next write finishes it, and what was recorded meanwhile stays.
    #[cfg(any(unix, windows))]
    #[test]
    fn a_clearing_that_fails_again_at_the_next_start_is_finished_later() {
        let (dir, mut recorder) = full_folder("forget-fails-again");
        // Write-protected before the clearing: with its folder, it can then not even be emptied.
        let held = dir.join(HELD_LISTENS_FILE);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o444)).unwrap();
        }
        recorder.stops_after = Some(1);
        // Asked past the check of the held file, which would refuse it (it got stuck later).
        recorder.held_on_disk = false;
        recorder.forget();
        drop(recorder);

        let stuck = stick(&dir, &held);
        let mut recorder = HistoryRecorder::in_directory(&dir);
        assert_eq!(ids(&recorder), Vec::<String>::new(), "the log could go");
        assert_eq!(
            clearing::take_left(&dir),
            Some(clearing::LeftClearing::Unfinished)
        );
        assert_eq!(clearing::take_left(&dir), None, "told once");
        recorder.write(listen("meanwhile", 5_000), false, 5_000);
        assert_eq!(ids(&recorder), ["meanwhile"]);
        assert!(dir.join(clearing::MARKER_FILE).exists());
        assert!(held.exists());
        assert_eq!(clearing::take_left(&dir), None, "not at each write");

        drop(stuck);
        recorder.write(listen("after", 6_000), false, 6_000);
        assert_eq!(ids(&recorder), ["meanwhile", "after"]);
        assert_eq!(left_of_history(&dir), [names::LISTENING_HISTORY]);
        assert_eq!(
            clearing::take_left(&dir),
            Some(clearing::LeftClearing::Finished)
        );
        drop(recorder);
        let recorder = HistoryRecorder::in_directory(&dir);
        assert_eq!(ids(&recorder), ["meanwhile", "after"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A folder that takes no changes, or a damaged copy that cannot be removed: the clearing is
    /// refused before anything is touched.
    #[cfg(any(unix, windows))]
    #[test]
    fn a_damaged_copy_that_cannot_be_removed_refuses_the_clearing() {
        let (dir, mut recorder) = full_folder("forget-copy-stuck");
        let before = left_of_history(&dir);
        let stuck = stick(&dir, &dir.join("favorite_times.txt.bad.2"));
        assert_eq!(recorder.forget(), ClearOutcome::Refused);
        drop(stuck);
        assert_eq!(left_of_history(&dir), before);
        assert_eq!(recorder.forget(), ClearOutcome::Cleared);
        assert_eq!(left_of_history(&dir), Vec::<String>::new());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
