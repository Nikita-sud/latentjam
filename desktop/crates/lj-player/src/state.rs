// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What the player is asked to do and what it shows.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use lj_audio::{OutputChoice, OutputDevice};
use lj_core::{MediaButton, Track};
use lj_dsp::EqSettings;
use lj_history::types::PickSurface;
use lj_playback::model::{RepeatMode, ShuffleMode, TrackDescriptor, TrackId};
use lj_playback::sleep_timer::SleepTimerState;

use lj_playback::adaptive_crossfade::TransitionFit;

use crate::loudness::NormalizationStatus;
use crate::queue_row::QueueRow;
use crate::smart::SmartAnswer;
use crate::source::QueueSource;

/// A request to the player. Rows are indices into the queue as [`PlayerState::queue`] shows it.
#[derive(Clone, Debug)]
pub enum Command {
    /// Plays `tracks` from row `index` (`play`, PlaybackController.ios.kt:853): with shuffle on,
    /// that track first and the rest shuffled; in SMART, that track alone, SMART adding the rest.
    PlayTracks {
        tracks: Vec<TrackDescriptor>,
        index: usize,
    },
    /// As [`Command::PlayTracks`], except that in SMART the rows keep their order and SMART
    /// continues after the last one (`playInOrder`): a For You mix.
    PlayInOrder {
        tracks: Vec<TrackDescriptor>,
        index: usize,
    },
    /// A start that planned its queue first (`playPlannedFrom`, ForYouPlayback.kt): `tracks` from
    /// row `index` as [`Command::PlayTracks`] plays them, each SMART row carrying its place in
    /// the plan (`positions`), then on from `resume_at_ms` when it is an unfinished track's.
    /// Ignored when the listener started other music since `user_starts` was read (the plan took
    /// seconds; what they picked meanwhile is the newer wish): `None` plays in any case.
    ///
    /// `smart_mode`: the start says SMART ("SMART from here" on a Map region), so it plays in
    /// SMART mode, as every other "SMART from here" does, and the plan stays the queue (SMART
    /// tops it up after its last row) instead of being planned again. The mode changes only when
    /// the start plays.
    PlayPlanned {
        tracks: Vec<TrackDescriptor>,
        index: usize,
        positions: HashMap<TrackId, i32>,
        resume_at_ms: Option<i64>,
        unless_started_since: Option<u64>,
        smart_mode: bool,
    },
    /// SMART's continuation after a For You row (`appendSmartPlan`): appended only to the queue
    /// that row started (exactly the rows of `row`, any order) and not under repeat all, where
    /// the row itself loops. Each appended track carries its place in the plan.
    AppendSmartPlan {
        tracks: Vec<TrackDescriptor>,
        positions: HashMap<TrackId, i32>,
        row: Vec<TrackId>,
    },
    /// The next start the listener asks for (a played list, a planned start, opened files) comes
    /// from here: the queue's listens log it as their parent ([`QueueSource::parent_collection_id`]),
    /// whatever is queued or added by SMART later. A start without one logs no parent.
    /// `surface` is where the listener picked it, for the picked track's own listen
    /// (`PersonalSignals.pick`).
    NextStartFrom {
        source: Option<QueueSource>,
        surface: Option<PickSurface>,
    },
    /// Plays files opened from outside (the command line, Finder): they replace the queue, and a
    /// file the library does not hold plays as a temporary track (no history, not added).
    OpenFiles(Vec<PathBuf>),
    /// The library's tracks, so an opened file it holds plays as itself.
    SetLibrary(Arc<[Track]>),
    /// The file opened from outside at `from` is in the library now as `to` (a copy of it): its
    /// temporary track becomes that library track as soon as the library holds it.
    FileAdded {
        from: PathBuf,
        to: PathBuf,
    },
    PlayAt(QueueRow),
    Toggle,
    Play,
    Pause,
    Next,
    Previous,
    SeekTo(i64),
    /// The panel's and the keyboard's Stop: a pause that ends the listen at once. The song and
    /// its place stay, and Play goes on from there.
    Stop,
    SetRepeat(RepeatMode),
    /// Off → all → one → off.
    CycleRepeat,
    /// Shuffle on (`ShuffleMode::On`) or off (`ShuffleMode::Off`).
    SetShuffle(bool),
    /// The system media controls' shuffle switch: on, or off. SMART is shown there as shuffled,
    /// so on leaves SMART as it is; off ends any shuffle.
    SetShuffled(bool),
    /// The mode button: off → shuffle → SMART → off, SMART left out while it is not available
    /// (`cycleShuffleMode`).
    ToggleShuffle,
    /// A mode asked for by name; SMART becomes plain order while it is not available
    /// (`setShuffleMode`).
    SetShuffleMode(ShuffleMode),
    /// Whether SMART can be a mode ("Use SMART" in Settings, and an engine to plan with). Off, a
    /// SMART queue goes on in plain order with what it holds (`setSmartAvailable`).
    SetSmartAvailable(bool),
    /// How many tracks SMART keeps ahead of the playing one (`setSmartQueueLength`).
    SetSmartQueueLength(i32),
    /// The tracks SMART may recommend (the library less hidden and excluded tracks): SMART rows
    /// ahead that left it go (`setSmartLibrary`).
    SetSmartLibrary(Arc<HashSet<TrackId>>),
    /// A SMART setting changed (artist variety, a playlist marked "keep together"): the SMART rows
    /// ahead are planned again (`invalidateSmartFuture`).
    InvalidateSmartFuture,
    /// SMART can now plan from the sound of this song, which its plan was made without: as
    /// [`InvalidateSmartFuture`](Self::InvalidateSmartFuture) when SMART's rows ahead follow it (it
    /// plays, or is the last of a curated start), else nothing.
    ReplanSmartFrom(TrackId),
    /// SMART's answer to the player's request.
    SmartAnswer(SmartAnswer),
    /// 0..=1.
    SetVolume(f32),
    SetCrossfadeSeconds(i32),
    /// "Volume normalization" (`normalizeVolume`, off by default): loud tracks are turned down
    /// toward one level, measured as they come to play.
    SetNormalizeVolume(bool),
    /// "Smart crossfade" (`adaptiveCrossfade`, off by default): the crossfade slider becomes the
    /// longest blend, and SMART shortens a seam across a change of sound or pace.
    SetAdaptiveCrossfade(bool),
    /// SMART's fit of the seam `outgoing` → `incoming`, read in the background
    /// ([`crate::SmartPlanner::transition_fits`]); `None` when the pair cannot be read.
    TransitionFit {
        outgoing: TrackId,
        incoming: TrackId,
        fit: Option<TransitionFit>,
    },
    /// Moves row `from` so it ends up at `to` of the queue the listener saw.
    MoveQueueItem {
        from: QueueRow,
        to: usize,
    },
    RemoveQueueItem(QueueRow),
    /// Every row of these tracks leaves the queue: their files were deleted (`retainQueue`,
    /// PlaybackController.kt:412). The playing one goes last, as if it ended: what plays next is
    /// none of them.
    RemoveTracks(HashSet<TrackId>),
    /// A scan of the library ended, having found `found` (the hidden ones too): the rows whose
    /// files it saw to be gone leave the queue (`queueRetentionIds`, QueueReconciliation.kt). A
    /// drive unplugged or a folder taken off the list proves nothing, and its rows stay.
    Rescanned {
        found: Arc<[lj_core::Track]>,
        reach: Arc<lj_core::ScanReach>,
    },
    /// Puts the tracks right behind the playing one, in their order.
    PlayNext(Vec<TrackDescriptor>),
    /// Puts the tracks at the end of the queue.
    AddToQueue(Vec<TrackDescriptor>),
    /// These files were written anew (their tags saved): what the player has open of them, the
    /// playing song or the one after it, is opened again where it is (`rereadFiles`,
    /// PlaybackController.kt).
    Reread(Vec<PathBuf>),
    /// The equalizer's curve and the output level of the output in use.
    SetEqualizer(EqSettings),
    /// The equalizer's curve only (on or off, the bands, the bass); the output level in it is
    /// left as it is. The level is the output's own: [`Command::SetOutputLevel`].
    SetEqualizerCurve(EqSettings),
    /// The output level (millibels, -3000..=0) of the output in use, kept for that output
    /// (`EqualizerController.setPreamp`). With `route`, only while that output
    /// ([`PlayerState::output_route`]) is still the one in use: a level asked for one output
    /// never lands on the next.
    SetOutputLevel {
        millibels: i32,
        route: Option<String>,
    },
    /// Folds the output levels of a backup into the player's: per output the lower of the two,
    /// so a restore never makes one louder.
    RestoreOutputLevels(String),
    /// Where the music goes: the system default, or a device (the system default standing in
    /// while it is not there). Kept across restarts; a playing track goes on in its place.
    SetOutputDevice(OutputChoice),
    SleepTimer(SleepRequest),
    /// "Remember searches" in Settings: off, a search the queue was started from is not saved with
    /// it.
    SetRememberSearches(bool),
    /// The privacy switch for the listening history: off, no listen is written (the one in
    /// progress is dropped); on again, recording starts with the next play.
    SetHistoryEnabled(bool),
    /// Empties the listening history, and keeps the listen in progress out of the emptied log.
    /// The number is the asker's own for this request: it comes back with what became of it in
    /// [`PlayerState::history_clearing`].
    ClearHistory(u64),
    /// A local backup restore rewrites the history: `true` keeps the listens that finish back
    /// from the log; `false` reads the log again and writes them.
    HoldHistory(bool),
    /// A button of the system's media controls.
    Media(MediaButton),
    /// Saves, writes the listen in progress, stops the sound and ends the player thread.
    Shutdown,
    /// News for the player from another thread (the device, a loudness scan, a cover read): the
    /// player thread ticks to take it in. Asks nothing of the player itself.
    #[doc(hidden)]
    Wake,
}

/// What became of the last [`Command::ClearHistory`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryClearing {
    /// The number the request carried.
    pub request: u64,
    pub outcome: ClearOutcome,
}

/// How far a "Clear history" went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClearOutcome {
    /// The log and everything "Clear history" promises (the listens a restore holds, SMART's
    /// impression log, the heart times, the For You offers) are gone.
    Cleared,
    /// Nothing was cleared (a file of the history was busy, or the log could not be read or
    /// removed): it is all still there.
    Refused,
    /// The log was emptied, but something that goes with it could not be (it stays on disk;
    /// asking again clears it).
    Partly,
}

/// What [`PlayerState::last_error`] is about, for the window to put it in plain words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerErrorKind {
    /// No sound device could be opened, or the one in use went away.
    Device,
    /// A file could not be opened or played.
    File,
}

/// How [`PlayerState::last_error`] begins when it is about the sound device.
pub const DEVICE_ERROR: &str = "Sound device";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SleepRequest {
    Minutes(i32),
    EndOfTrack,
    Cancel,
}

/// A file that would not play.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailedFile {
    /// Its song's title, or the file's name.
    pub title: String,
    /// The file was read, but nothing here plays its format; else it could not be read.
    pub unsupported: bool,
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
    /// Which queue `queue` is, for [`PlayerState::queue_row`].
    pub queue_version: u64,
    /// -1: no row.
    pub queue_index: i32,
    /// What the queue was started from ("Playing from"), when that is known; it comes back with
    /// the queue after a restart.
    pub source: Option<Arc<QueueSource>>,
    pub repeat: RepeatMode,
    pub shuffle_mode: ShuffleMode,
    /// SMART can be chosen as a mode.
    pub smart_available: bool,
    /// SMART is choosing the next track and nothing is queued after the playing one.
    pub smart_planning: bool,
    /// Rows SMART added only to keep the music going, not as recommendations
    /// (`smartContinuationIds`); the queue labels them.
    pub smart_continuations: Arc<[TrackId]>,
    pub volume: f32,
    pub crossfade_seconds: i32,
    pub normalize_volume: bool,
    /// Where normalization stands for the playing track.
    pub normalization: NormalizationStatus,
    pub adaptive_crossfade: bool,
    /// The equalizer; its `preamp` is the output level of the output in use.
    pub equalizer: EqSettings,
    /// The rate the equalizer works at (Hz): the open sound device's. `None` before it opens.
    pub stream_rate: Option<u32>,
    /// Where the listener wants the music to go.
    pub output_choice: OutputChoice,
    /// The device the music goes to now (`None` before the device first opens, and for an
    /// output that is no sound device).
    pub output_device: Option<OutputDevice>,
    /// The chosen device was not there at the last open: the system default plays instead.
    pub output_fell_back: bool,
    /// The output the level belongs to (`EqualizerPreampRoutes.keyFor`), for
    /// [`Command::SetOutputLevel`].
    pub output_route: String,
    /// The level of every output met, as the saved file holds them ([`crate::levels`] reads it).
    pub output_levels: Option<Arc<str>>,
    pub sleep_timer: SleepTimerState,
    /// The last thing that went wrong (a file that would not play, the sound device), for the
    /// window to show ([`PlayerState::last_error_kind`] says which). A file's stays while the queue
    /// moves on by itself, and is cleared when the listener starts something; the sound device's
    /// is cleared when a device opens.
    pub last_error: Option<String>,
    /// The file `last_error` last told of, for the window to name; `None` while it is about the
    /// sound device or nothing.
    pub failed_file: Option<FailedFile>,
    /// Counts the files that failed: it moves on when `last_error` tells of a new failure, also
    /// one in the very same words (a broken file reached again as the queue goes round, once
    /// another file has played).
    pub file_failures: u64,
    /// How many songs failed when `last_error` last told of a file: that one, and those before it
    /// since another one played.
    pub failed_songs: usize,
    /// Counts the starts the listener asked for (a tapped track, a played list, a planned
    /// start, opened files, a queue row): a start that plans first reads it when tapped and
    /// stands down if it moved (`LaterStartWatch`).
    pub user_starts: u64,
    /// The number of the play under way: another one each time a song begins, also the same song
    /// again (Repeat one). `None` until the song in `track` is heard.
    pub play_number: Option<i64>,
    /// The last "Clear history" the player carried out, and whether it cleared: `None` before
    /// the first.
    pub history_clearing: Option<HistoryClearing>,
}

impl PlayerState {
    /// Row `row` of this queue, for a command about it.
    pub fn queue_row(&self, row: usize) -> QueueRow {
        QueueRow {
            row,
            seen: Some((self.queue.clone(), self.queue_version)),
        }
    }

    /// What [`last_error`](Self::last_error) is about: the sound device when it begins with
    /// [`DEVICE_ERROR`], else a file (one that would not play, or opened files that failed).
    pub fn last_error_kind(&self) -> Option<PlayerErrorKind> {
        let error = self.last_error.as_deref()?;
        Some(if error.starts_with(DEVICE_ERROR) {
            PlayerErrorKind::Device
        } else {
            PlayerErrorKind::File
        })
    }
}

impl Default for PlayerState {
    fn default() -> Self {
        PlayerState {
            track: None,
            playing: false,
            position_ms: 0,
            duration_ms: 0,
            queue: Arc::from(Vec::new()),
            queue_version: 0,
            queue_index: -1,
            source: None,
            repeat: RepeatMode::Off,
            shuffle_mode: ShuffleMode::Off,
            smart_available: false,
            smart_planning: false,
            smart_continuations: Arc::from(Vec::new()),
            volume: 1.0,
            crossfade_seconds: 0,
            normalize_volume: false,
            normalization: NormalizationStatus::default(),
            adaptive_crossfade: false,
            equalizer: EqSettings::default(),
            stream_rate: None,
            output_choice: OutputChoice::SystemDefault,
            output_device: None,
            output_fell_back: false,
            output_route: lj_playback::preamp_routes::EqualizerPreampRoutes::DEFAULT_KEY
                .to_string(),
            output_levels: None,
            sleep_timer: SleepTimerState::Off,
            last_error: None,
            failed_file: None,
            file_failures: 0,
            failed_songs: 0,
            user_starts: 0,
            play_number: None,
            history_clearing: None,
        }
    }
}
