// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The scheduler in the app: one thread that starts the analysis process after a scan, passes
//! the pause, the playback state and the battery on to it, reads its reports into a [`Status`]
//! the window shows, restarts it after a crash (charging the tracks it was on), and stops it on
//! exit. The app's own memory and start-up do not change: the models live in the other process,
//! which starts only when a scan has finished and ends a while after its work is done.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use lj_platform::power::Power;
use serde::{Deserialize, Serialize};

use crate::backend::{Backend, WorkerEvent, WorkerHandle};
use crate::eta::Eta;
use crate::limit::{OVERDUE_IN_A_ROW, TRACK_LIMIT};
use crate::protocol::{source_revision, First, FromWorker, Job, JobTrack, Rows, ToWorker};

/// The file the scheduler keeps beside the analysis files.
pub const STATE_FILE: &str = "analysis_desktop.json";

/// A track that was being analysed when the analysis process ended unexpectedly this many times
/// is given up on until its file changes. The second time it was analysed alone, so the end was
/// its own.
pub const GIVE_UP_AFTER: u32 = 2;

/// Unexpected ends with no track under way (the models, the store) before the analysis stops
/// for this session.
const MAX_BARE_CRASHES: u32 = 3;

/// The battery wait (the phone's state table, AnalysisGate.kt): unplugged at or below this
/// percentage, analysis waits…
pub const BATTERY_WAIT_PERCENT: u8 = 15;
/// …until plugged in or above this one.
pub const BATTERY_RESUME_PERCENT: u8 = 20;

/// How long a stopping analysis process may take to save and end before it is ended.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(3);
/// The same where nothing waits for its end: a big library on a slow disk is saved in peace.
const SAVE_WAIT: Duration = Duration::from_secs(30);

/// The save before the process of a paused pass ends.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ParkSave {
    NotAsked,
    Asked,
    Saved,
}

/// What the analysis is doing, for the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// No models were installed with this copy: nothing is analysed.
    NoModels,
    /// Waits for the first scan of this session.
    WaitingForLibrary,
    /// Reconciling the stored analysis with the library.
    Syncing,
    /// Loading the models.
    Loading,
    /// Analysing.
    Running,
    /// Paused by the listener.
    Paused,
    /// Waiting for power: the battery is nearly empty.
    WaitingBattery,
    /// Text vectors and energies after the sound vectors.
    Finishing,
    /// Everything that can be analysed is.
    Done,
    /// The analysis cannot go on in this session, and why.
    Stopped(StopReason),
    /// "Use SMART" is off: nothing is analysed (the phone's master switch); what is analysed
    /// stays on disk, and switching it on goes on from there.
    Off,
}

/// Why the analysis cannot go on in this session. The window says it in the listener's language;
/// the details (a system's or a library's error) go to the log, in English.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    /// The program was updated under the running app: the analysis process would be another build.
    Updated,
    /// The models could not be loaded.
    Models,
    /// The analysis process could not be started.
    NotStarted,
    /// The analysis process ended unexpectedly again and again.
    Crashes,
    /// Several files in a row took longer than any file should: the drive does not answer.
    NoAnswer,
    /// What was analysed could not be written (no room, a folder that takes nothing). The
    /// analysis process keeps it, and trying again writes it.
    NotSaved,
}

impl StopReason {
    /// Whether [`Analysis::try_again`] can help without a restart of the program.
    pub fn can_retry(self) -> bool {
        self != StopReason::Updated
    }
}

/// Why a track could not be analysed, for the window to say. The details go to the log and to
/// [`STATE_FILE`], in English.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureReason {
    /// The analysis process ended on it twice: skipped until the file changes.
    Skipped,
    /// It took longer than any file should (a decoder or a drive that hangs).
    TooLong,
    /// It failed in an earlier run, and why was not kept.
    Earlier,
    /// The file could not be read.
    Unreadable,
    /// What is in the file cannot be analysed: damaged, too short, no format we decode.
    Unusable,
    /// The model failed on it.
    Other,
}

impl FailureReason {
    /// Of a reason as [`STATE_FILE`] keeps it: [`GAVE_UP_REASON`], [`TOO_LONG_REASON`], or an
    /// [`AudioError`](lj_analysis::audio::AudioError) in its words.
    pub(crate) fn of(kept: Option<&str>) -> FailureReason {
        match kept {
            None => FailureReason::Earlier,
            Some(GAVE_UP_REASON) => FailureReason::Skipped,
            Some(TOO_LONG_REASON) => FailureReason::TooLong,
            Some(words) if words.starts_with("unavailable: ") => FailureReason::Unreadable,
            Some(words) if words.starts_with("invalid audio: ") => FailureReason::Unusable,
            Some(_) => FailureReason::Other,
        }
    }
}

/// A track that could not be analysed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub id: String,
    /// The file, for showing.
    pub path: String,
    pub reason: FailureReason,
}

/// The analysis as the window shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    /// Tracks with a sound vector…
    pub done: usize,
    /// …of the tracks the library shows.
    pub total: usize,
    /// "About N min left", once there is evidence.
    pub eta_minutes: Option<u32>,
    /// Slower, and why: music plays, or the computer runs on its battery (`None`: full speed,
    /// or not at work).
    pub slower: Option<Slower>,
    pub failures: Vec<Failure>,
}

/// Why the analysis runs slower: the sound and the window come first while music plays, and a
/// battery lasts longer (the phone slows down in Battery Saver only; a computer's battery is
/// its nearest match).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slower {
    Playing,
    OnBattery,
    PlayingOnBattery,
}

impl Slower {
    /// The reason for these two conditions, `None` when neither holds.
    pub fn of(playing: bool, on_battery: bool) -> Option<Slower> {
        match (playing, on_battery) {
            (true, true) => Some(Slower::PlayingOnBattery),
            (true, false) => Some(Slower::Playing),
            (false, true) => Some(Slower::OnBattery),
            (false, false) => None,
        }
    }

    /// As the app's log says it.
    pub fn log_words(self) -> &'static str {
        match self {
            Slower::Playing => "slower while music plays",
            Slower::OnBattery => "slower on battery",
            Slower::PlayingOnBattery => "slower while music plays on battery",
        }
    }
}

impl Status {
    /// Whether the analysis is at work (or about to be): the window refreshes its line then.
    pub fn active(&self) -> bool {
        matches!(
            self.state,
            State::Syncing | State::Loading | State::Running | State::Finishing
        )
    }
}

/// The power supply as the log names it: `mains`, `battery 57 %`.
pub fn power_words(p: Option<Power>) -> String {
    match p {
        None => "unknown".to_string(),
        Some(Power {
            on_battery: false, ..
        }) => "mains".to_string(),
        Some(Power {
            on_battery: true,
            percent: Some(pct),
        }) => format!("battery {pct} %"),
        Some(Power {
            on_battery: true,
            percent: None,
        }) => "battery".to_string(),
    }
}

/// How the scheduler is set up.
pub struct Config {
    /// The app's data folder (analysis files and [`STATE_FILE`]).
    pub data_dir: PathBuf,
    /// The models; `None`: no analysis.
    pub models_dir: Option<PathBuf>,
    pub backend: Box<dyn Backend>,
    /// Worker threads of the analysis process, at most.
    pub workers: usize,
    /// The memory this process may use (`None`: unknown); fewer workers where it is short
    /// ([`lj_analysis::scheduler::workers_within`]).
    pub memory: Option<u64>,
    /// The power supply now.
    pub power: Box<dyn FnMut() -> Option<Power> + Send>,
    /// How often the power supply is read.
    pub power_every: Duration,
    /// How long an idle analysis process waits for more work, or a paused one for the end of the
    /// pause, before it ends (and its models with it).
    pub linger: Duration,
    /// The pause before a crashed analysis process is started again.
    pub restart_delay: Duration,
    /// Passed to the process (tests save often).
    pub save_every_ms: Option<u64>,
    /// How long one window of a track may run ([`crate::limit`]).
    pub track_limit: Duration,
}

/// Where the models are: `LJ_INFER_MODELS` (development), else the folder installed with the
/// program ([`lj_platform::bundled_ml_dir`]). A folder without the audio model does not count.
pub fn locate_models() -> Option<PathBuf> {
    std::env::var_os("LJ_INFER_MODELS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .into_iter()
        .chain(lj_platform::bundled_ml_dir())
        .find(|dir| dir.join(lj_analysis::assets::AUDIO_MODEL).is_file())
}

impl Config {
    /// The app's set-up: models found by [`locate_models`], the app's own program as the
    /// analysis process, workers by lj-analysis' rule, the system's power supply.
    pub fn for_app(data_dir: PathBuf) -> Config {
        let models_dir = locate_models();
        let backend: Box<dyn Backend> = match crate::backend::ChildBackend::this_program() {
            Ok(b) => Box::new(b),
            Err(e) => Box::new(NoBackend(e.to_string())),
        };
        Config {
            data_dir,
            models_dir,
            backend,
            workers: lj_analysis::scheduler::default_workers(),
            memory: lj_platform::memory::usable_memory(),
            power: Box::new(lj_platform::power::power),
            power_every: Duration::from_secs(30),
            linger: Duration::from_secs(60),
            restart_delay: Duration::from_secs(1),
            save_every_ms: None,
            track_limit: TRACK_LIMIT,
        }
    }
}

struct NoBackend(String);

impl Backend for NoBackend {
    fn spawn(&mut self, _: crate::backend::Sink) -> std::io::Result<Box<dyn WorkerHandle>> {
        Err(std::io::Error::other(self.0.clone()))
    }
}

/// What the scheduler remembers between runs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Persisted {
    version: u32,
    /// Paused by the listener (stays paused across a restart).
    paused: bool,
    /// Unexpected ends of the analysis process each track was under way for.
    strikes: BTreeMap<String, u32>,
    /// Why each remembered failure failed (the store keeps only that it did).
    reasons: BTreeMap<String, String>,
    /// The last pass, if it ran to its end and did all there was to do.
    last: Option<LastPass>,
    /// Tracks that ran past their limit, until the store has them as failed.
    #[serde(default)]
    overdue: BTreeSet<String>,
    /// Failed tracks to try again, until a pass has them.
    #[serde(default)]
    retry: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct LastPass {
    /// Of the library, the models and the switches the pass ran with.
    fingerprint: String,
    analysed: usize,
    total: usize,
    failed: Vec<String>,
    /// The analysis files as the pass left them ([`store_files`]).
    #[serde(default)]
    stores: Vec<(String, u64)>,
}

/// The names and lengths of the analysis' tables in `dir`, by name. A table that is missing or
/// cut short since a pass ended shows here without reading any.
fn store_files(dir: &Path) -> Vec<(String, u64)> {
    const TABLES: [&str; 4] = [
        "smart_index",
        "smart_text_index",
        "smart_energy",
        "smart_semantic_text",
    ];
    let mut files: Vec<(String, u64)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let table = name.ends_with(".bin") && TABLES.iter().any(|t| name.starts_with(t));
            table.then_some((name, e.metadata().ok()?.len()))
        })
        .collect();
    files.sort();
    files
}

/// The version of [`STATE_FILE`]. Before 2 its last pass could have left work undone.
const STATE_VERSION: u32 = 2;

impl Persisted {
    fn load(dir: &Path) -> Persisted {
        let mut p: Persisted = std::fs::read(dir.join(STATE_FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if p.version < STATE_VERSION {
            p.last = None;
        }
        p.version = STATE_VERSION;
        p
    }

    fn save(&self, dir: &Path) {
        let Ok(bytes) = serde_json::to_vec(self) else {
            return;
        };
        let _ = std::fs::create_dir_all(dir);
        if let Err(e) = lj_core::atomic_file::write(&dir.join(STATE_FILE), &bytes) {
            eprintln!("[analysis] cannot save {STATE_FILE}: {e}");
        }
    }
}

/// What [`STATE_FILE`] keeps as the reason of a file given up on after it ended the analysis
/// process. Files of earlier versions hold these words: they stay as they are.
const GAVE_UP_REASON: &str =
    "The analysis stopped on this file twice; it is skipped until the file changes";

/// The same of a file that ran past its limit.
const TOO_LONG_REASON: &str = "The analysis of this file took too long";

/// How many files that could not be analysed one pass names in the log. A drive unplugged under
/// it fails every file left, and a line for each would fill the log to its cap.
const FAILURES_NAMED: usize = 100;

/// The rows of a song analysed first, as the stored tables hold them.
#[derive(Clone, Debug, PartialEq)]
pub struct FirstRows {
    pub audio: Vec<f32>,
    /// The trusted text row and the artist-free one, where the pass makes them.
    pub text: Option<Vec<f32>>,
    pub sem_text: Option<Vec<f32>>,
}

impl FirstRows {
    fn of(rows: Rows) -> FirstRows {
        let floats = |bits: Vec<u32>| bits.into_iter().map(f32::from_bits).collect();
        FirstRows {
            audio: floats(rows.audio),
            text: rows.text.map(floats),
            sem_text: rows.sem_text.map(floats),
        }
    }
}

/// Told once: the song's rows, or `None` when it is not analysed now. Called on the scheduler's
/// thread, or at once on the caller's when the scheduler has ended: keep it short.
pub type FirstReply = Box<dyn FnOnce(Option<FirstRows>) + Send>;

/// A song asked for first, until it is answered.
struct Asked {
    id: String,
    revision: String,
    message: First,
    /// Given to the process; not while the last one is ending after its idle time.
    sent: bool,
    /// Its analysis began (it had no sound vector).
    began: bool,
    reply: FirstReply,
}

enum Input {
    /// Analyse this song now ([`Analysis::analyse_first`]).
    First(Box<lj_core::Track>, FirstReply),
    Library(
        Arc<[lj_core::Track]>,
        HashSet<String>,
        Arc<lj_core::ScanReach>,
    ),
    Pause(bool),
    Playing(bool),
    Enabled(bool),
    /// Try these failed tracks again (`None`: all of them).
    Retry(Option<Vec<String>>),
    /// Go on after a stop.
    TryAgain,
    /// Rebuild SMART analysis; told when the files are deleted.
    Rebuild(Sender<std::io::Result<()>>),
    Worker(u64, WorkerEvent),
    Shutdown(Sender<()>),
}

struct Shared {
    status: Mutex<Status>,
    revision: AtomicU64,
    watchers: Mutex<Vec<WatchWhile>>,
    /// Turns of the scheduler's loop.
    #[cfg(test)]
    turns: AtomicU64,
}

/// Told of each new status, on the scheduler's thread.
pub type Watcher = Box<dyn Fn(&Status) + Send>;

/// Told of each new status, on the scheduler's thread, until it answers false (its listener is
/// gone): then it is dropped.
pub type WatchWhile = Box<dyn FnMut(&Status) -> bool + Send>;

/// The scheduler. Dropping it stops the analysis and waits for it (as [`shutdown`](Self::shutdown)).
pub struct Analysis {
    tx: Mutex<Sender<Input>>,
    shared: Arc<Shared>,
    playing: AtomicU8,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Analysis {
    /// Starts the scheduler's thread. Nothing else starts until [`set_library`](Self::set_library).
    pub fn start(config: Config) -> Analysis {
        let initial = Status {
            state: if config.models_dir.is_some() {
                State::WaitingForLibrary
            } else {
                State::NoModels
            },
            done: 0,
            total: 0,
            eta_minutes: None,
            slower: None,
            failures: Vec::new(),
        };
        let shared = Arc::new(Shared {
            status: Mutex::new(initial.clone()),
            revision: AtomicU64::new(1),
            watchers: Mutex::new(Vec::new()),
            #[cfg(test)]
            turns: AtomicU64::new(0),
        });
        let (tx, rx) = mpsc::channel();
        let s = Arc::clone(&shared);
        let own = tx.clone();
        let thread = std::thread::Builder::new()
            .name("lj-analysis-scheduler".into())
            .spawn(move || Scheduler::new(config, s, own, initial).run(&rx))
            .expect("spawn the analysis scheduler");
        Analysis {
            tx: Mutex::new(tx),
            shared,
            playing: AtomicU8::new(2),
            thread: Mutex::new(Some(thread)),
        }
    }

    fn send(&self, input: Input) {
        let sent = self
            .tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send(input);
        if let Err(mpsc::SendError(Input::First(_, reply))) = sent {
            reply(None);
        }
    }

    /// Analyses `track` now, for someone who waits for it (SMART started from it): ahead of a
    /// pass under way and beside it, without a restart; under a pause, on a low battery and at
    /// full speed while music plays, which all stay as they are for the pass; in a process
    /// started for it when none runs. The rows are the ones a pass makes, in the same store.
    /// `None` at once where nothing is analysed ("Use SMART" off, no models, the analysis
    /// stopped or being replaced) and for a song that failed before, until its file changes or
    /// the library is scanned again. A newer song takes the turn of one that has not begun.
    pub fn analyse_first(&self, track: lj_core::Track, reply: FirstReply) {
        self.send(Input::First(Box::new(track), reply));
    }

    /// The library after a scan: every scanned track, `hidden` naming those the library hides
    /// (they keep their analysis but are not analysed). `reach`: what the scan could see; the
    /// analysis of a track not in the list is dropped only when it vouches the track is gone
    /// (`true` for a list that is the whole library, `false` to drop nothing).
    pub fn set_library(
        &self,
        tracks: Arc<[lj_core::Track]>,
        hidden: impl IntoIterator<Item = String>,
        reach: impl Into<lj_core::ScanReach>,
    ) {
        let reach = Arc::new(reach.into());
        // Turned into the job's list on the scheduler's thread, not the window's.
        let hidden: HashSet<String> = hidden.into_iter().collect();
        self.send(Input::Library(tracks, hidden, reach));
    }

    /// Pauses (kept across restarts) or resumes.
    pub fn set_paused(&self, paused: bool) {
        self.send(Input::Pause(paused));
    }

    /// "Use SMART" on or off. Off cancels a pass under way as quitting does (the process saves
    /// what it did and ends) and starts none until it is on again, which goes on from the
    /// library last given (the phone's `setSmartEnabled`). On at start.
    pub fn set_enabled(&self, on: bool) {
        self.send(Input::Enabled(on));
    }

    /// Tries failed tracks again: `ids`, or all of them. Under a pause they wait for its end.
    pub fn retry_failed(&self, ids: Option<Vec<String>>) {
        self.send(Input::Retry(ids));
    }

    /// Goes on after [`State::Stopped`], as a new start of the program would, with the library
    /// last given. After [`StopReason::Updated`] it does not help: the program on disk is another
    /// one until this one is started again.
    pub fn try_again(&self) {
        self.send(Input::TryAgain);
    }

    /// Music plays or not. Cheap: only a change is passed on (called with every player state).
    pub fn set_playing(&self, playing: bool) {
        if self.playing.swap(u8::from(playing), Ordering::AcqRel) != u8::from(playing) {
            self.send(Input::Playing(playing));
        }
    }

    /// Calls `watch` with the status now and with every change after, on the scheduler's thread
    /// (keep it short: it holds the scheduler).
    pub fn watch(&self, watch: Watcher) {
        self.watch_while(Box::new(move |s| {
            watch(s);
            true
        }));
    }

    /// As [`watch`](Self::watch), until `watch` answers false: it is dropped then, and told
    /// nothing more (a window's watcher, which ends with its window).
    pub fn watch_while(&self, mut watch: WatchWhile) {
        // Under the watchers' lock: a change published meanwhile reaches it after this status.
        let mut watchers = self
            .shared
            .watchers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if watch(&self.status()) {
            watchers.push(watch);
        }
    }

    /// A copy of the status.
    pub fn status(&self) -> Status {
        self.shared
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Changes whenever the status does.
    pub fn revision(&self) -> u64 {
        self.shared.revision.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn turns(&self) -> u64 {
        self.shared.turns.load(Ordering::Acquire)
    }

    /// "Rebuild SMART analysis" (`AppGraph.rebuildAnalysis`): the pass under way is cancelled
    /// and its process ended before the stored analysis is deleted (the sound vectors, the
    /// energies and both text tables, with the failures remembered for them), so no old job
    /// writes rows after it; then the pass starts again for the whole library, unpaused, even when
    /// a deletion failed. Nothing else in the data folder is touched. Returns once the files are
    /// deleted, with the first deletion that failed; blocks: call it off the window's thread.
    pub fn rebuild(&self) -> std::io::Result<()> {
        let (reply, answer) = mpsc::channel();
        self.send(Input::Rebuild(reply));
        answer
            .recv()
            .unwrap_or_else(|_| Err(std::io::Error::other("the analysis has stopped")))
    }

    /// Stops the analysis: the process is told to cancel, saves and ends (ended after a few
    /// seconds if it does not); the scheduler's state is saved. Waits for all that. A second call
    /// does nothing.
    pub fn shutdown(&self) {
        let Some(thread) = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return;
        };
        let (ack, done) = mpsc::channel();
        self.send(Input::Shutdown(ack));
        let _ = done.recv_timeout(SHUTDOWN_WAIT + Duration::from_secs(2));
        let _ = thread.join();
    }
}

impl Drop for Analysis {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// The library the scheduler was given: the scanned files as the window shares them (the job's
/// list is made from them only when a job is sent, not kept beside them), the hidden ones, and
/// what the scan could see.
#[derive(Clone)]
struct Shelf {
    tracks: Arc<[lj_core::Track]>,
    hidden: Arc<HashSet<String>>,
    reach: Arc<lj_core::ScanReach>,
}

struct Scheduler {
    cfg: Config,
    shared: Arc<Shared>,
    tx: Sender<Input>,
    persisted: Persisted,
    published: Status,
    library: Option<Shelf>,
    /// Failed files' paths as shown (`note_failed_paths`).
    paths: HashMap<String, String>,
    fingerprint: Option<String>,
    /// The one of the last job sent: SMART may be off when a newer library comes, and no job goes.
    sent_fingerprint: Option<String>,
    worker: Option<Box<dyn WorkerHandle>>,
    generation: u64,
    jobs_sent: u64,
    jobs_done: u64,
    give_up_sent: Vec<(String, String)>,
    retry_sent: Vec<String>,
    in_flight: HashSet<String>,
    /// Songs asked for first, and the file revisions of those that failed since the last scan.
    asked: Vec<Asked>,
    first_failed: HashMap<String, String>,
    /// The idle process was told to end.
    closing: bool,
    /// "Use SMART" is on.
    enabled: bool,
    /// The process was told to save and end ("Use SMART" off, a rebuild, its idle time over);
    /// nothing starts until it has.
    stopping: bool,
    /// The process was ended for a track past its limit; the next one starts when it is gone, or
    /// at this time (a process stuck in a read of a dead drive cannot even be ended).
    replace_at: Option<Instant>,
    /// Tracks past their limit since one was done.
    overdue_in_a_row: u32,
    /// When a process told to end is ended if it has not by then; `killed`: it was, and this is
    /// when the scheduler goes on without it.
    kill_at: Option<Instant>,
    killed: bool,
    /// A pass was asked for meanwhile: that process' end starts it.
    again: bool,
    /// Rebuilds waiting for the process to end.
    rebuilds: Vec<Sender<std::io::Result<()>>>,
    user_paused: bool,
    playing: bool,
    power: Option<Power>,
    battery_wait: bool,
    sent: Option<(bool, bool)>,
    linger_until: Option<Instant>,
    restart_at: Option<Instant>,
    /// When the process of a paused pass is told to end.
    park_at: Option<Instant>,
    /// What it did is saved before that.
    park_save: ParkSave,
    /// The pass is paused with no process (or one told to end): the end of the pause starts it
    /// again.
    parked: bool,
    next_power: Instant,
    bare_crashes: u32,
    models_failed: bool,
    /// The analysis process is another build than this app (the program was updated while the
    /// app ran): no process is started again until the app is.
    other_build: bool,
    // The job under way.
    state: State,
    total: usize,
    analysed: usize,
    to_do: usize,
    indexed: usize,
    failed_ids: Vec<String>,
    /// Failures of this job (with the sound vectors made, the work it did).
    failed_now: usize,
    /// Those of both that were asked for first: they say nothing of the pass' pace.
    firsts_now: usize,
    eta: Option<Eta>,
    wait_since: Option<Instant>,
    epoch: Instant,
    /// When the job under way was planned, and when its progress was last logged.
    planned_at: Option<Instant>,
    logged_at: Option<Instant>,
}

fn ms(epoch: Instant, at: Instant) -> i64 {
    at.saturating_duration_since(epoch).as_millis() as i64
}

impl Scheduler {
    fn new(cfg: Config, shared: Arc<Shared>, tx: Sender<Input>, initial: Status) -> Scheduler {
        let persisted = Persisted::load(&cfg.data_dir);
        let now = Instant::now();
        Scheduler {
            user_paused: persisted.paused,
            persisted,
            state: initial.state.clone(),
            published: initial,
            cfg,
            shared,
            tx,
            library: None,
            paths: HashMap::new(),
            fingerprint: None,
            sent_fingerprint: None,
            worker: None,
            generation: 0,
            jobs_sent: 0,
            jobs_done: 0,
            give_up_sent: Vec::new(),
            retry_sent: Vec::new(),
            in_flight: HashSet::new(),
            asked: Vec::new(),
            first_failed: HashMap::new(),
            closing: false,
            enabled: true,
            stopping: false,
            replace_at: None,
            overdue_in_a_row: 0,
            kill_at: None,
            killed: false,
            again: false,
            rebuilds: Vec::new(),
            playing: false,
            power: None,
            battery_wait: false,
            sent: None,
            linger_until: None,
            restart_at: None,
            park_at: None,
            park_save: ParkSave::NotAsked,
            parked: false,
            next_power: now,
            bare_crashes: 0,
            models_failed: false,
            other_build: false,
            total: 0,
            analysed: 0,
            to_do: 0,
            indexed: 0,
            failed_ids: Vec::new(),
            failed_now: 0,
            firsts_now: 0,
            eta: None,
            wait_since: None,
            epoch: now,
            planned_at: None,
            logged_at: None,
        }
    }

    fn run(mut self, rx: &Receiver<Input>) {
        loop {
            #[cfg(test)]
            self.shared.turns.fetch_add(1, Ordering::AcqRel);
            let now = Instant::now();
            let input = if self.at_rest() {
                // Nothing runs, nothing is due: no wake until an input comes. The power supply,
                // not read while at rest, is read before the input is handled (a pass it starts
                // knows the battery, as one started from the timed reads did).
                let input = rx.recv().map_err(|_| RecvTimeoutError::Disconnected);
                self.read_power(Instant::now());
                input
            } else {
                // The time left changes with the clock while a pass runs; else only what is due
                // wakes it.
                let every_second = self.job_running().then(|| now + Duration::from_secs(1));
                let mut wake = self.next_power;
                for at in [
                    every_second,
                    self.linger_until,
                    self.restart_at,
                    self.replace_at,
                    self.kill_at,
                    self.park_at,
                ]
                .into_iter()
                .flatten()
                {
                    wake = wake.min(at);
                }
                rx.recv_timeout(wake.saturating_duration_since(now))
            };
            match input {
                Ok(Input::Shutdown(ack)) => {
                    self.stop(rx);
                    let _ = ack.send(());
                    return;
                }
                Ok(input) => self.handle(input),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    self.stop(rx);
                    return;
                }
            }
            self.tick();
            self.publish();
        }
    }

    fn job_running(&self) -> bool {
        self.jobs_done < self.jobs_sent
    }

    /// A pass runs, is paused without a process, or goes on in a moment: its process ended and the
    /// next one is due.
    fn under_way(&self) -> bool {
        let cut_short = matches!(
            self.state,
            State::Syncing | State::Loading | State::Running | State::Finishing
        );
        self.job_running()
            || self.parked
            || (cut_short && (self.stopping || self.restart_at.is_some()))
    }

    /// No pass runs, no analysis process is there, and nothing waits for its time: the status
    /// does not change with the clock, and the power supply matters to no pass (one that waits for
    /// power alone does look at it).
    fn at_rest(&self) -> bool {
        !self.job_running()
            && self.worker.is_none()
            && self.linger_until.is_none()
            && self.restart_at.is_none()
            && self.kill_at.is_none()
            && self.replace_at.is_none()
            && !(self.parked && self.battery_wait && !self.user_paused)
    }

    fn handle(&mut self, input: Input) {
        match input {
            Input::First(track, reply) => self.analyse_first(&track, reply),
            Input::Library(tracks, hidden, reach) => {
                // A file that could not be read may be back.
                self.first_failed.clear();
                // Shown paths are worked out for failed files only (`publish`): a map of every
                // file's was two more copies of each path, tens of megabytes at 100,000 files.
                self.paths.clear();
                self.fingerprint = Some(self.fingerprint_of(&tracks, &hidden, &reach));
                self.library = Some(Shelf {
                    tracks,
                    hidden: Arc::new(hidden),
                    reach,
                });
                self.bare_crashes = 0;
                self.overdue_in_a_row = 0;
                self.forget_gone();
                self.start_job();
            }
            Input::Retry(ids) => {
                let mut again = Vec::new();
                self.failed_ids.retain(|id| {
                    let keep = ids.as_ref().is_some_and(|ids| !ids.contains(id));
                    if !keep {
                        again.push(id.clone());
                    }
                    keep
                });
                if again.is_empty() {
                    return;
                }
                for id in again {
                    self.first_failed.remove(&id);
                    self.persisted.strikes.remove(&id);
                    self.persisted.overdue.remove(&id);
                    self.persisted.reasons.remove(&id);
                    self.persisted.retry.insert(id);
                }
                self.persisted.save(&self.cfg.data_dir);
                self.go_on();
            }
            Input::TryAgain => {
                if matches!(self.state, State::Stopped(_)) {
                    self.go_on();
                }
            }
            Input::Pause(on) => {
                if on && !self.under_way() {
                    // Nothing under way to hold back (a finished library is not paused).
                    return;
                }
                self.user_paused = on;
                self.persisted.paused = on;
                self.persisted.save(&self.cfg.data_dir);
                self.apply_controls();
                if !on && !self.job_running() && self.worker.is_none() && self.library.is_some() {
                    self.start_job();
                }
            }
            Input::Enabled(on) => {
                if on == self.enabled {
                    return;
                }
                self.enabled = on;
                if on {
                    self.state = State::WaitingForLibrary;
                    self.start_job();
                } else {
                    self.switch_off();
                }
            }
            Input::Playing(on) => {
                self.playing = on;
                self.apply_controls();
            }
            Input::Rebuild(reply) => {
                self.rebuilds.push(reply);
                self.refuse_firsts();
                if self.worker.is_some() {
                    self.closing = false;
                    self.end_process(SHUTDOWN_WAIT);
                } else {
                    self.finish_rebuild();
                }
            }
            Input::Worker(generation, event) => {
                if generation == self.generation {
                    self.on_worker(event);
                }
            }
            Input::Shutdown(_) => {}
        }
    }

    /// Strikes and time-outs of songs that are gone go with them; those of songs in a folder that
    /// was away for the scan stay.
    fn forget_gone(&mut self) {
        let marked = self.persisted.strikes.keys().chain(&self.persisted.overdue);
        let gone: Vec<String> = marked
            .filter(|id| {
                let reach = self.library.as_ref().map(|l| &l.reach);
                self.shown(id).is_none() && reach.is_some_and(|r| r.vouches_gone(id))
            })
            .cloned()
            .collect();
        if gone.is_empty() {
            return;
        }
        for id in &gone {
            self.persisted.strikes.remove(id);
            self.persisted.overdue.remove(id);
        }
        self.persisted.save(&self.cfg.data_dir);
    }

    /// Whether the library shows the track or hides it; `None` when it does not list it. Looks
    /// through the whole list: for the few marked tracks.
    fn shown(&self, id: &str) -> Option<bool> {
        let shelf = self.library.as_ref()?;
        let listed = shelf.tracks.iter().any(|t| t.id.0 == id);
        listed.then(|| !shelf.hidden.contains(id))
    }

    /// The suspects of a crash the pass analyses alone. One hidden or not listed now keeps its
    /// strike, but no pass has it to do.
    fn suspects(&self) -> Vec<String> {
        let strikes = self.persisted.strikes.iter();
        strikes
            .filter(|(id, &n)| n < GIVE_UP_AFTER && self.shown(id) == Some(true))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// The tracks the pass gives up on, and why. One not listed now waits until it is.
    fn to_give_up(&self) -> Vec<(String, String)> {
        let strikes = self.persisted.strikes.iter();
        strikes
            .filter(|(_, &n)| n >= GIVE_UP_AFTER)
            .map(|(id, _)| (id, GAVE_UP_REASON))
            .chain(
                self.persisted
                    .overdue
                    .iter()
                    .map(|id| (id, TOO_LONG_REASON)),
            )
            .filter(|(id, _)| self.shown(id).is_some())
            .map(|(id, why)| (id.clone(), why.to_string()))
            .collect()
    }

    /// Starts the pass again after what stopped it.
    fn go_on(&mut self) {
        self.bare_crashes = 0;
        self.models_failed = false;
        self.overdue_in_a_row = 0;
        self.start_job();
    }

    /// A digest of what a pass depends on: the tracks as sent, the switch, the models' versions.
    fn fingerprint_of(
        &self,
        tracks: &[lj_core::Track],
        hidden: &HashSet<String>,
        reach: &lj_core::ScanReach,
    ) -> String {
        let mut hash: u64 = 0xCBF2_9CE4_8422_2325;
        let mut eat = |bytes: &[u8]| {
            for &b in bytes {
                hash = (hash ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3);
            }
            hash = (hash ^ 0xFF).wrapping_mul(0x0000_0100_0000_01B3);
        };
        // A folder away, or back, is a different pass: its rows are kept or vouched for.
        eat(serde_json::to_string(reach).unwrap_or_default().as_bytes());
        if let Some(dir) = &self.cfg.models_dir {
            for name in [
                lj_analysis::assets::EMBEDDING_VERSION,
                lj_analysis::assets::TEXT_ENCODER_VERSION,
                lj_analysis::assets::SEMANTIC_VERSION,
            ] {
                eat(&std::fs::read(dir.join(name)).unwrap_or_default());
            }
        }
        for t in tracks {
            let job = JobTrack::from_track(t, hidden.contains(&t.id.0));
            eat(crate::protocol::encode(&job).as_bytes());
        }
        format!("{hash:016x}:{}", tracks.len())
    }

    /// Whether the analysis files are those `last` left: a finished pass is only trusted while
    /// they are. SMART passes over a damaged table without a word, and only a pass repairs it.
    fn stores_are_of(&self, last: &LastPass) -> bool {
        !last.stores.is_empty() && last.stores == store_files(&self.cfg.data_dir)
    }

    fn start_job(&mut self) {
        // Under a pause it reconciles the library, then its process goes again.
        self.parked = false;
        self.park_at = None;
        let Some(models) = self.cfg.models_dir.clone() else {
            self.state = State::NoModels;
            return;
        };
        if !self.enabled {
            self.state = State::Off;
            return;
        }
        if self.stopping {
            // The end of the process that still saves starts the pass; from now on it is waited for.
            self.again = true;
            self.state = State::Syncing;
            self.end_process(SHUTDOWN_WAIT);
            return;
        }
        self.again = false;
        if self.replace_at.is_some() {
            // Started once the ended process is gone.
            self.state = State::Syncing;
            return;
        }
        if self.models_failed {
            self.state = State::Stopped(StopReason::Models);
            return;
        }
        if self.other_build {
            self.state = State::Stopped(StopReason::Updated);
            return;
        }
        let Some(Shelf {
            tracks,
            hidden,
            reach,
        }) = self.library.clone()
        else {
            return;
        };
        self.restart_at = None;
        let (alone, give_up) = (self.suspects(), self.to_give_up());
        // The same library as the last pass that ran to its end: nothing to do, and no process.
        if !self.job_running()
            && alone.is_empty()
            && give_up.is_empty()
            && self.persisted.retry.is_empty()
        {
            if let (Some(last), Some(fp)) = (&self.persisted.last, &self.fingerprint) {
                if &last.fingerprint == fp && self.stores_are_of(last) {
                    self.total = last.total;
                    self.analysed = last.analysed;
                    self.failed_ids = last.failed.clone();
                    self.to_do = 0;
                    self.state = State::Done;
                    return;
                }
            }
        }
        if !self.have_worker() {
            self.state = State::Stopped(StopReason::NotStarted);
            return;
        }
        let retry: Vec<String> = self.persisted.retry.iter().cloned().collect();
        let (paused, throttled) = self.wanted_controls();
        let workers =
            lj_analysis::scheduler::workers_within(self.cfg.workers, self.cfg.memory, tracks.len());
        if workers < self.cfg.workers {
            eprintln!(
                "[analysis] {workers} of {} workers: {} MiB of memory for {} tracks",
                self.cfg.workers,
                self.cfg.memory.unwrap_or(0) >> 20,
                tracks.len()
            );
        }
        let job = Job {
            data_dir: self.cfg.data_dir.to_string_lossy().into_owned(),
            models_dir: models.to_string_lossy().into_owned(),
            tracks: tracks
                .iter()
                .map(|t| JobTrack::from_track(t, hidden.contains(&t.id.0)))
                .collect(),
            prune: (*reach).clone(),
            alone,
            give_up: give_up.clone(),
            retry: retry.clone(),
            workers,
            paused,
            throttled,
            save_every_ms: self.cfg.save_every_ms,
            track_limit_ms: self.cfg.track_limit.as_millis() as u64,
        };
        let sent = self
            .worker
            .as_mut()
            .map(|w| w.send(&ToWorker::Job(Box::new(job))));
        if !matches!(sent, Some(Ok(()))) {
            // The process is gone; its exit restarts it.
            return;
        }
        self.jobs_sent += 1;
        self.sent_fingerprint = self.fingerprint.clone();
        self.give_up_sent = give_up;
        self.retry_sent = retry;
        self.sent = Some((paused, throttled));
        self.linger_until = None;
        // A song asked for first is analysed to its end before the new job begins.
        let asked = &self.asked;
        self.in_flight
            .retain(|id| asked.iter().any(|a| a.id == *id));
        self.state = State::Syncing;
        self.total = tracks.iter().filter(|t| !hidden.contains(&t.id.0)).count();
        self.indexed = 0;
        self.failed_now = 0;
        self.firsts_now = 0;
        self.to_do = 0;
        self.eta = None;
        self.wait_since = paused.then(Instant::now);
        self.park_at = paused.then(|| Instant::now() + self.cfg.linger);
        self.park_save = ParkSave::NotAsked;
    }

    /// The pause goes on: the process saves what it did and ends, and its models with it.
    fn park(&mut self) {
        eprintln!("[analysis] paused: the analysis process ends until the pass goes on");
        self.park_at = None;
        self.parked = true;
        // A song asked for meanwhile is sent once it has ended.
        self.closing = true;
        self.end_process(SAVE_WAIT);
    }

    /// Starts the analysis process when there is none; false when it cannot be.
    fn have_worker(&mut self) -> bool {
        if self.worker.is_some() {
            return true;
        }
        self.generation += 1;
        let generation = self.generation;
        let tx = self.tx.clone();
        let sink = Box::new(move |e: WorkerEvent| {
            let _ = tx.send(Input::Worker(generation, e));
        });
        match self.cfg.backend.spawn(sink) {
            Ok(w) => self.worker = Some(w),
            Err(e) => {
                eprintln!("[analysis] the analysis process could not be started: {e}");
                return false;
            }
        }
        self.closing = false;
        self.sent = None;
        // A fresh process counts its jobs from here.
        self.jobs_sent = 0;
        self.jobs_done = 0;
        true
    }

    fn analyse_first(&mut self, track: &lj_core::Track, reply: FirstReply) {
        let id = &track.id.0;
        let revision = source_revision(track.file_size, track.mtime_ms);
        let Some(models) = self
            .cfg
            .models_dir
            .as_ref()
            .filter(|_| self.may_analyse_first(id, &revision))
        else {
            reply(None);
            return;
        };
        let message = First {
            data_dir: self.cfg.data_dir.to_string_lossy().into_owned(),
            models_dir: models.to_string_lossy().into_owned(),
            track: JobTrack::from_track(track, false),
            track_limit_ms: self.cfg.track_limit.as_millis() as u64,
        };
        self.asked.push(Asked {
            id: id.clone(),
            revision,
            message,
            sent: false,
            began: false,
            reply,
        });
        self.send_firsts();
    }

    /// Whether a song can be analysed now, and is worth it.
    fn may_analyse_first(&self, id: &str, revision: &str) -> bool {
        let analysing = self.enabled
            && (!self.stopping || self.closing)
            && !self.models_failed
            && !self.other_build
            && self.replace_at.is_none()
            && self.restart_at.is_none()
            && !matches!(self.state, State::Stopped(_));
        // The suspects of a crash are analysed alone: a second one beside them would be charged
        // to them too.
        let suspects = self.persisted.strikes.contains_key(id)
            || (self.job_running() && !self.suspects().is_empty());
        let failed = self.failed_ids.iter().any(|f| f == id)
            || self.first_failed.get(id).is_some_and(|r| r == revision);
        analysing && !suspects && !failed
    }

    /// Gives the songs asked for to the process, started if there is none. One that is ending
    /// takes nothing: its end sends them.
    fn send_firsts(&mut self) {
        if self.closing || self.asked.iter().all(|a| a.sent) {
            return;
        }
        if !self.have_worker() {
            self.refuse_firsts();
            return;
        }
        self.linger_until = None;
        for a in self.asked.iter_mut().filter(|a| !a.sent) {
            a.sent = true;
            if let Some(w) = self.worker.as_mut() {
                // An error: the process is gone, and its end answers.
                let _ = w.send(&ToWorker::First(Box::new(a.message.clone())));
            }
        }
    }

    /// Nobody waits any longer for a song asked for first.
    fn refuse_firsts(&mut self) {
        for a in std::mem::take(&mut self.asked) {
            (a.reply)(None);
        }
    }

    fn wanted_controls(&self) -> (bool, bool) {
        (
            self.user_paused || self.battery_wait,
            self.slower().is_some(),
        )
    }

    /// Why the pass runs slower now, if it does.
    fn slower(&self) -> Option<Slower> {
        Slower::of(self.playing, self.power.is_some_and(|p| p.on_battery))
    }

    fn apply_controls(&mut self) {
        let (paused, throttled) = self.wanted_controls();
        let was = self.sent;
        if let (Some((was_paused, was_throttled)), true) = (was, self.job_running()) {
            if let Some(w) = self.worker.as_mut() {
                if paused != was_paused {
                    let _ = w.send(&ToWorker::Pause { on: paused });
                }
                if throttled != was_throttled {
                    let _ = w.send(&ToWorker::Throttle { on: throttled });
                }
                self.sent = Some((paused, throttled));
            }
            if paused != was_paused {
                let now = Instant::now();
                self.park_at = paused.then(|| now + self.cfg.linger);
                self.park_save = ParkSave::NotAsked;
                if paused {
                    self.wait_since = Some(now);
                } else if let Some(since) = self.wait_since.take() {
                    if let Some(eta) = self.eta.as_mut() {
                        eta.skip(now.saturating_duration_since(since).as_millis() as i64);
                    }
                }
            }
        }
        if self.parked && !paused {
            self.start_job();
        }
    }

    fn on_worker(&mut self, event: WorkerEvent) {
        let now = Instant::now();
        if self.replace_at.is_some() && matches!(event, WorkerEvent::Message(_)) {
            // Of a process already ended.
            return;
        }
        match event {
            WorkerEvent::Message(m) => match m {
                FromWorker::Planned {
                    total,
                    analysed,
                    failed,
                    to_do,
                    dropped,
                } => {
                    if dropped > 0 {
                        eprintln!("[analysis] {dropped} sound vectors dropped for changed or removed files");
                    }
                    eprintln!(
                        "[analysis] {total} tracks: {analysed} analysed, {to_do} to analyse, {} could not be analysed",
                        failed.len()
                    );
                    self.planned_at = Some(now);
                    self.logged_at = Some(now);
                    self.total = total;
                    self.analysed = analysed;
                    // What a job it replaced still said is in `analysed`.
                    self.indexed = 0;
                    self.failed_now = 0;
                    self.firsts_now = 0;
                    self.to_do = to_do;
                    self.failed_ids = failed;
                    self.eta = Some(Eta::new(ms(self.epoch, now)));
                    if let Some(since) = self.wait_since {
                        // A job sent paused waits from its start.
                        self.wait_since = Some(since.max(now));
                    }
                    for (id, why) in std::mem::take(&mut self.give_up_sent) {
                        self.persisted.strikes.remove(&id);
                        self.persisted.overdue.remove(&id);
                        self.persisted.reasons.insert(id, why);
                    }
                    for id in std::mem::take(&mut self.retry_sent) {
                        self.persisted.retry.remove(&id);
                    }
                    let keep: HashSet<&String> = self.failed_ids.iter().collect();
                    // A failed file in a folder away for the scan keeps its reason, as its
                    // failure row is kept.
                    let reach = self.library.as_ref().map(|l| Arc::clone(&l.reach));
                    self.persisted.reasons.retain(|id, _| {
                        keep.contains(id) || reach.as_ref().is_some_and(|r| !r.vouches_gone(id))
                    });
                    self.persisted.save(&self.cfg.data_dir);
                    self.state = if to_do > 0 {
                        State::Running
                    } else {
                        State::Finishing
                    };
                }
                FromWorker::Loading => self.state = State::Loading,
                FromWorker::Started { id } => {
                    let mut first = false;
                    for a in self.asked.iter_mut().filter(|a| a.id == id) {
                        first = true;
                        a.began = true;
                    }
                    if let Some(eta) = self.eta.as_mut().filter(|_| !first) {
                        eta.work_begins(ms(self.epoch, now));
                    }
                    if matches!(self.state, State::Loading | State::Syncing) {
                        self.state = State::Running;
                    }
                    self.in_flight.insert(id);
                }
                FromWorker::Finished { id } => {
                    self.in_flight.remove(&id);
                    self.overdue_in_a_row = 0;
                    if self.persisted.strikes.remove(&id).is_some() {
                        self.persisted.save(&self.cfg.data_dir);
                    }
                }
                FromWorker::Overdue { id } => self.end_overdue(id, now),
                FromWorker::First {
                    id,
                    rows,
                    failed,
                    counted,
                } => {
                    self.firsts_now += usize::from(counted);
                    // No job is there to count it for a pass paused without a process.
                    let made = self.parked && !counted && rows.is_some();
                    if made
                        && self.asked.iter().any(|a| a.id == id && a.began)
                        && self.shown(&id) == Some(true)
                    {
                        self.indexed += 1;
                    }
                    let rows = rows.map(FirstRows::of);
                    if let Some(why) = &failed {
                        eprintln!("[analysis] {id}, asked for first, could not be analysed: {why}");
                    }
                    for a in std::mem::take(&mut self.asked) {
                        if a.id != id {
                            self.asked.push(a);
                            continue;
                        }
                        if failed.is_some() {
                            self.first_failed.insert(a.id, a.revision);
                        }
                        (a.reply)(rows.clone());
                    }
                    let unsaved = self.state == State::Stopped(StopReason::NotSaved);
                    if !self.job_running() && !unsaved {
                        self.linger_until = Some(now + self.cfg.linger);
                    }
                }
                FromWorker::Progress {
                    indexed,
                    failed,
                    finishing,
                } => {
                    self.indexed = indexed;
                    if !failed.is_empty() {
                        for (id, reason) in failed {
                            if !self.failed_ids.contains(&id) {
                                self.failed_ids.push(id.clone());
                            }
                            match self.failed_now {
                                n if n < FAILURES_NAMED => {
                                    eprintln!("[analysis] {id} could not be analysed: {reason}");
                                }
                                FAILURES_NAMED => eprintln!(
                                    "[analysis] more files could not be analysed; they are not named"
                                ),
                                _ => {}
                            }
                            self.persisted.reasons.insert(id, reason);
                            self.failed_now += 1;
                        }
                        self.persisted.save(&self.cfg.data_dir);
                    }
                    if finishing {
                        self.state = State::Finishing;
                    } else if matches!(self.state, State::Loading | State::Syncing) && indexed > 0 {
                        self.state = State::Running;
                    }
                }
                FromWorker::Note { text } => eprintln!("[analysis] {text}"),
                FromWorker::Saved { ok } => {
                    if self.park_at.is_some() && self.park_save == ParkSave::Asked {
                        if ok {
                            self.park_save = ParkSave::Saved;
                            self.park_at = Some(now);
                        } else {
                            // No room for it: the work stays in the process, and is tried again
                            // now and then.
                            self.park_save = ParkSave::NotAsked;
                            self.park_at = Some(now + self.cfg.linger * 5);
                        }
                    }
                }
                FromWorker::ModelsFailed { error } => {
                    eprintln!("[analysis] the models cannot be used: {error}");
                    self.models_failed = true;
                    self.state = State::Stopped(StopReason::Models);
                }
                FromWorker::OtherBuild { worker, app } => {
                    eprintln!(
                        "[analysis] the analysis program on disk ({worker}) is not this app's \
                         build ({app}): it was updated while the app ran"
                    );
                    self.other_build = true;
                    self.state = State::Stopped(StopReason::Updated);
                }
                FromWorker::Done {
                    cancelled,
                    complete,
                    saved,
                } => {
                    self.jobs_done += 1;
                    if self.job_running() {
                        // The job a newer one replaced.
                        return;
                    }
                    self.in_flight.clear();
                    self.park_at = None;
                    if !cancelled {
                        // It was done before it heard that it should end for a pause.
                        self.parked = false;
                    }
                    if !self.models_failed {
                        if cancelled {
                            // Cancelled by the scheduler only when it stops or replaces it.
                        } else {
                            let secs = self
                                .planned_at
                                .map_or(0.0, |at| now.saturating_duration_since(at).as_secs_f64());
                            eprintln!(
                                "[analysis] done: {} of {} analysed, {} this run in {secs:.1} s, {} could not be analysed",
                                self.analysed + self.indexed,
                                self.total,
                                self.indexed,
                                self.failed_ids.len()
                            );
                            self.state = if saved {
                                State::Done
                            } else {
                                State::Stopped(StopReason::NotSaved)
                            };
                            if self.user_paused {
                                self.user_paused = false;
                                self.persisted.paused = false;
                            }
                            // One that left work undone is no reason to skip the next.
                            let fingerprint = self.sent_fingerprint.clone().filter(|_| complete);
                            self.persisted.last = fingerprint.map(|fingerprint| LastPass {
                                fingerprint,
                                analysed: self.analysed + self.indexed,
                                total: self.total,
                                failed: self.failed_ids.clone(),
                                stores: store_files(&self.cfg.data_dir),
                            });
                            self.persisted.save(&self.cfg.data_dir);
                        }
                    }
                    // What could not be saved is in that process alone: it stays.
                    self.linger_until = saved.then(|| now + self.cfg.linger);
                }
            },
            WorkerEvent::Exited { clean } => {
                self.worker = None;
                self.kill_at = None;
                self.killed = false;
                self.park_at = None;
                if !std::mem::take(&mut self.closing) {
                    self.refuse_firsts();
                }
                let replaced = self.replace_at.take().is_some();
                if std::mem::take(&mut self.stopping) {
                    // Ended because SMART was switched off, for a rebuild, under a pause or idle:
                    // nothing to charge.
                    self.jobs_sent = 0;
                    self.jobs_done = 0;
                    self.linger_until = None;
                    self.in_flight.clear();
                    if !self.rebuilds.is_empty() {
                        self.finish_rebuild();
                    } else if self.again {
                        self.start_job();
                    }
                    self.send_firsts();
                    return;
                }
                if self.other_build {
                    // It refused before taking a job: nothing to charge, nothing to restart.
                    self.in_flight.clear();
                    self.jobs_sent = 0;
                    self.jobs_done = 0;
                    self.restart_at = None;
                    return;
                }
                if replaced {
                    self.jobs_sent = 0;
                    self.jobs_done = 0;
                    self.linger_until = None;
                    if self.library.is_some() && !matches!(self.state, State::Stopped(_)) {
                        self.start_job();
                    }
                    return;
                }
                let interrupted = self.job_running() || !clean;
                self.jobs_sent = 0;
                self.jobs_done = 0;
                self.linger_until = None;
                if !interrupted {
                    self.send_firsts();
                    return;
                }
                self.refuse_firsts();
                let suspects: Vec<String> = self.in_flight.drain().collect();
                if suspects.is_empty() {
                    self.bare_crashes += 1;
                } else {
                    for id in &suspects {
                        // No pass tries a hidden song again, asked for first: it is given up.
                        let hidden = self.library.as_ref().is_some_and(|l| l.hidden.contains(id));
                        *self.persisted.strikes.entry(id.clone()).or_insert(0) +=
                            if hidden { GIVE_UP_AFTER } else { 1 };
                    }
                    self.persisted.save(&self.cfg.data_dir);
                    eprintln!(
                        "[analysis] the analysis process ended while on {} file(s); they are tried again one at a time",
                        suspects.len()
                    );
                }
                if self.bare_crashes >= MAX_BARE_CRASHES {
                    eprintln!(
                        "[analysis] the analysis process keeps ending unexpectedly: stopped until \
                         the next start"
                    );
                    self.state = State::Stopped(StopReason::Crashes);
                } else if self.library.is_some() {
                    self.restart_at = Some(now + self.cfg.restart_delay);
                }
            }
        }
    }

    /// A track ran past its limit: it counts as failed, and the process goes, for nothing else
    /// ends a decoder that hangs. The other tracks under way are not to blame: they are analysed
    /// again. Too many such tracks in a row and the analysis stops.
    fn end_overdue(&mut self, id: String, now: Instant) {
        if self.replace_at.is_some() || self.stopping {
            return;
        }
        eprintln!("[analysis] {id} took too long: it is skipped, and the analysis process is started again");
        if !self.failed_ids.contains(&id) {
            self.failed_ids.push(id.clone());
        }
        self.persisted.strikes.remove(&id);
        self.persisted
            .reasons
            .insert(id.clone(), TOO_LONG_REASON.to_string());
        self.persisted.overdue.insert(id);
        self.persisted.save(&self.cfg.data_dir);
        self.in_flight.clear();
        self.refuse_firsts();
        self.overdue_in_a_row += 1;
        if self.overdue_in_a_row >= OVERDUE_IN_A_ROW {
            eprintln!("[analysis] {OVERDUE_IN_A_ROW} files in a row took too long: stopped");
            self.state = State::Stopped(StopReason::NoAnswer);
        }
        self.replace_at = Some(now + SHUTDOWN_WAIT);
        if let Some(w) = self.worker.as_mut() {
            w.kill();
        }
    }

    /// The process has ended (or there was none): the stored analysis is deleted, what the
    /// scheduler remembered of it goes (`analysisRetries.prune`, the pause, the stop reason), and
    /// the pass starts again for the whole library.
    fn finish_rebuild(&mut self) {
        // The tables as the analysis opens them (each store knows its files once read), then
        // deleted as `clearAnalysis` deletes them.
        let first = lj_analysis::library::Library::open_dir(&self.cfg.data_dir)
            .clear()
            .err();
        match &first {
            Some(e) => eprintln!("[analysis] rebuild: the analysis could not all be deleted: {e}"),
            None => eprintln!("[analysis] rebuild: the analysis was deleted; analysing again"),
        }
        self.first_failed.clear();
        self.persisted.strikes.clear();
        self.persisted.reasons.clear();
        self.persisted.overdue.clear();
        self.persisted.retry.clear();
        self.persisted.last = None;
        self.persisted.paused = false;
        self.persisted.save(&self.cfg.data_dir);
        self.user_paused = false;
        self.failed_ids.clear();
        self.give_up_sent.clear();
        self.retry_sent.clear();
        self.overdue_in_a_row = 0;
        self.paths.clear();
        self.bare_crashes = 0;
        self.analysed = 0;
        self.indexed = 0;
        self.to_do = 0;
        self.failed_now = 0;
        self.eta = None;
        self.wait_since = None;
        let text = first.as_ref().map(|e| (e.kind(), e.to_string()));
        for reply in std::mem::take(&mut self.rebuilds) {
            let _ = reply.send(match &text {
                None => Ok(()),
                Some((kind, words)) => Err(std::io::Error::new(*kind, words.clone())),
            });
        }
        if self.enabled {
            self.state = State::WaitingForLibrary;
            self.start_job();
        }
    }

    /// Tells the process to save and end, once; nothing starts until it has. It is ended if it has
    /// not `within` this time (the shortest asked for counts).
    fn end_process(&mut self, within: Duration) {
        self.restart_at = None;
        self.linger_until = None;
        self.in_flight.clear();
        let Some(w) = self.worker.as_mut() else {
            return;
        };
        if !self.stopping {
            let _ = w.send(&ToWorker::Cancel);
            w.close();
            self.stopping = true;
        }
        if !self.killed {
            let at = Instant::now() + within;
            self.kill_at = Some(self.kill_at.map_or(at, |k| k.min(at)));
        }
    }

    /// "Use SMART" went off: the pass under way is cancelled and its process told to save and
    /// end, without waiting here (its end arrives as an event); no restart is planned.
    fn switch_off(&mut self) {
        self.refuse_firsts();
        self.closing = false;
        self.parked = false;
        self.park_at = None;
        self.end_process(SAVE_WAIT);
        if self.job_running() {
            eprintln!("[analysis] SMART switched off: the pass stops, what is analysed is kept");
        }
        self.state = State::Off;
    }

    fn tick(&mut self) {
        let now = Instant::now();
        // A line in the app's log every half minute while a pass runs.
        if self.job_running()
            && self
                .logged_at
                .is_some_and(|at| now.saturating_duration_since(at) >= Duration::from_secs(30))
        {
            self.logged_at = Some(now);
            let (paused, _) = self.wanted_controls();
            let slower = self.slower().filter(|_| !paused);
            eprintln!(
                "[analysis] {} of {}{}{}",
                self.analysed + self.indexed,
                self.total,
                if paused { ", paused" } else { "" },
                slower.map_or(String::new(), |w| format!(", {}", w.log_words()))
            );
        }
        if now >= self.next_power {
            self.read_power(now);
        }
        if self.linger_until.is_some_and(|at| now >= at) {
            self.linger_until = None;
            if !self.job_running() && self.asked.is_empty() && !self.stopping {
                // Idle for a while: the process ends, and its models with it.
                self.closing = self.worker.is_some();
                self.end_process(SAVE_WAIT);
            }
        }
        if self.kill_at.is_some_and(|at| now >= at) {
            if self.killed {
                self.go_on_without();
            } else {
                eprintln!("[analysis] the analysis process did not end in time; ending it");
                self.killed = true;
                self.kill_at = Some(now + SHUTDOWN_WAIT);
                if let Some(w) = self.worker.as_mut() {
                    w.kill();
                }
            }
        }
        if self.replace_at.is_some_and(|at| now >= at) {
            self.go_on_without();
        }
        if self.park_at.is_some_and(|at| now >= at) {
            if self.state == State::Syncing || !self.asked.is_empty() || self.replace_at.is_some() {
                // The counts, or a song someone waits for, come first.
                self.park_at = Some(now + self.cfg.linger);
                self.park_save = ParkSave::NotAsked;
            } else if self.park_save == ParkSave::NotAsked {
                self.park_save = ParkSave::Asked;
                self.park_at = Some(now + SAVE_WAIT);
                if let Some(w) = self.worker.as_mut() {
                    let _ = w.send(&ToWorker::Save);
                }
            } else {
                // Saved, or so stuck that it does not even answer.
                self.park();
            }
        }
        if self.restart_at.is_some_and(|at| now >= at) {
            self.restart_at = None;
            self.start_job();
        }
    }

    /// The process was ended and is still there (stuck in a read of a dead drive): it counts as
    /// gone.
    fn go_on_without(&mut self) {
        eprintln!("[analysis] the ended analysis process is still there; going on without it");
        // Whatever it still says is of an earlier generation from here on.
        self.generation += 1;
        self.on_worker(WorkerEvent::Exited { clean: false });
    }

    /// Reads the power supply: a low battery holds the pass.
    fn read_power(&mut self, now: Instant) {
        self.next_power = now + self.cfg.power_every;
        let p = (self.cfg.power)();
        if p != self.power {
            eprintln!("[analysis] power: {}", power_words(p));
        }
        self.power = p;
        self.battery_wait = match p {
            Some(Power {
                on_battery: true,
                percent: Some(pct),
            }) => {
                if self.battery_wait {
                    pct <= BATTERY_RESUME_PERCENT
                } else {
                    pct <= BATTERY_WAIT_PERCENT
                }
            }
            _ => false,
        };
        self.apply_controls();
    }

    fn status(&self) -> Status {
        let (paused, _) = self.wanted_controls();
        let running = self.under_way();
        // Text and energies are made to their end under a pause, unless their process has gone.
        let held = running && paused && (self.parked || self.state != State::Finishing);
        let state = match &self.state {
            // Whatever the ending process still reports.
            State::NoModels => State::NoModels,
            _ if !self.enabled => State::Off,
            State::Running | State::Loading | State::Syncing | State::Finishing if held => {
                if self.user_paused {
                    State::Paused
                } else {
                    State::WaitingBattery
                }
            }
            s => s.clone(),
        };
        let done = self.analysed + self.indexed;
        let worked = self.indexed + self.failed_now;
        let left = self.to_do.saturating_sub(worked);
        let eta_minutes = match (&state, &self.eta) {
            (State::Running, Some(eta)) => eta
                .remaining_ms_of_work(
                    worked.saturating_sub(self.firsts_now),
                    left,
                    ms(self.epoch, Instant::now()),
                )
                .map(Eta::minutes_from),
            _ => None,
        };
        let failures = self
            .failed_ids
            .iter()
            .map(|id| Failure {
                id: id.clone(),
                path: self.paths.get(id).cloned().unwrap_or_else(|| id.clone()),
                reason: FailureReason::of(self.persisted.reasons.get(id).map(String::as_str)),
            })
            .collect();
        Status {
            state,
            done,
            total: self.total,
            eta_minutes,
            slower: self.slower().filter(|_| running && !paused && self.enabled),
            failures,
        }
    }

    /// The shown path of every failed file, read from the library list in one pass for those
    /// not known yet; paths of files no longer failed are forgotten.
    fn note_failed_paths(&mut self) {
        if self.paths.len() > self.failed_ids.len() {
            let failed: HashSet<&String> = self.failed_ids.iter().collect();
            self.paths.retain(|id, _| failed.contains(id));
        }
        let missing: HashSet<&String> = self
            .failed_ids
            .iter()
            .filter(|id| !self.paths.contains_key(*id))
            .collect();
        if missing.is_empty() {
            return;
        }
        let Some(shelf) = &self.library else {
            return;
        };
        let mut found: HashMap<String, String> = shelf
            .tracks
            .iter()
            .filter(|t| missing.contains(&t.id.0))
            .map(|t| (t.id.0.clone(), t.path.display().to_string()))
            .collect();
        // A file no longer in the library is shown by its id, and not looked for again.
        for id in missing {
            found.entry(id.clone()).or_insert_with(|| id.clone());
        }
        self.paths.extend(found);
    }

    fn publish(&mut self) {
        self.note_failed_paths();
        let status = self.status();
        if status != self.published {
            *self
                .shared
                .status
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = status.clone();
            self.shared.revision.fetch_add(1, Ordering::AcqRel);
            self.shared
                .watchers
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .retain_mut(|watch| watch(&status));
            self.published = status;
        }
    }

    /// Cancels the job, lets the process save and end (ends it if it takes too long), saves the
    /// scheduler's state.
    fn stop(&mut self, rx: &Receiver<Input>) {
        self.refuse_firsts();
        if let Some(mut w) = self.worker.take() {
            let _ = w.send(&ToWorker::Cancel);
            w.close();
            let deadline = Instant::now() + SHUTDOWN_WAIT;
            let mut exited = false;
            while !exited {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                match rx.recv_timeout(left) {
                    Ok(Input::Worker(g, WorkerEvent::Exited { .. })) if g == self.generation => {
                        exited = true
                    }
                    Ok(Input::Shutdown(ack)) => {
                        let _ = ack.send(());
                    }
                    Ok(Input::First(_, reply)) => reply(None),
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            if !exited {
                eprintln!("[analysis] the analysis process did not end in time; ending it");
                w.kill();
            }
        }
        self.persisted.save(&self.cfg.data_dir);
    }
}
