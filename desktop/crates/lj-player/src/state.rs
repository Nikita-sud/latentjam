// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What the player is asked to do and what it shows.

use std::path::PathBuf;
use std::sync::Arc;

use lj_core::{MediaButton, Track};
use lj_dsp::EqSettings;
use lj_playback::model::{RepeatMode, TrackDescriptor};
use lj_playback::sleep_timer::SleepTimerState;

/// A request to the player. Rows are indices into the queue as [`PlayerState::queue`] shows it.
#[derive(Clone, Debug)]
pub enum Command {
    /// Plays `tracks` from row `index` (with shuffle on, that track first and the rest shuffled).
    PlayTracks {
        tracks: Vec<TrackDescriptor>,
        index: usize,
    },
    /// Plays files opened from outside (the command line, Finder): they replace the queue, and a
    /// file the library does not hold plays as a temporary track (no history, not added).
    OpenFiles(Vec<PathBuf>),
    /// The library's tracks, so an opened file it holds plays as itself.
    SetLibrary(Arc<[Track]>),
    PlayAt(usize),
    Toggle,
    Play,
    Pause,
    Next,
    Previous,
    SeekTo(i64),
    Stop,
    SetRepeat(RepeatMode),
    /// Off → all → one → off.
    CycleRepeat,
    SetShuffle(bool),
    ToggleShuffle,
    /// 0..=1.
    SetVolume(f32),
    SetCrossfadeSeconds(i32),
    /// Moves row `from` so it ends up at `to`.
    MoveQueueItem {
        from: usize,
        to: usize,
    },
    RemoveQueueItem(usize),
    PlayNext(TrackDescriptor),
    AddToQueue(TrackDescriptor),
    SetEqualizer(EqSettings),
    SleepTimer(SleepRequest),
    /// The privacy switch for the listening history: off, no listen is written (the one in
    /// progress is dropped); on again, recording starts with the next play.
    SetHistoryEnabled(bool),
    /// Empties the listening history, and keeps the listen in progress out of the emptied log.
    ClearHistory,
    /// A button of the system's media controls.
    Media(MediaButton),
    /// Saves, writes the listen in progress, stops the sound and ends the player thread.
    Shutdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SleepRequest {
    Minutes(i32),
    EndOfTrack,
    Cancel,
}

/// What the window shows.
#[derive(Clone, Debug)]
pub struct PlayerState {
    pub track: Option<TrackDescriptor>,
    pub playing: bool,
    pub position_ms: i64,
    pub duration_ms: i64,
    /// Shared: a new one only when the queue changed.
    pub queue: Arc<[TrackDescriptor]>,
    /// -1: no row.
    pub queue_index: i32,
    pub repeat: RepeatMode,
    pub shuffle: bool,
    pub volume: f32,
    pub crossfade_seconds: i32,
    pub equalizer: EqSettings,
    pub sleep_timer: SleepTimerState,
    /// The last thing that went wrong (a file that would not play, the sound device), for the
    /// window to show. Cleared when a track starts.
    pub last_error: Option<String>,
}

impl Default for PlayerState {
    fn default() -> Self {
        PlayerState {
            track: None,
            playing: false,
            position_ms: 0,
            duration_ms: 0,
            queue: Arc::from(Vec::new()),
            queue_index: -1,
            repeat: RepeatMode::Off,
            shuffle: false,
            volume: 1.0,
            crossfade_seconds: 0,
            equalizer: EqSettings::default(),
            sleep_timer: SleepTimerState::Off,
            last_error: None,
        }
    }
}
