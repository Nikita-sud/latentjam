// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! SMART on a thread of its own: the engine (`DefaultSimilarityEngine`) over the rows the analysis
//! process stored, the next-track chooser (`EngineNextTrackChooser`) and what they read (the
//! listening history, favourites, playlists, exclusions, the settings), answering the player's
//! requests. It does nothing between requests and inputs: no timer, no polling.
//!
//! The analysis runs in another process and writes the phone's store files; the engine reads them
//! when it is first needed and again when they changed (at most every [`RELOAD_EVERY`] while the
//! analysis runs, at once after it stops), between requests, never while one waits.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use lj_analysis::text::TextEncoder;
use lj_history::files::{FileHistoryStore, LinesFile};
use lj_history::history::ListeningHistory;
use lj_history::smart_exclusions::{SmartExclusionState, SmartExclusions};
use lj_history::smart_recorder::{favourite_changes, SmartLogRecorder, SmartPlanRow};
use lj_history::time::LocalOffset;
use lj_playback::adaptive_crossfade::{TransitionFit, TransitionFitSource};
use lj_playback::model::TrackDescriptor as PlaybackTrack;
use lj_playback::temporary::is_temporary_track_id;
use lj_player::{Command, SmartAnswer, SmartPlanner, SmartRequest, TrackId};
use lj_smart::chain::engine_config::{SmartEngineConfig, ARTIST_VARIETY_PENALTIES};
use lj_smart::engine::chooser::{ChooserInputs, EngineNextTrackChooser, QueuePlanner};
use lj_smart::engine::{required_audio_corpus, EngineStores, QueueLabel, QueuePlan, SmartEngine};
use lj_smart::personal::app::{
    device_local_day, smart_companion_memberships, smart_history_for, smart_history_from_recent,
    smart_personal_playlists, ArtistKeysOf, PersonalModelCache,
};
use lj_smart::personal::model::PersonalModel;
use lj_smart::personal::term::PersonalInputs;
use lj_smart::text::knowledge::SmartKnowledge;
use lj_smart::{SmartHistoryEvent, SmartPlaylist, TrackDescriptor};

use crate::continuation::Continuations;
use crate::descriptor::{content_hash, content_key, descriptor_of_row, smart_descriptor};
use crate::seeds::{AnalyseFirst, AnalysedElsewhere, Ends, Seeds, Waiter};

/// While the analysis runs, its new rows are read at most this often.
pub const RELOAD_EVERY: Duration = Duration::from_secs(5 * 60);

/// The settings SMART plans with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SmartSettings {
    /// "Use SMART" (`smartEnabled`, on by default): off, nothing is read or planned.
    pub enabled: bool,
    /// "Learn from my habits" (`learnFromHabits`, on by default).
    pub learn_from_habits: bool,
    /// "Artist variety", 0..=4 (`artistVariety`, 2 by default).
    pub artist_variety: i32,
}

impl Default for SmartSettings {
    fn default() -> Self {
        SmartSettings {
            enabled: true,
            learn_from_habits: true,
            artist_variety: 2,
        }
    }
}

/// Where SMART stands, for the window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SmartStatus {
    /// The engine has read the stored analysis.
    pub loaded: bool,
    /// Sound rows the engine holds.
    pub audio_rows: usize,
    /// Text rows the engine holds.
    pub text_rows: usize,
    /// Engine B's rows (`None` with Engine B off), and whether the latest snapshot ran it.
    pub engine_b_rows: Option<usize>,
    pub engine_b: bool,
    /// Library tracks, and those SMART may recommend.
    pub library: usize,
    pub eligible: usize,
    /// How the latest plan was made.
    pub last_label: Option<QueueLabel>,
}

/// A whole queue SMART planned from a seed (`smartQueue`, as a For You start asks for it).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlannedQueue {
    /// The planned rows after the seed, in queue order, as the player queues them.
    pub tracks: Vec<PlaybackTrack>,
    /// Each row's 1-based position in the plan (`smartPlanPositions`).
    pub positions: HashMap<TrackId, i32>,
    /// How it was planned.
    pub label: Option<QueueLabel>,
}

/// The engine's answer to a search by meaning (`semanticSearch`), with what it cost.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SemanticAnswer {
    /// The tracks whose metadata vector is nearest the query's text vector, best first; empty
    /// with SMART switched off, without the text encoder or before the engine is ready.
    pub candidates: Vec<lj_search::ScoredTrack>,
    /// Time spent running the text encoder on the query.
    pub encode: Duration,
    /// Time spent comparing the query's vector with the library's.
    pub nearest: Duration,
}

pub(crate) enum Input {
    Connect(Sender<Command>),
    Request(Box<SmartRequest>),
    /// Smart crossfade asks how `outgoing` → `incoming` fits (`transitionFit`).
    Fit {
        outgoing: TrackId,
        incoming: TrackId,
    },
    Plan {
        seed: String,
        length: i32,
        reply: Sender<Option<PlannedQueue>>,
    },
    Habits(Sender<Option<Arc<PersonalModel>>>),
    Semantic {
        query: String,
        limit: usize,
        reply: Sender<SemanticAnswer>,
    },
    Library {
        tracks: Arc<[lj_core::Track]>,
        hidden: HashSet<String>,
        reach: Arc<lj_core::ScanReach>,
    },
    Descriptors {
        tracks: Vec<TrackDescriptor>,
        hidden: HashSet<String>,
        reach: Arc<lj_core::ScanReach>,
    },
    ExclusionsChanged,
    Playlists(Vec<SmartPlaylist>),
    Favourites(Vec<String>),
    Settings(SmartSettings),
    AnalysisRunning(bool),
    /// The stored analysis was deleted (Rebuild SMART analysis).
    AnalysisCleared,
    /// The analysis made the rows of a song after the plan from it had stopped waiting.
    SeedReady(String),
    Shutdown,
}

impl Input {
    /// The wait for a seed this input ends when it is sent.
    pub(crate) fn ends(&self) -> Option<Ends> {
        match self {
            Input::Request(_) => Some(Ends::Queue),
            Input::Plan { .. } | Input::AnalysisCleared | Input::Shutdown => Some(Ends::Any),
            Input::Settings(s) if !s.enabled => Some(Ends::Any),
            _ => None,
        }
    }
}

/// What the service is built with.
pub struct ServiceConfig {
    /// The app's data folder: the analysis' store files and the exclusions.
    pub data_dir: PathBuf,
    /// The models folder (the artist knowledge); `None` plans without it.
    pub models_dir: Option<PathBuf>,
    /// The listening history the player writes, shared.
    pub history: Option<Arc<ListeningHistory<FileHistoryStore>>>,
    /// The settings at start.
    pub settings: SmartSettings,
    /// Told whenever [`SmartService::status`] changes (the window wakes on it).
    pub on_status: Option<Box<dyn Fn() + Send>>,
    /// The clock in epoch milliseconds; `None` is the system's.
    pub clock: Option<Arc<dyn Fn() -> i64 + Send + Sync>>,
    /// The listener's time zone (the habits' calendar days); `None` is the system's.
    pub zone: Option<Arc<dyn LocalOffset>>,
    /// SMART's impression log, shared with the player's history recorder (`SmartLogRecorder`);
    /// `None` logs nothing.
    pub smart_log: Option<Arc<SmartLogRecorder>>,
}

impl ServiceConfig {
    /// A service over `data_dir` with no models, no history and the default settings, on the
    /// system's clock and zone.
    pub fn new(data_dir: PathBuf) -> ServiceConfig {
        ServiceConfig {
            data_dir,
            models_dir: None,
            history: None,
            settings: SmartSettings::default(),
            on_status: None,
            clock: None,
            zone: None,
            smart_log: None,
        }
    }
}

/// The running service. Dropping it ends the thread.
pub struct SmartService {
    tx: Sender<Input>,
    /// The analysis' last running state passed on (0 no, 1 yes, 2 never told).
    analysis_running: std::sync::atomic::AtomicU8,
    shared: Arc<Shared>,
    seeds: Arc<Seeds>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

struct Shared {
    status: Mutex<SmartStatus>,
    revision: AtomicU64,
    /// The library tracks SMART must not suggest (`hidesFromSmart`), as last worked out, and a
    /// number that changes with them.
    not_recommended: Mutex<(u64, Arc<HashSet<String>>)>,
    /// The excluded artist names that hide each track hidden by one.
    hiding_artists: Mutex<HashMap<String, Vec<String>>>,
}

/// The player's [`SmartPlanner`]: requests go to the service's thread.
struct Planner(Sender<Input>, Arc<Seeds>);

impl SmartPlanner for Planner {
    fn plan(&mut self, request: SmartRequest) {
        let input = Input::Request(Box::new(request));
        self.1.sending(&input);
        let _ = self.0.send(input);
    }

    fn transition_fits(&self) -> Option<Box<dyn TransitionFitSource + Send>> {
        Some(Box::new(FitAsker(self.0.clone())))
    }
}

/// Smart crossfade's seams, read on the service's thread: a seam is asked about without waiting,
/// and the answer comes back to the player as [`Command::TransitionFit`] (the phone's
/// `SeamCrossfades` launches the same read and keeps the slider until it lands).
struct FitAsker(Sender<Input>);

impl TransitionFitSource for FitAsker {
    fn fit(&mut self, from: &TrackId, to: &TrackId) -> Option<TransitionFit> {
        let _ = self.0.send(Input::Fit {
            outgoing: from.clone(),
            incoming: to.clone(),
        });
        None
    }
}

impl SmartService {
    /// Starts the thread. Nothing is read until the library arrives.
    pub fn start(config: ServiceConfig) -> SmartService {
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            status: Mutex::new(SmartStatus::default()),
            revision: AtomicU64::new(1),
            not_recommended: Mutex::new((0, Arc::new(HashSet::new()))),
            hiding_artists: Mutex::new(HashMap::new()),
        });
        let s = Arc::clone(&shared);
        let seeds = Arc::new(Seeds::new(tx.clone()));
        let its_seeds = Arc::clone(&seeds);
        // SMART's big scans (the hub pass, the per-row passes) spread over a bounded set of
        // threads, half the cores at most, each at a lower priority so the sound and the window
        // keep theirs. The results do not depend on the count (`lj_smart::parallel`).
        let workers = lj_smart::parallel::Workers {
            on_start: Some(lj_platform::prio::lower_this_thread),
            ..lj_smart::parallel::Workers::for_this_machine()
        };
        lj_analysis::store::set_parallel_reads(lj_analysis::store::ParallelReads {
            threads: workers.threads,
            on_start: workers.on_start,
        });
        lj_smart::parallel::configure(workers);
        let thread = std::thread::Builder::new()
            .name("smart".into())
            .spawn(move || Worker::new(config, s, its_seeds).run(&rx))
            .expect("the SMART thread starts");
        SmartService {
            tx,
            analysis_running: std::sync::atomic::AtomicU8::new(2),
            shared,
            seeds,
            thread: Mutex::new(Some(thread)),
        }
    }

    /// The planner to give the player ([`lj_player::PlayerCore::set_smart_planner`]).
    pub fn planner(&self) -> Box<dyn SmartPlanner> {
        Box::new(Planner(self.tx.clone(), Arc::clone(&self.seeds)))
    }

    /// Where a song SMART starts from is analysed when it is not analysed yet
    /// ([`lj_app_analysis::Analysis::analyse_first`]). Without it such a start is planned from the
    /// song's tags.
    pub fn connect_analysis(&self, analyse: AnalyseFirst) {
        self.seeds.connect(analyse);
    }

    /// Plans a whole queue of `length` from the library track `seed` over the tracks SMART may
    /// recommend, with the seed's listening history and the marked playlists (`smartQueue` as
    /// `ForYouPlayback` calls it), and waits for it. `None` with SMART switched off, an unknown
    /// seed or a stopped service. Blocks: call it off the window's thread.
    pub fn plan_queue(&self, seed: &str, length: i32) -> Option<PlannedQueue> {
        let (reply, answer) = mpsc::channel();
        self.send(Input::Plan {
            seed: seed.to_owned(),
            length,
            reply,
        });
        answer.recv().ok().flatten()
    }

    /// The `limit` library tracks whose trusted metadata vector is nearest the text vector of
    /// `query` (`semanticSearch(query, limit)`), for search by meaning, and waits for them. The
    /// text encoder is loaded from the models on the first call. Blocks behind a SMART press in
    /// progress: call it off the window's thread, after the typing pauses
    /// ([`lj_search::meaning::SEMANTIC_DEBOUNCE_MS`]).
    pub fn semantic_search(&self, query: &str, limit: usize) -> SemanticAnswer {
        let (reply, answer) = mpsc::channel();
        self.send(Input::Semantic {
            query: query.to_owned(),
            limit,
            reply,
        });
        answer.recv().unwrap_or_default()
    }

    /// The listener's habits as SMART counts them over its library (`AppGraph.personalModel`), for
    /// the Statistics page. `None` with SMART off, no library yet, or no memory for them. Waits
    /// for the service's thread: call it off the window's.
    pub fn personal_model(&self) -> Option<Arc<PersonalModel>> {
        let (reply, answer) = mpsc::channel();
        self.send(Input::Habits(reply));
        answer.recv().ok().flatten()
    }

    /// Where answers and SMART's library go: the player's commands.
    pub fn connect(&self, player: Sender<Command>) {
        self.send(Input::Connect(player));
    }

    /// The library after a scan; `hidden` are the tracks the library hides, `reach` what the
    /// scan could see: a track not listed loses its rows only when it vouches the track is gone
    /// (`true` for a list that is the whole library, `false` to drop nothing).
    pub fn set_library(
        &self,
        tracks: Arc<[lj_core::Track]>,
        hidden: HashSet<String>,
        reach: impl Into<lj_core::ScanReach>,
    ) {
        self.send(Input::Library {
            tracks,
            hidden,
            reach: Arc::new(reach.into()),
        });
    }

    /// A library SMART takes as given, already in its descriptors (the stand libraries the
    /// checks replay); the answers' rows are made from them.
    pub fn set_library_descriptors(
        &self,
        tracks: Vec<TrackDescriptor>,
        hidden: HashSet<String>,
        complete: bool,
    ) {
        self.send(Input::Descriptors {
            tracks,
            hidden,
            reach: Arc::new(complete.into()),
        });
    }

    /// The exclusions file changed.
    pub fn exclusions_changed(&self) {
        self.send(Input::ExclusionsChanged);
    }

    /// The playlists (marked ones keep their tracks together, the others feed the habits).
    pub fn set_playlists(&self, playlists: Vec<SmartPlaylist>) {
        self.send(Input::Playlists(playlists));
    }

    /// The hearted tracks, in the favourites' order.
    pub fn set_favourites(&self, ids: Vec<String>) {
        self.send(Input::Favourites(ids));
    }

    pub fn set_settings(&self, settings: SmartSettings) {
        self.send(Input::Settings(settings));
    }

    /// The analysis process runs (its new rows are read after a press at most every
    /// [`RELOAD_EVERY`]) or has stopped (they are read at once).
    /// The analysis files were deleted (Rebuild SMART analysis): the engine and the plan made
    /// from them go now, and the engine reads the stores again as the new pass fills them.
    /// Call it after the files are gone.
    pub fn analysis_cleared(&self) {
        self.send(Input::AnalysisCleared);
    }

    pub fn set_analysis_running(&self, running: bool) {
        // Cheap: only a change is passed on (called with every status of the analysis).
        if self
            .analysis_running
            .swap(u8::from(running), Ordering::AcqRel)
            == u8::from(running)
        {
            return;
        }
        self.send(Input::AnalysisRunning(running));
    }

    pub fn status(&self) -> SmartStatus {
        self.shared
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The library's tracks SMART must not suggest: the excluded tracks, and the tracks of the
    /// excluded artists by the engine's artist keys and credit segments once the engine is
    /// built, else by the credit as shown (`hidesFromSmart`). Other surfaces that suggest (For
    /// You) leave them out too, with a number that changes whenever they do. Empty until the
    /// library arrives.
    pub fn not_recommended(&self) -> (u64, Arc<HashSet<String>>) {
        let n = self
            .shared
            .not_recommended
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        (n.0, Arc::clone(&n.1))
    }

    /// The excluded artist names that keep the track `id` out of SMART, as last worked out:
    /// "Queen" for a song of "Queen, David Bowie" too (`artistsHiding`).
    pub fn artists_hiding(&self, id: &str) -> Vec<String> {
        let all = self.shared.hiding_artists.lock();
        let all = all.unwrap_or_else(PoisonError::into_inner);
        all.get(id).cloned().unwrap_or_default()
    }

    /// Changes whenever the status does.
    pub fn revision(&self) -> u64 {
        self.shared.revision.load(Ordering::Acquire)
    }

    fn send(&self, input: Input) {
        self.seeds.sending(&input);
        let _ = self.tx.send(input);
    }

    /// Ends the thread and waits for it.
    pub fn shutdown(&self) {
        self.send(Input::Shutdown);
        let thread = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(t) = thread {
            let _ = t.join();
        }
    }
}

impl Drop for SmartService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// The engine as the chooser's planner, keeping the label of each plan.
struct Labelled<'a> {
    engine: &'a mut SmartEngine,
    label: Option<QueueLabel>,
    /// The ids of the plan made, for the impression log.
    planned: Option<Vec<String>>,
}

impl QueuePlanner for Labelled<'_> {
    fn continue_smart_queue(
        &mut self,
        seed: &TrackDescriptor,
        library: &[&TrackDescriptor],
        length: i32,
        history: &[SmartHistoryEvent],
        companion_groups: &[Vec<String>],
        preceding_track_ids: &[String],
        personal: Option<PersonalInputs>,
    ) -> QueuePlan {
        let plan = self.engine.continue_smart_queue(
            seed,
            library,
            length,
            history,
            companion_groups,
            preceding_track_ids,
            personal,
        );
        self.label = Some(plan.label);
        self.planned = Some(plan.ids.clone());
        if let Some(line) = plan.second_log_line() {
            // The phone's own line, in the app's log.
            eprintln!("[smart] {line}");
        }
        plan
    }
}

/// The chooser's inputs, read from the service's state.
struct Inputs<'a> {
    groups: &'a [Vec<String>],
    learn: bool,
    eligible: &'a Arc<[TrackDescriptor]>,
    personal: &'a mut Option<PersonalModelCache>,
    history: Option<&'a ListeningHistory<FileHistoryStore>>,
    favourites: &'a [String],
    personal_playlists: &'a [Vec<String>],
    now_ms: i64,
}

impl ChooserInputs for Inputs<'_> {
    fn companion_groups(&self) -> Vec<Vec<String>> {
        self.groups.to_vec()
    }

    fn learn_from_habits(&self) -> bool {
        self.learn
    }

    fn library(&self) -> Arc<[TrackDescriptor]> {
        Arc::clone(self.eligible)
    }

    fn personal_model(&mut self, library: &[TrackDescriptor]) -> Option<Arc<PersonalModel>> {
        let history = self.history?;
        match self.personal.as_mut()?.model(history, library, false) {
            Ok(model) => model,
            Err(e) => {
                eprintln!("[smart] the habits could not be read: {e}");
                None
            }
        }
    }

    fn favourites(&self) -> Vec<String> {
        self.favourites.to_vec()
    }

    fn use_favourites(&self) -> bool {
        // The phone's chooser always reads the hearts under "Learn from my habits" (AppGraph.kt).
        true
    }

    fn personal_playlists(&self) -> Vec<Vec<String>> {
        self.personal_playlists.to_vec()
    }

    fn smart_history(&mut self, current: &TrackDescriptor) -> Vec<SmartHistoryEvent> {
        let id = lj_history::types::TrackId::new(&current.id);
        match self.history {
            Some(h) => match smart_history_for(h, &id, self.now_ms) {
                Ok(events) => events,
                Err(e) => {
                    eprintln!("[smart] the history could not be read: {e}");
                    smart_history_from_recent(&[], &id, self.now_ms)
                }
            },
            None => smart_history_from_recent(&[], &id, self.now_ms),
        }
    }
}

/// The store files' names, lengths and modification times: a change means new analysis.
pub(crate) fn stores_signature(dir: &Path) -> Vec<(String, u64, Option<std::time::SystemTime>)> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.starts_with("smart_") || !name.ends_with(".bin") {
                continue;
            }
            if let Ok(m) = e.metadata() {
                out.push((name, m.len(), m.modified().ok()));
            }
        }
    }
    out.sort();
    out
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// The artist knowledge in `dir` (pack, entity list, adapter), as the phone loads it.
pub fn load_knowledge(dir: &Path) -> Option<SmartKnowledge> {
    // The pack and the entity index are read in place, mapped where the system allows it
    // (`lj_platform::mapped`): 12 MB of installed, read-only assets the heap held otherwise.
    let shared = |name: &str| {
        lj_platform::mapped::FileBytes::open(&dir.join(name))
            .ok()
            .map(lj_analysis::bytes::SharedBytes::new)
    };
    let pack = shared(lj_analysis::assets::ARTIST_KNOWLEDGE)?;
    let entities =
        shared(lj_analysis::assets::MUSIC_ENTITIES).and_then(lj_analysis::text::EntityIndex::parse);
    let adapter = std::fs::read(dir.join("artist_adapter.bin")).ok();
    Some(SmartKnowledge::shared(
        entities,
        Some(pack),
        adapter.as_deref(),
    ))
}

struct Worker {
    data_dir: PathBuf,
    models_dir: Option<PathBuf>,
    history: Option<Arc<ListeningHistory<FileHistoryStore>>>,
    on_status: Option<Box<dyn Fn() + Send>>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    zone: Option<Arc<dyn LocalOffset>>,
    shared: Arc<Shared>,
    seeds: Arc<Seeds>,
    /// The seed of the queue's plan when it was planned from its tags for want of its sound.
    planned_unheard: Option<String>,
    /// The store changed by a song SMART already has the rows of ([`Self::reload_if_changed`]).
    own_rows: bool,
    player: Option<Sender<Command>>,
    engine: Option<SmartEngine>,
    chooser: EngineNextTrackChooser,
    /// The last answer from the plan: its token and its track. The next request says whether it
    /// joined the queue.
    last_planned: Option<(u64, String)>,
    continuations: Continuations,
    personal: Option<PersonalModelCache>,
    tracks: Arc<[lj_core::Track]>,
    /// The library as SMART reads it, in the library's order.
    all: Arc<[TrackDescriptor]>,
    by_id: HashMap<String, usize>,
    hidden: HashSet<String>,
    /// What the scan of the library could see (`complete` on the phone, per track here).
    reach: Arc<lj_core::ScanReach>,
    library_known: bool,
    eligible: Vec<bool>,
    /// The eligible tracks themselves, in the library's order, shared with every press (the
    /// chooser's `library()`), made when the eligibility changes rather than on each press.
    eligible_tracks: Arc<[TrackDescriptor]>,
    exclusions: SmartExclusionState,
    /// They were read once in this run; until then they are looked for again before every plan.
    exclusions_known: bool,
    groups: Vec<Vec<String>>,
    groups_known: bool,
    personal_playlists: Vec<Vec<String>>,
    favourites: Vec<String>,
    settings: SmartSettings,
    /// The window has passed on its settings once.
    settings_told: bool,
    /// The engine has not been told of the library since it changed.
    unsynced: bool,
    signature: Vec<(String, u64, Option<std::time::SystemTime>)>,
    loaded_at: Option<Instant>,
    analysis_running: bool,
    last_label: Option<QueueLabel>,
    /// The text encoder search by meaning runs, once looked for (`None` inside when the models
    /// have none of this index's version).
    text_encoder: Option<Option<Arc<TextEncoder>>>,
    /// SMART's impression log, the name of the SMART queue being served there and how many plans
    /// it has had (`queueId`, `plansInQueue`).
    smart_log: Option<Arc<SmartLogRecorder>>,
    log_queue: String,
    log_plans: i32,
    /// The hearts last seen (the first list is the baseline: it records nothing).
    hearts_seen: Option<Vec<String>>,
}

impl Worker {
    fn new(config: ServiceConfig, shared: Arc<Shared>, seeds: Arc<Seeds>) -> Worker {
        let mut worker = Worker {
            data_dir: config.data_dir,
            models_dir: config.models_dir,
            history: config.history,
            on_status: config.on_status,
            clock: config.clock.unwrap_or_else(|| Arc::new(now_ms)),
            zone: config.zone,
            shared,
            seeds,
            planned_unheard: None,
            own_rows: false,
            player: None,
            engine: None,
            chooser: EngineNextTrackChooser::new(),
            last_planned: None,
            continuations: Continuations::default(),
            personal: None,
            tracks: Arc::from(Vec::new()),
            all: Arc::from(Vec::new()),
            by_id: HashMap::new(),
            hidden: HashSet::new(),
            reach: Arc::new(lj_core::ScanReach::nowhere()),
            library_known: false,
            eligible: Vec::new(),
            eligible_tracks: Arc::from(Vec::new()),
            exclusions: SmartExclusionState::default(),
            exclusions_known: false,
            groups: Vec::new(),
            groups_known: false,
            personal_playlists: Vec::new(),
            favourites: Vec::new(),
            settings: config.settings,
            settings_told: false,
            unsynced: false,
            signature: Vec::new(),
            loaded_at: None,
            analysis_running: false,
            last_label: None,
            text_encoder: None,
            smart_log: config.smart_log,
            log_queue: String::new(),
            log_plans: 0,
            hearts_seen: None,
        };
        worker.read_exclusions();
        worker
    }

    /// Reads the exclusions; a file that cannot be read keeps those held, and is read again
    /// before the next song is chosen.
    fn read_exclusions(&mut self) {
        let file = self
            .data_dir
            .join(lj_history::files::names::SMART_EXCLUSIONS);
        match SmartExclusions::new(LinesFile::new(file)).load() {
            Ok(read) => {
                self.exclusions = read;
                self.exclusions_known = true;
            }
            Err(e) => {
                self.exclusions_known = false;
                eprintln!("[smart] the exclusions could not be read: {e}");
            }
        }
    }

    /// Exclusions the last read of which failed are read before a song is chosen, if they can be
    /// now.
    fn retry_exclusions(&mut self) {
        if self.exclusions_known {
            return;
        }
        self.read_exclusions();
        if self.exclusions_known && self.library_known {
            self.compute_eligible();
            self.publish_eligible();
        }
    }

    fn run(mut self, rx: &Receiver<Input>) {
        while let Ok(input) = rx.recv() {
            if !self.handle(input) {
                return;
            }
            // Inputs that came together are taken together; then, with nothing waiting, the
            // engine catches up (reads new rows, warms the next press's snapshot).
            let mut stop = false;
            while let Ok(input) = rx.try_recv() {
                if !self.handle(input) {
                    stop = true;
                    break;
                }
            }
            if stop {
                return;
            }
            self.catch_up();
        }
    }

    /// Handles one input; false ends the thread.
    fn handle(&mut self, input: Input) -> bool {
        self.seeds.taking(&input);
        match input {
            Input::Shutdown => return false,
            Input::Connect(player) => {
                self.player = Some(player);
                if self.library_known {
                    self.publish_eligible();
                }
            }
            // The player asks again only once it no longer takes the answer before.
            Input::Request(_) if self.seeds.given_up() => {}
            Input::Request(r) => {
                let answer = self.answer(&r);
                if let Some(p) = &self.player {
                    let _ = p.send(Command::SmartAnswer(answer));
                }
            }
            Input::Fit { outgoing, incoming } => {
                let fit = self.transition_fit(&outgoing, &incoming);
                self.tell(Command::TransitionFit {
                    outgoing,
                    incoming,
                    fit,
                });
            }
            Input::Plan {
                seed,
                length,
                reply,
            } => {
                let _ = reply.send(self.plan_queue(&seed, length));
            }
            Input::Habits(reply) => {
                if self.library_known && self.settings.enabled {
                    self.ensure_engine();
                }
                let model = match (&self.history, self.personal.as_mut()) {
                    (Some(history), Some(cache)) if self.settings.enabled => cache
                        .model(history, &self.eligible_tracks, true)
                        .unwrap_or_else(|e| {
                            eprintln!("[smart] the habits could not be read: {e}");
                            None
                        }),
                    _ => None,
                };
                let _ = reply.send(model);
            }
            Input::Semantic {
                query,
                limit,
                reply,
            } => {
                let _ = reply.send(self.semantic_search(&query, limit));
            }
            Input::Library {
                tracks,
                hidden,
                reach,
            } => {
                let all = tracks.iter().map(smart_descriptor).collect();
                self.set_library(tracks, all, hidden, reach);
            }
            Input::Descriptors {
                tracks,
                hidden,
                reach,
            } => self.set_library(Arc::from(Vec::new()), tracks, hidden, reach),
            Input::ExclusionsChanged => {
                self.read_exclusions();
                if self.library_known {
                    self.compute_eligible();
                    self.publish_eligible();
                }
            }
            Input::Playlists(playlists) => {
                self.personal_playlists = smart_personal_playlists(&playlists)
                    .into_iter()
                    .map(|p| p.into_iter().map(|id| id.0.to_string()).collect())
                    .collect();
                let groups: Vec<Vec<String>> = smart_companion_memberships(&playlists)
                    .into_iter()
                    .map(|p| p.into_iter().map(|id| id.0.to_string()).collect())
                    .collect();
                // A change of the marked playlists after the first replans the SMART rows ahead
                // (`shouldInvalidateSmartFuture`, AppPageModels.kt).
                let replan = self.groups_known && groups != self.groups;
                self.groups = groups;
                self.groups_known = true;
                if replan {
                    self.tell(Command::InvalidateSmartFuture);
                }
            }
            Input::Favourites(ids) => {
                self.log_hearts(&ids);
                self.favourites = ids;
            }
            Input::Settings(settings) => {
                let variety_changed = settings.artist_variety != self.settings.artist_variety;
                self.settings = settings;
                if !settings.enabled {
                    // Read again for the next search by meaning.
                    self.text_encoder = None;
                }
                if !settings.enabled && self.engine.is_some() {
                    // A plain player holds no SMART: the tables, the snapshot and the knowledge
                    // pack go (some 47 MB at 3,000 tracks); switched on, they are read again.
                    self.engine = None;
                    self.personal = None;
                    self.signature = Vec::new();
                    self.loaded_at = None;
                    lj_smart::text::artist_sets::forget_normalized();
                    self.update_status();
                }
                if let Some(e) = self.engine.as_mut() {
                    e.set_artist_run_penalty(penalty_of(settings.artist_variety));
                }
                // The SMART rows ahead follow a new level at once (`ArtistVarietyApplier`), but not
                // the level the window starts with.
                let first = !self.settings_told;
                self.settings_told = true;
                if variety_changed && !first {
                    self.tell(Command::InvalidateSmartFuture);
                }
            }
            Input::AnalysisRunning(running) => {
                self.analysis_running = running;
                self.own_rows = false;
            }
            Input::SeedReady(id) => {
                // The queue planned without it is planned again, if it is still that one: the
                // rows ahead only (`invalidateSmartFuture`), and only while the song they were
                // planned from plays or is still ahead.
                if self.settings.enabled && self.planned_unheard.as_ref() == Some(&id) {
                    self.planned_unheard = None;
                    self.chooser = EngineNextTrackChooser::new();
                    self.tell(Command::ReplanSmartFrom(TrackId(id)));
                }
            }
            Input::AnalysisCleared => {
                // As switching SMART off drops it: read again from the emptied stores at the
                // next catch-up; the cached plan goes with the analysis it came from.
                self.engine = None;
                self.personal = None;
                self.signature = Vec::new();
                self.loaded_at = None;
                self.chooser = EngineNextTrackChooser::new();
                self.seeds.forget();
                self.planned_unheard = None;
                self.own_rows = false;
                self.update_status();
            }
        }
        true
    }

    /// Hearts given and taken back go to the impression log, by content hash
    /// (`launchFavoriteRecorder`); the first list seen is the baseline.
    fn log_hearts(&mut self, ids: &[String]) {
        let before = self.hearts_seen.replace(ids.to_vec());
        let (Some(log), Some(before)) = (self.smart_log.as_ref(), before) else {
            return;
        };
        let (added, removed) = favourite_changes(&before, ids);
        let key = |id: &String| {
            self.by_id
                .get(id)
                .map(|&i| content_hash(&content_key(&self.all[i])))
                .unwrap_or_default()
        };
        let added: Vec<String> = added.iter().map(key).collect();
        let removed: Vec<String> = removed.iter().map(key).collect();
        log.favourites_changed(&added, &removed, (self.clock)());
    }

    /// A new plan of `ids` from `seed` goes to the impression log (EngineNextTrackChooser.kt:157):
    /// a new queue when nothing preceded the seed.
    fn log_plan(
        &mut self,
        seed: &TrackDescriptor,
        recent: &[String],
        candidates: &[&TrackDescriptor],
        ids: &[String],
    ) {
        let Some(log) = self.smart_log.clone() else {
            return;
        };
        let now = (self.clock)();
        if recent.is_empty() || self.log_queue.is_empty() {
            let seed_hash = content_hash(&content_key(seed));
            self.log_queue = format!("{}.c.{now}", &seed_hash[..12]);
            self.log_plans = 0;
        } else {
            self.log_plans += 1;
        }
        let wanted: HashSet<&str> = ids.iter().map(String::as_str).collect();
        let keys: HashMap<&str, String> = candidates
            .iter()
            .filter(|t| wanted.contains(t.id.as_str()))
            .map(|t| (t.id.as_str(), content_hash(&content_key(t))))
            .collect();
        let rows: Vec<SmartPlanRow> = ids
            .iter()
            .map(|id| SmartPlanRow {
                track_id: lj_history::types::TrackId::new(id),
                track_key: keys.get(id.as_str()).cloned().unwrap_or_default(),
                score: f64::NAN,
                probability: 1.0,
                tie: false,
                source: "chain".into(),
            })
            .collect();
        log.planned(
            &self.log_queue,
            self.log_plans,
            recent.len() as i32,
            "chain",
            &rows,
            now,
        );
    }

    fn tell(&self, command: Command) {
        if let Some(p) = &self.player {
            let _ = p.send(command);
        }
    }

    fn set_library(
        &mut self,
        tracks: Arc<[lj_core::Track]>,
        all: Vec<TrackDescriptor>,
        hidden: HashSet<String>,
        reach: Arc<lj_core::ScanReach>,
    ) {
        self.all = all.into();
        self.by_id = self
            .all
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id.clone(), i))
            .collect();
        self.tracks = tracks;
        self.hidden = hidden;
        self.reach = reach;
        self.library_known = true;
        self.unsynced = true;
        if !self.exclusions_known {
            self.read_exclusions();
        }
        self.compute_eligible();
        self.publish_eligible();
    }

    /// The library less hidden tracks and what SMART must not suggest (`hidesFromSmart`: the
    /// excluded tracks, and the excluded artists by the engine's artist keys and credit segments
    /// when the engine is built, else by the credit as shown).
    fn compute_eligible(&mut self) {
        let names: Vec<&str> = self.exclusions.artists.iter().map(String::as_str).collect();
        let text = self.engine.as_ref().map(SmartEngine::text);
        let by_artist = text.as_ref().map(|t| t.artist_exclusion(&names));
        let excluded_ids = &self.exclusions.track_ids;
        self.eligible = self
            .all
            .iter()
            .map(|t| {
                if self.hidden.contains(&t.id)
                    || excluded_ids.contains(&lj_history::types::TrackId::new(&t.id))
                {
                    return false;
                }
                if names.is_empty() {
                    return true;
                }
                match &by_artist {
                    Some(e) => !e.hides(t),
                    None => !self.exclusions.excludes_artist(t.artist.as_deref()),
                }
            })
            .collect();
        // Name by name for the few tracks an artist hides, so "recommend again" lifts them all.
        let one_by_one: Vec<_> = (text.as_ref().filter(|_| !names.is_empty()))
            .map(|t| names.iter().map(|n| t.artist_exclusion(&[*n])).collect())
            .unwrap_or_default();
        let mut hiding: HashMap<String, Vec<String>> = HashMap::new();
        for (t, _) in (self.all.iter().zip(&self.eligible))
            .filter(|(t, e)| !names.is_empty() && !**e && !self.hidden.contains(&t.id))
        {
            let credit = t.artist.as_deref().map_or("", str::trim);
            let by: Vec<String> = (names.iter().enumerate())
                .filter(|(i, n)| match one_by_one.get(*i) {
                    Some(e) => e.hides(t),
                    None => lj_history::smart_exclusions::is_same_name(n, credit),
                })
                .map(|(_, n)| n.to_string())
                .collect();
            if !by.is_empty() {
                hiding.insert(t.id.clone(), by);
            }
        }
        *(self.shared.hiding_artists.lock()).unwrap_or_else(PoisonError::into_inner) = hiding;
        let not_recommended: HashSet<String> = self
            .all
            .iter()
            .zip(&self.eligible)
            .filter(|(t, e)| !**e && !self.hidden.contains(&t.id))
            .map(|(t, _)| t.id.clone())
            .collect();
        {
            let mut n = self
                .shared
                .not_recommended
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if *n.1 != not_recommended {
                *n = (n.0 + 1, Arc::new(not_recommended));
            }
        }
        // Usually every track is eligible: the library itself is shared, not copied.
        self.eligible_tracks = if self.eligible.iter().all(|e| *e) {
            Arc::clone(&self.all)
        } else {
            self.all
                .iter()
                .zip(&self.eligible)
                .filter(|(_, e)| **e)
                .map(|(t, _)| t.clone())
                .collect()
        };
        self.update_status();
    }

    fn publish_eligible(&self) {
        let ids: HashSet<TrackId> = self
            .all
            .iter()
            .zip(&self.eligible)
            .filter(|(_, e)| **e)
            .map(|(t, _)| TrackId(t.id.clone()))
            .collect();
        self.tell(Command::SetSmartLibrary(Arc::new(ids)));
    }

    /// Builds the engine over the stored analysis, once.
    fn ensure_engine(&mut self) {
        if self.engine.is_some() {
            return;
        }
        let _sk = lj_smart::stage::t("knowledge load");
        let knowledge = self
            .models_dir
            .as_deref()
            .and_then(load_knowledge)
            .map(Arc::new);
        drop(_sk);
        let stores = lj_analysis::library::Stores::in_dir(&self.data_dir);
        let engine_stores = EngineStores {
            audio: stores.audio,
            text: Some(stores.text),
            energy: Some(stores.energy),
            sem_text: Some(stores.sem_text),
        };
        let config = SmartEngineConfig::production(self.settings.artist_variety);
        let signature = stores_signature(&self.data_dir);
        let mut engine = SmartEngine::new(
            config,
            engine_stores,
            Box::new(AnalysedElsewhere(Arc::clone(&self.seeds))),
            None,
            knowledge,
        );
        engine.initialize();
        let text = engine.text();
        let artist_keys_of: ArtistKeysOf = Box::new(move |t| Ok(text.artist_keys_of(t)));
        let offset: Arc<dyn LocalOffset> = match &self.zone {
            Some(z) => Arc::clone(z),
            None => {
                let zone = lj_platform::LocalZone::system();
                Arc::new(move |ms: i64| zone.offset_ms(ms))
            }
        };
        let clock = Arc::clone(&self.clock);
        self.personal = Some(PersonalModelCache::new(
            artist_keys_of,
            Box::new(device_local_day(offset)),
            Box::new(move || clock()),
        ));
        self.engine = Some(engine);
        self.signature = signature;
        self.loaded_at = Some(Instant::now());
        self.unsynced = true;
        // The artist exclusions match by the engine's keys from now on.
        if !self.exclusions.artists.is_empty() {
            self.compute_eligible();
            self.publish_eligible();
        }
    }

    /// Reads the stored analysis again when it changed: at once once the analysis has stopped,
    /// at most every [`RELOAD_EVERY`] while it runs, or when the change is one song's rows SMART
    /// was given already: a reload drops the snapshot the queue is planned with.
    fn reload_if_changed(&mut self) {
        let Some(engine) = self.engine.as_mut() else {
            return;
        };
        if (self.analysis_running || self.own_rows)
            && self.loaded_at.is_some_and(|at| at.elapsed() < RELOAD_EVERY)
        {
            return;
        }
        let signature = stores_signature(&self.data_dir);
        if signature == self.signature {
            return;
        }
        engine.reload_stored_rows();
        self.own_rows = false;
        self.signature = signature;
        self.loaded_at = Some(Instant::now());
        self.unsynced = true;
    }

    /// Tells the engine of the library (`synchronizeLibrary`).
    fn sync(&mut self) {
        if !self.unsynced || !self.library_known {
            return;
        }
        let Some(engine) = self.engine.as_mut() else {
            return;
        };
        // Lent, not copied: the engine keeps its own copy of each track it did not know.
        let visible: Vec<&TrackDescriptor> = self
            .all
            .iter()
            .filter(|t| !self.hidden.contains(&t.id))
            .collect();
        let reach = &self.reach;
        engine.synchronize_library_vouched(&visible, &|id| reach.vouches_gone(id), &self.hidden);
        self.unsynced = false;
        self.update_status();
    }

    /// With nothing waiting: the engine reads what changed and builds the next press's snapshot
    /// (`warmSmart`), so a press finds it ready.
    fn catch_up(&mut self) {
        if !self.library_known || !self.settings.enabled {
            return;
        }
        let _st = lj_smart::stage::t("catch_up total");
        self.ensure_engine();
        self.reload_if_changed();
        self.sync();
        if let Some(e) = self.engine.as_mut() {
            let _s = lj_smart::stage::t("warm_smart");
            e.warm_smart();
        }
    }

    /// The engine's fit of a seam (`transitionFit`), in the player's terms; `None` with SMART off
    /// (a plain player holds no SMART), or for a pair the engine cannot read.
    fn transition_fit(&mut self, outgoing: &TrackId, incoming: &TrackId) -> Option<TransitionFit> {
        if !self.settings.enabled {
            return None;
        }
        self.ensure_engine();
        self.sync();
        let fit = self
            .engine
            .as_mut()?
            .transition_fit(&outgoing.0, &incoming.0)?;
        Some(TransitionFit {
            closeness: fit.closeness,
            energy_gap: fit.energy_gap,
        })
    }

    /// The next plan is of `seed` over `candidates` other tracks. Its sound is asked for only
    /// when the plan would use it: below the engine's least number of sound rows the phone
    /// analyses the seed and plans from the tags all the same.
    fn offer_seed(&self, seed: &str, candidates: usize, waiter: Waiter) {
        let track = (self.by_id.get(seed))
            .and_then(|&i| self.tracks.get(i))
            .filter(|_| {
                let rows = self.engine.as_ref().map_or(0, |e| e.loaded_rows().0);
                rows + 1 >= required_audio_corpus(candidates + 1)
            });
        self.seeds.offer(track.cloned(), waiter);
    }

    /// The store holds, or soon will, the rows a plan was just given: nothing to read again.
    fn note_adopted(&mut self) {
        if self.seeds.adopted() && !self.analysis_running {
            self.own_rows = true;
            self.loaded_at = Some(Instant::now());
        }
    }

    /// What became of the last answer from the plan: served, or given back to the plan when the
    /// queue had changed and did not take it. The impression log needs no word of a last answer
    /// no request follows: a track that plays counts as served there.
    fn settle_last_planned(&mut self, taken: Option<u64>) {
        let Some((token, id)) = self.last_planned.take() else {
            return;
        };
        if taken != Some(token) {
            self.chooser.declined(&id);
        } else if let Some(log) = &self.smart_log {
            log.served(&lj_history::types::TrackId::new(&id));
        }
    }

    fn answer(&mut self, r: &SmartRequest) -> SmartAnswer {
        self.settle_last_planned(r.taken);
        if !self.settings.enabled {
            return SmartAnswer::nothing(r.token);
        }
        self.retry_exclusions();
        // New stored rows are read after the answer (`catch_up`), never before it: a press does
        // not wait for a reload.
        let _st = lj_smart::stage::t("press");
        self.ensure_engine();
        self.sync();
        let _sc = lj_smart::stage::t("candidates");
        let seed = match self.by_id.get(&r.seed.id.0) {
            Some(&i) => self.all[i].clone(),
            None => descriptor_of_row(&r.seed),
        };
        // The queued and removed ids by their text: the same membership as asking the request's
        // sets, without a new id per library track.
        let unwanted: HashSet<&str> = r
            .queued
            .iter()
            .chain(&r.removed)
            .map(|id| id.0.as_str())
            .collect();
        let wanted = |id: &str| !unwanted.contains(id) && !is_temporary_track_id(id);
        // The library's descriptors are lent to the plan, not copied: shared handles keep them
        // while `self` is borrowed again below.
        let all = Arc::clone(&self.all);
        let eligible_tracks = Arc::clone(&self.eligible_tracks);
        // Tracks of a pool the library does not know, made here and lent like the rest.
        let mut unknown: Vec<TrackDescriptor> = Vec::new();
        // `smartTopUpCandidates(smartCandidatePool(...))`.
        let candidates: Vec<&TrackDescriptor> = match &r.pool {
            None => {
                let mut c = Vec::with_capacity(eligible_tracks.len());
                c.extend(eligible_tracks.iter().filter(|t| wanted(&t.id)));
                c
            }
            Some(pool) => {
                let mut seen = HashSet::new();
                let picked: Vec<Option<usize>> = pool
                    .iter()
                    .filter(|row| seen.insert(row.id.clone()) && wanted(&row.id.0))
                    .map(|row| match self.by_id.get(&row.id.0) {
                        Some(&i) => Some(i),
                        None => {
                            unknown.push(descriptor_of_row(row));
                            None
                        }
                    })
                    .collect();
                let mut made = unknown.iter();
                picked
                    .into_iter()
                    .map(|p| match p {
                        Some(i) => &all[i],
                        None => made.next().expect("one made per unknown row"),
                    })
                    .collect()
            }
        };
        drop(_sc);
        if candidates.is_empty() {
            return SmartAnswer::nothing(r.token);
        }
        self.offer_seed(&seed.id, candidates.len(), Waiter::Queue);
        let recent: Vec<String> = r.recent_ids.iter().map(|id| id.0.clone()).collect();
        let Some(engine) = self.engine.as_mut() else {
            return SmartAnswer::nothing(r.token);
        };
        let mut inputs = Inputs {
            groups: &self.groups,
            learn: self.settings.learn_from_habits,
            eligible: &self.eligible_tracks,
            personal: &mut self.personal,
            history: self.history.as_deref(),
            favourites: &self.favourites,
            personal_playlists: &self.personal_playlists,
            now_ms: (self.clock)(),
        };
        let mut planner = Labelled {
            engine,
            label: None,
            planned: None,
        };
        let choice = self
            .chooser
            .choose(&mut planner, &mut inputs, &seed, &recent, &candidates);
        let Labelled { label, planned, .. } = planner;
        self.note_adopted();
        if self.seeds.given_up() {
            if planned.is_some() {
                // Planned for nobody, perhaps without the seed's sound: not to be served later.
                self.chooser = EngineNextTrackChooser::new();
            } else if let Some(choice) = &choice {
                self.chooser.declined(&choice.track.id);
            }
            return SmartAnswer::nothing(r.token);
        }
        if let Some(label) = label {
            self.last_label = Some(label);
            self.planned_unheard =
                (label == QueueLabel::MetadataSeedUnanalysed).then(|| seed.id.clone());
            self.update_status();
        }
        if let Some(ids) = planned {
            self.log_plan(&seed, &recent, &candidates, &ids);
        }
        if let Some(choice) = choice {
            self.last_planned = Some((r.token, choice.track.id.clone()));
            return SmartAnswer {
                token: r.token,
                track: Some(self.playback_track(&choice.track.id, r)),
                plan_position: Some(choice.plan_position as i32),
                personal_changed: Some(self.chooser.personal_changed().contains(&choice.track.id)),
                continuation: false,
            };
        }
        if !r.may_continue {
            return SmartAnswer::nothing(r.token);
        }
        let last_played: HashMap<String, i64> = self
            .history
            .as_ref()
            .and_then(|h| h.stats().ok())
            .map(|stats| {
                stats
                    .iter()
                    .map(|(id, s)| (id.as_str().to_string(), s.last_played_at_ms))
                    .collect()
            })
            .unwrap_or_default();
        match self.continuations.next(&candidates, &last_played) {
            Some(t) => SmartAnswer {
                token: r.token,
                track: Some(self.playback_track(&t.id, r)),
                plan_position: None,
                personal_changed: None,
                continuation: true,
            },
            None => SmartAnswer::nothing(r.token),
        }
    }

    /// `smartQueue(seed, library, length, smartHistoryFor(history, seed), companionGroups)`.
    /// `semanticSearch(query, limit)`: nothing with SMART off, for a blank query or a limit of
    /// zero, before the engine is ready or without the text encoder; else the nearest rows of the
    /// trusted text index to the trimmed query's vector, the tracks the library does not show
    /// left out.
    fn semantic_search(&mut self, query: &str, limit: usize) -> SemanticAnswer {
        let mut answer = SemanticAnswer::default();
        if !self.settings.enabled || limit == 0 || lj_search::meaning::is_blank(query) {
            return answer;
        }
        self.ensure_engine();
        // Unlike a press, a search is not hurried: rows written since are read first, for it may
        // be asked just because the analysis has ended.
        self.reload_if_changed();
        self.sync();
        if !self.engine.as_ref().is_some_and(SmartEngine::is_ready) {
            return answer;
        }
        let Some(encoder) = self.text_encoder() else {
            return answer;
        };
        let started = Instant::now();
        let vector = lj_search::meaning::encode_query(&encoder, query);
        answer.encode = started.elapsed();
        let (Some(vector), Some(engine)) = (vector, self.engine.as_ref()) else {
            return answer;
        };
        let started = Instant::now();
        answer.candidates =
            lj_search::meaning::nearest(engine.text_index(), &vector, limit, engine.not_shown());
        answer.nearest = started.elapsed();
        answer
    }

    /// The text encoder of the shipped models, read once; `None` when its version is not the
    /// stored text index's (as the analysis decides).
    fn text_encoder(&mut self) -> Option<Arc<TextEncoder>> {
        if self.text_encoder.is_none() {
            let loaded = self.models_dir.as_deref().and_then(|dir| {
                let version =
                    std::fs::read_to_string(dir.join(lj_analysis::assets::TEXT_ENCODER_VERSION))
                        .ok()?;
                if version.trim() != lj_analysis::text::TEXT_INDEX_VERSION {
                    return None;
                }
                let model = std::fs::read(dir.join(lj_analysis::assets::TEXT_MODEL)).ok()?;
                let vocab =
                    std::fs::read_to_string(dir.join(lj_analysis::assets::TEXT_VOCAB)).ok()?;
                match TextEncoder::new(&model, &vocab) {
                    Ok(e) => Some(Arc::new(e)),
                    Err(e) => {
                        eprintln!("[smart] the text encoder could not be loaded: {e}");
                        None
                    }
                }
            });
            self.text_encoder = Some(loaded);
        }
        self.text_encoder.clone().flatten()
    }

    fn plan_queue(&mut self, seed: &str, length: i32) -> Option<PlannedQueue> {
        if !self.settings.enabled || length <= 0 {
            return None;
        }
        self.retry_exclusions();
        let _st = lj_smart::stage::t("planned start");
        self.ensure_engine();
        self.sync();
        let seed = self.all.get(*self.by_id.get(seed)?)?.clone();
        let id = lj_history::types::TrackId::new(&seed.id);
        let now = (self.clock)();
        let history = match self.history.as_deref() {
            Some(h) => smart_history_for(h, &id, now).unwrap_or_else(|e| {
                eprintln!("[smart] the history could not be read: {e}");
                smart_history_from_recent(&[], &id, now)
            }),
            None => smart_history_from_recent(&[], &id, now),
        };
        self.offer_seed(&seed.id, self.eligible_tracks.len(), Waiter::Start);
        let engine = self.engine.as_mut()?;
        let plan = engine.smart_queue(&seed, &self.eligible_tracks, length, &history, &self.groups);
        if let Some(line) = plan.second_log_line() {
            eprintln!("[smart] {line}");
        }
        self.note_adopted();
        self.last_label = Some(plan.label);
        self.update_status();
        let mut positions = HashMap::with_capacity(plan.ids.len());
        for (i, id) in plan.ids.iter().enumerate() {
            positions.insert(TrackId(id.clone()), i as i32 + 1);
        }
        let tracks = plan
            .ids
            .iter()
            .filter(|id| self.by_id.contains_key(id.as_str()))
            .map(|id| self.library_track(id))
            .collect();
        Some(PlannedQueue {
            tracks,
            positions,
            label: Some(plan.label),
        })
    }

    /// A library track as the player queues it.
    fn library_track(&self, id: &str) -> PlaybackTrack {
        match self.by_id.get(id) {
            Some(&i) => match self.tracks.get(i) {
                Some(t) => PlaybackTrack::from(t),
                None => row_of_descriptor(&self.all[i]),
            },
            None => PlaybackTrack::new(TrackId(id.to_string())),
        }
    }

    /// The chosen track as the player queues it: the library's track, else the pool's row.
    fn playback_track(&self, id: &str, r: &SmartRequest) -> PlaybackTrack {
        if self.by_id.contains_key(id) {
            return self.library_track(id);
        }
        r.pool
            .as_ref()
            .and_then(|p| p.iter().find(|t| t.id.0 == id).cloned())
            .unwrap_or_else(|| PlaybackTrack::new(TrackId(id.to_string())))
    }

    fn update_status(&self) {
        let status = SmartStatus {
            loaded: self.engine.is_some(),
            audio_rows: self.engine.as_ref().map_or(0, |e| e.loaded_rows().0),
            text_rows: self.engine.as_ref().map_or(0, |e| e.loaded_rows().1),
            engine_b_rows: self.engine.as_ref().and_then(|e| e.loaded_rows().2),
            engine_b: self.engine.as_ref().is_some_and(|e| e.snapshot_engine_b()),
            library: self.all.len(),
            eligible: self.eligible.iter().filter(|e| **e).count(),
            last_label: self.last_label,
        };
        let mut s = self
            .shared
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *s != status {
            *s = status;
            drop(s);
            self.shared.revision.fetch_add(1, Ordering::AcqRel);
            if let Some(f) = &self.on_status {
                f();
            }
        }
    }
}

/// A queue row of a library given as descriptors.
fn row_of_descriptor(t: &TrackDescriptor) -> PlaybackTrack {
    PlaybackTrack {
        title: t.title.clone(),
        artist: t.artist.clone(),
        album: t.album.clone(),
        album_artist: t.album_artist.clone(),
        genre: t.genre.clone(),
        year: t.year,
        duration_ms: t.duration_ms,
        audio_uri: t.audio_uri.clone(),
        track_number: t.track_number,
        disc_number: t.disc_number,
        ..PlaybackTrack::new(TrackId(t.id.clone()))
    }
}

/// The artist-run penalty of an artist-variety level (`ARTIST_VARIETY_PENALTIES`).
fn penalty_of(level: i32) -> f32 {
    ARTIST_VARIETY_PENALTIES
        [lj_smart::chain::engine_config::sanitize_artist_variety(level) as usize]
}
