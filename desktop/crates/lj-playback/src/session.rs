// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The desktop's playback session: a queue played into output samples with the app's own rules.
//!
//! Two halves, one per thread:
//!
//! * [`PlaybackSession`] (control thread: the player thread, the UI): owns the queue, decides what
//!   plays next with the ported rules (repeat, Previous, album seams, crossfade length, the
//!   length SMART fits to a seam when smart crossfade is on), opens
//!   files through a [`SourceOpener`] and keeps their decoders fed ([`PlaybackSession::poll`]).
//! * [`SessionRenderer`] (audio thread): [`SessionRenderer::render`] fills the device's buffer:
//!   the current track, sample after sample into the next one (gapless), or the two overlapped
//!   with the equal-power curves and the soft knee of `Crossfade.kt` (crossfade), under the
//!   transport fades of `TransportFade.kt` (pause, resume, a manual change, a seek), each track at
//!   its loudness-normalisation gain with the 400 ms ramp, then the equalizer (lj-dsp: tone,
//!   output level, look-ahead limiter) and the volume.
//!
//! They talk through two bounded channels and a few atomics. After construction the renderer
//! neither allocates nor takes a lock: its buffers are sized up front, channel slots are
//! preallocated, sources are opened and dropped on the control thread (a used source is handed
//! back, not dropped), and the control side never blocks on either channel (it uses `try_send` /
//! `try_recv` and keeps a backlog), so the channels' wait lists, the only place they lock, stay
//! empty. The one exception: should the event channel be full, a source the renderer hands back is
//! dropped where it is (an allocator call); [`SessionStatus::dropped_events`] counts that.
//!
//! Each side acts on what it last heard of the other, and what it hears may be old: the renderer
//! goes from one track into the next on its own while the control side changes the queue. So every
//! deck has a number, and a message says which deck it is about. [`Command::Queue`] and
//! [`Command::Unqueue`] name the deck they are meant to follow, and mean nothing once another one
//! plays; an event names the deck it tells of. A deck the renderer began just before it was taken
//! back is then taken as the current one ([`PlaybackSession`] keeps those it took back until the
//! renderer hands them over), and one that ran out before its successor came goes on with it.
//!
//! The track to follow may be opened by the opener on another thread, since a drive can take
//! seconds to answer and the current track is fed here ([`SourceOpener::open_ahead`]). Each such
//! open has a number too: what comes of it is taken in by [`PlaybackSession::poll`], and dropped
//! when another track was asked for since. Until it is there the current track may end; it is then
//! waited for, as a deck on its way to the renderer is.
//!
//! Every source must deliver the session's own format (rate and channels): converting is the
//! opener's job.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::Arc;

use lj_core::{DecoderFactory, PcmFormat, SeekWarmup};
use lj_dsp::{EqControl, Equalizer};

use crate::adaptive_crossfade::{
    NoTransitionFits, SeamCrossfades, TransitionFit, TransitionFitSource,
};
use crate::crossfade::{
    continues_album, normalization_ramp_volume, overlap_in_gain, overlap_knee, overlap_length_ms,
    overlap_out_gain, sanitize_crossfade_seconds, soft_clip, NORMALIZATION_RAMP_MS,
};
use crate::model::{
    NowPlaying, PlaybackFailure, PlaybackStart, RepeatMode, StartCause, TrackDescriptor, TrackId,
};
use crate::queue_transitions::{
    playback_error_recovery_traversal, playback_queue_traversal, previous_playback_queue_index,
};
use crate::source::{DecoderPump, PcmSource};
use crate::starts::PlaybackStartLedger;
use crate::transport_fade::{ManualChange, TransportFadeState};

const COMMAND_SLOTS: usize = 64;
const EVENT_SLOTS: usize = 256;

/// A song whose file breaks sooner than this after one that broke is of the same trouble: it was
/// opened, and its start read, before the drive went. The history calls a shorter listen skipped.
const BREAKS_AT_ONCE_MS: i64 = 30_000;

/// A file opened in its middle that gives less than this is damaged there: one whose drive went
/// would not open, or would give what is read ahead of it (seconds).
const DAMAGED_HERE_MS: i64 = 500;

/// How the session is built.
#[derive(Clone, Copy, Debug)]
pub struct SessionConfig {
    /// The output format every source must deliver.
    pub format: PcmFormat,
    /// The largest block the renderer works on at once; a bigger `render` call is cut into
    /// blocks of this size. Fixes the scratch buffers' size.
    pub max_block_frames: usize,
    /// Run the equalizer (lj-dsp). Off, the output is the mix itself, with no fixed delay.
    pub equalizer: bool,
    /// Decoded audio kept ahead per open file, in frames.
    pub ring_frames: usize,
}

impl SessionConfig {
    /// 48 kHz stereo, 4096-frame blocks, equalizer on, two seconds of decoded audio ahead.
    pub fn stereo_48k() -> SessionConfig {
        SessionConfig {
            format: PcmFormat {
                sample_rate: 48_000,
                channels: 2,
            },
            max_block_frames: 4096,
            equalizer: true,
            ring_frames: 96_000,
        }
    }
}

/// An opened track.
pub struct OpenedSource {
    /// What the renderer reads.
    pub source: Box<dyn PcmSource>,
    /// The decoder side to keep fed from the control thread, when the source is a ring.
    pub pump: Option<DecoderPump>,
    /// The track's whole length, when known: an overlap needs it.
    pub duration_ms: Option<i64>,
    /// Where the source starts within the track (after a seek).
    pub start_ms: i64,
    /// The opener's name for this source, which [`SourceOpener::open_after`] takes back to join
    /// the next track onto it; `None` when the opener has nothing to join.
    pub link: Option<u64>,
}

/// Opens tracks for the session. Called on the control thread: it may allocate, and [`open`] and
/// [`open_after`] may block on the disk.
///
/// [`open`]: SourceOpener::open
/// [`open_after`]: SourceOpener::open_after
pub trait SourceOpener {
    /// Opens `track` positioned at `start_ms`.
    fn open(&mut self, track: &TrackDescriptor, start_ms: i64) -> lj_core::Result<OpenedSource>;

    /// Opens `track` from its start to follow, sample after sample, the source the opener named
    /// `link` (a gapless join with no overlap). An opener that converts can carry its converter's
    /// state across the join, so the seam stays continuous; the default opens the track afresh.
    fn open_after(&mut self, track: &TrackDescriptor, link: u64) -> lj_core::Result<OpenedSource> {
        let _ = link;
        self.open(track, 0)
    }

    /// Opens `track` from its start to follow the one that plays: joined onto the source `after`
    /// ([`open_after`](Self::open_after)), or by itself. An opener that does so on another thread
    /// answers `None`, and gives what came of it, under the number `request`, through
    /// [`opened_ahead`](Self::opened_ahead). Only the request made last is still wanted.
    fn open_ahead(
        &mut self,
        request: u64,
        track: &TrackDescriptor,
        after: Option<u64>,
    ) -> Option<lj_core::Result<OpenedSource>> {
        let _ = request;
        Some(match after {
            Some(link) => self.open_after(track, link),
            None => self.open(track, 0),
        })
    }

    /// What came of an [`open_ahead`](Self::open_ahead) that answered `None`, once.
    fn opened_ahead(&mut self) -> Option<(u64, lj_core::Result<OpenedSource>)> {
        None
    }

    /// Nothing asked for with [`open_ahead`](Self::open_ahead) is wanted any more.
    fn forget_ahead(&mut self) {}
}

/// Opens tracks by their `audio_uri` (a file path) with a [`DecoderFactory`] (lj-audio's
/// `AppDecoders`). The decoder must already produce the session's format.
pub struct DecoderOpener<F: DecoderFactory> {
    pub factory: F,
    pub format: PcmFormat,
    pub ring_frames: usize,
}

impl<F: DecoderFactory> SourceOpener for DecoderOpener<F> {
    fn open(&mut self, track: &TrackDescriptor, start_ms: i64) -> lj_core::Result<OpenedSource> {
        let path = track
            .audio_uri
            .as_deref()
            .ok_or_else(|| lj_core::Error::Unsupported("the track has no file".into()))?;
        let mut decoder = self.factory.open(Path::new(path))?;
        decoder.set_seek_warmup(SeekWarmup::Full);
        let duration_ms = decoder
            .duration_ms()
            .map(|ms| ms.min(i64::MAX as u64) as i64)
            .or(track.duration_ms);
        let start_ms = if start_ms > 0 {
            decoder.seek(start_ms as u64)?.min(i64::MAX as u64) as i64
        } else {
            0
        };
        let (mut pump, source) = DecoderPump::new(decoder, self.format, self.ring_frames)?;
        pump.pump();
        Ok(OpenedSource {
            source: Box::new(source),
            pump: Some(pump),
            duration_ms,
            start_ms,
            link: None,
        })
    }
}

/// What the renderer publishes for the control thread and the UI.
#[derive(Default)]
pub struct SessionStatus {
    current_seq: AtomicU64,
    position_frames: AtomicU64,
    sounding: AtomicBool,
    volume_bits: AtomicU32,
    rendered_frames: AtomicU64,
    underrun_frames: AtomicU64,
    dropped_events: AtomicU64,
}

impl SessionStatus {
    /// Frames rendered since the session began (silence included).
    pub fn rendered_frames(&self) -> u64 {
        self.rendered_frames.load(Ordering::Relaxed)
    }
    /// Frames a source could not deliver in time (filled with silence).
    pub fn underrun_frames(&self) -> u64 {
        self.underrun_frames.load(Ordering::Relaxed)
    }
    /// Events lost to a full channel (should stay 0).
    pub fn dropped_events(&self) -> u64 {
        self.dropped_events.load(Ordering::Relaxed)
    }
    /// Whether the renderer is producing sound (not paused, stopped or at the queue's end).
    pub fn sounding(&self) -> bool {
        self.sounding.load(Ordering::Relaxed)
    }
}

/// One opened track in the renderer.
struct Deck {
    seq: u64,
    source: Box<dyn PcmSource>,
    /// Total frames of the track, when known.
    total_frames: Option<u64>,
    /// The next frame the source gives, counted from the track's start.
    position: u64,
    /// Frames of this deck overlapped with the one before it (0: joined sample after sample).
    overlap_frames: u64,
    gain_from: f32,
    gain_to: f32,
    gain_elapsed: u64,
    /// Some of it was played.
    heard: bool,
    /// [`Event::Started`] was sent for it.
    announced: bool,
}

impl Deck {
    /// Moves to the normalisation gain `gain` over the ramp, from the one it has; before the
    /// first sample at once (CrossfadeAudioProcessor.kt `beginGainRamp`).
    fn move_gain(&mut self, gain: f32, rate: u64) {
        self.gain_from = if self.heard { self.gain(0, rate) } else { gain };
        self.gain_to = gain;
        self.gain_elapsed = 0;
    }

    /// The normalisation gain of the frame `offset` frames on, per `normalizationRampVolume`.
    fn gain(&self, offset: u64, rate: u64) -> f32 {
        if self.gain_from == self.gain_to {
            return self.gain_to;
        }
        let elapsed_ms = ((self.gain_elapsed + offset) * 1000 / rate) as i64;
        normalization_ramp_volume(
            self.gain_from,
            self.gain_to,
            elapsed_ms,
            NORMALIZATION_RAMP_MS,
        )
    }

    fn advance_gain(&mut self, frames: u64, rate: u64) {
        self.heard |= frames > 0;
        if self.gain_from == self.gain_to {
            return;
        }
        self.gain_elapsed += frames;
        if self.gain_elapsed * 1000 / rate >= NORMALIZATION_RAMP_MS as u64 {
            self.gain_from = self.gain_to;
            self.gain_elapsed = 0;
        }
    }
}

enum Command {
    /// Plays `deck` now, nothing else sounding; `false` loads it paused.
    Start(Deck, bool),
    /// A change by hand: the sound leaves, `deck` replaces the current track, the sound comes back.
    /// The flag says whether to play where nothing plays any more (the track had just run out).
    Change(Deck, ManualChange, bool),
    /// The track after the deck of the number given (nothing, if another one plays by now).
    Queue(Deck, u64),
    /// Forget the track queued after the deck of this number.
    Unqueue(u64),
    Pause,
    Resume,
    /// Silence at once; every track is handed back.
    Stop,
    /// A new normalisation gain for the deck `seq`, reached over the 400 ms ramp.
    SetGain(u64, f32),
}

enum Event {
    /// The deck `seq` began to sound.
    Started(u64),
    /// The deck `seq` played to its end.
    Finished(u64),
    /// The deck `seq` ended with nothing queued, `resumes` [`Command::Resume`]s having come
    /// before that. Sent again when a track that might have followed it is taken back.
    QueueEnded { seq: u64, resumes: u64 },
    /// A pause reached silence.
    Paused,
    /// A deck the renderer is done with: its number, and its source, which the control thread
    /// must drop.
    Release(u64, Box<dyn PcmSource>),
}

/// The deck the renderer ran out of with nothing queued behind it. One queued late still follows.
#[derive(Clone, Copy)]
struct RanOut {
    seq: u64,
    resumes: u64,
    /// Paused before or since: a late one waits for Play.
    paused: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunState {
    Stopped,
    Playing,
    Paused,
}

/// The audio-thread half. Call [`SessionRenderer::render`] from the device callback.
pub struct SessionRenderer {
    channels: usize,
    rate: u64,
    commands: Receiver<Command>,
    events: SyncSender<Event>,
    status: Arc<SessionStatus>,
    current: Option<Deck>,
    /// The track leaving through an overlap, with the frames of the overlap done.
    outgoing: Option<(Deck, u64)>,
    next: Option<Deck>,
    change: Option<(Deck, ManualChange)>,
    ran_out: Option<RanOut>,
    /// The [`Command::Resume`]s taken so far.
    resumes: u64,
    state: RunState,
    fade: TransportFadeState,
    fade_gain: f32,
    now_frames: u64,
    block_frames: usize,
    scratch_a: Vec<f32>,
    scratch_b: Vec<f32>,
    equalizer: Option<Equalizer>,
    volume: f32,
}

/// The control half: the queue and the commands.
pub struct PlaybackSession<O: SourceOpener> {
    opener: O,
    format: PcmFormat,
    commands: SyncSender<Command>,
    backlog: VecDeque<Command>,
    events: Receiver<Event>,
    status: Arc<SessionStatus>,
    equalizer: Option<EqControl>,
    pumps: Vec<PumpEntry>,
    queue: Vec<TrackDescriptor>,
    index: i32,
    repeat_mode: RepeatMode,
    crossfade_ms: i64,
    finishing_current_track: bool,
    /// Plays to its end where it plays now, and nowhere again
    /// ([`set_last_play_of`](Self::set_last_play_of)).
    last_play_of: Option<TrackId>,
    playing: bool,
    next_seq: u64,
    current: Option<LiveDeck>,
    queued: Option<LiveDeck>,
    /// The track to be queued next, while the opener opens it elsewhere.
    opening: Option<Opening>,
    /// The [`SourceOpener::open_ahead`]s asked for so far.
    requests: u64,
    /// The position last seen, and the deck it was of.
    seen: (u64, i64),
    /// Decks queued and taken back that the renderer has not handed over yet: it may have begun
    /// one before it heard.
    withdrawn: Vec<LiveDeck>,
    /// Where playback rests with no track open.
    rest: Option<Place>,
    /// Where the first of the files that broke or would not open in a row was left, while
    /// playback has gone on from it and no song has ended whole since.
    broke_at: Option<BrokeAt>,
    /// The play left last for one that came in under its end: its number, and how long the two
    /// sound together ([`take_left_under`](Self::take_left_under)).
    left_under: Option<(i64, i64)>,
    /// The deck last left for one that came in under its end, and its track: while the two sound
    /// together its gain still follows [`set_track_volumes`](Self::set_track_volumes).
    leaving: Option<(u64, TrackId)>,
    /// The [`Command::Resume`]s sent so far.
    resumes_sent: u64,
    track_volumes: HashMap<TrackId, f32>,
    /// Smart crossfade: each seam's length, fitted by SMART to the pair (off until switched on).
    seams: SeamCrossfades<Box<dyn TransitionFitSource + Send>>,
    ledger: PlaybackStartLedger,
    failures: Vec<PlaybackFailure>,
    /// Those met in choosing the track after the current one, told of together once one is found
    /// or none is left: thousands may fail in a row, each opened apart from the others.
    failures_ahead: Vec<PlaybackFailure>,
    /// Tracks that would not open while choosing the track after the current one: not tried again
    /// for that until the queue is replaced, a row is started or a song has been heard to its end
    /// (their drive may be back by then), so a settings change does not report them anew.
    failed_ahead: HashSet<TrackId>,
    /// Tracks that opened and gave nothing at all: not tried again until the queue is replaced or
    /// a row is started, or they would go round and round in silence.
    silent: HashSet<TrackId>,
    /// The deck the renderer ran out of while the one to follow it was not there yet.
    ran_out: Option<u64>,
    /// The renderer is paused and is to play the row being opened ([`play_row_on`](Self::play_row_on)).
    resume_with_row: bool,
    /// The renderer is not being called (the stream is suspended at rest): commands wait in
    /// `backlog`, superseded ones are dropped there ([`park`](Self::park)).
    parked: bool,
}

/// A decoder being kept fed, and the track it plays (for reporting an error).
struct PumpEntry {
    seq: u64,
    pump: DecoderPump,
    track: TrackDescriptor,
}

/// A track asked of [`SourceOpener::open_ahead`].
struct Opening {
    request: u64,
    track: TrackDescriptor,
    /// The source it is to be joined onto.
    after: Option<u64>,
    row: i32,
    cause: StartCause,
    /// The rows to try should it not open.
    rest: std::vec::IntoIter<(i32, StartCause)>,
    /// Its file was written anew since it was asked for.
    outdated: bool,
}

#[derive(Clone, Debug)]
struct LiveDeck {
    seq: u64,
    index: i32,
    duration_ms: Option<i64>,
    cause: Option<StartCause>,
    start_ms: i64,
    /// The listen it belongs to is in the ledger: it sounded, or is a seek within one that did.
    begun: bool,
    /// The opener's name for the source, for joining the next track onto it.
    link: Option<u64>,
    /// How long it sounds together with the track before it (a crossfade), when it was queued.
    overlap_ms: i64,
    /// The deck it was queued behind (0: none).
    after: u64,
    /// What was opened: the track, and the source it was joined to.
    of: (TrackDescriptor, Option<u64>),
    /// Its file was written anew since.
    outdated: bool,
    /// Its file broke: it ends short of its length, once what was read is played.
    broken: bool,
}

/// The place in a song whose file broke, and the number of its start when it had begun.
#[derive(Clone, Debug)]
struct BrokeAt {
    place: Place,
    sequence: Option<i64>,
}

/// A row of the queue and where playback is in it, to go on from there: in the same session, with
/// no track open, or in another one ([`PlaybackSession::load`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub row: usize,
    pub position_ms: i64,
    pub duration_ms: Option<i64>,
    /// The queue ended on this row: Play moves on to the one after it.
    pub over: bool,
    /// The listen is under way: going on with it is no new start.
    pub begun: bool,
    /// How the listen starts, when it does.
    pub cause: Option<StartCause>,
}

impl Place {
    /// `row` at `position_ms`, its listen not begun.
    pub fn new(row: usize, position_ms: i64, cause: Option<StartCause>) -> Place {
        Place {
            row,
            position_ms,
            duration_ms: None,
            over: false,
            begun: false,
            cause,
        }
    }
}

/// Which way rows are tried when one will not open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Search {
    /// The rows after it.
    Onward,
    /// The rows after it, round to the first under repeat-all (Next).
    Next,
    /// The rows before it, round to the last under repeat-all (Previous).
    Previous,
}

/// Where row `row` of `old` is in the edited queue `new`, whose playing row went from `from` to
/// `to`; `None` when it is no longer there. Of several rows of the same track, the nearest to
/// where it was.
fn row_after_edit(
    old: &[TrackDescriptor],
    new: &[TrackDescriptor],
    row: i32,
    (from, to): (i32, i32),
) -> Option<i32> {
    if row == from {
        return Some(to);
    }
    let track = old.get(row as usize)?;
    // A track may have got another id with the edit (an opened file now found in the library).
    let same = |t: &TrackDescriptor| {
        t.id == track.id || (t.audio_uri.is_some() && t.audio_uri == track.audio_uri)
    };
    (0..new.len() as i32)
        .filter(|i| *i != to && same(&new[*i as usize]))
        .min_by_key(|i| (i - to - (row - from)).abs())
}

impl<O: SourceOpener> PlaybackSession<O> {
    /// A session and its renderer. Move the renderer to the audio thread.
    pub fn new(opener: O, config: SessionConfig) -> (PlaybackSession<O>, SessionRenderer) {
        let channels = config.format.channels.max(1) as usize;
        let rate = config.format.sample_rate.max(1) as u64;
        let (command_tx, command_rx) = sync_channel(COMMAND_SLOTS);
        let (event_tx, event_rx) = sync_channel(EVENT_SLOTS);
        let status = Arc::new(SessionStatus::default());
        status.volume_bits.store(1f32.to_bits(), Ordering::Relaxed);
        let equalizer = if config.equalizer {
            Equalizer::new(config.format.sample_rate, channels).map(|mut eq| {
                eq.set_settings(&lj_dsp::EqSettings::default());
                eq.reset();
                eq
            })
        } else {
            None
        };
        let control = equalizer.as_ref().map(Equalizer::control);
        let block_frames = config.max_block_frames.max(1);
        let renderer = SessionRenderer {
            channels,
            rate,
            commands: command_rx,
            events: event_tx,
            status: status.clone(),
            current: None,
            outgoing: None,
            next: None,
            change: None,
            ran_out: None,
            resumes: 0,
            state: RunState::Stopped,
            fade: TransportFadeState::new(),
            fade_gain: 1.0,
            now_frames: 0,
            block_frames,
            scratch_a: vec![0.0; block_frames * channels],
            scratch_b: vec![0.0; block_frames * channels],
            equalizer,
            volume: 1.0,
        };
        let session = PlaybackSession {
            opener,
            format: config.format,
            commands: command_tx,
            backlog: VecDeque::new(),
            events: event_rx,
            status,
            equalizer: control,
            pumps: Vec::new(),
            queue: Vec::new(),
            index: -1,
            repeat_mode: RepeatMode::Off,
            crossfade_ms: 0,
            finishing_current_track: false,
            last_play_of: None,
            playing: false,
            next_seq: 1,
            current: None,
            queued: None,
            opening: None,
            requests: 0,
            seen: (0, 0),
            withdrawn: Vec::new(),
            rest: None,
            broke_at: None,
            left_under: None,
            leaving: None,
            resumes_sent: 0,
            track_volumes: HashMap::new(),
            seams: SeamCrossfades::new(Box::new(NoTransitionFits)),
            ledger: PlaybackStartLedger::new(),
            failures: Vec::new(),
            failures_ahead: Vec::new(),
            failed_ahead: HashSet::new(),
            silent: HashSet::new(),
            ran_out: None,
            resume_with_row: false,
            parked: false,
        };
        (session, renderer)
    }

    /// The renderer will not be called for a while: the output's stream is suspended while
    /// nothing sounds. Commands are kept on this side until [`unpark`](Self::unpark), and one
    /// that a later command makes moot is dropped here at once (with its open file), so that
    /// seeks and settings changes made at rest hold at most the decks the renderer will need,
    /// not one per change. Commands already handed over stay where they are, ahead of these.
    pub fn park(&mut self) {
        self.parked = true;
    }

    /// The renderer is called again (call before the stream resumes): what was kept goes to it, in
    /// order, ahead of its first block.
    pub fn unpark(&mut self) {
        self.parked = false;
        self.flush_backlog();
    }

    /// Whether [`park`](Self::park)ed.
    pub fn parked(&self) -> bool {
        self.parked
    }

    /// Commands not yet handed to the renderer.
    pub fn held_commands(&self) -> usize {
        self.backlog.len()
    }

    /// The equalizer's settings handle (the EQ page writes through it), when the equalizer runs.
    pub fn equalizer(&self) -> Option<&EqControl> {
        self.equalizer.as_ref()
    }

    /// What the renderer publishes.
    pub fn status(&self) -> &SessionStatus {
        &self.status
    }

    /// The opener (tests and the app reach their own state through it).
    pub fn opener_mut(&mut self) -> &mut O {
        &mut self.opener
    }

    /// Plays `tracks` from `start_index`.
    pub fn play(&mut self, tracks: Vec<TrackDescriptor>, start_index: usize) {
        self.play_from(tracks, start_index, 0);
    }

    /// Plays `tracks` from `position_ms` of the row `start_index`.
    pub fn play_from(
        &mut self,
        tracks: Vec<TrackDescriptor>,
        start_index: usize,
        position_ms: i64,
    ) {
        self.queue = tracks;
        // What still sounds is no row of this queue.
        self.index = -1;
        self.failed_ahead.clear();
        self.silent.clear();
        self.ledger.forget_queued();
        let place = Place::new(start_index, position_ms, Some(StartCause::UserPick));
        if !self.play_row_on(&place) {
            self.stop();
            self.rest_at(place);
        }
    }

    /// Plays the queue's row `index`. When neither it nor a row after it opens, playback stays as
    /// it is.
    pub fn play_at(&mut self, index: usize) {
        self.play_row_on(&Place::new(index, 0, Some(StartCause::UserPick)));
    }

    /// Starts `place` and plays, paused or not before; false when nothing opened, and playback is
    /// as it was. A renderer that is paused, or fading into a pause, is told so just before it
    /// gets the row ([`reopen`](Self::reopen)): a change of its track alone leaves it paused, and
    /// told earlier it would play the old one while the new one opens.
    fn play_row_on(&mut self, place: &Place) -> bool {
        let was_playing = self.playing;
        self.resume_with_row = !was_playing && self.current.is_some();
        self.playing = true;
        let started = self.start_row(place, Search::Onward);
        self.resume_with_row = false;
        self.playing = started || was_playing;
        started
    }

    /// Puts `tracks` in place with row `index` loaded at `position_ms`, paused, as
    /// [`load`](Self::load).
    pub fn load_paused(&mut self, tracks: Vec<TrackDescriptor>, index: usize, position_ms: i64) {
        self.load(tracks, Place::new(index, position_ms, None), false);
    }

    /// Puts `tracks` in place at `place`, playing or paused (a queue restored at launch, or carried
    /// to another device). A row that will not open passes to the next, as a start does; when none
    /// opens, playback rests at `place`, and Play tries it again.
    pub fn load(&mut self, tracks: Vec<TrackDescriptor>, place: Place, play: bool) {
        self.queue = tracks;
        self.failed_ahead.clear();
        self.silent.clear();
        self.playing = false;
        self.stop_sound();
        if self.queue.is_empty() {
            self.index = -1;
            return;
        }
        let place = Place {
            row: place.row.min(self.queue.len() - 1),
            position_ms: place.position_ms.max(0),
            ..place
        };
        if !place.over {
            self.playing = play;
            if self.start_row(&place, Search::Onward) {
                return;
            }
            self.playing = false;
        }
        let over = place.over;
        self.rest_at(place);
        if over && play {
            self.resume();
        }
    }

    /// Rests at `place` with nothing open.
    fn rest_at(&mut self, place: Place) {
        self.index = place.row as i32;
        let known = self.queue.get(place.row).and_then(|t| t.duration_ms);
        self.rest = Some(Place {
            duration_ms: place.duration_ms.or(known),
            ..place
        });
    }

    /// Where playback is, to go on from there in another session. `None`: nothing is loaded.
    pub fn place(&self) -> Option<Place> {
        let Some(current) = self.current.as_ref() else {
            return self.rest.clone();
        };
        Some(Place {
            row: current.index.max(0) as usize,
            position_ms: self.position_ms(),
            duration_ms: current.duration_ms,
            over: false,
            begun: current.begun,
            cause: current.cause,
        })
    }

    /// Plays row `row` from its start, or loads it paused (`play` false), with the start's cause
    /// (`None`: nobody chose it, as when the playing row is taken out of the queue).
    pub fn play_row(&mut self, row: usize, cause: Option<StartCause>, play: bool) {
        if !play && self.current.is_some() {
            // Without a fade: the rest of a queue that ended under the listener's hand.
            self.stop_sound();
        }
        let place = Place::new(row, 0, cause);
        let started = if play {
            self.play_row_on(&place)
        } else {
            self.playing = false;
            self.start_row(&place, Search::Onward)
        };
        // At the end of another row, one that will not open changes nothing.
        let at_an_end = |rest: &Place| rest.over && rest.row != row;
        if !started && !self.rest.as_ref().is_some_and(at_an_end) {
            // What sounds, if anything, is no longer the queue's.
            self.stop();
            self.rest_at(place);
        }
    }

    /// The row playback is on (-1: none).
    pub fn index(&self) -> i32 {
        self.index
    }

    /// How each playback instance began, and which rows the listener queued by hand.
    pub fn ledger(&self) -> &PlaybackStartLedger {
        &self.ledger
    }

    /// How each playback instance began; the player marks rows queued by hand here.
    pub fn ledger_mut(&mut self) -> &mut PlaybackStartLedger {
        &mut self.ledger
    }

    pub fn pause(&mut self) {
        if self.playing {
            self.playing = false;
            self.send(Command::Pause);
        }
    }

    pub fn resume(&mut self) {
        if self.playing {
            return;
        }
        if self.current.is_some() {
            self.playing = true;
            self.send_resume();
            return;
        }
        if self.queue.is_empty() {
            return;
        }
        let last = self.queue.len() - 1;
        let place = match self.rest.clone() {
            // Play moves on to the row after the one the queue ended on, or starts the last row
            // again when there is none.
            Some(rest) if rest.over => match rest.row {
                row if row < last => Place::new(row + 1, 0, Some(StartCause::AutoAdvance)),
                _ if self.repeat_mode == RepeatMode::All => {
                    Place::new(0, 0, Some(StartCause::AutoAdvance))
                }
                row => Place::new(row.min(last), 0, Some(StartCause::UserPick)),
            },
            Some(rest) => rest,
            None => {
                let row = self.index.clamp(0, last as i32) as usize;
                Place::new(row, 0, Some(StartCause::UserPick))
            }
        };
        self.playing = true;
        let after_the_end = self.rest.as_ref().is_some_and(|rest| rest.over);
        let top = Place::new(0, 0, Some(StartCause::UserPick));
        // When nothing opens behind the row the queue ended on, Play starts from the top.
        if !self.start_row(&place, Search::Onward)
            && !(after_the_end && place.row > 0 && self.start_row(&top, Search::Onward))
        {
            self.playing = false;
            if self.rest.is_none() {
                self.rest_at(place);
            }
        }
    }

    fn send_resume(&mut self) {
        self.resumes_sent += 1;
        self.send(Command::Resume);
    }

    pub fn toggle_play_pause(&mut self) {
        if self.playing {
            self.pause()
        } else {
            self.resume()
        }
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// The next row that opens (repeat-all wraps); false when there is none, and playback stays as
    /// it is.
    pub fn skip_next(&mut self) -> bool {
        let size = self.queue.len() as i32;
        if size == 0 {
            return false;
        }
        let target = if self.index + 1 < size {
            self.index + 1
        } else if self.repeat_mode == RepeatMode::All {
            0
        } else {
            return false;
        };
        let place = Place::new(target as usize, 0, Some(StartCause::SkipNext));
        self.start_row(&place, Search::Next)
    }

    /// Previous: the row before, or the current one again past three seconds
    /// (`previousPlaybackQueueIndex`). When no row before it opens, playback stays as it is.
    pub fn previous(&mut self) {
        let position = self.position_ms();
        let target = previous_playback_queue_index(
            self.queue.len() as i32,
            self.index,
            position,
            self.repeat_mode,
        );
        if target < 0 {
            return;
        }
        if target == self.index {
            self.seek_to(0);
        } else {
            let place = Place::new(target as usize, 0, Some(StartCause::SkipPrevious));
            self.start_row(&place, Search::Previous);
        }
    }

    /// Moves within the current track.
    pub fn seek_to(&mut self, position_ms: i64) {
        let Some(place) = self.place() else {
            return;
        };
        let target = match place.duration_ms {
            Some(duration) if duration > 0 => position_ms.clamp(0, duration),
            _ => position_ms.max(0),
        };
        // At rest the row is loaded again, paused, at the new place.
        let place = Place {
            position_ms: target,
            ..place
        };
        if self.reopen(&place, ManualChange::Seek) {
            self.broke_at = None;
        } else if let Some(rest) = self.rest.as_mut().filter(|rest| !rest.over) {
            rest.position_ms = target;
        }
    }

    /// The files `changed` says yes to were written anew: what is open of them is opened again
    /// where it is, since a decoder goes by where things were in the file.
    pub fn reread(&mut self, changed: impl Fn(&TrackDescriptor) -> bool) {
        let hit = |deck: &Option<LiveDeck>| {
            let row = deck.as_ref().map(|d| d.index as usize);
            row.and_then(|row| self.queue.get(row))
                .is_some_and(&changed)
        };
        let (current, queued) = (hit(&self.current), hit(&self.queued));
        if let Some(deck) = self.queued.as_mut().filter(|_| queued) {
            deck.outdated = true;
        }
        let opening = self.opening.as_mut().filter(|o| changed(&o.track));
        let opening = opening.map(|o| o.outdated = true).is_some();
        let again = |t: &&TrackDescriptor| changed(t);
        for track in self.queue.iter().filter(again) {
            self.failed_ahead.remove(&track.id);
            self.silent.remove(&track.id);
        }
        if current {
            if let Some(place) = self.place() {
                self.reopen(&place, ManualChange::Seek);
            }
        } else if queued || opening {
            self.requeue();
        }
        // A song on its way out (under a crossfade, behind the fade of a change by hand) is not
        // opened again: it sounds as far as it was decoded, and leaves in silence.
        let decks = self.current.iter().chain(&self.queued);
        let kept: Vec<u64> = decks.chain(&self.withdrawn).map(|deck| deck.seq).collect();
        self.pumps
            .retain(|entry| kept.contains(&entry.seq) || !changed(&entry.track));
    }

    pub fn set_repeat_mode(&mut self, mode: RepeatMode) {
        if self.repeat_mode != mode {
            self.repeat_mode = mode;
            self.requeue();
        }
    }

    pub fn repeat_mode(&self) -> RepeatMode {
        self.repeat_mode
    }

    /// The crossfade slider, in seconds (0 = off), sanitised as `sanitizeCrossfadeSeconds`.
    pub fn set_crossfade_seconds(&mut self, seconds: i32) {
        let ms = sanitize_crossfade_seconds(seconds) as i64 * 1000;
        if ms != self.crossfade_ms {
            self.crossfade_ms = ms;
            self.requeue();
        }
    }

    /// Smart crossfade (`setAdaptiveCrossfade`): the slider becomes the longest blend, and each
    /// seam is as long as SMART's fit of the two tracks gives ([`fitted_crossfade_ms`]). Off, every
    /// seam is the slider.
    ///
    /// [`fitted_crossfade_ms`]: crate::adaptive_crossfade::fitted_crossfade_ms
    pub fn set_adaptive_crossfade(&mut self, enabled: bool) {
        if self.seams.enabled() != enabled {
            self.seams.set_enabled(enabled);
            self.requeue();
        }
    }

    pub fn adaptive_crossfade(&self) -> bool {
        self.seams.enabled()
    }

    /// Where seams' fits are read: asked once per pair, when the track after the current one is
    /// queued. A source that only starts the read answers through
    /// [`transition_fit_arrived`](Self::transition_fit_arrived). Keeps whether smart crossfade is
    /// on.
    pub fn set_transition_fits(&mut self, source: Box<dyn TransitionFitSource + Send>) {
        let enabled = self.seams.enabled();
        self.seams = SeamCrossfades::new(source);
        self.seams.set_enabled(enabled);
        self.requeue();
    }

    /// A fit read in the background has landed: the track queued behind the current one is
    /// planned again with it when it is that seam's and the seam has not begun. [`poll`](Self::poll)
    /// first, for the renderer's news: a seam that has begun is not planned again.
    pub fn transition_fit_arrived(
        &mut self,
        outgoing: &TrackId,
        incoming: &TrackId,
        fit: Option<TransitionFit>,
    ) {
        if !self.seams.arrived(outgoing, incoming, fit) {
            return;
        }
        let row_id = |deck: &Option<LiveDeck>| {
            deck.as_ref()
                .and_then(|d| self.queue.get(d.index as usize))
                .map(|t| &t.id)
        };
        if row_id(&self.current) == Some(outgoing) && row_id(&self.queued) == Some(incoming) {
            self.requeue();
        }
    }

    /// The sleep timer's "end of this track": nothing is queued after the current track.
    pub fn set_finishing_current_track(&mut self, finishing: bool) {
        if self.finishing_current_track != finishing {
            self.finishing_current_track = finishing;
            self.requeue();
        }
    }

    /// A track whose file is gone: what is open of it plays to its end, and no row of it is chosen
    /// after that, under repeat-one either.
    pub fn set_last_play_of(&mut self, track: Option<TrackId>) {
        if self.last_play_of != track {
            self.last_play_of = track;
            self.requeue();
        }
    }

    /// The track that sounds, or is paused within; not one the queue ended on.
    pub fn open_track(&self) -> Option<&TrackId> {
        let current = self.current.as_ref()?;
        Some(&self.queue.get(current.index as usize)?.id)
    }

    /// Playback rests in the middle of a song: its file, and what was to follow, could not be read
    /// on.
    pub fn stopped_within(&self) -> bool {
        let within = |rest: &Place| rest.begun && !rest.over;
        self.current.is_none() && self.rest.as_ref().is_some_and(within)
    }

    /// Output volume, 0..=1 (applied after the limiter, ramped over one `render` call).
    pub fn set_volume(&mut self, volume: f32) {
        let volume = if volume.is_nan() {
            1.0
        } else {
            volume.clamp(0.0, 1.0)
        };
        self.status
            .volume_bits
            .store(volume.to_bits(), Ordering::Relaxed);
    }

    /// Loudness-normalisation gains per track (`IntegratedLoudness::normalization_volume`); a
    /// track not listed plays at 1. A playing track moves to its new gain over 400 ms.
    pub fn set_track_volumes(&mut self, volumes: HashMap<TrackId, f32>) {
        self.track_volumes = volumes;
        if let Some((seq, track)) = self.leaving.clone() {
            let gain = self.gain_of(&track);
            self.send(Command::SetGain(seq, gain));
        }
        let decks: Vec<LiveDeck> = [self.current.clone(), self.queued.clone()]
            .into_iter()
            .flatten()
            .collect();
        for deck in decks {
            if let Some(track) = self.queue.get(deck.index as usize) {
                let gain = self.gain_of(&track.id);
                self.send(Command::SetGain(deck.seq, gain));
            }
        }
    }

    /// The loudness-normalisation gains the session holds now (empty: every track at 1).
    pub fn track_volumes(&self) -> &HashMap<TrackId, f32> {
        &self.track_volumes
    }

    /// Replaces the queue, keeping the playing row at `current_index` (an edit on the queue page).
    /// The track queued behind the current one is chosen again.
    pub fn edit_queue(&mut self, tracks: Vec<TrackDescriptor>, current_index: i32) {
        let moved = (self.index, current_index);
        for deck in self.withdrawn.iter_mut().chain(self.queued.as_mut()) {
            deck.index = row_after_edit(&self.queue, &tracks, deck.index, moved).unwrap_or(-1);
        }
        self.broke_at = self.broke_at.take().and_then(|mut broke| {
            let row = row_after_edit(&self.queue, &tracks, broke.place.row as i32, moved)?;
            broke.place.row = usize::try_from(row).ok()?;
            Some(broke)
        });
        self.queue = tracks;
        self.index = current_index;
        if let Some(current) = self.current.as_mut() {
            current.index = current_index;
        }
        if let Some(rest) = self.rest.as_mut() {
            rest.row = current_index.max(0) as usize;
        }
        self.requeue();
    }

    /// The queue's rows with what is known of their tracks now (tags edited since): the same tracks
    /// in the same rows. What is open stays open; only where the new tags change how the song after
    /// the current one comes in (an album's seam is not crossfaded) is that one queued anew.
    pub fn refresh_tracks(&mut self, tracks: Vec<TrackDescriptor>) {
        let rows = self.queue.iter().map(|t| &t.id);
        if !tracks.iter().map(|t| &t.id).eq(rows) {
            return;
        }
        let fades = self.fades_into_next();
        self.queue = tracks;
        if let Some(opening) = self.opening.as_mut() {
            if let Some(fresh) = self.queue.get(opening.row as usize) {
                opening.track = fresh.clone();
            }
        }
        if self.fades_into_next() != fades {
            self.requeue();
        }
    }

    /// Whether the track to follow the current one comes in under its end; `None` without one.
    fn fades_into_next(&self) -> Option<bool> {
        let queued = self.queued.as_ref().map(|deck| deck.index);
        let next = queued.or(self.opening.as_ref().map(|opening| opening.row))?;
        let current = self.queue.get(self.current.as_ref()?.index as usize)?;
        Some(self.fades(current, self.queue.get(next as usize)?))
    }

    pub fn queue(&self) -> &[TrackDescriptor] {
        &self.queue
    }

    /// The number of the play that the one going on now came in under, and how long the two sound
    /// together, once: the track left is heard to its end that much later.
    pub fn take_left_under(&mut self) -> Option<(i64, i64)> {
        self.left_under.take()
    }

    /// Tracks that would not open since the last call.
    pub fn take_failures(&mut self) -> Vec<PlaybackFailure> {
        std::mem::take(&mut self.failures)
    }

    /// Stops and forgets the current track (the queue stays).
    pub fn stop(&mut self) {
        self.playing = false;
        self.stop_sound();
    }

    fn stop_sound(&mut self) {
        self.current = None;
        self.queued = None;
        if self.opening.take().is_some() {
            self.opener.forget_ahead();
        }
        self.failures.append(&mut self.failures_ahead);
        self.withdrawn.clear();
        self.rest = None;
        self.broke_at = None;
        self.send(Command::Stop);
    }

    /// The current position in the playing track.
    pub fn position_ms(&self) -> i64 {
        let Some(current) = self.current.as_ref() else {
            return self.rest.as_ref().map_or(0, |rest| rest.position_ms);
        };
        let sounds = self.status.current_seq.load(Ordering::Acquire);
        let frames = self.status.position_frames.load(Ordering::Acquire);
        let position_ms = (frames * 1000 / self.format.sample_rate.max(1) as u64) as i64;
        if sounds == current.seq {
            return position_ms;
        }
        let last_seen = match self.seen {
            (seq, position_ms) if seq == current.seq => position_ms,
            _ => current.start_ms,
        };
        // The renderer has gone on to the track behind this one, which is not known here yet: this
        // one is at its end, or as far into the overlap as the other. (Not one whose file broke:
        // it ended where it was seen last.)
        let next = self.queued.iter().chain(&self.withdrawn);
        match next.into_iter().find(|deck| deck.seq == sounds) {
            Some(next) if !current.broken => current.duration_ms.map_or(last_seen, |duration_ms| {
                let into_ms = position_ms.min(next.overlap_ms);
                (duration_ms - next.overlap_ms + into_ms).max(last_seen)
            }),
            // Not heard yet.
            _ => last_seen,
        }
    }

    /// The state the UI shows.
    pub fn now_playing(&self) -> NowPlaying {
        NowPlaying {
            queue: self.queue.clone(),
            ..self.now_playing_without_queue()
        }
    }

    /// [`now_playing`](Self::now_playing) with an empty `queue`: what a caller that asks every few
    /// milliseconds needs, without copying a queue of thousands of rows each time.
    pub fn now_playing_without_queue(&self) -> NowPlaying {
        let (row, duration_ms) = match (&self.current, &self.rest) {
            (Some(deck), _) => (Some(deck.index as usize), deck.duration_ms),
            (None, Some(rest)) => (Some(rest.row), rest.duration_ms),
            (None, None) => (None, None),
        };
        let track = row.and_then(|row| self.queue.get(row)).cloned();
        let duration_ms = duration_ms.unwrap_or(0);
        NowPlaying {
            track,
            repeat_mode: self.repeat_mode,
            position_ms: self.position_ms(),
            duration_ms,
            queue_index: self.index,
            playback_start: self.ledger.current().cloned(),
            paused_at_item_end: self.rest.as_ref().is_some_and(|rest| rest.over),
            ..NowPlaying::new(self.playing)
        }
    }

    /// While a track plays along with nothing about to change: the milliseconds until the next
    /// one starts under its end (a crossfade), `i64::MAX` when none will. Until then
    /// [`poll`](Self::poll) has only the decoders to feed. `None`: something is due or may be at
    /// any moment, and `poll` is wanted every 10–50 ms: nothing plays (or a pause fades out), a
    /// change waits behind its fade, a command waits for room, or the playing track is decoded to
    /// its end, which is then at most a ring's length away and sounds at a sample no clock on
    /// this side knows (the length a file states may be wrong).
    pub fn steady_ms(&self) -> Option<i64> {
        let current = self.current.as_ref().filter(|_| self.playing)?;
        let sounds = self.status.current_seq.load(Ordering::Acquire) == current.seq;
        let decoding = self.pumps.iter().any(|entry| entry.seq == current.seq);
        if self.parked || !self.backlog.is_empty() || !sounds || !decoding {
            return None;
        }
        let overlap_ms = self.queued.as_ref().map_or(0, |next| next.overlap_ms);
        Some(match current.duration_ms {
            Some(duration_ms) if overlap_ms > 0 => {
                (duration_ms - overlap_ms - self.position_ms()).max(0)
            }
            _ => i64::MAX,
        })
    }

    /// Keeps decoders fed, hands commands over and reads what the renderer did. Call it often
    /// (every 10–50 ms) from the control thread; while [`steady_ms`](Self::steady_ms) says so,
    /// as often as keeps the rings from running low.
    pub fn poll(&mut self) {
        self.flush_backlog();
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Started(seq) => self.on_started(seq),
                Event::Finished(seq) => {
                    self.pumps.retain(|entry| entry.seq != seq);
                    self.leaving.take_if(|(leaving, _)| *leaving == seq);
                }
                Event::QueueEnded { seq, resumes } => self.on_queue_ended(seq, resumes),
                Event::Paused => {}
                Event::Release(seq, source) => {
                    self.withdrawn.retain(|deck| deck.seq != seq);
                    drop(source);
                }
            }
        }
        self.take_opened();
        self.feed();
        // The song playing does not fade out under a file that turned out to give nothing.
        let silent = |deck: &LiveDeck| deck.overlap_ms > 0 && self.silent.contains(&deck.of.0.id);
        if self.queued.as_ref().is_some_and(silent) {
            self.requeue();
        }
        self.flush_backlog();
    }

    /// Takes in what came of the opens made elsewhere: the track wanted is queued, or the next
    /// row tried in its place; any other is dropped.
    fn take_opened(&mut self) {
        while let Some((request, opened)) = self.opener.opened_ahead() {
            let Some(opening) = self.opening.take_if(|o| o.request == request) else {
                continue;
            };
            let queued = self.queue_opened(&opening.track, opening.row, opening.cause, opened);
            if queued || self.queue_next(opening.rest, None) {
                continue;
            }
            // The renderer may have run out meanwhile: it says so again.
            if let Some(after) = self.current.as_ref().map(|deck| deck.seq) {
                self.send(Command::Unqueue(after));
            }
        }
    }

    /// Whether the current track is over and nothing sounds until the one to follow it is open.
    pub fn waits_in_silence(&self) -> bool {
        let current = self.current.as_ref().map(|deck| deck.seq);
        self.playing && self.opening.is_some() && current.is_some() && self.ran_out == current
    }

    /// Keeps the decoders fed and nothing else: what the renderer did stays unread
    /// ([`poll`](Self::poll)).
    pub fn feed(&mut self) {
        if let Some(seq) = self.current.as_ref().map(|deck| deck.seq) {
            self.seen = (seq, self.position_ms());
        }
        let failures = &mut self.failures;
        let mut broken: Vec<(u64, Option<TrackId>)> = Vec::new();
        let mut empty: Vec<(u64, TrackId)> = Vec::new();
        self.pumps.retain_mut(|entry| {
            entry.pump.pump();
            if let Some(error) = entry.pump.take_error() {
                let silent = entry.pump.silent();
                broken.push((entry.seq, silent.then(|| entry.track.id.clone())));
                // The track ends where its file broke; the queue goes on with the next one.
                failures.push(PlaybackFailure {
                    track_id: entry.track.id.clone(),
                    unsupported_format: false,
                    title: entry.track.title.clone(),
                    message: Some(error.to_string()),
                });
            } else if entry.pump.empty() {
                empty.push((entry.seq, entry.track.id.clone()));
            }
            !entry.pump.done()
        });
        for (seq, silent) in broken {
            let mut decks = (self.current.iter_mut())
                .chain(self.queued.as_mut())
                .chain(&mut self.withdrawn);
            let Some(deck) = decks.find(|deck| deck.seq == seq) else {
                continue;
            };
            deck.broken = true;
            // A file that opens and gives nothing at all would come round again and again under
            // repeat, with no sound in between.
            if let Some(track) = silent.filter(|_| deck.start_ms == 0) {
                self.silent.insert(track);
            }
        }
        // As little to play as in a file that breaks at once, though it says nothing of it.
        for (seq, track) in empty {
            let mut decks = (self.current.iter())
                .chain(&self.queued)
                .chain(&self.withdrawn);
            if decks.any(|deck| deck.seq == seq && deck.start_ms == 0) {
                self.silent.insert(track);
            }
        }
    }

    fn on_started(&mut self, seq: u64) {
        if let Some(next) = self.queued.take_if(|deck| deck.seq == seq) {
            self.go_on_with(next);
        } else if let Some(at) = self.withdrawn.iter().position(|deck| deck.seq == seq) {
            // Taken back too late: it had begun.
            let next = self.withdrawn.remove(at);
            if next.index < 0 {
                self.leave_removed();
                return;
            }
            let track = self.queue.get(next.index as usize);
            let gain = track.map_or(1.0, |t| self.gain_of(&t.id));
            self.go_on_with(next);
            self.send(Command::SetGain(seq, gain));
        } else if let Some(current) = self.current.clone() {
            // (Any other number is of a deck a later command has replaced.)
            if current.seq == seq && !current.begun {
                self.begin(current);
            }
        }
    }

    /// The renderer went on by itself to `next`.
    fn go_on_with(&mut self, next: LiveDeck) {
        self.note_break();
        if let (Some(left), Some(start)) = (&self.current, self.ledger.current()) {
            if left.begun && !left.broken && next.overlap_ms > 0 {
                self.left_under = Some((start.sequence, next.overlap_ms));
            }
        }
        let left = self.current.as_ref().filter(|_| next.overlap_ms > 0);
        self.leaving = left.and_then(|deck| {
            let track = self.queue.get(deck.index as usize)?;
            Some((deck.seq, track.id.clone()))
        });
        let heard = (self.current.as_ref()).is_some_and(|deck| {
            let track = self.queue.get(deck.index as usize);
            deck.begun && !deck.broken && track.is_none_or(|t| !self.silent.contains(&t.id))
        });
        if heard {
            self.failed_ahead.clear();
        }
        self.index = next.index;
        self.begin(next);
        self.requeue();
    }

    /// `deck`, the current one from now on, began to sound.
    fn begin(&mut self, deck: LiveDeck) {
        if let Some(track) = self.queue.get(deck.index as usize) {
            self.ledger.begin(track.id.clone(), deck.cause);
        }
        self.current = Some(LiveDeck {
            begun: true,
            ..deck
        });
    }

    /// The renderer went on to a row that has just left the queue: the row that follows the
    /// current one now takes its place, or the queue has ended.
    fn leave_removed(&mut self) {
        self.note_break();
        for (row, cause) in self.following_rows() {
            let place = Place::new(row as usize, 0, Some(cause));
            if self.reopen(&place, ManualChange::Track) {
                return;
            }
        }
        let last = self.current.take();
        let broke_at = self.broke_at.take();
        self.stop();
        self.broke_at = broke_at;
        self.rest_after(last);
    }

    /// The current track is over (call while it is still the current one). Where its file broke,
    /// the place it was heard up to is kept for the case that nothing after it plays, unless it is
    /// one more file of the trouble that began before it.
    fn note_break(&mut self) {
        let Some(current) = self.current.as_ref() else {
            return;
        };
        if !current.broken {
            self.broke_at = None;
            return;
        }
        let heard_ms = self.position_ms() - current.start_ms;
        if self.broke_at.is_some() && heard_ms < BREAKS_AT_ONCE_MS {
            return;
        }
        // Tried from this very place in vain, the song is over: Play goes on from here as from an
        // end instead of trying it for ever.
        let over = current.start_ms > 0 && heard_ms < DAMAGED_HERE_MS;
        self.broke_at = (self.place()).map(|place| self.broken_at(Place { over, ..place }));
    }

    fn broken_at(&self, place: Place) -> BrokeAt {
        let start = self.ledger.current().filter(|_| place.begun);
        BrokeAt {
            sequence: start.map(|start| start.sequence),
            place,
        }
    }

    fn on_queue_ended(&mut self, seq: u64, resumes: u64) {
        if self.current.as_ref().map(|deck| deck.seq) != Some(seq) {
            // A later command has replaced that track.
            return;
        }
        self.ran_out = Some(seq);
        // A track queued behind it is on its way there and will follow, as one being opened will;
        // of one taken back too, the renderer is still to say whether it began.
        if self.queued.is_some()
            || self.opening.is_some()
            || self.withdrawn.iter().any(|deck| deck.after == seq)
        {
            return;
        }
        // Play was pressed after the end (under a pause) and before this news: it is meant.
        let pressed = self.playing && self.resumes_sent > resumes;
        self.playing = false;
        self.note_break();
        let last = self.current.take();
        self.rest_after(last);
        if pressed {
            self.resume();
        }
    }

    /// Rests at the end of `last`, the row the queue ended on; or, when files broke and nothing
    /// played after them, where the first of them was left, for Play to try it again from there.
    fn rest_after(&mut self, last: Option<LiveDeck>) {
        if let Some(broke) = self.broke_at.take() {
            self.go_back_to(broke);
            return;
        }
        self.rest = last.map(|deck| Place {
            row: deck.index.max(0) as usize,
            position_ms: deck.duration_ms.unwrap_or(0),
            duration_ms: deck.duration_ms,
            over: true,
            begun: deck.begun,
            cause: deck.cause,
        });
    }

    /// Rests where the file of `broke` was left. What is heard of it later belongs to the listen
    /// that was cut off there.
    fn go_back_to(&mut self, broke: BrokeAt) {
        let left = self.ledger.current().map(|start| start.sequence) != broke.sequence;
        let track = self.queue.get(broke.place.row);
        if let Some(track) = track.filter(|_| left && broke.place.begun) {
            let track_id = track.id.clone();
            let earlier = broke.sequence.map(|sequence| PlaybackStart {
                sequence,
                track_id: track_id.clone(),
                cause: None,
            });
            self.ledger
                .announce_return(track_id.clone(), earlier.as_ref());
            self.ledger.begin(track_id, None);
        }
        self.rest_at(broke.place);
    }

    fn gain_of(&self, id: &TrackId) -> f32 {
        self.track_volumes.get(id).copied().unwrap_or(1.0)
    }

    /// Opens `place`, or the first row that opens from it on as `search` says, from its start. When
    /// none does, false, and everything stays as it is: what sounds goes on.
    fn start_row(&mut self, place: &Place, search: Search) -> bool {
        // Files that were not there may be by now (a drive plugged in again).
        self.failed_ahead.clear();
        self.silent.clear();
        let size = self.queue.len() as i32;
        let row = place.row as i32;
        let direction = if search == Search::Previous { -1 } else { 1 };
        let wrap = search != Search::Onward && self.repeat_mode == RepeatMode::All;
        for candidate in playback_queue_traversal(size, row, direction, wrap) {
            let opened = if candidate == row {
                self.reopen(place, ManualChange::Track)
            } else if candidate == self.index && self.current.is_some() {
                // Round to the row that plays: it goes on.
                return false;
            } else {
                // A row passed over because it would not open was chosen by nobody.
                self.reopen(
                    &Place::new(candidate as usize, 0, None),
                    ManualChange::Track,
                )
            };
            if opened {
                // Passed on from a row that would not open: back to it if nothing plays after all.
                self.broke_at = (candidate != row).then(|| self.broken_at(place.clone()));
                return true;
            }
        }
        false
    }

    /// Opens `place` and makes it the current track; false, and nothing changed, when it will not
    /// open.
    fn reopen(&mut self, place: &Place, kind: ManualChange) -> bool {
        let Some(track) = self.queue.get(place.row).cloned() else {
            return false;
        };
        let row = place.row as i32;
        let opened = self.opener.open(&track, place.position_ms);
        let opened = match self.deck_of(&track, row, place.cause, opened) {
            Ok(decks) => Some(decks),
            Err(failure) => {
                self.failures.push(failure);
                None
            }
        };
        let Some((deck, mut live)) = opened else {
            return false;
        };
        live.begun = place.begun;
        let sounding = self.current.is_some();
        self.index = row;
        self.queued = None;
        self.withdrawn.clear();
        self.rest = None;
        self.current = Some(live);
        if sounding {
            if self.resume_with_row {
                self.send_resume();
            }
            self.send(Command::Change(deck, kind, self.playing));
        } else {
            self.send(Command::Start(deck, self.playing));
        }
        self.requeue();
        true
    }

    /// The deck of `track`, which plays in `row`, from what the opener gave.
    fn deck_of(
        &mut self,
        track: &TrackDescriptor,
        row: i32,
        cause: Option<StartCause>,
        opened: lj_core::Result<OpenedSource>,
    ) -> Result<(Deck, LiveDeck), PlaybackFailure> {
        match opened {
            Ok(opened) => {
                let seq = self.next_seq;
                self.next_seq += 1;
                if let Some(pump) = opened.pump {
                    self.pumps.push(PumpEntry {
                        seq,
                        pump,
                        track: track.clone(),
                    });
                }
                let rate = self.format.sample_rate as u64;
                let duration_ms = opened.duration_ms.or(track.duration_ms);
                let gain = self.gain_of(&track.id);
                let deck = Deck {
                    seq,
                    source: opened.source,
                    total_frames: duration_ms
                        .filter(|ms| *ms > 0)
                        .map(|ms| ms as u64 * rate / 1000),
                    position: opened.start_ms.max(0) as u64 * rate / 1000,
                    overlap_frames: 0,
                    gain_from: gain,
                    gain_to: gain,
                    gain_elapsed: 0,
                    heard: false,
                    announced: false,
                };
                let live = LiveDeck {
                    seq,
                    index: row,
                    duration_ms,
                    cause,
                    start_ms: opened.start_ms,
                    begun: false,
                    link: opened.link,
                    overlap_ms: 0,
                    after: 0,
                    of: (track.clone(), None),
                    outdated: false,
                    broken: false,
                };
                Ok((deck, live))
            }
            Err(error) => Err(PlaybackFailure {
                track_id: track.id.clone(),
                unsupported_format: matches!(error, lj_core::Error::Unsupported(_)),
                title: track.title.clone(),
                message: Some(error.to_string()),
            }),
        }
    }

    /// The rows that may follow the current one, in the order they are tried (a row that will not
    /// open passes to the next; every row at most once, so a queue of broken files ends). Under
    /// repeat all the current one is the last of them: it goes on alone when no other opens.
    fn following_rows(&self) -> Vec<(i32, StartCause)> {
        if self.finishing_current_track || self.current.is_none() {
            return Vec::new();
        }
        let size = self.queue.len() as i32;
        let index = self.index;
        if index < 0 || index >= size {
            return Vec::new();
        }
        let gone = |row: i32| Some(&self.queue[row as usize].id) == self.last_play_of.as_ref();
        match self.repeat_mode {
            RepeatMode::One if !gone(index) => vec![(index, StartCause::Repeat)],
            RepeatMode::All if size == 1 && !gone(index) => vec![(index, StartCause::AutoAdvance)],
            mode => playback_error_recovery_traversal(size, index, mode == RepeatMode::All, None)
                .into_iter()
                .chain((mode == RepeatMode::All).then_some(index))
                .filter(|row| !gone(*row))
                .map(|row| (row, StartCause::AutoAdvance))
                .collect(),
        }
    }

    /// Chooses the track behind the current one again (after any change of queue or settings). The
    /// one queued stays with the renderer until the new one is open: the current track may end
    /// meanwhile. Not one whose row has left the queue, when the new one is opened elsewhere and
    /// may take long.
    fn requeue(&mut self) {
        if self.keeps_queued() {
            self.failures.append(&mut self.failures_ahead);
            return;
        }
        let old = self.queued.take();
        self.withdrawn.extend(old);
        let opening = self.opening.take();
        self.failures.append(&mut self.failures_ahead);
        let Some(after) = self.current.as_ref().map(|deck| deck.seq) else {
            if opening.is_some() {
                self.opener.forget_ahead();
            }
            return;
        };
        let was_opening = opening.is_some();
        let rows = self.following_rows().into_iter();
        let follows = self.queue_next(rows, opening);
        let mut behind = self.withdrawn.iter().filter(|deck| deck.after == after);
        let taken_back = if follows {
            self.opening.is_some() && behind.any(|deck| deck.index < 0)
        } else {
            was_opening || behind.next().is_some()
        };
        if taken_back {
            self.send(Command::Unqueue(after));
        }
    }

    /// Whether the track queued is still the one to follow, and in the same way: it stays, since
    /// another opening of it would break a join sample after sample. Its row may be another one.
    fn keeps_queued(&mut self) -> bool {
        let (Some(current), Some(queued)) = (self.current.clone(), self.queued.clone()) else {
            return false;
        };
        let silent = self.silent.contains(&queued.of.0.id);
        if queued.after != current.seq || queued.outdated || queued.broken || silent {
            return false;
        }
        let track = |row: i32| self.queue.get(usize::try_from(row).ok()?).cloned();
        let failed = |row: i32| track(row).is_none_or(|t| self.passes_over(&t.id));
        let first = (self.following_rows().into_iter()).find(|(row, _)| !failed(*row));
        let Some((row, cause)) = first else {
            return false;
        };
        let (Some(previous), Some(next)) = (track(current.index), track(row)) else {
            return false;
        };
        let (opened, joined) = &queued.of;
        let file = |t: &TrackDescriptor| (t.id.clone(), t.audio_uri.clone(), t.duration_ms);
        let link = current.link.filter(|_| !self.fades(&previous, &next));
        if file(opened) != file(&next)
            || *joined != link
            || queued.overlap_ms != self.overlap_ms(&current, &previous, &queued, &next)
        {
            return false;
        }
        if let Some(queued) = self.queued.as_mut() {
            queued.index = row;
            queued.cause = Some(cause);
        }
        true
    }

    /// How long `next` sounds together with the end of `previous`: the slider, or the length SMART
    /// fitted to this pair.
    fn overlap_ms(
        &mut self,
        current: &LiveDeck,
        previous: &TrackDescriptor,
        incoming: &LiveDeck,
        next: &TrackDescriptor,
    ) -> i64 {
        if !self.fades(previous, next) {
            return 0;
        }
        let seam_ms = (self.seams).length_for(&previous.id, &next.id, self.crossfade_ms);
        let (out_ms, in_ms) = (current.duration_ms, incoming.duration_ms);
        overlap_length_ms(seam_ms, out_ms.unwrap_or(0), in_ms.unwrap_or(0)).max(0)
    }

    /// Whether `next` comes in under the end of `previous`. An album seam played in order is left
    /// alone (Crossfade.kt, `queueFadeEdges`), and a track never overlaps its own opening
    /// (CrossfadeCoordinator.kt `nextItem`): its next play would start seconds in, past the
    /// listening log's idea of a restart.
    fn fades(&self, previous: &TrackDescriptor, next: &TrackDescriptor) -> bool {
        self.crossfade_ms > 0
            && previous.id != next.id
            && !continues_album(Some(previous), Some(next))
    }

    /// Whether `id` is not tried now as the track to follow.
    fn passes_over(&self, id: &TrackId) -> bool {
        self.failed_ahead.contains(id) || self.silent.contains(id)
    }

    /// Opens and queues the first of `rows` that opens; false when none does. One opened elsewhere
    /// counts as opening until it says otherwise ([`take_opened`](Self::take_opened)). `asked` is
    /// the one being opened so: it is waited for when it is still the one to follow.
    fn queue_next(
        &mut self,
        mut rows: std::vec::IntoIter<(i32, StartCause)>,
        mut asked: Option<Opening>,
    ) -> bool {
        let current = self.current.as_ref().map(|deck| (deck.index, deck.link));
        let playing = current.and_then(|(row, link)| Some((self.queue.get(row as usize)?, link)));
        let playing = playing.map(|(track, link)| (track.clone(), link));
        while let (Some((previous, link)), Some((row, cause))) = (&playing, rows.next()) {
            let Some(next) = self.queue.get(row as usize).cloned() else {
                continue;
            };
            if self.passes_over(&next.id) {
                continue;
            }
            // A join sample after sample may carry the opener's conversion across the seam.
            let after = link.filter(|_| !self.fades(previous, &next));
            let same = |o: &mut Opening| !o.outdated && o.after == after && o.track == next;
            if let Some(opening) = asked.take_if(same) {
                self.opening = Some(Opening {
                    row,
                    cause,
                    rest: rows,
                    ..opening
                });
                return true;
            }
            self.requests += 1;
            let request = self.requests;
            let Some(opened) = self.opener.open_ahead(request, &next, after) else {
                self.opening = Some(Opening {
                    request,
                    track: next,
                    after,
                    row,
                    cause,
                    rest: rows,
                    outdated: false,
                });
                return true;
            };
            if self.queue_opened(&next, row, cause, opened) {
                return true;
            }
        }
        if asked.is_some() {
            self.opener.forget_ahead();
        }
        self.failures.append(&mut self.failures_ahead);
        false
    }

    /// Queues `next`, the queue's row `row`, behind the current track with what the opener gave;
    /// false when it did not open.
    fn queue_opened(
        &mut self,
        next: &TrackDescriptor,
        row: i32,
        cause: StartCause,
        opened: lj_core::Result<OpenedSource>,
    ) -> bool {
        let (mut deck, mut live) = match self.deck_of(next, row, Some(cause), opened) {
            Ok(decks) => decks,
            Err(failure) => {
                self.failures_ahead.push(failure);
                self.failed_ahead.insert(next.id.clone());
                return false;
            }
        };
        let Some(current) = self.current.clone() else {
            return false;
        };
        if let Some(previous) = self.queue.get(current.index as usize).cloned() {
            live.overlap_ms = self.overlap_ms(&current, &previous, &live, next);
            deck.overlap_frames = live.overlap_ms as u64 * self.format.sample_rate as u64 / 1000;
            live.of.1 = current.link.filter(|_| !self.fades(&previous, next));
        }
        live.after = current.seq;
        self.queued = Some(live);
        self.failures.append(&mut self.failures_ahead);
        self.send(Command::Queue(deck, current.seq));
        true
    }

    fn send(&mut self, command: Command) {
        if self.parked {
            self.hold(command);
            return;
        }
        self.backlog.push_back(command);
        self.flush_backlog();
    }

    /// Keeps `command` for the renderer while parked, first dropping the kept commands it makes
    /// moot. What the renderer ends up doing is the same as with all of them, in any state it is
    /// in, except that decks it would only have handed back never reach it:
    ///
    /// * a `Start` or a `Stop` drops every track and resets the run state and the fades, so
    ///   nothing kept before it matters (a `Started` event it would have caused names a deck this
    ///   side has already replaced, and is ignored here anyway);
    /// * the queued track (`Queue`, `Unqueue`) is replaced, released or dropped by every later
    ///   `Queue`, `Unqueue`, `Change`, `Start` and `Stop`, and read by nothing else (a `SetGain`
    ///   for a dropped deck finds no deck, as it would once the deck was replaced);
    /// * a `Change` is replaced by a later one: paused, each swaps its deck in at once; playing,
    ///   the later one takes the earlier one's place behind the same fade. Never across a `Pause`
    ///   or a `Resume`, whose fades a change interacts with.
    fn hold(&mut self, command: Command) {
        let supersedes: fn(&Command) -> bool = match &command {
            Command::Start(..) | Command::Stop => {
                let resumes = |c: &&Command| matches!(c, Command::Resume);
                self.resumes_sent -= self.backlog.iter().filter(resumes).count() as u64;
                self.backlog.clear();
                |_| false
            }
            Command::Change(..) => |c| {
                matches!(
                    c,
                    Command::Change(..) | Command::Queue(..) | Command::Unqueue(_)
                )
            },
            Command::Queue(..) | Command::Unqueue(_) => {
                |c| matches!(c, Command::Queue(..) | Command::Unqueue(_))
            }
            _ => |_| false,
        };
        let mut row = self.backlog.len();
        while row > 0 {
            row -= 1;
            match &self.backlog[row] {
                Command::Start(..) | Command::Stop | Command::Pause | Command::Resume => break,
                kept if supersedes(kept) => {
                    // Dropped here: its file closes on this thread, and its decoder's pump stops
                    // at the next poll (nobody reads its ring).
                    if let Some(Command::Queue(deck, _)) = self.backlog.remove(row) {
                        self.withdrawn.retain(|live| live.seq != deck.seq);
                    }
                }
                _ => {}
            }
        }
        self.backlog.push_back(command);
    }

    fn flush_backlog(&mut self) {
        if self.parked {
            return;
        }
        while let Some(command) = self.backlog.pop_front() {
            match self.commands.try_send(command) {
                Ok(()) => {}
                Err(TrySendError::Full(command)) => {
                    self.backlog.push_front(command);
                    return;
                }
                Err(TrySendError::Disconnected(_)) => {
                    self.backlog.clear();
                    return;
                }
            }
        }
    }
}

impl SessionRenderer {
    /// What the renderer publishes.
    pub fn status(&self) -> &Arc<SessionStatus> {
        &self.status
    }

    /// The equalizer's fixed delay in frames (0 without it).
    pub fn latency_frames(&self) -> usize {
        self.equalizer.as_ref().map_or(0, Equalizer::latency_frames)
    }

    /// Fills `out` (interleaved, whole frames) with the next output. Never allocates or locks.
    pub fn render(&mut self, out: &mut [f32]) {
        // Paused or at rest, the output was silence: a volume set meanwhile is taken whole, as a resume
        // comes in from silence anyway (with the stream suspended at rest, this call may be the
        // first since the change, which then lands under the fade-in, not in a ramp of its own).
        let was_silent = self.state != RunState::Playing;
        self.take_commands();
        let channels = self.channels;
        let target_volume = f32::from_bits(self.status.volume_bits.load(Ordering::Relaxed));
        if was_silent {
            self.volume = target_volume;
        }
        let block_samples = self.block_frames * channels;
        let total_frames = (out.len() / channels).max(1) as f32;
        let mut done_frames = 0f32;
        let start_volume = self.volume;
        for block in out.chunks_mut(block_samples) {
            let whole = block.len() / channels * channels;
            let block = &mut block[..whole];
            let frames = whole / channels;
            self.render_block(block, frames);
            if let Some(eq) = self.equalizer.as_mut() {
                eq.process_f32(block);
            }
            if start_volume != target_volume || target_volume != 1.0 {
                for (index, frame) in block.chunks_exact_mut(channels).enumerate() {
                    let t = (done_frames + index as f32 + 1.0) / total_frames;
                    let volume = start_volume + (target_volume - start_volume) * t;
                    for sample in frame {
                        *sample *= volume;
                    }
                }
            }
            done_frames += frames as f32;
        }
        self.volume = target_volume;
        self.publish();
    }

    fn publish(&self) {
        if let Some(current) = self.current.as_ref() {
            self.status
                .position_frames
                .store(current.position, Ordering::Release);
            self.status
                .current_seq
                .store(current.seq, Ordering::Release);
        }
        self.status
            .sounding
            .store(self.state == RunState::Playing, Ordering::Relaxed);
        self.status
            .rendered_frames
            .store(self.now_frames, Ordering::Relaxed);
    }

    fn emit(&self, event: Event) {
        if let Err(TrySendError::Full(_)) = self.events.try_send(event) {
            self.status.dropped_events.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn release(&self, deck: Deck) {
        self.emit(Event::Release(deck.seq, deck.source));
    }

    fn now_ms(&self) -> i64 {
        (self.now_frames * 1000 / self.rate) as i64
    }

    fn take_commands(&mut self) {
        while let Ok(command) = self.commands.try_recv() {
            match command {
                Command::Start(deck, playing) => {
                    self.drop_all();
                    self.begin_anew(deck, playing);
                }
                Command::Change(deck, kind, playing) => {
                    self.ran_out = None;
                    if let Some(next) = self.next.take() {
                        self.release(next);
                    }
                    let replaced = self.change.take();
                    let leaving = self.current.is_some() || replaced.is_some();
                    if let Some((old, _)) = replaced {
                        self.release(old);
                    }
                    // Resumed a moment ago and not heard yet: there is no sound to leave.
                    let silent = self.fade_gain == 0.0 && !self.fade.change_pending();
                    if self.state == RunState::Playing && leaving && !silent {
                        let now = self.now_ms();
                        self.fade.begin_change(now, kind.out_ms());
                        self.change = Some((deck, kind));
                    } else if self.state == RunState::Stopped {
                        self.begin_anew(deck, playing);
                    } else {
                        // Nothing sounds: the change is made at once, and the state stays.
                        self.swap_in(deck);
                    }
                }
                Command::Queue(deck, after) => {
                    if let Some(over) = self.ran_out.filter(|over| over.seq == after) {
                        // Late: the track before it is over already.
                        self.begin_anew(deck, !over.paused);
                    } else if self.last_seq() != Some(after) {
                        self.release(deck);
                    } else if let Some(old) = self.next.replace(deck) {
                        self.release(old);
                    }
                }
                Command::Unqueue(after) => {
                    if let Some(over) = self.ran_out.filter(|over| over.seq == after) {
                        self.emit(Event::QueueEnded {
                            seq: over.seq,
                            resumes: over.resumes,
                        });
                    } else if self.last_seq() == Some(after) {
                        if let Some(old) = self.next.take() {
                            self.release(old);
                        }
                    }
                }
                Command::Pause => {
                    if let Some(over) = self.ran_out.as_mut() {
                        over.paused = true;
                    }
                    if self.state == RunState::Playing {
                        if let Some((deck, _)) = self.change.take() {
                            self.swap_in(deck);
                        }
                        let now = self.now_ms();
                        self.fade.begin_pause(now);
                    }
                }
                Command::Resume => {
                    self.resumes += 1;
                    if let Some(over) = self.ran_out.as_mut() {
                        over.paused = false;
                    }
                    if self.change.is_some() {
                        self.fade.forget_pause();
                    } else if self.current.is_some() && self.state != RunState::Stopped {
                        let now = self.now_ms();
                        self.fade.begin_resume(now, true);
                        self.fade_gain = self.fade.gain_at(now);
                        self.state = RunState::Playing;
                        self.announce();
                    }
                }
                Command::Stop => {
                    self.drop_all();
                    self.state = RunState::Stopped;
                    self.fade.reset();
                }
                Command::SetGain(seq, gain) => {
                    let rate = self.rate;
                    let changing = self.change.as_mut().map(|(deck, _)| deck);
                    let outgoing = self.outgoing.as_mut().map(|(deck, _)| deck);
                    let (current, next) = (self.current.as_mut(), self.next.as_mut());
                    for deck in [current, next, changing, outgoing]
                        .into_iter()
                        .flatten()
                        .filter(|deck| deck.seq == seq)
                    {
                        deck.move_gain(gain, rate);
                    }
                }
            }
        }
    }

    /// The number of the deck a queued one would follow: that of the change under way, if any.
    fn last_seq(&self) -> Option<u64> {
        let changing = self.change.as_ref().map(|(deck, _)| deck);
        changing.or(self.current.as_ref()).map(|deck| deck.seq)
    }

    /// `deck` with nothing before it, playing or paused at its start. In the middle of a track the
    /// sound comes in over the resume's fade.
    fn begin_anew(&mut self, deck: Deck, playing: bool) {
        let within = deck.position > 0;
        self.ran_out = None;
        self.current = Some(deck);
        self.fade.reset();
        self.fade_gain = 1.0;
        if playing {
            self.state = RunState::Playing;
            if within {
                self.fade.begin_resume(self.now_ms(), true);
                self.fade_gain = 0.0;
            }
            self.announce();
        } else {
            self.state = RunState::Paused;
        }
    }

    /// Tells, once, that the current track sounds.
    fn announce(&mut self) {
        if let Some(deck) = self.current.as_mut().filter(|deck| !deck.announced) {
            deck.announced = true;
            let seq = deck.seq;
            self.emit(Event::Started(seq));
        }
    }

    fn drop_all(&mut self) {
        self.ran_out = None;
        for deck in [self.current.take(), self.next.take()]
            .into_iter()
            .flatten()
        {
            self.release(deck);
        }
        if let Some((deck, _)) = self.outgoing.take() {
            self.release(deck);
        }
        if let Some((deck, _)) = self.change.take() {
            self.release(deck);
        }
    }

    /// Replaces the current track (and any overlap) by `deck`.
    fn swap_in(&mut self, deck: Deck) {
        if let Some(old) = self.current.replace(deck) {
            self.release(old);
        }
        if let Some((old, _)) = self.outgoing.take() {
            self.release(old);
        }
        if self.state == RunState::Playing {
            self.announce();
        }
    }

    fn render_block(&mut self, out: &mut [f32], frames: usize) {
        if self.state != RunState::Playing {
            out.fill(0.0);
            self.now_frames += frames as u64;
            return;
        }
        // The transport fade moves in 1 ms steps, ramped linearly within each.
        let step = (self.rate / 1000).max(1) as usize;
        let channels = self.channels;
        let mut offset = 0;
        while offset < frames {
            let count = step.min(frames - offset);
            let slice = &mut out[offset * channels..(offset + count) * channels];
            self.mix(slice, count);
            let from = self.fade_gain;
            self.now_frames += count as u64;
            let now = self.now_ms();
            let to = self.fade.gain_at(now);
            if from != 1.0 || to != 1.0 {
                for (index, frame) in slice.chunks_exact_mut(channels).enumerate() {
                    let gain = from + (to - from) * ((index + 1) as f32 / count as f32);
                    for sample in frame {
                        *sample *= gain;
                    }
                }
            }
            self.fade_gain = to;
            offset += count;
            if !self.fade.active() {
                if self.fade.change_pending() {
                    if let Some((deck, kind)) = self.change.take() {
                        if self.fade.pause_pending() {
                            // Changed while the pause faded out: it stays silent, and has not
                            // begun until Play.
                            self.state = RunState::Paused;
                            self.swap_in(deck);
                            self.emit(Event::Paused);
                        } else {
                            self.swap_in(deck);
                            self.fade.end_change(now, kind.in_ms(), true);
                        }
                        self.fade_gain = 0.0;
                    }
                } else if self.fade.pause_pending() && self.state == RunState::Playing {
                    // (Not where the last track ended in this very step: nothing is left to
                    // pause, and one that comes now is begun as after any end.)
                    self.state = RunState::Paused;
                    self.emit(Event::Paused);
                }
            }
            if self.state != RunState::Playing {
                out[offset * channels..].fill(0.0);
                self.now_frames += (frames - offset) as u64;
                return;
            }
        }
    }

    /// Mixes `frames` frames of the playing track(s) into `out`.
    fn mix(&mut self, out: &mut [f32], frames: usize) {
        let channels = self.channels;
        let rate = self.rate;
        let mut filled = 0;
        while filled < frames {
            let want = frames - filled;
            let Some(current) = self.current.as_mut() else {
                out[filled * channels..].fill(0.0);
                return;
            };
            if let Some((outgoing, done)) = self.outgoing.as_mut() {
                // Inside an overlap: the leaving track under the out-curve, the arriving one under
                // the in-curve, their sum through the knee that follows how much both sound
                // (`overlapKnee(4 · out · in)`, as the phone's crossfade processor).
                let total = current.overlap_frames.max(1);
                let count = want.min((total - *done) as usize);
                let a = &mut self.scratch_a[..count * channels];
                let b = &mut self.scratch_b[..count * channels];
                let got_a = outgoing.source.read(a);
                a[got_a..].fill(0.0);
                let got_b = current.source.read(b);
                b[got_b..].fill(0.0);
                if got_b < b.len() && !current.source.ended() {
                    self.status
                        .underrun_frames
                        .fetch_add(((b.len() - got_b) / channels) as u64, Ordering::Relaxed);
                }
                let dst = &mut out[filled * channels..(filled + count) * channels];
                for frame in 0..count {
                    let progress = (*done + frame as u64) as f32 / total as f32;
                    let out_curve = overlap_out_gain(progress);
                    let in_curve = overlap_in_gain(progress);
                    let knee = overlap_knee(4.0 * out_curve * in_curve);
                    let gain_a = outgoing.gain(frame as u64, rate) * out_curve;
                    let gain_b = current.gain(frame as u64, rate) * in_curve;
                    for channel in 0..channels {
                        let index = frame * channels + channel;
                        let sum = a[index] * gain_a + b[index] * gain_b;
                        dst[index] = soft_clip(sum, knee);
                    }
                }
                outgoing.position += (got_a / channels) as u64;
                outgoing.advance_gain(count as u64, rate);
                current.position += (got_b / channels) as u64;
                current.advance_gain(count as u64, rate);
                *done += count as u64;
                filled += count;
                if *done >= total {
                    if let Some((deck, _)) = self.outgoing.take() {
                        let seq = deck.seq;
                        self.release(deck);
                        self.emit(Event::Finished(seq));
                    }
                }
                continue;
            }
            // Before an overlap: play up to where it begins.
            let mut count = want;
            // (The track queued behind a change that waits for silence follows the change's.)
            let queued = self.next.as_ref().filter(|_| self.change.is_none());
            let overlap = queued.map_or(0, |next| next.overlap_frames);
            if overlap > 0 {
                if let Some(total) = current.total_frames {
                    let begins = total.saturating_sub(overlap);
                    if current.position >= begins {
                        self.begin_overlap();
                        continue;
                    }
                    count = count.min((begins - current.position) as usize);
                }
            }
            let samples = &mut out[filled * channels..(filled + count) * channels];
            let got = current.source.read(samples);
            if current.gain_from == current.gain_to {
                let gain = current.gain_to;
                if gain != 1.0 {
                    for sample in &mut samples[..got] {
                        *sample *= gain;
                    }
                }
            } else {
                for (frame, chunk) in samples[..got].chunks_exact_mut(channels).enumerate() {
                    let gain = current.gain(frame as u64, rate);
                    for sample in chunk {
                        *sample *= gain;
                    }
                }
            }
            let got_frames = got / channels;
            current.position += got_frames as u64;
            current.advance_gain(got_frames as u64, rate);
            filled += got_frames;
            if got_frames < count {
                if current.source.ended() {
                    // The track is over: the next one carries on in the same sample (gapless).
                    let over = self.current.as_ref().map(|deck| deck.seq);
                    if let Some(ended) = self.current.take() {
                        let seq = ended.seq;
                        self.release(ended);
                        self.emit(Event::Finished(seq));
                    }
                    if self.change.is_some() {
                        // The listener has moved on already: silence until the change lands.
                        out[filled * channels..].fill(0.0);
                        return;
                    }
                    match self.next.take() {
                        Some(next) => {
                            self.current = Some(next);
                            self.announce();
                        }
                        None => {
                            out[filled * channels..].fill(0.0);
                            self.state = RunState::Stopped;
                            if let Some(seq) = over {
                                self.ran_out = Some(RanOut {
                                    seq,
                                    resumes: self.resumes,
                                    paused: self.fade.pause_pending(),
                                });
                                let resumes = self.resumes;
                                self.emit(Event::QueueEnded { seq, resumes });
                            }
                            return;
                        }
                    }
                } else {
                    // The decoder is late: silence for the rest of this step, not the end.
                    let missing = count - got_frames;
                    out[filled * channels..(filled + missing) * channels].fill(0.0);
                    self.status
                        .underrun_frames
                        .fetch_add(missing as u64, Ordering::Relaxed);
                    filled += missing;
                }
            }
        }
    }

    fn begin_overlap(&mut self) {
        if let Some(mut next) = self.next.take() {
            // Begun late (a seek into it, a next track that opened late), it is shorter: over when
            // the leaving track is, not cut off there with the next one still hardly heard. Never
            // under 20 ms, which would click.
            if let Some((current, total)) =
                (self.current.as_ref()).and_then(|deck| Some((deck, deck.total_frames?)))
            {
                let left = total.saturating_sub(current.position);
                next.overlap_frames = next.overlap_frames.min(left.max(self.rate / 50));
            }
            if let Some(leaving) = self.current.replace(next) {
                self.outgoing = Some((leaving, 0));
            }
            self.announce();
        }
    }
}

#[cfg(test)]
mod late_news_tests;
#[cfg(test)]
mod model_tests;
#[cfg(test)]
mod tests;
