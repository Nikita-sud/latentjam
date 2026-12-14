// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The listening history, fed from the player's states as the phone feeds it
//! (`launchPlaybackHistoryRecorder`, PlaybackHistoryRecorder.kt): every state goes to the
//! [`HistorySessionTracker`] with the time read when the state was made; a finished listen is
//! written to the log. A temporary track (a file opened from outside the library) reads as
//! nothing playing. A pause that holds for a second ends the sitting (`PAUSE_SETTLE_MS`), as on the
//! phone when the app is not on screen, and so do Stop and quitting.

use std::path::Path;

use lj_history::files::FileHistoryStore;
use lj_history::types::{ListenEvent, ListenStart};
use lj_history::{HistorySessionTracker, ListenStartSignal, ListeningHistory, Snapshot};
use lj_playback::model::{PlaybackStart, StartCause, TrackId};
use lj_playback::temporary::is_temporary_track_id;

/// A pause taken back within this is not the end of a sitting (PlaybackHistoryRecorder.kt:334).
pub const PAUSE_SETTLE_MS: i64 = 1_000;

/// What the history needs of one player state.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryView {
    pub track_id: Option<TrackId>,
    pub position_ms: i64,
    pub duration_ms: i64,
    pub playing: bool,
    pub start: Option<PlaybackStart>,
    /// "OFF" or "ON" (the phone writes its shuffle mode's name).
    pub shuffle_mode: &'static str,
}

/// Turns player states into listens and writes them.
pub struct HistoryRecorder {
    tracker: HistorySessionTracker,
    history: ListeningHistory<FileHistoryStore>,
    paused_since: Option<i64>,
    settled: bool,
    last: Option<HistoryView>,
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
    pub fn in_directory(data_dir: &Path) -> HistoryRecorder {
        HistoryRecorder {
            tracker: HistorySessionTracker::default(),
            history: ListeningHistory::new(FileHistoryStore::in_directory(data_dir)),
            paused_since: None,
            settled: false,
            last: None,
        }
    }

    /// The log (tests read it back).
    pub fn history(&self) -> &ListeningHistory<FileHistoryStore> {
        &self.history
    }

    /// One player state, at `now_ms`. Equal states in a row are one.
    pub fn on_state(&mut self, view: &HistoryView, now_ms: i64) {
        if self.last.as_ref() == Some(view) {
            return;
        }
        self.last = Some(view.clone());
        if view.playing {
            self.paused_since = None;
            self.settled = false;
        } else if self.paused_since.is_none() {
            self.paused_since = Some(now_ms);
        }
        let track = view
            .track_id
            .as_ref()
            .filter(|id| !is_temporary_track_id(&id.0))
            .map(|id| lj_history::types::TrackId::new(&id.0));
        let signal = view.start.as_ref().map(|s| {
            ListenStartSignal::new(
                s.sequence,
                lj_history::types::TrackId::new(&s.track_id.0),
                listen_start(s.cause),
            )
        });
        let mut snapshot = Snapshot::new(
            track.as_ref(),
            view.position_ms,
            view.duration_ms,
            Some(view.shuffle_mode),
            now_ms,
        )
        .playing(view.playing);
        if let Some(signal) = signal.as_ref() {
            snapshot = snapshot.start(signal);
        }
        if let Some(event) = self.tracker.on_snapshot(&snapshot) {
            self.write(event);
        }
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
        if let Some(event) = self.tracker.flush(Some(now_ms)) {
            self.write(event);
        }
    }

    fn write(&mut self, event: ListenEvent) {
        // As on the phone, a failed write costs this listen only; recording goes on.
        if let Err(e) = self.history.record(event) {
            eprintln!("[history] a listen could not be written: {e}");
        }
    }
}
