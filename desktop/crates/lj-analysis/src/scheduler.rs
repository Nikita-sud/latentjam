// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The background analysis: a queue of tracks worked by a few threads, each with its own model
//! session, and one coordinator that stores the results, encodes the text vectors, scores the
//! energies and saves the files.
//!
//! - Worker count: [`default_workers`] — the machine's cores minus room for playback and the UI.
//! - Pause / resume / cancel: checked before every 10-s window (one window is the unit of work,
//!   ~0.1–0.3 s of one core); a paused worker keeps its track and its place.
//! - Playback: while [`Analyzer::set_playback_active`] says so, only
//!   [`Options::playback_workers`] workers take new tracks, each resting
//!   [`Options::playback_rest`] before a window (a worker mid-track finishes its track so). std has no portable thread priority (no `nice`, no `SetThreadPriority` without
//!   `unsafe` FFI, which this crate forbids), so throttling is by fewer threads and a duty cycle.
//! - Memory per track: only the three windows are decoded, each after a seek (see
//!   [`crate::audio::decode`]); a worker holds one window (1.25 MB) plus ~10 s of source PCM.
//! - A corrupt file is a recorded failure and the queue goes on; a decoder panic is caught where
//!   the build unwinds (with `panic = "abort"`, as the release profile has it, it ends the process;
//!   the desktop app therefore runs a pass in a process of its own, `lj-app-analysis`, and names
//!   the track a worker is on through [`Options::observer`]).
//! - Progress: [`Analyzer::progress`].

use std::cell::RefCell;
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use lj_core::tag_saves::Revision;

use crate::assets;
use crate::audio::{AudioError, AudioModel, Stopped, TrackWindows, AUDIO_MODEL_VERSION};
use crate::audio::{SAMPLE_RATE, WINDOW_SAMPLES};
use crate::library::{Library, Track, TrackOutcome};
use crate::semantic::{trained_encoder, SemanticHead};
use crate::text::{ArtistKnowledge, EntityIndex, KnowledgePack, TextEncoder, TEXT_INDEX_VERSION};
use crate::Error;

/// The models a pass uses. The text side and the head are optional: without them only sound
/// vectors are made.
#[derive(Clone)]
pub struct Models {
    /// The audio encoder.
    pub audio: Arc<AudioModel>,
    /// The text encoder.
    pub text: Option<Arc<TextEncoder>>,
    /// The semantic head, only when trained on this audio encoder.
    pub head: Option<Arc<SemanticHead>>,
    /// The artist knowledge the text strings use.
    pub knowledge: Option<Arc<ArtistKnowledge>>,
}

impl Models {
    /// Loads the shipped assets from `dir`, checking each version file against the version this
    /// crate stores under (a mismatch would file vectors under the wrong version).
    pub fn load(dir: &Path) -> Result<Models, Error> {
        Models::load_with_knowledge(dir, load_knowledge(dir))
    }

    /// As [`load`](Self::load), with the artist knowledge already read ([`load_knowledge`]).
    pub fn load_with_knowledge(
        dir: &Path,
        knowledge: Option<Arc<ArtistKnowledge>>,
    ) -> Result<Models, Error> {
        let read = |name: &str| {
            std::fs::read(dir.join(name)).map_err(|e| Error::Model(format!("{name}: {e}")))
        };
        let read_text = |name: &str| {
            std::fs::read_to_string(dir.join(name))
                .map_err(|e| Error::Model(format!("{name}: {e}")))
        };
        let audio_version = read_text(assets::EMBEDDING_VERSION)?;
        if audio_version.trim() != AUDIO_MODEL_VERSION {
            return Err(Error::Model(format!(
                "the audio model is {}, this build stores {AUDIO_MODEL_VERSION}",
                audio_version.trim()
            )));
        }
        let audio = Arc::new(AudioModel::new(&read(assets::AUDIO_MODEL)?)?);
        let text = match (
            read_text(assets::TEXT_ENCODER_VERSION),
            read(assets::TEXT_MODEL),
            read_text(assets::TEXT_VOCAB),
        ) {
            (Ok(v), Ok(model), Ok(vocab)) if v.trim() == TEXT_INDEX_VERSION => {
                Some(Arc::new(TextEncoder::new(&model, &vocab)?))
            }
            _ => None,
        };
        let head = match (
            read_text(assets::SEMANTIC_VERSION),
            read(assets::SEMANTIC_HEAD),
        ) {
            (Ok(v), Ok(bytes)) if trained_encoder(&v) == Some(AUDIO_MODEL_VERSION) => {
                Some(Arc::new(SemanticHead::new(&bytes)?))
            }
            _ => None,
        };
        Ok(Models {
            audio,
            text,
            head,
            knowledge,
        })
    }
}

/// The artist knowledge in `dir` (entity index and knowledge pack), without the models: what
/// [`Library::synchronize`] needs to judge whether a text vector is still current.
pub fn load_knowledge(dir: &Path) -> Option<Arc<ArtistKnowledge>> {
    let read = |name: &str| std::fs::read(dir.join(name)).ok();
    let entities = read(assets::MUSIC_ENTITIES).and_then(EntityIndex::parse);
    let pack = read(assets::ARTIST_KNOWLEDGE).and_then(KnowledgePack::parse);
    (entities.is_some() || pack.is_some()).then(|| Arc::new(ArtistKnowledge::new(entities, pack)))
}

/// What a worker tells an [`Observer`] about a track, on the worker's own thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackEvent<'a> {
    /// The worker is about to decode this track (before its first byte is read).
    Started(&'a str),
    /// The worker holds or rests between two windows of the track, for as long as the pause lasts
    /// or music plays: the time is not the track's.
    Resting(&'a str),
    /// A window of the track is done and the next one begins (after a rest, if there was one).
    Working(&'a str),
    /// The worker is done with it (vector, failure or cancelled).
    Finished(&'a str),
}

/// Told when a worker starts and ends a track, synchronously on that worker: the analysis
/// process writes the start down before the decoder runs, so a decoder that ends the process
/// (`panic = "abort"`) names its track.
#[derive(Clone)]
pub struct Observer(pub Arc<dyn Fn(TrackEvent<'_>) + Send + Sync>);

impl std::fmt::Debug for Observer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Observer")
    }
}

/// How a pass runs.
#[derive(Debug, Clone)]
pub struct Options {
    /// Worker threads (each with its own audio session).
    pub workers: usize,
    /// Workers allowed while playback is active.
    pub playback_workers: usize,
    /// Rest after each window while playback is active.
    pub playback_rest: Duration,
    /// Save at least this often while results come in.
    pub save_every: Duration,
    /// Told of every track a worker starts and ends.
    pub observer: Option<Observer>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            workers: default_workers(),
            playback_workers: 1,
            playback_rest: Duration::from_millis(250),
            save_every: Duration::from_secs(30),
            observer: None,
        }
    }
}

/// Workers for this machine: its hardware threads minus two (playback with its decoder, and the
/// UI), at least one, at most eight (beyond that, memory bandwidth is the limit and each session
/// holds its own buffers).
pub fn default_workers() -> usize {
    let n = std::thread::available_parallelism().map_or(1, |n| n.get());
    workers_for(n)
}

/// [`default_workers`] for `n` hardware threads.
pub fn workers_for(n: usize) -> usize {
    n.saturating_sub(2).clamp(1, 8)
}

/// Memory a pass takes besides its workers and its tracks: the models and the process itself.
/// `analysis_bench` (below) peaked at 91 MB with one worker of 45 MB: 46 MB, rounded up.
pub const PASS_BASE_BYTES: u64 = 64 << 20;

/// Memory one more worker takes: `analysis_bench` over 48 real 3–4-minute files (mp3, FLAC, AAC,
/// Vorbis, Opus, ALAC) peaked at 91, 130, 231 and 403 MB with 1, 2, 4 and 8 workers, 45 MB a
/// worker (its decoder, the window and the model session's buffers), rounded up.
pub const WORKER_BYTES: u64 = 48 << 20;

/// Memory a pass takes per library track (its row in every table, its track record, the job
/// list, the copies a save makes): the app's analysis process in the Linux check over 30,000 and
/// 100,000 files at 8 workers peaked at 775 and 1,757 MiB, 14.4 KiB for each of the 70,000
/// tracks between them, rounded up.
pub const TRACK_BYTES: u64 = 15 << 10;

/// [`default_workers`]'s `cpu_workers`, fewer where memory is short: a pass of `tracks` tracks
/// may use half of `memory` (the bytes this process may use: the machine's, or its container's
/// limit), the other half left to the app (244 MiB idle at 100,000 files in the Linux check) and
/// to everything else the machine runs. At least one worker: a pass that cannot fit runs slowly
/// rather than not at all.
pub fn workers_within(cpu_workers: usize, memory: Option<u64>, tracks: usize) -> usize {
    let Some(memory) = memory else {
        return cpu_workers.max(1);
    };
    let fixed = PASS_BASE_BYTES + TRACK_BYTES * tracks as u64;
    let room = (memory / 2).saturating_sub(fixed) / WORKER_BYTES;
    (room as usize).clamp(1, cpu_workers.max(1))
}

/// Where a pass is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    /// Not started.
    #[default]
    Idle,
    /// Sound vectors are being made.
    Audio,
    /// Text vectors and energies.
    Finishing,
    /// Done (or cancelled).
    Done,
}

/// A pass's progress.
#[derive(Debug, Clone, Default)]
pub struct Progress {
    /// Where the pass is.
    pub phase: Phase,
    /// Tracks in the pass.
    pub total: usize,
    /// Tracks settled so far (indexed, skipped or failed).
    pub done: usize,
    /// Sound vectors made.
    pub indexed: usize,
    /// Already had one.
    pub skipped: usize,
    /// Failed (each with its reason in [`Progress::errors`]).
    pub failed: usize,
    /// Text vectors added.
    pub text_added: usize,
    /// Energies added.
    pub energies_added: usize,
    /// The tracks being worked on now.
    pub current: Vec<String>,
    /// The failures of this pass (track id, reason).
    pub errors: Vec<(String, String)>,
    /// Whether the pass is paused.
    pub paused: bool,
    /// Whether it was cancelled.
    pub cancelled: bool,
    /// A save that failed (the vectors stay in memory and are saved by the next one).
    pub save_error: Option<String>,
}

struct Control {
    paused: bool,
    playback: bool,
    /// The queue holds what the pass has to analyse.
    planned: bool,
}

struct Shared {
    control: Mutex<Control>,
    wake: Condvar,
    cancelled: AtomicBool,
    queue: Mutex<VecDeque<Track>>,
    progress: Mutex<Progress>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Shared {
    /// Called before each window. Blocks while the pass is paused; between tracks, also while
    /// this worker is beyond the playback allowance. While music plays, rests once before going
    /// on. False when the pass is cancelled, or between tracks when nothing is left to take.
    /// `on_hold` runs once before either wait, so that nothing of the track stays open meanwhile.
    /// A pause may last for hours, and the track's drive could not be ejected. A rest is short,
    /// but on Windows a file on a stick (exFAT, FAT) or on some network shares cannot be replaced
    /// while it is open: saving its tags tries for half a second, and with the file held through
    /// the rests and the inference between them it would find no gap. The next window opens the
    /// file again; while music plays the speed that costs does not matter.
    fn checkpoint(
        &self,
        worker: usize,
        opts: &Options,
        between_tracks: bool,
        on_hold: &mut dyn FnMut(),
    ) -> bool {
        let mut rested = false;
        let mut told = false;
        loop {
            if self.cancelled.load(Ordering::Acquire) {
                return false;
            }
            let c = lock(&self.control);
            let held =
                c.paused || (between_tracks && c.playback && worker >= opts.playback_workers);
            if held {
                // A worker held between tracks leaves when the others have taken everything, so
                // the pass ends while music still plays.
                if between_tracks && lock(&self.queue).is_empty() {
                    return false;
                }
            }
            let rest = c.playback && !rested && !opts.playback_rest.is_zero();
            if (held || rest) && !told {
                told = true;
                drop(c);
                on_hold();
                continue;
            }
            if held {
                let _ = self
                    .wake
                    .wait_timeout(c, Duration::from_millis(500))
                    .unwrap_or_else(|p| p.into_inner());
                continue;
            }
            if rest {
                // A duty cycle while music plays: rest, then look again (a pause or a cancel may
                // have come meanwhile). A worker mid-track when playback starts finishes its track
                // this way, at most two more windows.
                rested = true;
                let _ = self
                    .wake
                    .wait_timeout(c, opts.playback_rest)
                    .unwrap_or_else(|p| p.into_inner());
                continue;
            }
            return true;
        }
    }
}

/// A running pass. Dropping it cancels the pass and waits for its threads.
pub struct Analyzer {
    shared: Arc<Shared>,
    coordinator: Option<JoinHandle<()>>,
}

enum Message {
    Started(String),
    Finished(Box<(Track, Result<Vec<f32>, AudioError>)>),
}

impl Analyzer {
    /// Starts analysing `tracks` into `library` in the background.
    pub fn start(
        library: Arc<Mutex<Library>>,
        models: Models,
        tracks: Vec<Track>,
        opts: Options,
    ) -> Analyzer {
        let shared = Arc::new(Shared {
            control: Mutex::new(Control {
                paused: false,
                playback: false,
                planned: false,
            }),
            wake: Condvar::new(),
            cancelled: AtomicBool::new(false),
            queue: Mutex::new(VecDeque::new()),
            progress: Mutex::new(Progress {
                total: tracks.len(),
                ..Progress::default()
            }),
        });
        let s = Arc::clone(&shared);
        let coordinator = std::thread::Builder::new()
            .name("lj-analysis".into())
            .spawn(move || coordinate(&s, &library, &models, tracks, &opts))
            .expect("spawn the analysis thread");
        Analyzer {
            shared,
            coordinator: Some(coordinator),
        }
    }

    /// Holds every worker before its next window.
    pub fn pause(&self) {
        lock(&self.shared.control).paused = true;
        lock(&self.shared.progress).paused = true;
        self.shared.wake.notify_all();
    }

    /// Lets the workers go on.
    pub fn resume(&self) {
        lock(&self.shared.control).paused = false;
        lock(&self.shared.progress).paused = false;
        self.shared.wake.notify_all();
    }

    /// Music is playing (or stopped): the pass narrows to [`Options::playback_workers`] workers
    /// with a rest after each window, or widens again.
    pub fn set_playback_active(&self, active: bool) {
        lock(&self.shared.control).playback = active;
        self.shared.wake.notify_all();
    }

    /// Takes the track `id` out of the pass before a worker has begun it (it is analysed by another
    /// pass over the same library): whether it was still waiting. Waits for the pass to know its
    /// tracks, which is right after its start.
    pub fn take_out(&self, id: &str) -> bool {
        let mut c = lock(&self.shared.control);
        while !c.planned && !self.is_finished() {
            c = self
                .shared
                .wake
                .wait_timeout(c, Duration::from_millis(50))
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
        drop(c);
        let mut queue = lock(&self.shared.queue);
        let at = queue.iter().position(|t| t.id == id);
        at.and_then(|at| queue.remove(at)).is_some()
    }

    /// Stops the pass: tracks in progress are dropped (neither vector nor failure), what was
    /// stored stays, and the files are saved.
    pub fn cancel(&self) {
        self.shared.cancelled.store(true, Ordering::Release);
        lock(&self.shared.progress).cancelled = true;
        self.shared.wake.notify_all();
    }

    /// A copy of the progress.
    pub fn progress(&self) -> Progress {
        lock(&self.shared.progress).clone()
    }

    /// Whether the pass has ended.
    pub fn is_finished(&self) -> bool {
        self.coordinator
            .as_ref()
            .is_none_or(JoinHandle::is_finished)
    }

    /// Waits for the end of the pass and returns its final progress.
    pub fn wait(mut self) -> Progress {
        if let Some(h) = self.coordinator.take() {
            let _ = h.join();
        }
        self.progress()
    }
}

impl Drop for Analyzer {
    fn drop(&mut self) {
        if let Some(h) = self.coordinator.take() {
            self.cancel();
            let _ = h.join();
        }
    }
}

fn record(progress: &mut Progress, id: &str, outcome: &TrackOutcome) {
    progress.done += 1;
    match outcome {
        TrackOutcome::Indexed => progress.indexed += 1,
        TrackOutcome::Skipped => progress.skipped += 1,
        TrackOutcome::Failed { error, .. } => {
            progress.failed += 1;
            progress.errors.push((id.to_string(), error.to_string()));
        }
    }
}

fn save(shared: &Shared, library: &Mutex<Library>) {
    let result = lock(library).persist();
    lock(&shared.progress).save_error = result.err().map(|e| e.to_string());
}

fn coordinate(
    shared: &Arc<Shared>,
    library: &Arc<Mutex<Library>>,
    models: &Models,
    tracks: Vec<Track>,
    opts: &Options,
) {
    lock(&shared.progress).phase = Phase::Audio;
    let plan = lock(library).plan(&tracks);
    {
        let mut p = lock(&shared.progress);
        for (id, outcome) in &plan.settled {
            record(&mut p, id, outcome);
        }
    }
    lock(&shared.queue).extend(plan.to_embed);
    lock(&shared.control).planned = true;
    shared.wake.notify_all();

    let (tx, rx) = mpsc::channel::<Message>();
    let workers: Vec<JoinHandle<()>> = (0..opts.workers.max(1))
        .map(|w| {
            let shared = Arc::clone(shared);
            let model = Arc::clone(&models.audio);
            let tx = tx.clone();
            let opts = opts.clone();
            std::thread::Builder::new()
                .name(format!("lj-analysis-{w}"))
                .spawn(move || work(w, &shared, &model, &tx, &opts))
                .expect("spawn an analysis worker")
        })
        .collect();
    drop(tx);

    // Text first: milliseconds per track, and SMART's text side is useful long before the sound
    // side is done. The workers decode meanwhile; their results wait in the channel.
    if let Some(text) = &models.text {
        let mut session = text.session();
        let knowledge = models.knowledge.as_deref();
        for chunk in tracks.chunks(64) {
            if shared.cancelled.load(Ordering::Acquire) {
                break;
            }
            let added = lock(library).index_text(chunk, &mut session, knowledge);
            lock(&shared.progress).text_added += added;
            if added > 0 {
                // The lock is not fair: without a gap a song asked for first beside this pass
                // waits for the text of the whole library.
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    let mut last_save = Instant::now();
    for message in rx {
        match message {
            Message::Started(id) => lock(&shared.progress).current.push(id),
            Message::Finished(finished) => {
                let (track, result) = *finished;
                let outcome = lock(library).install(&track, result);
                let mut p = lock(&shared.progress);
                p.current.retain(|c| c != &track.id);
                if let Some(outcome) = outcome {
                    record(&mut p, &track.id, &outcome);
                }
            }
        }
        if last_save.elapsed() >= opts.save_every {
            save(shared, library);
            last_save = Instant::now();
        }
    }
    for w in workers {
        let _ = w.join();
    }
    lock(&shared.progress).phase = Phase::Finishing;
    save(shared, library);
    if !shared.cancelled.load(Ordering::Acquire) {
        if let Some(head) = &models.head {
            let mut session = head.session();
            let added = lock(library).ensure_energies(&mut session);
            lock(&shared.progress).energies_added += added;
        }
    }
    save(shared, library);
    let mut p = lock(&shared.progress);
    p.phase = Phase::Done;
    p.current.clear();
}

/// What a track came to, when its file was the same from the first window to after the last. One
/// written meanwhile (its tags are saved, and the sound moves within the file) gave windows of
/// neither the old file nor the new: it is analysed again, and nothing is remembered of it.
fn of_one_file(
    result: Result<Vec<f32>, AudioError>,
    before: Option<Revision>,
    after: Option<Revision>,
) -> Result<Vec<f32>, AudioError> {
    match result {
        Ok(_) | Err(AudioError::Invalid(_)) if before != after => Err(AudioError::Unavailable {
            detail: "the file changed while it was analysed".into(),
            track_local: false,
        }),
        same => same,
    }
}

fn work(
    worker: usize,
    shared: &Shared,
    model: &AudioModel,
    tx: &mpsc::Sender<Message>,
    opts: &Options,
) {
    let mut session = model.session();
    loop {
        if !shared.checkpoint(worker, opts, true, &mut || {}) {
            return;
        }
        let Some(track) = lock(&shared.queue).pop_front() else {
            return;
        };
        let Some(path) = track.path.clone() else {
            continue;
        };
        // Told before the file is looked at in any way: its drive may never answer, and who
        // listens counts the time from here.
        if let Some(o) = &opts.observer {
            (o.0)(TrackEvent::Started(&track.id));
        }
        let before = Revision::of(&path);
        let _ = tx.send(Message::Started(track.id.clone()));
        // The first window follows the check above; the others check again.
        let mut first = true;
        let windows = RefCell::new(TrackWindows::new(&path, SAMPLE_RATE, WINDOW_SAMPLES));
        let tell = |e: TrackEvent<'_>| {
            if let Some(o) = &opts.observer {
                (o.0)(e);
            }
        };
        let mut checkpoint = || {
            if std::mem::take(&mut first) {
                return true;
            }
            let on = shared.checkpoint(worker, opts, false, &mut || {
                windows.borrow_mut().release();
                tell(TrackEvent::Resting(&track.id));
            });
            tell(TrackEvent::Working(&track.id));
            on
        };
        let result = catch_unwind(AssertUnwindSafe(|| {
            session.embed_windows(&windows, track.duration_ms, &mut checkpoint)
        }));
        // Closed before anyone hears that the track is finished.
        drop(windows);
        let after = Revision::of(&path);
        if let Some(o) = &opts.observer {
            (o.0)(TrackEvent::Finished(&track.id));
        }
        let result = match result {
            Ok(Ok(r)) => r,
            Ok(Err(Stopped)) => return,
            Err(_) => {
                // The session may be mid-run: start a fresh one.
                session = model.session();
                Err(AudioError::Invalid(
                    "the decoder failed on this file".into(),
                ))
            }
        };
        let result = of_one_file(result, before, after);
        if tx
            .send(Message::Finished(Box::new((track, result))))
            .is_err()
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests;
