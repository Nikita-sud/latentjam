// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The player, synchronous: commands in, [`PlayerCore::tick`] to move time on, states out. The
//! [`Player`](crate::Player) runs it on a thread of its own; tests drive it directly.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use lj_audio::{OutputChoice, OutputDevice, OutputSelection};
use lj_core::{
    pathcodec, track_key, AudioOutput, DecoderFactory, MediaButton, MediaControls, OutputEvent,
    PcmFormat, TagReader, Track, Wake,
};
use lj_dsp::EqSettings;
use lj_history::types::PickSurface;
use lj_playback::adaptive_crossfade::{NoTransitionFits, TransitionFitSource};
use lj_playback::crossfade::sanitize_crossfade_seconds;
use lj_playback::equalizer::EqualizerOutputKind;
use lj_playback::model::{
    NowPlaying, PlaybackFailure, RepeatMode, StartCause, TrackDescriptor, TrackId,
};
use lj_playback::preamp_routes::{EqualizerPreampRoutes, PreampRouteTable};
use lj_playback::queue_refresh::refreshed_tracks;
use lj_playback::queue_transitions::{
    previous_playback_queue_index, row_after_removing_current, source_order_keeping_current,
    source_queue_after_manual_inserts, source_queue_after_visible_reorder, SourceQueueInsertion,
};
use lj_playback::random::{shuffle, KotlinRandom};
use lj_playback::session::{Place, PlaybackSession, SessionConfig};
use lj_playback::sleep_timer::{SleepTimerController, SleepTimerHost, SleepTimerState};
use lj_playback::starts::{moved_toward_playhead, PlaybackStartLedger};
use lj_playback::temporary::{is_temporary_track_id, temporary_track_id};
use lj_playback::ShuffleMode;

use crate::history::{HistoryRecorder, HistoryView};
use crate::loudness::Normalizer;
use crate::opener::{probe_format, AppOpener};
use crate::persist::{
    self, repeat_from_name, repeat_name, resume_position_ms, shuffle_mode_name, SavedPlayback,
};
use crate::queue_row::{entry_now, place_now, QueueRow};
use crate::smart::SmartPlanner;
use crate::source::QueueSource;
use crate::state::{Command, FailedFile, PlayerState, SleepRequest};

mod smart_mode;
use smart_mode::SmartQueue;

/// The track, its row, the queue's length, repeat, mode and volume (as bits).
type MediaDetailsKey = (Option<TrackId>, i32, usize, RepeatMode, ShuffleMode, u32);

/// Milliseconds since the Unix epoch.
pub type Clock = Box<dyn FnMut() -> i64 + Send>;

/// A function told of every new state.
pub type Listener = Box<dyn FnMut(&PlayerState) + Send>;

/// The output stream is paused after the session has been silent this long, so a paused player
/// costs no CPU.
const QUIET_MS: i64 = 500;
/// Told to pause, the session is silent well within this; a stream that no longer runs (its
/// device died) never says so.
const STOPPING_MS: i64 = 2_000;
/// How often the player ticks while something may happen at any moment: a track's end or a change
/// close by, a fade, the half second of quiet before the stream pauses.
const BUSY_TICK_MS: i64 = 20;
/// How often at least while a track just plays along: the decoders' rings hold
/// [`PlayerConfig::ring_seconds`] and are filled up again at each tick, so of two seconds ahead
/// no more than an eighth is ever used up between two.
const STEADY_TICK_MS: i64 = 250;
/// A crossfade is waited for from this long before it with [`BUSY_TICK_MS`]: the position read
/// is that of the device's last period, which may be long (a wireless output's: 100 ms).
const SEAM_AHEAD_MS: i64 = 200;
/// A state that differs only in its position is published this often (the phone's ticker,
/// PlaybackHistoryRecorder.kt: "~2×/s").
const POSITION_PUBLISH_MS: i64 = 500;
/// The system's media panel is told the position at most this often (it extrapolates between).
const MEDIA_PUBLISH_MS: i64 = 1_000;
/// A position this far from where the panel's own clock has it by now is a jump (a seek), told
/// without waiting for [`MEDIA_PUBLISH_MS`]. At rest that clock stands still, and any other
/// position is one.
const MEDIA_JUMP_MS: i64 = 1_000;
/// Jumps are told at most this often: a dragged scrubber or a held arrow makes many.
const MEDIA_JUMP_GAP_MS: i64 = 100;
/// The lowest rate the output is asked for: a compact disc's.
const MUSIC_RATE: u32 = 44_100;

/// After the device failed to open, the next try waits this long.
const DEVICE_RETRY_MS: i64 = 2_000;
/// A setting (the volume, the equalizer, ...) is written once it has not changed for this long:
/// each write holds the whole queue, and a slider dragged across changes many times a second.
const SETTINGS_REST_MS: i64 = 1_000;
/// After a failed write of the saved state (a full or read-only disk) the next try waits this
/// long: the place moves unsaved for as long while playing anyway (`resume_position_ms`).
/// At rest every command's state tries, and quitting does.
const SAVE_RETRY_MS: i64 = 10_000;

/// How the player is built.
#[derive(Clone, Debug)]
pub struct PlayerConfig {
    /// Where the saved queue and the listening history live; `None` writes nothing.
    pub data_dir: Option<PathBuf>,
    /// Another copy of the program may be using `data_dir` (it could not be locked): the listen
    /// in progress is neither noted there nor taken up from there.
    pub data_dir_is_shared: bool,
    /// The format asked of the device before any track tells a better one.
    pub preferred_format: PcmFormat,
    pub max_block_frames: usize,
    pub equalizer: bool,
    /// Decoded audio kept ahead per open track.
    pub ring_seconds: u32,
    /// The shuffle's seed; `None`: from the clock.
    pub shuffle_seed: Option<i64>,
}

impl Default for PlayerConfig {
    fn default() -> Self {
        PlayerConfig {
            data_dir: None,
            data_dir_is_shared: false,
            preferred_format: PcmFormat {
                sample_rate: 48_000,
                channels: 2,
            },
            max_block_frames: 4096,
            equalizer: true,
            ring_seconds: 2,
            shuffle_seed: None,
        }
    }
}

/// A queue waiting for the session (restored at launch, or carried over a device change).
struct Pending {
    queue: Vec<TrackDescriptor>,
    place: Place,
    play: bool,
    ledger: Option<PlaybackStartLedger>,
}

/// The state of a player whose queue waits for its session.
fn waiting(p: &Pending, repeat_mode: RepeatMode) -> NowPlaying {
    let track = p.queue.get(p.place.row).cloned();
    let known = track.as_ref().and_then(|t| t.duration_ms);
    NowPlaying {
        track,
        repeat_mode,
        position_ms: p.place.position_ms,
        duration_ms: p.place.duration_ms.or(known).unwrap_or(0),
        queue_index: p.place.row as i32,
        playback_start: p.ledger.as_ref().and_then(|l| l.current().cloned()),
        paused_at_item_end: p.place.over,
        ..NowPlaying::new(false)
    }
}

/// The queue and its row as they are now, lent.
fn queue_of<'a>(
    session: &'a Option<PlaybackSession<AppOpener>>,
    pending: &'a Option<Pending>,
) -> (&'a [TrackDescriptor], i32) {
    match (session, pending) {
        (Some(s), _) => (s.queue(), s.index()),
        (None, Some(p)) => (p.queue.as_slice(), p.place.row as i32),
        (None, None) => (&[], -1),
    }
}

#[derive(Default)]
struct SleepHost {
    pause: bool,
    finishing: Option<bool>,
}

impl SleepTimerHost for SleepHost {
    fn pause(&mut self) {
        self.pause = true;
    }
    fn set_finishing_current_track(&mut self, finishing: bool) {
        self.finishing = Some(finishing);
    }
}

/// What the saved file holds besides the place, compared before a write: equal keys, nothing to
/// write.
#[derive(Clone, Debug, PartialEq)]
struct SaveKey {
    queue_generation: u64,
    repeat: RepeatMode,
    mode: ShuffleMode,
    volume: f32,
    crossfade: i32,
    normalize: bool,
    adaptive: bool,
    equalizer: EqSettings,
    output_device: String,
    output_levels: Option<Arc<str>>,
    source: Option<QueueSource>,
}

/// What is on the disk of the saved state (`persist`), and what waits to go there.
#[derive(Default)]
struct Saved {
    /// `playback.json` as last read or written: its content but the place, its place and its
    /// stamp (empty: none a place file could name, so the next write is a whole one).
    key: Option<SaveKey>,
    /// `None`: there is no such file yet, or it could not be read.
    whole_place: Option<(i32, i64)>,
    stamp: String,
    /// The place the next start would find, from either file.
    place: (i32, i64),
    /// Settings that changed and since when they have rested ([`SETTINGS_REST_MS`]).
    resting: Option<(SaveKey, i64)>,
    /// When a write last failed ([`SAVE_RETRY_MS`]).
    failed_at: Option<i64>,
}

type LoadLevels = Box<dyn FnMut() -> Option<String> + Send>;
type SaveLevels = Box<dyn FnMut(&str) + Send>;

/// The output level of each output (the phone's `PreampRouteTable`), kept in the saved file.
struct OutputLevels {
    table: PreampRouteTable<LoadLevels, SaveLevels>,
    /// What the table last wrote, or what the saved file held: the text the table reads.
    text: Arc<Mutex<Option<Arc<str>>>>,
}

impl OutputLevels {
    fn new() -> OutputLevels {
        let text: Arc<Mutex<Option<Arc<str>>>> = Arc::new(Mutex::new(None));
        let (load, save) = (text.clone(), text.clone());
        OutputLevels {
            table: PreampRouteTable::new(
                Box::new(move || {
                    let text = load.lock().unwrap_or_else(PoisonError::into_inner);
                    text.as_deref().map(String::from)
                }),
                Box::new(move |encoded: &str| {
                    *save.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::from(encoded));
                }),
            ),
            text,
        }
    }

    /// The saved table, read again.
    fn restore(&mut self, saved: Option<String>) {
        *self.text.lock().unwrap_or_else(PoisonError::into_inner) = saved.map(Arc::from);
        self.table.reload();
    }

    /// The table's text as it is to be saved.
    fn text(&self) -> Option<Arc<str>> {
        self.text
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The phone's kind of output for a device (the kinds carry the phone's names).
fn route_kind(device: &OutputDevice) -> Option<EqualizerOutputKind> {
    EqualizerOutputKind::ENTRIES
        .into_iter()
        .find(|k| k.name() == device.kind.name())
}

/// A level from the table as the equalizer takes it.
fn level_in_range(millibels: i32) -> i32 {
    millibels.clamp(
        lj_dsp::equalizer::PREAMP_RANGE.0,
        lj_dsp::equalizer::PREAMP_RANGE.1,
    )
}

pub struct PlayerCore {
    config: PlayerConfig,
    factory: Arc<dyn DecoderFactory + Sync>,
    tags: Option<Arc<dyn TagReader>>,
    output: Box<dyn AudioOutput>,
    session: Option<PlaybackSession<AppOpener>>,
    format: Option<PcmFormat>,
    output_paused: bool,
    quiet_since: Option<i64>,
    /// Since when the session, no longer playing, still sounds.
    stopping_since: Option<i64>,
    retry_at: Option<i64>,
    pending: Option<Pending>,
    /// The count of starts while neither a session nor a waiting queue holds it: the listening
    /// log knows them by number for the whole run.
    kept_ledger: Option<PlaybackStartLedger>,
    repeat: RepeatMode,
    /// Off, shuffle or SMART.
    mode: ShuffleMode,
    smart: SmartQueue,
    planner: Option<Box<dyn SmartPlanner>>,
    volume: f32,
    crossfade_seconds: i32,
    /// Smart crossfade (the session sizes seams by SMART's fit).
    adaptive_crossfade: bool,
    /// Volume normalization: what is measured, and the gains it gives.
    normalizer: Normalizer,
    /// The session holds the normalizer's gains as they are now.
    volumes_sent: bool,
    equalizer: EqSettings,
    source_queue: Vec<TrackDescriptor>,
    /// The restored queue came from a list too long to save: `source_queue` stands in for it
    /// until the library is there to take it from.
    source_left_out: bool,
    /// The playing track when its file is gone: it plays to its end, then leaves the queue.
    gone_playing: Option<TrackId>,
    random: KotlinRandom,
    library: Arc<[Track]>,
    library_index: Option<HashMap<TrackId, usize>>,
    history: Option<HistoryRecorder>,
    sleep: SleepTimerController<SleepHost>,
    last_error: Option<String>,
    /// The file `last_error` told of last.
    failed_file: Option<FailedFile>,
    /// Counts the failed files told of in `last_error`; the files told of already, and the play
    /// (its number in the ledger and its track) that was on at the last look at them. See
    /// [`note_failures`](Self::note_failures).
    file_failures: u64,
    failed_files: HashSet<TrackId>,
    failed_in: Option<(i64, TrackId)>,
    /// How many files failed since another one played: those of `failed_files`, and opened files
    /// that could not be read.
    failed_songs: usize,
    save_path: Option<PathBuf>,
    saved: Saved,
    /// The generation the queue was last started anew at: a row of an earlier one is of no use.
    queue_started: u64,
    queue_generation: u64,
    queue_arc: Arc<[TrackDescriptor]>,
    queue_arc_generation: u64,
    clock: Clock,
    /// The clock's last time ([`Self::note_clock`]).
    clock_seen: i64,
    /// The time of the last [`Self::tick`].
    ticked_at: i64,
    state: PlayerState,
    published_at: i64,
    media: Option<Box<dyn MediaControls>>,
    media_published: Option<(lj_core::NowPlaying, i64)>,
    /// The position jumped too soon after that to be told: it is, [`MEDIA_JUMP_GAP_MS`] later.
    media_behind: bool,
    /// The details last given to the media controls (sent again only when they change).
    media_details: Option<lj_core::MediaDetails>,
    /// The artists of the files opened last that the library does not hold, by their
    /// temporary ids.
    opened_artists: HashMap<TrackId, Vec<String>>,
    /// Files opened from outside that were copied into the library, by their address, and the
    /// copy's id ([`Command::FileAdded`]).
    added_files: HashMap<String, TrackId>,
    /// What [`Self::media_details`] were made from.
    media_details_key: Option<MediaDetailsKey>,
    /// The track whose cover the media controls were given (its id), and the cover being read
    /// for the next one, off this thread.
    media_art_for: Option<String>,
    media_art: Option<std::sync::mpsc::Receiver<ArtworkRead>>,
    /// The track the panel was told has no cover, and whether its file could not be read then.
    media_art_none: Option<(String, bool)>,
    /// The track whose cover the panel shows, and the picture.
    media_art_shown: Option<(String, Arc<[u8]>)>,
    listeners: Vec<Listener>,
    /// Shut down: commands and ticks do nothing more.
    shut: bool,
    /// [`PlayerState::user_starts`].
    user_starts: u64,
    /// [`PlayerState::history_clearing`].
    history_clearing: Option<crate::state::HistoryClearing>,
    /// What [`Command::NextStartFrom`] named for the next start, and the parent the listens of the
    /// queue playing now log.
    next_start: (Option<QueueSource>, Option<PickSurface>),
    /// Where the listener made their latest start.
    pick_surface: Option<PickSurface>,
    queue_source: Option<Arc<QueueSource>>,
    queue_parent: Option<Arc<str>>,
    /// [`Command::SetRememberSearches`].
    remember_searches: bool,
    /// The listener's choice of output, shared with the output that opens the device.
    selection: OutputSelection,
    /// The [`OutputSelection::version`] last looked at.
    selection_seen: Option<u64>,
    output_device: Option<OutputDevice>,
    output_fell_back: bool,
    /// The rate the open session works at.
    stream_rate: u32,
    /// The output levels of every output, and the key of the one in use.
    levels: OutputLevels,
    route_key: String,
    /// Wakes the thread that drives this player ([`Self::set_wake`]).
    wake: Option<Wake>,
}

fn system_clock() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// How many of the files that failed at once are named on the standard error.
const FAILURES_NAMED: usize = 10;

/// A file that would not play, in words.
fn device_error(error: &str) -> bool {
    error.starts_with(crate::state::DEVICE_ERROR)
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

fn failure_words(failure: &PlaybackFailure) -> String {
    let name = failure.title.as_ref().unwrap_or(&failure.track_id.0);
    let why = failure.message.as_deref().unwrap_or("cannot be played");
    format!("{name}: {why}")
}

/// The notes for files that failed at once: the first [`FAILURES_NAMED`], and how many more. A
/// queue of thousands whose drive is unplugged fails whole in one go, and a line for each would
/// fill the log to its cap, with room for nothing after it.
fn failure_notes(failures: &[PlaybackFailure]) -> Vec<String> {
    let mut notes: Vec<String> = failures
        .iter()
        .take(FAILURES_NAMED)
        .map(failure_words)
        .collect();
    if failures.len() > FAILURES_NAMED {
        let more = failures.len() - FAILURES_NAMED;
        notes.push(format!("and {more} more files that cannot be played"));
    }
    notes
}

impl PlayerCore {
    /// A player of `factory`'s files sounding through `output`. The saved queue (if any) is put
    /// back paused; the device opens at the first command that needs sound.
    pub fn new(
        config: PlayerConfig,
        factory: Arc<dyn DecoderFactory + Sync>,
        output: Box<dyn AudioOutput>,
    ) -> PlayerCore {
        PlayerCore::with_clock(config, factory, output, Box::new(system_clock))
    }

    /// As [`new`](Self::new), with a clock of the caller's (tests).
    pub fn with_clock(
        config: PlayerConfig,
        factory: Arc<dyn DecoderFactory + Sync>,
        output: Box<dyn AudioOutput>,
        mut clock: Clock,
    ) -> PlayerCore {
        let now = clock();
        let seed = config.shuffle_seed.unwrap_or(now);
        let save_path = config.data_dir.as_ref().map(|d| d.join(persist::FILE_NAME));
        let history = config
            .data_dir
            .as_ref()
            .map(|d| match config.data_dir_is_shared {
                false => HistoryRecorder::in_directory(d),
                true => HistoryRecorder::in_shared_directory(d),
            });
        let normalizer = Normalizer::new(factory.clone(), config.data_dir.as_deref());
        let mut core = PlayerCore {
            config,
            factory,
            tags: None,
            output,
            session: None,
            format: None,
            output_paused: false,
            quiet_since: None,
            stopping_since: None,
            retry_at: None,
            pending: None,
            kept_ledger: None,
            repeat: RepeatMode::Off,
            mode: ShuffleMode::Off,
            smart: SmartQueue::new(),
            planner: None,
            volume: 1.0,
            crossfade_seconds: 0,
            adaptive_crossfade: false,
            normalizer,
            volumes_sent: false,
            equalizer: EqSettings::default(),
            source_queue: Vec::new(),
            source_left_out: false,
            gone_playing: None,
            random: KotlinRandom::from_long(seed),
            library: Arc::from(Vec::new()),
            library_index: None,
            history,
            sleep: SleepTimerController::new(SleepHost::default()),
            last_error: None,
            failed_file: None,
            file_failures: 0,
            failed_songs: 0,
            failed_files: HashSet::new(),
            failed_in: None,
            save_path,
            saved: Saved::default(),
            queue_generation: 1,
            queue_started: 0,
            queue_arc: Arc::from(Vec::new()),
            queue_arc_generation: 0,
            clock,
            clock_seen: now,
            ticked_at: now,
            state: PlayerState::default(),
            published_at: i64::MIN / 2,
            media: None,
            media_published: None,
            media_behind: false,
            media_details: None,
            media_details_key: None,
            opened_artists: HashMap::new(),
            added_files: HashMap::new(),
            media_art_for: None,
            media_art: None,
            media_art_none: None,
            media_art_shown: None,
            user_starts: 0,
            history_clearing: None,
            next_start: (None, None),
            pick_surface: None,
            queue_source: None,
            queue_parent: None,
            remember_searches: true,
            listeners: Vec::new(),
            shut: false,
            selection: OutputSelection::default(),
            selection_seen: None,
            output_device: None,
            output_fell_back: false,
            stream_rate: 0,
            levels: OutputLevels::new(),
            route_key: EqualizerPreampRoutes::DEFAULT_KEY.to_string(),
            wake: None,
        };
        core.restore();
        core.enter_route(None, EqualizerPreampRoutes::DEFAULT_KEY.to_string());
        core.follow_output();
        core.state = core.build_state();
        core.saved.key = Some(core.save_key());
        core.saved.place = core.place(core.state.playing);
        core
    }

    /// The sound device's output with the listener's saved choice of device
    /// ([`lj_audio::default_output_with`]: the null and WAV outputs of `LATENTJAM_AUDIO_OUTPUT`
    /// too), the player keeping the choice to change it.
    pub fn with_device_output(
        config: PlayerConfig,
        factory: Arc<dyn DecoderFactory + Sync>,
    ) -> PlayerCore {
        let selection = OutputSelection::default();
        let output = lj_audio::default_output_with(selection.clone());
        let mut core = PlayerCore::new(config, factory, output);
        core.set_output_selection(selection);
        core
    }

    /// The choice of device the output reads when it opens (the one given to
    /// [`lj_audio::default_output_with`], or a test output's). It takes the saved choice at once.
    pub fn set_output_selection(&mut self, selection: OutputSelection) {
        selection.set_choice(self.selection.choice());
        self.selection = selection;
        self.selection_seen = None;
        self.follow_output();
        self.state = self.build_state();
    }

    /// Reads tags of opened files that the library does not hold.
    pub fn set_tag_reader(&mut self, tags: Arc<dyn TagReader>) {
        self.tags = Some(tags);
    }

    /// The system's media controls, told what plays.
    pub fn set_media_controls(&mut self, media: Box<dyn MediaControls>) {
        self.media = Some(media);
        self.media_published = None;
        self.media_details = None;
        self.media_details_key = None;
        self.publish_media(true, self.state.position_ms);
    }

    pub fn add_listener(&mut self, listener: Listener) {
        self.listeners.push(listener);
    }

    pub fn state(&self) -> &PlayerState {
        &self.state
    }

    /// The history recorder (tests read the log through it).
    pub fn history(&self) -> Option<&HistoryRecorder> {
        self.history.as_ref()
    }

    /// The format the session plays at, once the device is open.
    pub fn format(&self) -> Option<PcmFormat> {
        self.format
    }

    /// Whether nothing needs the clock often: no sound, nothing waiting on a device.
    pub fn idle(&self) -> bool {
        match &self.session {
            None => self.pending.as_ref().is_none_or(|p| !p.play),
            Some(_) => self.output_paused,
        }
    }

    /// While not [`idle`](Self::idle): the milliseconds until the next [`tick`](Self::tick).
    /// Short ones, except while a track plays along: then the tick comes when the position is to
    /// be told again, when the sleep timer, the history or a setting to be saved wants it, or a
    /// crossfade is near, and at least every [`STEADY_TICK_MS`]. News from elsewhere (a command,
    /// the device, a scan, a cover) wakes the thread at once in either case.
    pub fn busy_wait_ms(&mut self) -> i64 {
        let now = self.note_clock();
        let Some(seam_ms) = self.session.as_ref().and_then(|s| s.steady_ms()) else {
            // To play with no device to play on: until the next try to open one.
            let Some(at) = self.retry_at.filter(|_| self.session.is_none()) else {
                return BUSY_TICK_MS;
            };
            let due = self.next_due_ms().map_or(at, |due| due.min(at));
            return due.saturating_sub(now).clamp(BUSY_TICK_MS, DEVICE_RETRY_MS);
        };
        let position_due = self.published_at.saturating_add(POSITION_PUBLISH_MS);
        let due = self
            .next_due_ms()
            .map_or(position_due, |due| due.min(position_due));
        due.saturating_sub(now)
            .min(seam_ms.saturating_sub(SEAM_AHEAD_MS))
            .clamp(BUSY_TICK_MS, STEADY_TICK_MS)
    }

    /// How the thread that drives the player learns of news from other threads, so that while
    /// [`idle`](Self::idle) it can sleep with no timer: `wake` is called when the device reports
    /// or the list of devices changes, when a loudness scan ends, when the file of the next track is
    /// open (from now on another thread opens it) and when a cover read for the media controls is
    /// ready. The thread answers with a [`tick`](Self::tick).
    pub fn set_wake(&mut self, wake: Wake) {
        self.output.set_wake(wake.clone());
        self.normalizer.set_wake(wake.clone());
        if let Some(s) = self.session.as_mut() {
            s.opener_mut().set_wake(wake.clone());
        }
        self.wake = Some(wake);
    }

    /// While [`idle`](Self::idle): the milliseconds until [`tick`](Self::tick) has something to
    /// do on its own (a pause settling in the listening history, the sleep timer's countdown, a
    /// changed setting to be saved, the last of several quick seeks to be told to the system's
    /// panel), 0 when it is due. `None`: nothing waits on the clock, and
    /// only a command or a wake moves the player.
    pub fn idle_wait_ms(&mut self) -> Option<i64> {
        let now = self.note_clock();
        let due = self.next_due_ms()?;
        Some(due.saturating_sub(now).max(0))
    }

    /// The earliest moment something of the player's own waits for, music or not.
    fn next_due_ms(&self) -> Option<i64> {
        [
            self.history
                .as_ref()
                .and_then(HistoryRecorder::next_wake_ms),
            self.sleep.next_wake_ms(),
            self.save_due_ms(),
            self.media_published
                .as_ref()
                .filter(|_| self.media_behind)
                .map(|(_, at)| at.saturating_add(MEDIA_JUMP_GAP_MS)),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn restore(&mut self) {
        let Some(path) = &self.save_path else {
            return;
        };
        let Some(mut saved) = persist::load(path) else {
            return;
        };
        self.saved.whole_place = Some((saved.index, saved.position_ms));
        if let Some((index, position_ms)) = persist::load_place(path, &saved) {
            saved.index = index;
            saved.position_ms = position_ms;
        }
        self.saved.stamp = std::mem::take(&mut saved.stamp);
        self.repeat = repeat_from_name(&saved.repeat);
        // A saved SMART mode waits for word of whether SMART is available
        // (`Command::SetSmartAvailable`), which turns it to plain order if not.
        self.mode = saved.mode();
        self.smart.restore_labels(
            saved
                .smart_continuation_ids
                .iter()
                .map(|id| TrackId(id.clone())),
            saved
                .smart_plan_positions
                .iter()
                .map(|(id, p)| (TrackId(id.clone()), *p)),
        );
        self.volume = saved.volume;
        self.crossfade_seconds = saved.crossfade_seconds;
        self.adaptive_crossfade = saved.adaptive_crossfade;
        self.normalizer.set_enabled(saved.normalize_volume);
        self.equalizer = saved.equalizer.settings();
        self.selection
            .set_choice(OutputChoice::from_stored(Some(&saved.output_device)));
        match saved.output_levels.clone() {
            Some(levels) => self.levels.restore(Some(levels)),
            // A file from before the level was kept per output: its one level is what the phone
            // calls a level set before any output could be named (`DEFAULT_KEY`), which moves to
            // the first output met that is not the speaker (`EqualizerPreampRoutes.enter`).
            None if self.equalizer.preamp < 0 => {
                self.levels
                    .table
                    .set(EqualizerPreampRoutes::DEFAULT_KEY, self.equalizer.preamp);
            }
            None => {}
        }
        self.source_queue = saved.source_tracks();
        self.source_left_out = saved.source_left_out && self.source_queue.is_empty();
        if let Some((index, position_ms)) = saved.start() {
            self.set_source(saved.source());
            let queue = saved.tracks();
            if self.source_queue.is_empty() {
                self.source_queue = queue.clone();
            }
            self.pending = Some(Pending {
                queue,
                place: Place::new(index, position_ms, None),
                play: false,
                ledger: None,
            });
        }
    }

    // ----- the session and the device -----

    fn ensure_session(&mut self) -> bool {
        if self.session.is_some() {
            return true;
        }
        let now = (self.clock)();
        if self.retry_at.is_some_and(|at| now < at) {
            return false;
        }
        let pending = self.pending.take();
        let mut preferred = self.config.preferred_format;
        if let Some(track) = pending.as_ref().and_then(|p| p.queue.get(p.place.row)) {
            // Every later song is played at this rate too: one of speech (8 or 22 kHz) would take
            // the highs from the music after it.
            preferred.sample_rate = probe_format(self.factory.as_ref(), track)
                .map(|f| f.sample_rate)
                .filter(|&rate| rate >= MUSIC_RATE)
                .unwrap_or(preferred.sample_rate);
        }
        match self.build(preferred) {
            Ok(()) => {
                self.retry_at = None;
                // The device is there: its trouble, if there was one, is over.
                if self
                    .last_error
                    .as_deref()
                    .is_some_and(|e| e.starts_with(crate::state::DEVICE_ERROR))
                {
                    self.last_error = None;
                }
                // Next on an empty queue opens the device too.
                if let (Some(ledger), Some(s)) = (self.kept_ledger.take(), self.session.as_mut()) {
                    *s.ledger_mut() = ledger;
                }
                if let Some(p) = pending {
                    self.load(p);
                }
                true
            }
            Err(e) => {
                self.pending = pending;
                self.last_error = Some(format!("{}: {e}", crate::state::DEVICE_ERROR));
                self.retry_at = Some(now + DEVICE_RETRY_MS);
                false
            }
        }
    }

    fn build(&mut self, preferred: PcmFormat) -> lj_core::Result<()> {
        let format = self.output.open(preferred)?;
        self.stream_rate = format.sample_rate;
        // The level of the device just opened, before anything sounds on it.
        self.follow_output();
        let ring_frames = (format.sample_rate as usize * self.config.ring_seconds.max(1) as usize)
            .max(self.config.max_block_frames * 2);
        let config = SessionConfig {
            format,
            max_block_frames: self.config.max_block_frames,
            equalizer: self.config.equalizer,
            ring_frames,
        };
        let mut opener = AppOpener::new(self.factory.clone(), format, ring_frames);
        if let Some(wake) = &self.wake {
            opener.set_wake(wake.clone());
        }
        let (mut session, mut renderer) = PlaybackSession::new(opener, config);
        if let Err(e) = self
            .output
            .start(Box::new(move |out: &mut [f32]| renderer.render(out)))
        {
            self.output.stop();
            return Err(e);
        }
        session.set_repeat_mode(self.repeat);
        session.set_last_play_of(self.gone_playing.clone());
        session.set_crossfade_seconds(self.crossfade_seconds);
        session.set_transition_fits(self.transition_fits());
        session.set_adaptive_crossfade(self.adaptive_crossfade);
        session.set_track_volumes(self.normalizer.volumes());
        session.set_volume(self.volume);
        session.set_finishing_current_track(self.sleep.holding());
        if let Some(eq) = session.equalizer() {
            eq.set_settings(&self.equalizer);
        }
        self.session = Some(session);
        self.format = Some(format);
        self.output_paused = false;
        self.quiet_since = None;
        self.stopping_since = None;
        Ok(())
    }

    /// How each queued song came to be there; a queue that waits for its session keeps it for
    /// that session.
    fn ledger_mut(&mut self) -> Option<&mut PlaybackStartLedger> {
        match (self.session.as_mut(), self.pending.as_mut()) {
            (Some(s), _) => Some(s.ledger_mut()),
            (None, Some(p)) => Some(p.ledger.get_or_insert_with(PlaybackStartLedger::new)),
            (None, None) => None,
        }
    }

    /// The waiting queue goes; the count of its starts goes on with the next one.
    fn drop_pending(&mut self) {
        if let Some(ledger) = self.pending.take().and_then(|p| p.ledger) {
            self.kept_ledger = Some(ledger);
        }
    }

    /// The starts counted so far, for a new queue that waits for its session: what the listener
    /// put in the one before is forgotten.
    fn ledger_for_new_queue(&mut self) -> Option<PlaybackStartLedger> {
        self.drop_pending();
        let mut ledger = self.kept_ledger.take()?;
        ledger.forget_queued();
        Some(ledger)
    }

    fn load(&mut self, p: Pending) {
        let Some(s) = self.session.as_mut() else {
            return;
        };
        if let Some(ledger) = p.ledger {
            *s.ledger_mut() = ledger;
        }
        s.load(p.queue, p.place, p.play);
        self.queue_generation += 1;
    }

    /// Stops the stream and drops the session (the renderer goes with the stream).
    fn teardown(&mut self) {
        self.output.stop();
        self.session = None;
        self.format = None;
        self.output_paused = false;
    }

    /// Opens the device again, keeping the queue, the place and whether it plays.
    fn rebuild(&mut self) {
        self.hear_session();
        let pending = match self.session.as_mut() {
            Some(s) => {
                let row = s.index().max(0) as usize;
                let place =
                    (s.place()).unwrap_or_else(|| Place::new(row, 0, Some(StartCause::UserPick)));
                let queue = s.queue().to_vec();
                let ledger = Some(s.ledger().clone());
                if queue.is_empty() {
                    self.kept_ledger = ledger;
                    None
                } else {
                    Some(Pending {
                        place,
                        play: s.is_playing(),
                        ledger,
                        queue,
                    })
                }
            }
            None => self.pending.take(),
        };
        self.teardown();
        self.pending = pending;
        self.retry_at = None;
        if self.pending.is_some() {
            self.ensure_session();
        }
    }

    /// Takes the level of the output `key` (`kind` its kind) as the one in use, recording the
    /// use (`PreampRouteTable.enter`), and gives it to the equalizer.
    fn enter_route(&mut self, kind: Option<EqualizerOutputKind>, key: String) {
        let level = level_in_range(self.levels.table.enter(kind, &key));
        self.route_key = key;
        self.apply_output_level(level);
    }

    fn apply_output_level(&mut self, millibels: i32) {
        if self.equalizer.preamp == millibels {
            return;
        }
        self.equalizer.preamp = millibels;
        if let Some(eq) = self.session.as_ref().and_then(|s| s.equalizer()) {
            eq.set_settings(&self.equalizer);
        }
    }

    /// Looks at what the output says plays now (one lock while nothing changed): a new device
    /// brings its own output level, as the phone's level follows the route
    /// (`EqualizerPreampRoutes.switchTo`). No device at all (before the first open, an output
    /// that is none) keeps the level in use.
    fn follow_output(&mut self) {
        let version = self.selection.version();
        if self.selection_seen == Some(version) {
            return;
        }
        self.selection_seen = Some(version);
        self.output_device = self.selection.playing();
        self.output_fell_back = self.selection.fell_back();
        let kind = self.output_device.as_ref().and_then(route_kind);
        let name = self.output_device.as_ref().map(|d| d.name.as_str());
        if let Some(key) = EqualizerPreampRoutes::switch_to(&self.route_key, kind, name) {
            self.enter_route(kind, key);
        }
    }

    /// The session is to sound: the stream runs (resumed if it was suspended), and the renderer
    /// takes what was kept for it before its first block.
    fn wake_output(&mut self) {
        self.quiet_since = None;
        self.stopping_since = None;
        if self.output_paused {
            if let Some(s) = self.session.as_mut() {
                s.unpark();
            }
            self.output.set_paused(false);
            self.output_paused = false;
        }
    }

    /// Nothing sounds: the stream is suspended, and the session keeps what it would tell the
    /// renderer until [`wake_output`](Self::wake_output).
    fn suspend_output(&mut self) {
        if let Some(s) = self.session.as_mut() {
            s.park();
        }
        self.output.set_paused(true);
        self.output_paused = true;
    }

    /// Whether the session wants the renderer to run now: it plays (or was just told to). A
    /// command that leaves it paused (volume, repeat, shuffle, a queue edit, a seek, Next or
    /// Previous at rest, a setting) needs no sound: the session applies it on this side, keeps
    /// what the renderer must hear until the stream runs again, and a suspended stream stays
    /// suspended. A stream still running (a pause fading out, its half second of quiet) is left to
    /// [`tick`](Self::tick), which suspends it once quiet.
    fn wants_sound(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.is_playing())
    }

    /// The clock now. Set back (by hand, by the network's time, by another system on the same
    /// computer), what waits a while from a moment noted before begins its wait again: it would
    /// else last until the clock is there again, for hours, with the position standing still in
    /// the window and in the saved place.
    fn note_clock(&mut self) -> i64 {
        let now = (self.clock)();
        if now < self.clock_seen {
            self.published_at = self.published_at.min(now);
            for at in [
                self.quiet_since.as_mut(),
                self.stopping_since.as_mut(),
                self.saved.failed_at.as_mut(),
                self.saved.resting.as_mut().map(|(_, since)| since),
                self.media_published.as_mut().map(|(_, at)| at),
            ]
            .into_iter()
            .flatten()
            {
                *at = now.min(*at);
            }
            self.retry_at = self.retry_at.map(|at| at.min(now + DEVICE_RETRY_MS));
            if let Some(h) = self.history.as_mut() {
                h.clock_set_back(now);
            }
        }
        self.clock_seen = now;
        now
    }

    // ----- commands -----

    pub fn handle(&mut self, command: Command) {
        if self.shut {
            return;
        }
        let Some(command) = self.with_rows_now(command) else {
            return;
        };
        let now = self.note_clock();
        // Many commands may come before the next tick, and each may open files: the song that
        // plays is kept fed between them.
        self.feed_song();
        if matches!(command, Command::Shutdown) {
            self.shutdown();
            return;
        }
        // Only a call for the next tick: nothing is asked of the player, and the output stays
        // as it is.
        if matches!(command, Command::Wake) {
            return;
        }
        // At rest no tick may have come for long (the computer slept): a sleep timer whose time
        // ran out meanwhile ends now, before the command, and does not stop what it starts.
        if !self.wants_sound() {
            self.sleep.tick(now);
            self.apply_sleep_requests();
        }
        if let Command::NextStartFrom { source, surface } = command {
            self.next_start = (source, surface);
            return;
        }
        if matches!(
            command,
            Command::PlayTracks { .. }
                | Command::PlayInOrder { .. }
                | Command::PlayPlanned { .. }
                | Command::OpenFiles(_)
        ) {
            // A start that stands down takes its source with it.
            let (source, surface) = std::mem::take(&mut self.next_start);
            if let Command::PlayPlanned {
                unless_started_since: Some(seen),
                ..
            } = &command
            {
                if *seen != self.user_starts {
                    return;
                }
            }
            // Files that will not play start nothing: `open_files` says when they do.
            if !matches!(command, Command::OpenFiles(_)) {
                self.set_source(source);
                self.pick_surface = surface;
            }
        }
        if matches!(command, Command::PlayAt(_)) {
            self.pick_surface = Some(PickSurface::Queue);
        }
        if matches!(
            command,
            Command::PlayTracks { .. }
                | Command::PlayInOrder { .. }
                | Command::PlayPlanned { .. }
                | Command::PlayAt(_)
        ) {
            self.user_starts += 1;
        }
        // Next asks for what SMART is choosing; every other act leaves the silence be.
        let ran_out = matches!(command, Command::Next) && self.smart.ended_while_playing();
        if matches!(
            command,
            Command::PlayTracks { .. }
                | Command::PlayInOrder { .. }
                | Command::PlayPlanned { .. }
                | Command::PlayAt(_)
                | Command::Toggle
                | Command::Play
                | Command::Pause
                | Command::Next
                | Command::Previous
                | Command::SeekTo(_)
                | Command::Stop
        ) {
            self.smart.listener_acted();
        }
        match command {
            Command::PlayTracks { tracks, index } => {
                self.start_queue(tracks, index, 0, HashMap::new(), false)
            }
            Command::PlayInOrder { tracks, index } => {
                self.start_queue(tracks, index, 0, HashMap::new(), true)
            }
            Command::PlayPlanned {
                tracks,
                index,
                positions,
                resume_at_ms,
                smart_mode,
                ..
            } => {
                if smart_mode && self.smart.available {
                    self.enter_smart_for_plan();
                }
                let at = resume_at_ms.unwrap_or(0).max(0);
                self.start_queue(tracks, index, at, positions, false);
            }
            Command::AppendSmartPlan {
                tracks,
                positions,
                row,
            } => self.append_smart_plan(tracks, positions, &row),
            Command::OpenFiles(paths) => self.open_files(&paths),
            Command::SetLibrary(tracks) => {
                self.library = tracks;
                self.library_index = None;
                // A track's artists may have changed (its tags edited): details made again.
                self.media_details_key = None;
                // Another picture may lie beside the playing song by now, or none.
                self.media_art_for = None;
                self.take_source_from_library();
                self.adopt_library_tracks();
                self.refresh_library_tracks();
            }
            Command::FileAdded { from, to } => {
                self.added_files
                    .insert(pathcodec::to_address(&from), track_key(&to));
                self.adopt_library_tracks();
            }
            Command::PlayAt(QueueRow { row, .. }) => {
                if self.ensure_session() {
                    self.last_error = None;
                    if let Some(s) = self.session.as_mut() {
                        if row < s.queue().len() {
                            s.play_at(row);
                        }
                    }
                } else if self.wait_at(row as i32, StartCause::UserPick) {
                    if let Some(p) = self.pending.as_mut() {
                        p.play = true;
                    }
                }
            }
            Command::Toggle => {
                if self.session.as_ref().is_some_and(|s| s.is_playing()) {
                    self.pause();
                } else {
                    self.play();
                }
            }
            Command::Play => self.play(),
            Command::Pause => self.pause(),
            Command::Next => {
                if self.ensure_session() {
                    let moved = self.session.as_mut().is_some_and(|s| s.skip_next());
                    if !moved {
                        // SMART may be choosing the track after this one.
                        self.smart_next_at_end(ran_out);
                    }
                } else if let Some(p) = &self.pending {
                    let next = p.place.row + 1;
                    let round = self.repeat == RepeatMode::All;
                    let next = if next < p.queue.len() || !round {
                        next
                    } else {
                        0
                    };
                    self.wait_at(next as i32, StartCause::SkipNext);
                }
            }
            Command::Previous => {
                if self.ensure_session() {
                    if let Some(s) = self.session.as_mut() {
                        s.previous();
                    }
                } else if let Some(p) = &self.pending {
                    let row = previous_playback_queue_index(
                        p.queue.len() as i32,
                        p.place.row as i32,
                        p.place.position_ms,
                        self.repeat,
                    );
                    if row == p.place.row as i32 {
                        self.seek(0);
                    } else {
                        self.wait_at(row, StartCause::SkipPrevious);
                    }
                }
            }
            Command::SeekTo(ms) => self.seek(ms),
            Command::Stop => {
                self.pause();
                let now = (self.clock)();
                self.publish(now, true);
                if let Some(h) = self.history.as_mut() {
                    h.flush(now);
                }
            }
            Command::SetRepeat(mode) => self.set_repeat(mode),
            Command::CycleRepeat => self.set_repeat(match self.repeat {
                RepeatMode::Off => RepeatMode::All,
                RepeatMode::All => RepeatMode::One,
                RepeatMode::One => RepeatMode::Off,
            }),
            Command::SetShuffle(on) => self.apply_shuffle_mode(if on {
                ShuffleMode::On
            } else {
                ShuffleMode::Off
            }),
            // SMART counts as shuffled to the system controls: switching shuffle on there
            // leaves it as it is.
            Command::SetShuffled(on) => {
                if on != (self.mode != ShuffleMode::Off) {
                    self.apply_shuffle_mode(if on {
                        ShuffleMode::On
                    } else {
                        ShuffleMode::Off
                    })
                }
            }
            Command::ToggleShuffle => self.apply_shuffle_mode(self.mode.next(self.smart.available)),
            Command::SetShuffleMode(mode) => {
                self.apply_shuffle_mode(mode.allowed(self.smart.available))
            }
            Command::SetSmartAvailable(on) => self.set_smart_available(on),
            Command::SetSmartQueueLength(length) => self.set_smart_queue_length(length),
            Command::SetSmartLibrary(eligible) => self.set_smart_library(eligible),
            Command::InvalidateSmartFuture => self.invalidate_smart_future(),
            Command::ReplanSmartFrom(seed) => self.replan_smart_from(&seed),
            Command::SmartAnswer(answer) => self.on_smart_answer(answer),
            Command::SetVolume(v) => {
                self.volume = if v.is_finite() {
                    v.clamp(0.0, 1.0)
                } else {
                    1.0
                };
                if let Some(s) = self.session.as_mut() {
                    s.set_volume(self.volume);
                }
            }
            Command::SetRememberSearches(on) => self.remember_searches = on,
            Command::SetHistoryEnabled(on) => {
                if let Some(h) = self.history.as_mut() {
                    h.set_enabled(on);
                }
            }
            Command::ClearHistory(request) => {
                // Without a history there is nothing to clear: that is cleared.
                let outcome = self
                    .history
                    .as_mut()
                    .map_or(crate::state::ClearOutcome::Cleared, |h| h.forget());
                // The window waits for this to read again what it shows of the history.
                self.history_clearing = Some(crate::state::HistoryClearing { request, outcome });
            }
            Command::HoldHistory(hold) => {
                if let Some(h) = self.history.as_mut() {
                    if hold {
                        h.hold();
                    } else {
                        h.release();
                    }
                }
            }
            Command::SetCrossfadeSeconds(seconds) => {
                self.crossfade_seconds = sanitize_crossfade_seconds(seconds);
                if let Some(s) = self.session.as_mut() {
                    s.set_crossfade_seconds(self.crossfade_seconds);
                }
            }
            Command::SetNormalizeVolume(on) => self.normalizer.set_enabled(on),
            Command::SetAdaptiveCrossfade(on) => {
                self.adaptive_crossfade = on;
                if let Some(s) = self.session.as_mut() {
                    s.set_adaptive_crossfade(on);
                }
            }
            Command::TransitionFit {
                outgoing,
                incoming,
                fit,
            } => {
                // A seam that has begun is not planned again.
                self.hear_session();
                if let Some(s) = self.session.as_mut() {
                    s.transition_fit_arrived(&outgoing, &incoming, fit);
                }
            }
            Command::MoveQueueItem { from, to } => self.move_row(from.row, to),
            Command::RemoveQueueItem(row) => self.remove_row(row.row),
            Command::RemoveTracks(ids) => self.remove_tracks(&ids),
            Command::Rescanned { found, reach } => self.remove_gone(&found, &reach),
            Command::PlayNext(tracks) => self.insert(tracks, SourceQueueInsertion::PlayNext),
            Command::AddToQueue(tracks) => self.insert(tracks, SourceQueueInsertion::Append),
            Command::Reread(paths) => {
                // Which song plays now, before one is taken for it.
                self.hear_session();
                let written =
                    |t: &TrackDescriptor| t.file().is_some_and(|file| paths.contains(&file));
                if let Some(s) = self.session.as_mut() {
                    s.reread(written);
                }
                // Its cover may be another one now: read again for the system's panel.
                if self.state.track.as_ref().is_some_and(written) {
                    self.media_art_for = None;
                }
            }
            Command::SetEqualizer(settings) => {
                if settings.preamp != self.equalizer.preamp {
                    let level = self.levels.table.set(&self.route_key, settings.preamp);
                    self.equalizer.preamp = level_in_range(level);
                }
                self.set_curve(settings);
            }
            Command::SetEqualizerCurve(settings) => self.set_curve(settings),
            Command::SetOutputLevel { millibels, route } => {
                if route.as_ref().is_none_or(|r| *r == self.route_key) {
                    let level = self.levels.table.set(&self.route_key, millibels);
                    self.apply_output_level(level_in_range(level));
                }
            }
            // A restore only ever lowers: the output in use takes a lower level at once
            // (`restoreOutputLevels`, Equalizer.android.kt).
            Command::RestoreOutputLevels(levels) => {
                self.levels.table.merge_lowest(Some(&levels));
                let kind = self.output_device.as_ref().and_then(route_kind);
                let level = level_in_range(self.levels.table.enter(kind, &self.route_key));
                self.apply_output_level(level.min(self.equalizer.preamp));
            }
            Command::SetOutputDevice(choice) => self.selection.set_choice(choice),
            Command::SleepTimer(request) => self.sleep_timer(request),
            Command::Media(button) => self.handle(match button {
                MediaButton::Play => Command::Play,
                MediaButton::Pause => Command::Pause,
                MediaButton::Toggle => Command::Toggle,
                MediaButton::Next => Command::Next,
                MediaButton::Previous => Command::Previous,
                MediaButton::Stop => Command::Stop,
                MediaButton::SeekTo(ms) => Command::SeekTo(ms.min(i64::MAX as u64) as i64),
            }),
            Command::Shutdown | Command::NextStartFrom { .. } | Command::Wake => {}
        }
        self.smart_top_up();
        self.apply_sleep_requests();
        let sounding = self.wants_sound();
        if sounding {
            self.wake_output();
        }
        self.follow_output();
        let now = (self.clock)();
        // At rest no tick follows to publish a moved position later (a seek within half a second
        // of the last state would otherwise stay unseen): the command's result goes out whole.
        self.publish(now, !sounding);
    }

    /// `command` with the queue rows it names as they are now; `None` when what it was about has
    /// left the queue, or another queue was started since.
    fn with_rows_now(&self, command: Command) -> Option<Command> {
        let find = |r: &QueueRow| match &r.seen {
            Some((_, version)) if *version < self.queue_started => None,
            Some((seen, version)) if *version != self.queue_generation => {
                entry_now(seen, self.queue_view().0, r.row)
            }
            _ => Some(r.row),
        };
        Some(match command {
            Command::PlayAt(r) => Command::PlayAt(QueueRow::now(find(&r)?)),
            Command::RemoveQueueItem(r) => Command::RemoveQueueItem(QueueRow::now(find(&r)?)),
            Command::MoveQueueItem { from: r, to } => {
                let from = find(&r)?;
                let to = match &r.seen {
                    Some((seen, version)) if *version != self.queue_generation => {
                        place_now(seen, self.queue_view().0, (r.row, from), to)?
                    }
                    _ => to,
                };
                let from = QueueRow::now(from);
                Command::MoveQueueItem { from, to }
            }
            other => other,
        })
    }

    fn set_source(&mut self, source: Option<QueueSource>) {
        self.queue_parent = source
            .as_ref()
            .and_then(QueueSource::parent_collection_id)
            .map(Arc::from);
        self.queue_source = source.map(Arc::new);
    }

    /// The curve of `settings`; the output level stays the output's own.
    fn set_curve(&mut self, settings: EqSettings) {
        self.equalizer = EqSettings {
            preamp: self.equalizer.preamp,
            ..settings
        };
        if let Some(eq) = self.session.as_ref().and_then(|s| s.equalizer()) {
            eq.set_settings(&self.equalizer);
        }
    }

    fn play(&mut self) {
        if self.session.is_none() {
            if let Some(p) = self.pending.as_mut() {
                // It plays as soon as it is loaded.
                p.play = true;
                self.ensure_session();
                return;
            }
        }
        if self.ensure_session() {
            if let Some(s) = self.session.as_mut() {
                if s.open_track().is_none() {
                    // A file is tried again: that it fails again is news.
                    self.last_error = None;
                }
                s.resume();
            }
        }
    }

    fn pause(&mut self) {
        // Nothing SMART adds from now on starts by itself: the sleep timer may be what pauses.
        self.smart.listener_acted();
        match self.session.as_mut() {
            Some(s) => s.pause(),
            None => {
                if let Some(p) = self.pending.as_mut() {
                    p.play = false;
                }
            }
        }
    }

    /// Puts the queue that waits for a device at the start of `row`; false when it has none such.
    fn wait_at(&mut self, row: i32, cause: StartCause) -> bool {
        let Some(p) = self.pending.as_mut() else {
            return false;
        };
        let row = usize::try_from(row).unwrap_or(usize::MAX);
        if row >= p.queue.len() {
            return false;
        }
        p.place = Place::new(row, 0, Some(cause));
        true
    }

    fn seek(&mut self, ms: i64) {
        match self.session.as_mut() {
            Some(s) => s.seek_to(ms),
            None => {
                if let Some(p) = self.pending.as_mut() {
                    p.place.position_ms = ms.max(0);
                    p.place.over = false;
                }
            }
        }
    }

    fn set_repeat(&mut self, mode: RepeatMode) {
        self.repeat = mode;
        if let Some(s) = self.session.as_mut() {
            s.set_repeat_mode(mode);
        }
    }

    /// The queue and its row now (the pending one before the session exists).
    fn queue_and_index(&self) -> (Vec<TrackDescriptor>, i32) {
        match (&self.session, &self.pending) {
            (Some(s), _) => (s.queue().to_vec(), s.index()),
            (None, Some(p)) => (p.queue.clone(), p.place.row as i32),
            (None, None) => (Vec::new(), -1),
        }
    }

    /// The queue edited around the row playing now, which keeps playing.
    fn apply_queue(&mut self, queue: Vec<TrackDescriptor>, index: i32) {
        self.queue_generation += 1;
        match (self.session.as_mut(), self.pending.as_mut()) {
            (Some(s), _) => s.edit_queue(queue, index),
            (None, Some(p)) => {
                if queue.is_empty() {
                    self.drop_pending();
                } else {
                    p.queue = queue;
                    p.place.row = index.max(0) as usize;
                }
            }
            (None, None) => {}
        }
    }

    /// `tracks[index]` first, then the rest in a random order (the phone's shuffle on a new
    /// queue: `shuffleOrderStartingAt`, PlaybackController.android.kt).
    fn shuffled_from(&mut self, tracks: &[TrackDescriptor], index: usize) -> Vec<TrackDescriptor> {
        let mut rest: Vec<TrackDescriptor> = tracks
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != index)
            .map(|(_, t)| t.clone())
            .collect();
        shuffle(&mut rest, &mut self.random);
        let mut out = Vec::with_capacity(tracks.len());
        out.push(tracks[index].clone());
        out.extend(rest);
        out
    }

    /// Play next / Add to queue (playNext / addToQueue, PlaybackController.ios.kt).
    fn insert(&mut self, tracks: Vec<TrackDescriptor>, insertion: SourceQueueInsertion) {
        if tracks.is_empty() {
            return;
        }
        let (mut queue, index) = self.queue_and_index();
        let current_id = (index >= 0)
            .then(|| queue.get(index as usize))
            .flatten()
            .map(|t| t.id.clone());
        self.source_queue = source_queue_after_manual_inserts(
            &self.source_queue,
            current_id.as_ref(),
            &tracks,
            insertion,
        );
        let ids: Vec<TrackId> = tracks.iter().map(|t| t.id.clone()).collect();
        let was_empty = queue.is_empty();
        let at = match insertion {
            SourceQueueInsertion::PlayNext if index >= 0 => (index as usize + 1).min(queue.len()),
            _ => queue.len(),
        };
        queue.splice(at..at, tracks);
        if was_empty {
            // A queue built by hand comes from no place.
            self.set_source(None);
            // Nothing was current: the new row is put in place, paused (cueIfNothingCurrent).
            self.queue_generation += 1;
            let ledger = self.ledger_for_new_queue();
            self.pending = Some(Pending {
                queue,
                place: Place::new(0, 0, None),
                play: false,
                ledger,
            });
            if self.session.is_some() {
                let p = self.pending.take();
                if let Some(p) = p {
                    self.load(p);
                }
            }
        } else {
            let index = index.max(0);
            self.apply_queue(queue, index);
        }
        for id in ids {
            self.smart.release(&id);
            if let Some(ledger) = self.ledger_mut() {
                ledger.queued_by_hand(id);
            }
        }
        self.row_put_in_queue();
    }

    /// `appendSmartPlan(tracks, positions)` behind the guards `playFromForYou` reads at the last
    /// moment: the queue is still the row's, and repeat is not all.
    fn append_smart_plan(
        &mut self,
        tracks: Vec<TrackDescriptor>,
        positions: HashMap<TrackId, i32>,
        row: &[TrackId],
    ) {
        if tracks.is_empty() || self.repeat == RepeatMode::All {
            return;
        }
        let (mut queue, index) = self.queue_and_index();
        let row_ids: std::collections::HashSet<&TrackId> = row.iter().collect();
        if queue.is_empty()
            || queue.len() != row.len()
            || queue.iter().any(|t| !row_ids.contains(&t.id))
        {
            return;
        }
        self.source_queue = source_queue_after_manual_inserts(
            &self.source_queue,
            None,
            &tracks,
            SourceQueueInsertion::Append,
        );
        for track in tracks {
            queue.push(track.clone());
            self.smart.release(&track.id);
            if let Some(&p) = positions.get(&track.id) {
                self.smart.set_plan_position(track.id.clone(), p);
            }
        }
        self.apply_queue(queue, index.max(0));
    }

    fn move_row(&mut self, from: usize, to: usize) {
        let (mut queue, index) = self.queue_and_index();
        if from >= queue.len() || to >= queue.len() || from == to {
            return;
        }
        let track = queue.remove(from);
        queue.insert(to, track.clone());
        let (from_i, to_i) = (from as i32, to as i32);
        let new_index = if index == from_i {
            to_i
        } else if from_i < index && to_i >= index {
            index - 1
        } else if from_i > index && to_i <= index {
            index + 1
        } else {
            index
        };
        // A row moved ahead of the playhead was queued by hand (moved_toward_playhead).
        let toward = moved_toward_playhead(from_i, to_i, (index >= 0).then_some(new_index));
        self.source_queue =
            source_queue_after_visible_reorder(&self.source_queue, &queue, self.mode);
        // The order the listener makes by hand is the source from now on.
        self.source_left_out &= self.mode != ShuffleMode::Off;
        self.apply_queue(queue, new_index);
        if toward {
            if let Some(ledger) = self.ledger_mut() {
                ledger.queued_by_hand(track.id);
            }
        }
        self.row_put_in_queue();
    }

    fn remove_row(&mut self, row: usize) {
        let (mut queue, index) = self.queue_and_index();
        if row >= queue.len() {
            return;
        }
        let removed = queue.remove(row);
        // The track stays out of SMART's top-ups for the rest of this queue.
        self.smart.removed(removed.id.clone());
        if !queue.iter().any(|t| t.id == removed.id) {
            // No copy of it is left: it leaves the order shuffle off returns to as well, and a
            // later row of it is not the one the listener queued.
            self.source_queue.retain(|t| t.id != removed.id);
            if let Some(ledger) = self.ledger_mut() {
                ledger.unqueued(&removed.id);
            }
        }
        if row as i32 != index {
            let new_index = if (row as i32) < index {
                index - 1
            } else {
                index
            };
            self.apply_queue(queue, new_index);
            return;
        }
        // The playing row goes: as if it ended (row_after_removing_current).
        if queue.is_empty() {
            self.queue_generation += 1;
            self.drop_pending();
            if let Some(s) = self.session.as_mut() {
                s.stop();
                s.edit_queue(Vec::new(), -1);
            }
            return;
        }
        let after = row_after_removing_current(
            queue.len() as i32,
            row as i32,
            self.repeat == RepeatMode::All,
        );
        let target = after.index.max(0) as usize;
        let playing = self.session.as_ref().is_some_and(|s| s.is_playing());
        self.apply_queue(queue, target as i32);
        if let Some(s) = self.session.as_mut() {
            let play = playing && after.keeps_playing;
            if let Some(id) = s.queue().get(target).map(|t| t.id.clone()) {
                s.ledger_mut().announce_unchosen(id);
            }
            s.play_row(target, None, play);
        } else if let Some(p) = self.pending.as_mut() {
            p.place = Place::new(target, 0, None);
            p.play &= after.keeps_playing;
        }
    }

    /// [`Command::Rescanned`]. Files opened from outside the library are in no scan, and stay. The
    /// playing track goes on to its end first: its file is open, or read already.
    fn remove_gone(&mut self, found: &[lj_core::Track], reach: &lj_core::ScanReach) {
        let (queue, _) = self.queue_and_index();
        let mut gone: std::collections::HashSet<TrackId> = (queue.iter())
            .chain(self.source_queue.iter())
            .map(|t| &t.id)
            .filter(|id| !is_temporary_track_id(&id.0) && reach.vouches_gone(&id.0))
            .cloned()
            .collect();
        for track in found {
            if gone.is_empty() {
                break;
            }
            gone.remove(&track.id);
        }
        let playing = self.session.as_ref().and_then(|s| s.open_track());
        self.gone_playing = playing.and_then(|id| gone.take(id));
        if let Some(s) = self.session.as_mut() {
            s.set_last_play_of(self.gone_playing.clone());
        }
        if !gone.is_empty() {
            self.remove_tracks(&gone);
        }
    }

    /// Takes the gone file off the queue once it has played.
    fn let_go_of_gone(&mut self) {
        let Some(gone) = &self.gone_playing else {
            return;
        };
        if self.session.as_ref().and_then(|s| s.open_track()) == Some(gone) {
            return;
        }
        let gone = self.gone_playing.take().into_iter().collect();
        self.remove_tracks(&gone);
        if let Some(s) = self.session.as_mut() {
            s.set_last_play_of(None);
        }
    }

    /// [`Command::RemoveTracks`]: the other rows from the last, then the playing one.
    fn remove_tracks(&mut self, ids: &std::collections::HashSet<TrackId>) {
        let generation = self.queue_generation;
        let (queue, index) = self.queue_and_index();
        let playing = usize::try_from(index).ok().filter(|r| *r < queue.len());
        let playing_goes = playing.is_some_and(|r| ids.contains(&queue[r].id));
        let stays = |r: usize| Some(r) == playing || !ids.contains(&queue[r].id);
        let kept: Vec<TrackDescriptor> = (0..queue.len())
            .filter(|r| stays(*r))
            .map(|r| queue[r].clone())
            .collect();
        if kept.len() != queue.len() {
            // As in `remove_row`, all of them at once: the queue changes one time.
            for (_, gone) in queue.iter().enumerate().filter(|(r, _)| !stays(*r)) {
                self.smart.removed(gone.id.clone());
                if let Some(ledger) = self.ledger_mut() {
                    ledger.unqueued(&gone.id);
                }
            }
            let index = playing.map_or(index, |p| (0..p).filter(|r| stays(*r)).count() as i32);
            self.apply_queue(kept, index);
        }
        if playing_goes {
            let (_, index) = self.queue_and_index();
            if let Ok(row) = usize::try_from(index) {
                self.remove_row(row);
            }
        }
        let listed = self.source_queue.len();
        self.source_queue.retain(|t| !ids.contains(&t.id));
        if self.source_queue.len() != listed && self.queue_generation == generation {
            // Only the order shuffle off returns to held them: it is saved with the queue.
            self.queue_generation += 1;
        }
    }

    /// The whole library, for a restored queue whose source was too long to save (the phone's
    /// `resolveResumeSourceQueue`). Other lists that long keep the queue as it is.
    fn take_source_from_library(&mut self) {
        let of_all = (self.queue_source.as_ref())
            .is_some_and(|s| s.kind == crate::source::QueueSourceKind::Tracks);
        if !self.source_left_out || !of_all || self.library.is_empty() {
            return;
        }
        self.source_left_out = false;
        self.source_queue = self.library.iter().map(TrackDescriptor::from).collect();
        if self.mode == ShuffleMode::Off {
            // Switched off before the library was there: only the few rows of the queue came back.
            let (queue, index) = self.queue_and_index();
            let current = usize::try_from(index).ok().and_then(|i| queue.get(i));
            if let Some(current) = current {
                let order = source_order_keeping_current(&self.source_queue, current);
                self.apply_queue(order.tracks, order.current_index);
            }
        }
    }

    /// Temporary tracks (files opened from outside the library) that the new library holds
    /// become its tracks, in place: the queue's order, its row, the position and whether it
    /// plays stay as they are, and the listen in progress goes on as the library track's, from
    /// its real start.
    fn adopt_library_tracks(&mut self) {
        let (queue, index) = self.queue_and_index();
        // By file; `None` for one looked for and not found.
        let mut found: HashMap<String, Option<TrackDescriptor>> = HashMap::new();
        let candidates: Vec<String> = queue
            .iter()
            .chain(self.source_queue.iter())
            .filter(|t| is_temporary_track_id(&t.id.0))
            .filter_map(|t| t.audio_uri.clone())
            .collect();
        for uri in candidates {
            if found.contains_key(&uri) {
                continue;
            }
            let own = self.library_track(&track_key(&pathcodec::from_address(&uri)));
            let copy = self.added_files.get(&uri).cloned();
            let track = own.or_else(|| self.library_track(&copy?));
            found.insert(uri, track);
        }
        if found.values().all(Option::is_none) {
            return;
        }
        let swap = |t: &TrackDescriptor| -> Option<TrackDescriptor> {
            if !is_temporary_track_id(&t.id.0) {
                return None;
            }
            found.get(t.audio_uri.as_ref()?)?.clone()
        };
        let mut renames: HashMap<TrackId, TrackId> = HashMap::new();
        let mut note = |from: &TrackId, to: &TrackId| {
            renames.entry(from.clone()).or_insert_with(|| to.clone());
        };
        let mut changed = false;
        let new_queue: Vec<TrackDescriptor> = queue
            .iter()
            .map(|t| match swap(t) {
                Some(d) => {
                    note(&t.id, &d.id);
                    changed = true;
                    d
                }
                None => t.clone(),
            })
            .collect();
        self.source_queue = self
            .source_queue
            .iter()
            .map(|t| match swap(t) {
                Some(d) => {
                    note(&t.id, &d.id);
                    d
                }
                None => t.clone(),
            })
            .collect();
        for (from, to) in &renames {
            if let Some(s) = self.session.as_mut() {
                s.ledger_mut().rename(from, to);
            }
            if let Some(p) = self.pending.as_mut() {
                if let Some(l) = p.ledger.as_mut() {
                    l.rename(from, to);
                }
            }
            if let Some(h) = self.history.as_mut() {
                h.rename(from, to);
            }
        }
        if changed {
            self.apply_queue(new_queue, index);
        } else if !renames.is_empty() {
            // Only the order shuffle off returns to changed: it is saved with the queue.
            self.queue_generation += 1;
        }
    }

    /// The queue's tracks as the library knows them now (tags edited since they were queued), in
    /// place: what plays plays on.
    fn refresh_library_tracks(&mut self) {
        let queued: HashSet<TrackId> = (self.queue_view().0.iter())
            .chain(self.source_queue.iter())
            .map(|t| &t.id)
            .filter(|id| !is_temporary_track_id(&id.0))
            .cloned()
            .collect();
        let fresh: HashMap<TrackId, TrackDescriptor> = queued
            .into_iter()
            .filter_map(|id| {
                let track = self.library_track(&id)?;
                Some((id, track))
            })
            .collect();
        let queue = refreshed_tracks(self.queue_view().0, &fresh);
        let source = refreshed_tracks(&self.source_queue, &fresh);
        if queue.is_none() && source.is_none() {
            return;
        }
        if let Some(source) = source {
            self.source_queue = source;
        }
        if let Some(queue) = queue {
            // Which song plays now, before the one after it is looked at.
            self.hear_session();
            match (self.session.as_mut(), self.pending.as_mut()) {
                (Some(s), _) => s.refresh_tracks(queue),
                (None, Some(p)) => p.queue = queue,
                (None, None) => {}
            }
        }
        self.queue_refreshed();
    }

    fn library_track(&mut self, id: &TrackId) -> Option<TrackDescriptor> {
        let library = &self.library;
        let index = self.library_index.get_or_insert_with(|| {
            library
                .iter()
                .enumerate()
                .map(|(i, t)| (t.id.clone(), i))
                .collect()
        });
        index
            .get(id)
            .and_then(|i| self.library.get(*i))
            .map(TrackDescriptor::from)
    }

    /// Files opened from outside play as the queue (AppPlayback.kt:94-112 plays an opened file
    /// with `play(listOf(track), 0)`); one the library does not hold is a temporary track. When none
    /// of them can be played, the queue there is (at launch, the saved one) stays, with the
    /// collection it was started from.
    fn open_files(&mut self, paths: &[PathBuf]) {
        let paths = expand_opened_with(paths, &mut || self.feed_song());
        let artists = std::mem::take(&mut self.opened_artists);
        // The artists' source changed: the details are made again even for the same track.
        self.media_details_key = None;
        let mut tracks = Vec::new();
        let mut failed = Vec::new();
        let mut unread = None;
        for path in &paths {
            let id = track_key(path);
            if let Some(track) = self.library_track(&id) {
                tracks.push(track);
                continue;
            }
            let read = self.temporary_track(path);
            self.feed_song();
            match read {
                Ok(track) => tracks.push(track),
                Err(e) => {
                    failed.push(format!("{}: {e}", path.display()));
                    unread = Some(FailedFile {
                        title: file_name(path),
                        unsupported: false,
                    });
                }
            }
        }
        let mut unplayable = Vec::new();
        let mut starts = false;
        for track in &tracks {
            let path = track.file().unwrap_or_default();
            match self.factory.open(&path) {
                Ok(_) => {
                    starts = true;
                    break;
                }
                Err(e) => unplayable.push((path, e)),
            }
            self.feed_song();
        }
        if starts {
            self.set_source(None);
            self.pick_surface = Some(PickSurface::External);
            self.user_starts += 1;
            self.smart.listener_acted();
            // Those that will not play are told of as they are passed over.
            self.start_queue(tracks, 0, 0, HashMap::new(), false);
        } else {
            for (path, e) in unplayable {
                failed.push(format!("{}: {e}", path.display()));
                unread = Some(FailedFile {
                    title: file_name(&path),
                    unsupported: matches!(e, lj_core::Error::Unsupported(_)),
                });
            }
            self.opened_artists = artists;
        }
        // After the start, which clears the error of what played before.
        if !failed.is_empty() {
            self.last_error = Some(failed.join("; "));
            self.failed_file = unread;
            self.file_failures += 1;
            self.failed_songs = failed.len();
            if starts {
                // What played before is over: it neither counts nor ends this row of failures.
                self.failed_files.clear();
                self.failed_in = None;
            }
        }
    }

    /// Keeps the song that plays fed amid a command that reads many files.
    fn feed_song(&mut self) {
        if let Some(s) = self.session.as_mut() {
            s.feed();
        }
    }

    fn temporary_track(&mut self, path: &Path) -> std::io::Result<TrackDescriptor> {
        let meta = std::fs::metadata(path)?;
        if !meta.is_file() {
            return Err(std::io::Error::other("not a file"));
        }
        let hash = content_hash(path, meta.len())?;
        let tags = self
            .tags
            .as_ref()
            .and_then(|t| t.read(path).ok())
            .unwrap_or_default();
        let track = Track::from_tags(path.to_path_buf(), tags, meta.len(), 0);
        let mut descriptor = TrackDescriptor::from(&track);
        descriptor.id = temporary_track_id(&hash);
        // The descriptor keeps only the joined credit; the media controls want the list.
        self.opened_artists
            .insert(descriptor.id.clone(), track.artists);
        Ok(descriptor)
    }

    /// Gives the media controls the playing track's cover once per track. The file is read on a
    /// thread of its own (a cover can be megabytes), which wakes the player when it is read; the
    /// answer is taken on that tick, and an answer for a track that is no longer playing is
    /// dropped.
    fn publish_artwork(&mut self) {
        let id = self.state.track.as_ref().map(|t| t.id.0.clone());
        if let Some(rx) = &self.media_art {
            match rx.try_recv() {
                Ok((for_id, art, there)) => {
                    self.media_art = None;
                    if Some(&for_id) == id.as_ref() {
                        let known = self.media_art_none.take().filter(|(of, _)| *of == for_id);
                        let shown = self.media_art_shown.take().filter(|(of, _)| *of == for_id);
                        let news = match (&art, &shown) {
                            (Some(art), Some((_, shown))) => art.bytes != *shown,
                            (Some(_), None) => true,
                            // A file that cannot be read now takes no cover away.
                            (None, Some(_)) => there,
                            (None, None) => known.is_none(),
                        };
                        self.media_art_shown = match &art {
                            Some(art) => Some((for_id.clone(), art.bytes.clone())),
                            None => shown.filter(|_| !there),
                        };
                        if art.is_none() {
                            self.media_art_none = Some((for_id, !there));
                        }
                        if let Some(m) = self.media.as_mut().filter(|_| news) {
                            m.set_artwork(art);
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.media_art = None,
            }
        }
        if id == self.media_art_for {
            return;
        }
        self.media_art_for = id.clone();
        let path = self.state.track.as_ref().and_then(|t| t.file());
        let (Some(id), Some(path)) = (id, path) else {
            self.media_art = None;
            self.media_art_none = None;
            self.media_art_shown = None;
            if let Some(m) = self.media.as_mut() {
                m.set_artwork(None);
            }
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        self.media_art = Some(rx);
        let wake = self.wake.clone();
        let _ = std::thread::Builder::new()
            .name("lj-media-art".into())
            .spawn(move || {
                let art = read_artwork(&path);
                let there = std::fs::metadata(&path).is_ok();
                if tx.send((id, art, there)).is_ok() {
                    if let Some(wake) = wake {
                        wake();
                    }
                }
            });
    }

    fn sleep_timer(&mut self, request: SleepRequest) {
        let now = (self.clock)();
        match request {
            SleepRequest::Minutes(minutes) => self.sleep.start_countdown(minutes, now),
            SleepRequest::EndOfTrack => {
                if let Some(np) = self.now_playing() {
                    let (queue, _) = queue_of(&self.session, &self.pending);
                    self.sleep.start_at_end_of_track(&np, queue);
                }
            }
            SleepRequest::Cancel => self.sleep.cancel(),
        }
    }

    fn apply_sleep_requests(&mut self) {
        let host = self.sleep.host_mut();
        let pause = std::mem::take(&mut host.pause);
        let finishing = host.finishing.take();
        if let Some(s) = self.session.as_mut() {
            if let Some(f) = finishing {
                s.set_finishing_current_track(f);
            }
        }
        if pause {
            self.pause();
        }
    }

    /// The player's state, its queue left out; `None` with nothing there.
    fn now_playing(&self) -> Option<NowPlaying> {
        match (&self.session, &self.pending) {
            (Some(s), _) => Some(s.now_playing_without_queue()),
            (None, Some(p)) => Some(waiting(p, self.repeat)),
            (None, None) => None,
        }
    }

    /// Takes in what the session has to tell. Everywhere but where the session goes: a SMART queue
    /// that ran out is noted here, and only the first to hear of the end learns that it played.
    fn hear_session(&mut self) {
        if let Some(s) = self.session.as_mut() {
            s.poll();
        }
        self.note_smart_queue_end();
        // A song whose file broke has no end to wait for: the music has stopped, and Play later is
        // not held to that song.
        let stopped = |s: &PlaybackSession<AppOpener>| !s.is_playing() && s.stopped_within();
        if self.state.playing
            && self.sleep.state() == SleepTimerState::EndOfTrack
            && self.session.as_ref().is_some_and(stopped)
        {
            self.sleep.cancel();
            self.apply_sleep_requests();
        }
    }

    fn shutdown(&mut self) {
        let now = (self.clock)();
        if let Some(s) = self.session.as_mut() {
            s.poll();
        }
        self.publish(now, true);
        if let Some(h) = self.history.as_mut() {
            h.flush(now);
            // Quitting during a restore: what was held stays on disk for the next start.
            h.quit();
        }
        // Quitting while playing comes back paused at the exact place. The place alone first: it
        // is there at once, should the system not wait for the queue.
        self.save(false);
        self.save_whole_at_quit();
        if let Some(m) = self.media.as_mut() {
            m.set_now_playing(None);
        }
        self.teardown();
        self.shut = true;
    }

    /// Whether [`Command::Shutdown`] was handled.
    pub fn is_shut_down(&self) -> bool {
        self.shut
    }

    /// Publishes the state as it is now, position included (the window's state is otherwise up to
    /// half a second behind in its position).
    pub fn publish_now(&mut self) -> &PlayerState {
        let now = (self.clock)();
        self.publish(now, true);
        &self.state
    }

    // ----- time -----

    /// Moves time on: feeds the decoders, reads the device's news, ends a settled pause's listen,
    /// runs the sleep timer, publishes the state. While sound plays, call it after every
    /// [`busy_wait_ms`](Self::busy_wait_ms).
    pub fn tick(&mut self) {
        if self.shut {
            return;
        }
        let now = self.note_clock();
        let passed = Duration::from_millis(now.saturating_sub(self.ticked_at).max(0) as u64);
        self.ticked_at = now;
        while let Some(event) = self.output.poll_event() {
            match event {
                OutputEvent::DeviceChanged => {
                    let Some(format) = self.format else { continue };
                    match self.output.device_format(format) {
                        Ok(f) if f == format => {}
                        Ok(f) => {
                            eprintln!(
                                "[player] the device now runs at {} Hz, {} ch: opening it again",
                                f.sample_rate, f.channels
                            );
                            self.rebuild();
                        }
                        Err(e) => {
                            self.last_error = Some(format!("{}: {e}", crate::state::DEVICE_ERROR));
                            self.rebuild();
                        }
                    }
                }
                OutputEvent::DeviceLost(why) => {
                    eprintln!("[player] the sound device is gone ({why}): opening the default one");
                    // An error only if none can be opened (`ensure_session` says it): on Windows
                    // headphones plugged in come as a lost device too, and the music goes on.
                    self.rebuild();
                }
                OutputEvent::Unplugged => {
                    eprintln!("[player] what played was pulled out: paused");
                    // Paused first, so that not a moment of it sounds on the device opened now.
                    self.pause();
                    self.rebuild();
                }
                // Another device was chosen, or the chosen one is back: nothing went wrong.
                OutputEvent::Reopen => {
                    eprintln!("[player] opening the sound device again for the chosen output");
                    self.rebuild();
                }
            }
        }
        self.follow_output();
        if self.session.is_none() && self.pending.as_ref().is_some_and(|p| p.play) {
            self.ensure_session();
        }
        if let Some(s) = self.session.as_mut() {
            let silent = s.waits_in_silence();
            s.opener_mut().time_passed(passed, silent);
        }
        self.hear_session();
        if let Some(s) = self.session.as_mut() {
            let failures = s.take_failures();
            for line in failure_notes(&failures) {
                eprintln!("[player] {line}");
            }
            let play = s.ledger().current();
            let play = play.map(|p| (p.sequence, p.track_id.clone()));
            self.note_failures(&failures, play);
            let Some(s) = self.session.as_ref() else {
                return;
            };
            let sounding = s.status().sounding();
            if s.is_playing() {
                self.wake_output();
            } else if sounding && now - *self.stopping_since.get_or_insert(now) < STOPPING_MS {
                self.quiet_since = None;
            } else {
                let since = *self.quiet_since.get_or_insert(now);
                if !self.output_paused && now - since >= QUIET_MS {
                    self.suspend_output();
                }
            }
        }
        self.let_go_of_gone();
        if self.sleep.state() != SleepTimerState::Off {
            self.sleep.tick(now);
            if let Some(np) = self.now_playing() {
                let (queue, _) = queue_of(&self.session, &self.pending);
                self.sleep.on_state(&np, queue);
            }
            self.apply_sleep_requests();
        }
        if let Some(h) = self.history.as_mut() {
            h.tick(now);
        }
        self.smart_top_up();
        self.publish(now, false);
        if self.save_due_ms().is_some_and(|due| now >= due) {
            self.save(self.state.playing);
        }
        // A cover read for the media controls may be ready while nothing else changed (paused).
        if self.media_art.is_some() {
            self.publish_artwork();
        }
    }

    /// Puts files that failed into `last_error`, each once until another file has played: a file
    /// reached again as the queue goes round failed anew, but a queue with nothing else to play
    /// (repeat-one of a broken file, repeat-all of nothing but broken ones) goes round for ever
    /// and would tell of it for ever. `play` is the play on now.
    fn note_failures(&mut self, failures: &[PlaybackFailure], play: Option<(i64, TrackId)>) {
        if self.last_error.is_none() {
            // The listener started something since: whatever fails now is news.
            self.failed_files.clear();
            self.failed_songs = 0;
        }
        if self.failed_songs == 0 && failures.is_empty() {
            return;
        }
        if play.as_ref().map(|p| p.0) != self.failed_in.as_ref().map(|p| p.0) {
            let over = std::mem::replace(&mut self.failed_in, play);
            if over.is_some_and(|(_, track)| !self.failed_files.contains(&track)) {
                self.failed_files.clear();
                self.failed_songs = 0;
            }
        }
        let new = |f: &&PlaybackFailure| !self.failed_files.contains(&f.track_id);
        if let Some(last) = failures.iter().rev().find(new) {
            self.last_error = Some(failure_words(last));
            self.failed_file = Some(FailedFile {
                title: (last.title.clone().filter(|t| !t.trim().is_empty()))
                    .unwrap_or_else(|| pathcodec::name_in_id(&last.track_id.0).unwrap_or_default()),
                unsupported: last.unsupported_format,
            });
            self.file_failures += 1;
        }
        for failure in failures {
            if self.failed_files.insert(failure.track_id.clone()) {
                self.failed_songs += 1;
            }
        }
    }

    // ----- publishing -----

    /// Volume normalization's turn (`LoudnessNormalizer`): the playing track and the row after it
    /// are measured when they need to be, and the session gets the gains whenever they change.
    fn normalize(&mut self) {
        let (queue, index) = queue_of(&self.session, &self.pending);
        let row = |offset: usize| {
            usize::try_from(index)
                .ok()
                .and_then(|i| queue.get(i + offset))
        };
        let changed = self.normalizer.step(row(0), row(1));
        if changed || !self.volumes_sent {
            if let Some(s) = self.session.as_mut() {
                s.set_track_volumes(self.normalizer.volumes());
                self.volumes_sent = true;
            }
        }
    }

    /// A file that was away when its loudness and its cover were looked for (on a drive not
    /// plugged in) may be back, now that it is played. Whether its loudness is looked for again.
    fn look_at_files_again(&mut self) -> bool {
        if matches!(self.media_art_none, Some((_, true))) {
            self.media_art_for = None;
        }
        self.normalizer.look_again()
    }

    /// Where the session reads seams' fits: SMART's, when it has a planner.
    fn transition_fits(&self) -> Box<dyn TransitionFitSource + Send> {
        self.planner
            .as_ref()
            .and_then(|p| p.transition_fits())
            .unwrap_or_else(|| Box::new(NoTransitionFits))
    }

    /// The gains the session applies now (tests).
    pub fn track_volumes(&self) -> HashMap<TrackId, f32> {
        self.session
            .as_ref()
            .map(|s| s.track_volumes().clone())
            .unwrap_or_default()
    }

    fn build_state(&mut self) -> PlayerState {
        let np = self.now_playing().unwrap_or_else(|| NowPlaying::new(false));
        if self.queue_arc_generation != self.queue_generation {
            self.queue_arc = match (&self.session, &self.pending) {
                (Some(s), _) => Arc::from(s.queue()),
                (None, Some(p)) => Arc::from(p.queue.as_slice()),
                (None, None) => Arc::from(Vec::new()),
            };
            self.queue_arc_generation = self.queue_generation;
        }
        // While a song is being opened the last start is the one before it.
        let play_number = (np.playback_start.as_ref())
            .filter(|start| (np.track.as_ref()).is_some_and(|t| t.id == start.track_id))
            .map(|start| start.sequence);
        PlayerState {
            track: np.track,
            playing: np.is_playing,
            position_ms: np.position_ms,
            duration_ms: np.duration_ms,
            queue: self.queue_arc.clone(),
            queue_version: self.queue_arc_generation,
            queue_index: np.queue_index,
            source: self.queue_source.clone(),
            repeat: self.repeat,
            shuffle_mode: self.mode,
            smart_available: self.smart.available,
            smart_planning: self.smart.planning()
                && np.queue_index + 1 >= self.queue_arc.len() as i32,
            smart_continuations: self.smart.continuations(),
            volume: self.volume,
            crossfade_seconds: self.crossfade_seconds,
            normalize_volume: self.normalizer.enabled(),
            normalization: self.normalizer.status(),
            adaptive_crossfade: self.adaptive_crossfade,
            equalizer: self.equalizer,
            stream_rate: self.session.as_ref().map(|_| self.stream_rate),
            output_choice: self.selection.choice(),
            output_device: self.output_device.clone(),
            output_fell_back: self.output_fell_back,
            output_route: self.route_key.clone(),
            output_levels: self.levels.text(),
            sleep_timer: self.sleep.state(),
            last_error: self.last_error.clone(),
            failed_file: (self.failed_file.clone())
                .filter(|_| (self.last_error.as_deref()).is_some_and(|e| !device_error(e))),
            file_failures: self.file_failures,
            failed_songs: self.failed_songs,
            user_starts: self.user_starts,
            play_number,
            history_clearing: self.history_clearing,
        }
    }

    fn publish(&mut self, now: i64, force: bool) {
        self.normalize();
        let mut state = self.build_state();
        if state.playing && !self.state.playing && self.look_at_files_again() {
            self.normalize();
            state = self.build_state();
        }
        let changed = !same_but_position(&state, &self.state);
        let moved = state.position_ms != self.state.position_ms;
        if !(force || changed || (moved && now - self.published_at >= POSITION_PUBLISH_MS)) {
            if self.media_position_due(state.position_ms, now) {
                self.publish_media(false, state.position_ms);
            }
            return;
        }
        self.published_at = now;
        self.state = state;
        let left_under = (self.session.as_mut()).and_then(|s| s.take_left_under());
        if let Some(h) = self.history.as_mut() {
            let start = self
                .session
                .as_ref()
                .and_then(|s| s.now_playing_without_queue().playback_start);
            let current = self.state.track.as_ref().map(|t| &t.id);
            let (smart_plan_position, personal_changed) =
                current.map_or((None, None), |id| self.smart.pick_of(id));
            let view = HistoryView {
                track_id: self.state.track.as_ref().map(|t| t.id.clone()),
                position_ms: self.state.position_ms,
                duration_ms: self.state.duration_ms,
                playing: self.state.playing,
                start,
                shuffle_mode: shuffle_mode_name(self.mode),
                smart_plan_position,
                personal_changed,
                pick_surface: self.pick_surface,
                parent_id: self.queue_parent.clone(),
            };
            h.on_state_after(&view, &self.state.queue, left_under, now);
        }
        self.publish_media(changed, self.state.position_ms);
        self.save(self.state.playing);
        for listener in self.listeners.iter_mut() {
            listener(&self.state);
        }
    }

    /// Whether the system's panel is to be told `position_ms` now because it is not where the
    /// panel has it: it runs on by itself from the position told last while playing. A jump too
    /// soon after that is remembered, and the player wakes for it.
    fn media_position_due(&mut self, position_ms: i64, now: i64) -> bool {
        self.media_behind = false;
        let Some((told, at)) = &self.media_published else {
            return false;
        };
        let passed = now.saturating_sub(*at).max(0);
        let run = if told.playing { passed } else { 0 };
        let expected = i64::try_from(told.position_ms)
            .unwrap_or(i64::MAX)
            .saturating_add(run);
        // A pause fades out, and the position moves on a little meanwhile.
        let sounding =
            !self.output_paused && (self.session.as_ref()).is_some_and(|s| s.status().sounding());
        let slack = if told.playing || sounding {
            MEDIA_JUMP_MS
        } else {
            0
        };
        if position_ms.max(0).saturating_sub(expected).abs() <= slack {
            return false;
        }
        let due = passed >= MEDIA_JUMP_GAP_MS;
        self.media_behind = !due;
        due
    }

    fn publish_media(&mut self, changed: bool, position_ms: i64) {
        if self.media.is_none() {
            return;
        }
        self.publish_artwork();
        // The details go first and only when they changed; a change is published at once, as
        // it takes effect with the next `set_now_playing`.
        let details_changed = self.media_details_due();
        let now_ms = (self.clock)();
        let jumped = self.media_position_due(position_ms, now_ms);
        let Some(media) = self.media.as_mut() else {
            return;
        };
        if details_changed {
            media.set_details(self.media_details.as_ref());
        }
        let now = self.state.track.as_ref().map(|t| lj_core::NowPlaying {
            title: t.title.clone().unwrap_or_default(),
            artist: t.artist.clone().unwrap_or_default(),
            album: t.album.clone().unwrap_or_default(),
            duration_ms: self.state.duration_ms.max(0) as u64,
            position_ms: position_ms.max(0) as u64,
            playing: self.state.playing,
        });
        let due = details_changed
            || jumped
            || match &self.media_published {
                None => true,
                Some((old, at)) => {
                    changed
                        || old.title != now.as_ref().map(|n| n.title.clone()).unwrap_or_default()
                        || now_ms - at >= MEDIA_PUBLISH_MS
                }
            };
        if !due {
            return;
        }
        media.set_now_playing(now.as_ref());
        self.media_behind = false;
        self.media_published = Some((
            now.unwrap_or(lj_core::NowPlaying {
                title: String::new(),
                artist: String::new(),
                album: String::new(),
                duration_ms: 0,
                position_ms: 0,
                playing: false,
            }),
            now_ms,
        ));
    }

    /// Brings [`Self::media_details`] up to date; true when they changed. They are made again
    /// only when what they come from may have (the track, its row, the queue's length, repeat,
    /// the mode, the volume): not on every position update.
    fn media_details_due(&mut self) -> bool {
        let key = (
            self.state.track.as_ref().map(|t| t.id.clone()),
            self.state.queue_index,
            self.state.queue.len(),
            self.repeat,
            self.mode,
            self.volume.to_bits(),
        );
        if self.media_details_key.as_ref() == Some(&key) {
            return false;
        }
        self.media_details_key = Some(key);
        let details = self.media_details_now();
        if details == self.media_details {
            return false;
        }
        self.media_details = details;
        true
    }

    /// What the media controls show beside the title: every artist as its own entry (the
    /// library's list; the credit line alone for a file it does not hold), the album artists
    /// and genres split, the numbers, and the player's repeat, shuffle and volume, which are
    /// told with no track too, where they are not the usual ones.
    fn media_details_now(&mut self) -> Option<lj_core::MediaDetails> {
        let own = lj_core::MediaDetails {
            repeat: match self.repeat {
                RepeatMode::Off => lj_core::MediaRepeat::Off,
                RepeatMode::All => lj_core::MediaRepeat::All,
                RepeatMode::One => lj_core::MediaRepeat::One,
            },
            shuffle: self.mode != ShuffleMode::Off,
            volume: self.volume,
            ..lj_core::MediaDetails::default()
        };
        let Some(t) = self.state.track.clone() else {
            return (own != lj_core::MediaDetails::default()).then_some(own);
        };
        let split = |v: &Option<String>| {
            v.as_deref()
                .map(lj_core::MediaDetails::split_joined)
                .unwrap_or_default()
        };
        let number = |n: Option<i32>| n.and_then(|n| u32::try_from(n).ok()).filter(|&n| n > 0);
        let listed = self.library_artists(&t.id);
        let artists = if listed.is_empty() {
            t.artist.iter().filter(|a| !a.is_empty()).cloned().collect()
        } else {
            listed
        };
        let last = self.state.queue.len().saturating_sub(1);
        Some(lj_core::MediaDetails {
            track_id: t.id.0.clone(),
            path: t.file(),
            artists,
            album_artists: split(&t.album_artist),
            genres: split(&t.genre),
            track_number: number(t.track_number),
            disc_number: number(t.disc_number),
            // Next has somewhere to go: a row after this one, a queue that repeats (one song
            // that repeats is not left by it), or SMART, which adds the next. Previous always
            // does (it starts the track over).
            can_go_next: usize::try_from(self.state.queue_index).is_ok_and(|i| i < last)
                || self.repeat == RepeatMode::All
                || self.mode == ShuffleMode::Smart,
            can_go_previous: true,
            ..own
        })
    }

    /// The list of a track's artists: the library's, or an opened file's own (empty when
    /// neither knows the track).
    fn library_artists(&mut self, id: &TrackId) -> Vec<String> {
        if let Some(a) = self.opened_artists.get(id) {
            return a.clone();
        }
        let library = &self.library;
        let index = self.library_index.get_or_insert_with(|| {
            library
                .iter()
                .enumerate()
                .map(|(i, t)| (t.id.clone(), i))
                .collect()
        });
        index
            .get(id)
            .and_then(|i| self.library.get(*i))
            .map(|t| t.artists.clone())
            .unwrap_or_default()
    }

    fn save_key(&self) -> SaveKey {
        SaveKey {
            queue_generation: self.queue_generation,
            repeat: self.repeat,
            mode: self.mode,
            volume: self.volume,
            crossfade: self.crossfade_seconds,
            normalize: self.normalizer.enabled(),
            adaptive: self.adaptive_crossfade,
            equalizer: self.equalizer,
            output_device: self.selection.choice().to_stored(),
            output_levels: self.levels.text(),
            source: (self.queue_source.as_ref()).map(|s| s.saved(self.remember_searches)),
        }
    }

    /// The row and the position to save. `playing` says how the position is rounded.
    fn place(&self, playing: bool) -> (i32, i64) {
        let position_ms = resume_position_ms(self.state.position_ms, playing);
        (self.state.queue_index, position_ms)
    }

    /// Writes what changed of the saved state: all of it when the queue did, or a setting that
    /// has rested; the place alone when only that moved. `playing` says how it is rounded.
    fn save(&mut self, playing: bool) {
        // Shut down, there is no queue left to look at: what was saved then stands.
        let Some(path) = self.save_path.clone().filter(|_| !self.shut) else {
            return;
        };
        let now = (self.clock)();
        let key = self.save_key();
        let place = self.place(playing);
        let mut whole = false;
        if self.saved.key.as_ref() == Some(&key) {
            self.saved.resting = None;
        } else {
            let queue_changed = self
                .saved
                .key
                .as_ref()
                .is_none_or(|k| k.queue_generation != key.queue_generation);
            let since = match &self.saved.resting {
                Some((resting, since)) if *resting == key => *since,
                _ => {
                    self.saved.resting = Some((key.clone(), now));
                    now
                }
            };
            whole = queue_changed || now - since >= SETTINGS_REST_MS;
        }
        // No stamp a place file could name (a first save, a file of an older version).
        whole |= self.saved.place != place && self.saved.stamp.is_empty();
        if !whole && self.saved.place == place {
            return;
        }
        let failed_at = self.saved.failed_at;
        // Only while playing, where the next state comes by itself. At rest a state is a command's
        // (a pause, a seek): put off, it would never be written.
        if playing && failed_at.is_some_and(|at| (0..SAVE_RETRY_MS).contains(&(now - at))) {
            return;
        }
        let written = if whole {
            self.save_whole(&path, key, place)
        } else if self.state.queue.len() > persist::MAX_SAVED_QUEUE {
            // Saved as no queue at all: there is no row to come back to.
            self.saved.place = place;
            Ok(())
        } else {
            // A place file that cannot be replaced (its rights, another program holding it) while
            // the big one can: all of it then.
            persist::save_place(&path, &self.saved.stamp, place.0, place.1)
                .map(|()| self.saved.place = place)
                .or_else(|_| self.save_whole(&path, key, place))
        };
        self.saved.failed_at = None;
        if let Err(e) = written {
            self.saved.failed_at = Some(now);
            eprintln!("[player] cannot save the queue: {e}");
        }
    }

    /// When a changed setting has rested and is to be written ([`tick`](Self::tick) does it).
    /// `None`: nothing waits (or the last write failed: the next news tries again).
    fn save_due_ms(&self) -> Option<i64> {
        let (_, since) = self.saved.resting.as_ref()?;
        self.save_path.as_ref()?;
        (self.saved.failed_at.is_none()).then(|| since.saturating_add(SETTINGS_REST_MS))
    }

    /// Everything in the one file an older version of the program reads, the place too, and
    /// whatever setting still rested.
    fn save_whole_at_quit(&mut self) {
        let Some(path) = self.save_path.clone() else {
            return;
        };
        let key = self.save_key();
        let place = self.place(false);
        let whole_place = self.saved.whole_place.unwrap_or(self.saved.place);
        if self.saved.key.as_ref() == Some(&key) && whole_place == place {
            return;
        }
        if let Err(e) = self.save_whole(&path, key, place) {
            eprintln!("[player] cannot save the queue: {e}");
        }
    }

    /// Writes `playback.json` with a new stamp. The place file, of an older stamp now, no longer
    /// counts; the place is in this file.
    fn save_whole(&mut self, path: &Path, key: SaveKey, place: (i32, i64)) -> std::io::Result<()> {
        let queue = &self.state.queue;
        let queued: HashSet<&TrackId> = queue.iter().map(|t| &t.id).collect();
        let source_left_out =
            self.source_left_out || self.source_queue.len() > persist::MAX_SAVED_QUEUE;
        let saved = SavedPlayback {
            queue: if queue.len() <= persist::MAX_SAVED_QUEUE {
                queue.iter().map(persist::SavedTrack::from).collect()
            } else {
                Vec::new()
            },
            index: place.0,
            position_ms: place.1,
            source_left_out,
            source_queue: if !source_left_out {
                self.source_queue
                    .iter()
                    .map(persist::SavedTrack::from)
                    .collect()
            } else {
                Vec::new()
            },
            repeat: repeat_name(self.repeat).into(),
            shuffle: self.mode != ShuffleMode::Off,
            shuffle_mode: shuffle_mode_name(self.mode).into(),
            smart_continuation_ids: {
                let mut ids: Vec<String> = self
                    .smart
                    .continuation_ids
                    .iter()
                    .filter(|id| queued.contains(*id))
                    .map(|id| id.0.clone())
                    .collect();
                ids.sort();
                ids
            },
            smart_plan_positions: self
                .smart
                .plan_positions
                .iter()
                .filter(|(id, p)| **p >= 1 && queued.contains(*id))
                .map(|(id, p)| (id.0.clone(), *p))
                .collect(),
            volume: self.volume,
            crossfade_seconds: self.crossfade_seconds,
            normalize_volume: self.normalizer.enabled(),
            adaptive_crossfade: self.adaptive_crossfade,
            equalizer: (&self.equalizer).into(),
            output_device: key.output_device.clone(),
            output_levels: key.output_levels.as_deref().map(String::from),
            source_kind: key.source.as_ref().map(|s| s.kind.name().into()),
            source_name: key.source.as_ref().and_then(|s| s.name.clone()),
            source_reference: key.source.as_ref().and_then(|s| s.reference.clone()),
            stamp: persist::new_stamp(),
            ..SavedPlayback::default()
        };
        persist::save(path, &saved)?;
        self.saved = Saved {
            key: Some(key),
            whole_place: Some(place),
            stamp: saved.stamp,
            place,
            resting: None,
            failed_at: None,
        };
        Ok(())
    }
}

/// Whether two states differ in nothing but the position.
fn same_but_position(a: &PlayerState, b: &PlayerState) -> bool {
    a.track == b.track
        && a.playing == b.playing
        && a.duration_ms == b.duration_ms
        && Arc::ptr_eq(&a.queue, &b.queue)
        && a.queue_index == b.queue_index
        && a.source == b.source
        && a.repeat == b.repeat
        && a.shuffle_mode == b.shuffle_mode
        && a.smart_available == b.smart_available
        && a.smart_planning == b.smart_planning
        && Arc::ptr_eq(&a.smart_continuations, &b.smart_continuations)
        && a.volume == b.volume
        && a.crossfade_seconds == b.crossfade_seconds
        && a.normalize_volume == b.normalize_volume
        && a.normalization == b.normalization
        && a.adaptive_crossfade == b.adaptive_crossfade
        && a.equalizer == b.equalizer
        && a.stream_rate == b.stream_rate
        && a.output_choice == b.output_choice
        && a.output_device == b.output_device
        && a.output_fell_back == b.output_fell_back
        && a.output_route == b.output_route
        && a.output_levels == b.output_levels
        && a.sleep_timer == b.sleep_timer
        && a.last_error == b.last_error
        && a.failed_file == b.failed_file
        && a.file_failures == b.file_failures
        && a.user_starts == b.user_starts
        && a.play_number == b.play_number
        && a.history_clearing == b.history_clearing
}

/// A file's content as a short name (FNV-1a, 64 bits, hex): a temporary track's id. Its length
/// and four pieces of it, from the start to the end: a whole album read through on a slow drive
/// would keep the player from everything else.
fn content_hash(path: &Path, len: u64) -> std::io::Result<String> {
    use std::io::{Seek as _, SeekFrom};
    const PIECE: u64 = 64 * 1024;
    let mut file = std::fs::File::open(path)?;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut take = |bytes: &[u8]| {
        for b in bytes {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    take(&len.to_le_bytes());
    let mut piece = Vec::with_capacity(PIECE as usize);
    if len <= 4 * PIECE {
        file.read_to_end(&mut piece)?;
        take(&piece);
    } else {
        for i in 0..4 {
            piece.clear();
            file.seek(SeekFrom::Start((len - PIECE) * i / 3))?;
            file.by_ref().take(PIECE).read_to_end(&mut piece)?;
            take(&piece);
        }
    }
    Ok(format!("{hash:016x}"))
}

impl Drop for PlayerCore {
    fn drop(&mut self) {
        // Dropped without a shutdown: a setting that still rested is not lost.
        if !self.shut && self.saved.resting.is_some() {
            self.save_whole_at_quit();
        }
        self.output.stop();
    }
}
/// How deep "open" looks into a folder that holds only folders (an artist's folder of albums).
pub const OPEN_DEPTH: usize = 4;
/// At most this many files from one opened folder.
pub const OPEN_LIMIT: usize = 5000;

/// What "open" plays: files as given; a folder gives the audio files directly in it, by file
/// name in natural order ("2 Intro" before "10 Outro"). A folder with no audio files of its own
/// (an artist's folder of album folders) gives those of its sub-folders instead, down to
/// [`OPEN_DEPTH`] levels: in each folder its sub-folders first, in natural order, then its own
/// files; at most [`OPEN_LIMIT`] files. Hidden entries (".name") are skipped. The phone opens
/// single files only, so the folder rule is the desktop's own; it plays them as a temporary
/// queue like any opened file (library files keep their library identity).
pub fn expand_opened(paths: &[PathBuf]) -> Vec<PathBuf> {
    expand_opened_with(paths, &mut || {})
}

/// [`expand_opened`], calling `between` again and again on the way: a drive may take seconds.
pub fn expand_opened_with(paths: &[PathBuf], between: &mut dyn FnMut()) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for path in paths {
        if !path.is_dir() {
            out.push(path.clone());
            continue;
        }
        let (dirs, files) = folder_entries(path, between);
        if !files.is_empty() {
            out.extend(files.into_iter().take(OPEN_LIMIT));
            continue;
        }
        let mut found = Vec::new();
        for dir in dirs {
            descend(&dir, 1, &mut found, between);
        }
        out.extend(found);
    }
    out
}

/// The files under `dir` (at `depth` below the opened folder): sub-folders first, then its own.
fn descend(dir: &Path, depth: usize, out: &mut Vec<PathBuf>, between: &mut dyn FnMut()) {
    if depth > OPEN_DEPTH || out.len() >= OPEN_LIMIT {
        return;
    }
    let (dirs, files) = folder_entries(dir, between);
    for sub in dirs {
        descend(&sub, depth + 1, out, between);
    }
    let room = OPEN_LIMIT.saturating_sub(out.len());
    out.extend(files.into_iter().take(room));
}

/// A folder's sub-folders and audio files, each in natural name order, hidden ones left out.
fn folder_entries(dir: &Path, between: &mut dyn FnMut()) -> (Vec<PathBuf>, Vec<PathBuf>) {
    between();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (Vec::new(), Vec::new());
    };
    let (mut dirs, mut files) = (Vec::new(), Vec::new());
    for (i, entry) in entries.filter_map(|e| e.ok()).enumerate() {
        if i % 64 == 63 {
            between();
        }
        let p = entry.path();
        if p.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with('.'))
        {
            continue;
        }
        // The folder's listing tells the kind; only a link is followed.
        let kind = entry.file_type().ok().filter(|k| !k.is_symlink());
        if kind.map_or_else(|| p.is_dir(), |k| k.is_dir()) {
            dirs.push(p);
        } else if is_audio_file(&p) && kind.map_or_else(|| p.is_file(), |k| k.is_file()) {
            files.push(p);
        }
    }
    let by_name = |a: &PathBuf, b: &PathBuf| {
        let name = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().into_owned());
        lj_library::natural_order::compare_natural(
            &name(a).unwrap_or_default(),
            &name(b).unwrap_or_default(),
        )
    };
    dirs.sort_by(by_name);
    files.sort_by(by_name);
    (dirs, files)
}

/// A track's id, its cover, and whether its file was there.
type ArtworkRead = (String, Option<lj_core::Artwork>, bool);

/// A track's cover, as the system panels take it: a JPEG or PNG as stored; a WebP, GIF, BMP or
/// HEIC (where this system decodes it) as a PNG made from the decoded picture
/// (`lj_platform::pictures::media_artwork`). The one embedded in the file, else the one its
/// folder keeps ([`lj_core::library::folder_picture`]), as the window shows it.
pub fn read_artwork(path: &Path) -> Option<lj_core::Artwork> {
    const MOST: usize = lj_tags::MAX_COVER_BYTES as usize;
    let embedded = || {
        let source = lj_tags::FileSource::open(path).ok()?;
        let picture = lj_tags::read_cover(&source, lj_tags::MAX_COVER_BYTES).ok()??;
        lj_platform::pictures::media_artwork(picture.bytes, MOST)
    };
    let beside = || {
        let picture = lj_core::library::folder_picture(path)?;
        if std::fs::metadata(&picture).ok()?.len() > MOST as u64 {
            return None;
        }
        lj_platform::pictures::media_artwork(std::fs::read(&picture).ok()?, MOST)
    };
    embedded().or_else(beside)
}

fn is_audio_file(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        lj_core::library::AUDIO_EXTENSIONS
            .iter()
            .any(|a| a.eq_ignore_ascii_case(e))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A queue whose drive is unplugged: its files fail all at once, and the log keeps room for
    /// what comes after (it takes 1 MiB in a run).
    #[test]
    fn thousands_of_files_that_fail_at_once_take_a_few_lines_of_the_log() {
        let failure = |i: usize| PlaybackFailure {
            track_id: TrackId(format!("id{i}")),
            unsupported_format: false,
            title: i.is_multiple_of(2).then(|| format!("Song {i}")),
            message: Some("No such file or directory".into()),
        };
        let failures: Vec<_> = (0..10_000).map(failure).collect();
        let notes = failure_notes(&failures);
        assert_eq!(notes.len(), FAILURES_NAMED + 1);
        assert_eq!(notes[0], "Song 0: No such file or directory");
        assert_eq!(notes[1], "id1: No such file or directory");
        assert_eq!(notes[10], "and 9990 more files that cannot be played");
        assert_eq!(failure_notes(&failures[..10]).len(), 10);
        assert!(failure_notes(&[]).is_empty());
    }
}
