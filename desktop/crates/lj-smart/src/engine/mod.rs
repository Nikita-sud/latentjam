// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The planning half of `DefaultSimilarityEngine.kt` (core/smart, `smart`): restoring the stored
//! rows (`initialize`), reconciling them with the library (`synchronizeLibrary`), the press
//! snapshot and its caches (`snapshotFor`), and the queue itself (`smartQueue` /
//! `continueSmartQueue` → `planQueue` → `planAudioQueue` → `SmartChain.build` →
//! `JourneySequencer.order` → `rememberWalk`), with Engine B's activation, the walk cache, the
//! metadata fallback and its labels.
//!
//! The engine reads its rows through [`IndexStore`]s (the Kotlin `IndexStore`s) and asks an
//! [`EmbeddingBackend`] only for a seed without an audio row. Not ported here: indexing the
//! library (`indexLibrary`, `stageLibraryIndex`, energy passes, saving snapshots), the semantic
//! head (`classify`; the energies come from the stored pass as in a relaunched app), the learned
//! scorer, the background hub job (a hub penalty is computed inline for the snapshot's own rows
//! and kept, as `hubPenaltyFor` does), iOS container moves and the restore retries.
//!
//! [`chooser`] ports `EngineNextTrackChooser.kt`.

pub mod chooser;

use std::borrow::Borrow;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use lj_analysis::identity::{
    audio_failure_identity, audio_vector_identity, semantic_text_vector_identity,
    text_vector_identity, IdentityDigests,
};
use lj_analysis::index::VectorTable;
use lj_analysis::store::IndexStore;
use lj_analysis::text::metadata_string;
use lj_history::types::TrackId;
use lj_playback::random::{shuffle, KotlinRandom};

use crate::chain::engine_types::EngineError;
use crate::chain::metadata_fallback::{self, TextRows};
use crate::chain::rerank::{COMPANION_POINTS, JUDGED_WEIGHTS, SOUND_FLOOR};
use crate::chain::smart_chain::{
    ChainResult, ChainWalk, EngineTuning, PickTrace, SmartChain, CANDIDATE_WIDTH, WALK_WINDOW,
};
use crate::chain::transition_fit::{
    closeness_percentile, energy_gap, interquartile_range, transition_cosine, TransitionFit,
    TRANSITION_SAMPLE_SIZE,
};
use crate::chain::{
    ChainSnapshot, ChainTuning, CompanionMembership, CompanionWeights, JourneySequencer,
    SmartEngineConfig, ThemePool,
};
use crate::personal::term::{PersonalInputs, PersonalTerm};
use crate::snapshot::engine::{build_press_snapshot, snapshot_rows, HubCache, PressInputs};
use crate::snapshot::{AudioRow, Portable, SmartTrack, AUDIO_DIM, TEXT_DIM};
use crate::text::metadata::{TrackMeta, TrackMetaFields};
use crate::text::queue_classes::QueueClasses;
use crate::text::{AlbumGuess, EngineText, SmartKnowledge};
use crate::types::{SmartHistoryEvent, TrackDescriptor};

/// `TEXT_INDEX_VERSION`: the trusted text rows' store version.
pub const TEXT_INDEX_VERSION: &str = lj_analysis::text::TEXT_INDEX_VERSION;
/// `TRANSITION_SAMPLE_SEED` (DefaultSimilarityEngine.kt): the seed of the transition sample's
/// shuffle.
const TRANSITION_SAMPLE_SEED: i32 = 25;
/// `MIN_AUDIO_CORPUS`: the warm-up requirement's ceiling.
pub const MIN_AUDIO_CORPUS: usize = 64;
/// `MIN_AUDIO_CORPUS_FLOOR`: below this the metadata queue is the more honest one.
pub const MIN_AUDIO_CORPUS_FLOOR: usize = 24;
/// `WALKS_KEPT`: continuation walks kept for top-ups.
pub const WALKS_KEPT: usize = 4;
/// `TEXT_ENCODE_CACHE`: text-encoder outputs kept by input string.
pub const TEXT_ENCODE_CACHE: usize = 64;

/// `SEM_TEXT_INDEX_VERSION`: Engine B's artist-free rows' store version.
pub fn sem_text_index_version() -> String {
    format!("{TEXT_INDEX_VERSION}-b")
}

/// `energyVersion(encoder)`: the stored energy pass's version for an audio encoder.
pub fn energy_version(encoder: &str) -> String {
    format!("semantic-energy-v1-{encoder}")
}

/// `requiredAudioCorpus(librarySize)`: audio rows a library needs before SMART plans on audio.
pub fn required_audio_corpus(library_size: usize) -> usize {
    let coverage_target = (library_size * 4).div_ceil(5);
    MIN_AUDIO_CORPUS_FLOOR
        .max(coverage_target)
        .min(MIN_AUDIO_CORPUS.min(library_size))
}

/// `EmbeddingBackend` as planning uses it: the audio encoder, asked only for a seed without a row.
pub trait EmbeddingBackend {
    /// `loadModel()`.
    fn load_model(&mut self) -> Result<(), EngineError>;
    /// `embed(descriptor)`: the track's raw audio vector.
    fn embed(&mut self, track: &TrackDescriptor) -> Result<Vec<f32>, EngineError>;
    /// The text rows made with the vector [`embed`](Self::embed) just gave (the trusted one,
    /// Engine B's), where the backend makes them: the desktop's engine has no text encoder.
    fn text_rows(&mut self) -> [Option<Vec<f32>>; 2] {
        [None, None]
    }
}

/// `TextEncoder`: the on-device metadata text encoder.
pub trait TextEncoder {
    /// `load()`: whether the encoder is usable.
    fn load(&mut self) -> bool;
    /// `encode(metadata)`: the vector of one metadata string, `None` when it cannot.
    fn encode(&mut self, metadata: &str) -> Option<Vec<f32>>;
}

/// The stores an engine restores from (`IndexStore`s of the Kotlin engine's bindings).
pub struct EngineStores {
    /// The audio rows (`store`).
    pub audio: Box<dyn IndexStore + Send>,
    /// The trusted text rows (`textStore`).
    pub text: Option<Box<dyn IndexStore + Send>>,
    /// The stored energy pass (`energyStore`).
    pub energy: Option<Box<dyn IndexStore + Send>>,
    /// Engine B's artist-free text rows (`semTextStore`).
    pub sem_text: Option<Box<dyn IndexStore + Send>>,
}

/// How the engine answered a call (the `SMART: queue=...` line it printed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QueueLabel {
    /// `audio-geometry`: the chain planned (or, when its plan came back empty, the fallback
    /// answered under this label, as in the Kotlin).
    AudioGeometry,
    /// `metadata`: the audio-corpus gate or a memory failure sent the call to the fallback.
    Metadata,
    /// `metadata-seed-unanalysed`: no line was printed and the seed's embed was tried (and
    /// failed), so the fallback answered.
    MetadataSeedUnanalysed,
    /// No line and no embed attempt (an engine that is not ready, a seed whose audio is known
    /// to fail).
    Unlabelled,
}

impl QueueLabel {
    /// The label as written in the logs.
    pub fn name(self) -> &'static str {
        match self {
            QueueLabel::AudioGeometry => "audio-geometry",
            QueueLabel::Metadata => "metadata",
            QueueLabel::MetadataSeedUnanalysed => "metadata-seed-unanalysed",
            QueueLabel::Unlabelled => "none",
        }
    }
}

/// What one `smartQueue` / `continueSmartQueue` call returned and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuePlan {
    /// The returned ids, in queue order.
    pub ids: Vec<String>,
    /// How it was planned.
    pub label: QueueLabel,
    /// `snapshotEngineB` after the call: whether the snapshot ran Engine B.
    pub engine_b: bool,
    /// The rows the personal term changed, as `onPersonalChanged` last reported them during the
    /// call; `None` when it never reported (no personal inputs, or nothing changed).
    pub personal_changed: Option<Vec<String>>,
    /// Embeds the call attempted for its seed.
    pub seed_embed_attempts: u32,
    /// The chain planned and came out empty, so the metadata queue was given under the audio
    /// label: the phone then prints a second line, [`EMPTY_AUDIO_PLAN_LINE`].
    pub audio_plan_empty: bool,
}

/// The line the phone prints after its `SMART: queue=audio-…` line when the audio plan came out
/// empty and the metadata queue is given instead (DefaultSimilarityEngine.kt, e459e9c9c).
pub const EMPTY_AUDIO_PLAN_LINE: &str = "SMART: queue=metadata, the audio plan came out empty";

impl QueuePlan {
    /// The phone's second `queue=` line for this call, when it prints one.
    pub fn second_log_line(&self) -> Option<&'static str> {
        self.audio_plan_empty.then_some(EMPTY_AUDIO_PLAN_LINE)
    }
}

/// One traced pick as `SmartTraceHook.line` writes it: the seed, the pick, its chain position
/// and every scored candidate's id and values, each rounded as the hook rounds
/// (`round(x * 10000f) / 10000f`, ties to even).
#[derive(Debug, Clone, PartialEq)]
pub struct TracedPick {
    /// `seed`.
    pub seed: String,
    /// `pick`.
    pub pick: String,
    /// `position`.
    pub position: usize,
    /// `candidates`: id and the score, the correction and the 12 `Rerank` features.
    pub candidates: Vec<(String, [f32; CANDIDATE_WIDTH - 1])>,
}

/// `round(x * 10000f) / 10000f` with `kotlin.math.round` (ties to even).
pub fn trace_round(x: f32) -> f32 {
    (x * 10000.0).round_ties_even() / 10000.0
}

/// `SmartTraceHook.line(snapshot, seed, t)` as a value.
pub fn traced_pick(snapshot: &ChainSnapshot, seed: &str, t: &PickTrace) -> TracedPick {
    let mut candidates = Vec::new();
    let mut c = 0;
    while c + CANDIDATE_WIDTH <= t.candidates.len() {
        let row = t.candidates[c] as usize;
        let id = snapshot.id(row).unwrap_or_default().to_string();
        let mut values = [0f32; CANDIDATE_WIDTH - 1];
        for k in 1..CANDIDATE_WIDTH {
            values[k - 1] = trace_round(t.candidates[c + k]);
        }
        candidates.push((id, values));
        c += CANDIDATE_WIDTH;
    }
    TracedPick {
        seed: seed.to_string(),
        pick: snapshot.id(t.row).unwrap_or_default().to_string(),
        position: t.position,
        candidates,
    }
}

/// Where traced picks go (`SmartTraceHook.sink`).
pub type TraceSink = Box<dyn FnMut(TracedPick)>;

/// `TrackTable`: the known tracks by id, in insertion order.
#[derive(Default)]
struct TrackTable {
    tracks: Vec<TrackDescriptor>,
    at: HashMap<String, usize>,
}

impl TrackTable {
    fn get(&self, id: &str) -> Option<&TrackDescriptor> {
        self.at.get(id).map(|&i| &self.tracks[i])
    }

    /// `set`: replaces in place, or appends.
    fn set(&mut self, track: &TrackDescriptor) {
        match self.at.get(&track.id) {
            Some(&i) => self.tracks[i] = track.clone(),
            None => {
                self.at.insert(track.id.clone(), self.tracks.len());
                self.tracks.push(track.clone());
            }
        }
    }

    fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.tracks.retain(|t| keep(&t.id));
        self.at = self
            .tracks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id.clone(), i))
            .collect();
    }
}

/// `SemTextCoverage`: how far Engine B's rows cover the shown known tracks at a revision.
#[derive(Clone, Copy)]
struct SemTextCoverage {
    revision: i64,
    expected: usize,
    current: usize,
}

impl SemTextCoverage {
    fn ready(&self, already_active: bool) -> bool {
        if self.expected == 0 {
            return true;
        }
        if already_active && self.current >= self.expected.min(MIN_AUDIO_CORPUS_FLOOR) {
            return true;
        }
        self.current * 5 >= self.expected * 4 && self.current >= self.expected.min(2)
    }
}

/// `SnapshotCache`.
struct SnapshotCache {
    revision: i64,
    snapshot: Arc<ChainSnapshot>,
    want_engine_b: bool,
    engine_b: bool,
    /// Built by [`SmartEngine::warm_smart`], with no history, and not used by a press yet.
    warm: bool,
}

/// `CachedWalk`.
#[derive(Clone)]
struct CachedWalk {
    walk: ChainWalk,
    order: Vec<String>,
    companion_groups: Vec<Vec<String>>,
    planned_at: usize,
}

/// `ResumedWalk`.
struct ResumedWalk {
    walk: ChainWalk,
    through: Vec<String>,
}

/// The text index as the fallback reads it.
struct TableRows<'a>(&'a VectorTable);

impl TextRows for TableRows<'_> {
    fn text_row(&self, id: &str) -> Option<Vec<f32>> {
        self.0.vector(id)
    }
}

/// `continuesSmartPlan(plannedBefore, queuedBefore)` (SimilarityEngine.kt): whether a queue's
/// tracks before its tail share any track with what a plan saw before its own picks.
pub fn continues_smart_plan(planned_before: &[String], queued_before: &[String]) -> bool {
    if planned_before.is_empty() || queued_before.is_empty() {
        return false;
    }
    let planned: HashSet<&String> = planned_before.iter().collect();
    queued_before.iter().any(|q| planned.contains(q))
}

/// The engine (`DefaultSimilarityEngine`) with its planning state.
pub struct SmartEngine {
    config: SmartEngineConfig,
    stores: EngineStores,
    backend: Box<dyn EmbeddingBackend>,
    text_encoder: Option<Box<dyn TextEncoder>>,
    text: Arc<EngineText>,
    knowledge: Option<Arc<SmartKnowledge>>,
    ready: bool,
    artist_run_penalty: f32,
    known: TrackTable,
    not_shown: HashSet<String>,
    index: VectorTable,
    audio_identities: IdentityDigests,
    audio_failures: IdentityDigests,
    text_index: VectorTable,
    text_identities: IdentityDigests,
    sem_text_index: Option<VectorTable>,
    sem_text_identities: IdentityDigests,
    sem_coverage: Option<SemTextCoverage>,
    snapshot_engine_b: bool,
    index_revision: i64,
    audio_revision: i64,
    snapshot_cache: Option<SnapshotCache>,
    hub_cache: Option<HubCache>,
    energies: HashMap<String, f32>,
    energy_identities: HashMap<String, String>,
    text_encoder_loaded: bool,
    audio_model_loaded: bool,
    text_encode_cache: Vec<(String, Vec<f32>)>,
    seed_timeouts: HashMap<String, String>,
    walks: Vec<(String, CachedWalk)>,
    trace: Option<TraceSink>,
    printed: Option<QueueLabel>,
    /// The audio plan of this call came out empty (the phone's second `queue=` line).
    audio_plan_empty: bool,
    embed_attempts: u32,
    /// `transitionSample`: the library tracks a seam is placed against, with the index revision,
    /// row count and hidden count it was drawn at.
    transition_sample: Option<(i64, usize, usize, Vec<String>)>,
}

impl SmartEngine {
    /// `DefaultSimilarityEngine(backend, index, store, config, ..., textEncoder, artistKnowledge,
    /// textIndex, textStore, energyStore, semTextStore)` with the production row stores: audio and
    /// Engine B rows kept as halves, text rows as floats.
    pub fn new(
        config: SmartEngineConfig,
        stores: EngineStores,
        backend: Box<dyn EmbeddingBackend>,
        text_encoder: Option<Box<dyn TextEncoder>>,
        knowledge: Option<Arc<SmartKnowledge>>,
    ) -> SmartEngine {
        let text = Arc::new(EngineText::new(knowledge.clone(), config.artist_sets));
        SmartEngine {
            artist_run_penalty: config.artist_run_penalty.max(0.0),
            sem_text_index: config.engine_b.then(|| VectorTable::new(TEXT_DIM, true)),
            config,
            stores,
            backend,
            text_encoder,
            text,
            knowledge,
            ready: false,
            known: TrackTable::default(),
            not_shown: HashSet::new(),
            index: VectorTable::new(AUDIO_DIM, true),
            audio_identities: IdentityDigests::new(),
            audio_failures: IdentityDigests::new(),
            text_index: VectorTable::new(TEXT_DIM, false),
            text_identities: IdentityDigests::new(),
            sem_text_identities: IdentityDigests::new(),
            sem_coverage: None,
            snapshot_engine_b: false,
            index_revision: 0,
            audio_revision: 0,
            snapshot_cache: None,
            hub_cache: None,
            energies: HashMap::new(),
            energy_identities: HashMap::new(),
            text_encoder_loaded: false,
            audio_model_loaded: false,
            text_encode_cache: Vec::new(),
            seed_timeouts: HashMap::new(),
            walks: Vec::new(),
            trace: None,
            printed: None,
            audio_plan_empty: false,
            embed_attempts: 0,
            transition_sample: None,
        }
    }

    /// `SmartTraceHook.sink`: where traced picks go; `None` stops tracing.
    pub fn set_trace_sink(&mut self, sink: Option<TraceSink>) {
        self.trace = sink;
    }

    /// The engine's text state, shared (what `artistKeysOf` reads).
    pub fn text(&self) -> Arc<EngineText> {
        Arc::clone(&self.text)
    }

    /// `artistKeysOf(track)`.
    pub fn artist_keys_of(&self, track: &TrackDescriptor) -> Vec<String> {
        self.text.artist_keys_of(track)
    }

    /// `setArtistRunPenalty(penalty)`.
    pub fn set_artist_run_penalty(&mut self, penalty: f32) {
        self.artist_run_penalty = penalty.max(0.0);
    }

    /// `forgetWalks()`.
    pub fn forget_walks(&mut self) {
        self.walks.clear();
    }

    /// `energyCoverage()`: audio rows and stored energies.
    pub fn energy_coverage(&self) -> (usize, usize) {
        (self.index.len(), self.energies.len())
    }

    /// `transitionFit(from, to)`: how naturally `to` follows `from`, against a fixed sample of the
    /// library ([`TRANSITION_SAMPLE_SIZE`] tracks): the share of it further in sound from `from`
    /// than `to` is, and the two energies' gap against the sample's spread. `None` when either
    /// track has no audio row or the sample is too small (the player then keeps its slider).
    pub fn transition_fit(&mut self, from: &str, to: &str) -> Option<TransitionFit> {
        let outgoing = self.index.vector(from)?;
        let incoming = self.index.vector(to)?;
        let sample: Vec<String> = self
            .transition_sample()
            .iter()
            .filter(|id| id.as_str() != from && id.as_str() != to)
            .cloned()
            .collect();
        let mut others = Vec::with_capacity(sample.len());
        let mut row = vec![0.0f32; self.index.dim()];
        for id in &sample {
            if !self.index.copy_into(id, &mut row) {
                continue;
            }
            let similarity = transition_cosine(&outgoing, &row);
            if similarity.is_finite() {
                others.push(similarity);
            }
        }
        let closeness = closeness_percentile(transition_cosine(&outgoing, &incoming), &others)?;
        let energies: Vec<f64> = sample
            .iter()
            .filter_map(|id| self.energies.get(id).map(|e| *e as f64))
            .collect();
        let spread = interquartile_range(&energies);
        Some(TransitionFit {
            closeness,
            energy_gap: energy_gap(
                self.energies.get(from).map(|e| *e as f64),
                self.energies.get(to).map(|e| *e as f64),
                spread,
            ),
        })
    }

    /// `transitionSampleLocked()`: a fixed random [`TRANSITION_SAMPLE_SIZE`] of the audio rows
    /// (hidden tracks left out), in the phone's order (sorted by id, then Kotlin's shuffle with
    /// `Random(TRANSITION_SAMPLE_SEED)`), drawn again only when the rows change.
    fn transition_sample(&mut self) -> &[String] {
        let key = (self.index_revision, self.index.len(), self.not_shown.len());
        let fresh = matches!(&self.transition_sample, Some((r, n, h, _)) if (*r, *n, *h) == key);
        if !fresh {
            let mut drawn: Vec<String> = self
                .index
                .ids()
                .into_iter()
                .filter(|id| !self.not_shown.contains(id))
                .collect();
            drawn.sort_by(|a, b| lj_history::kotlin::cmp_utf16(a, b));
            let mut random = KotlinRandom::new(TRANSITION_SAMPLE_SEED);
            shuffle(&mut drawn, &mut random);
            drawn.truncate(TRANSITION_SAMPLE_SIZE);
            self.transition_sample = Some((key.0, key.1, key.2, drawn));
        }
        match &self.transition_sample {
            Some((_, _, _, drawn)) => drawn,
            None => &[],
        }
    }

    /// `state.value is EngineState.Ready`: the stored rows are loaded.
    pub fn is_ready(&self) -> bool {
        self.ready
    }

    /// The trusted metadata vectors (`textIndex`): what a search by meaning compares the query's
    /// text vector with.
    pub fn text_index(&self) -> &VectorTable {
        &self.text_index
    }

    /// The device's tracks the library does not show (`notShownIds`): in no search result.
    pub fn not_shown(&self) -> &HashSet<String> {
        &self.not_shown
    }

    /// The rows loaded into the audio, text and Engine B indexes.
    pub fn loaded_rows(&self) -> (usize, usize, Option<usize>) {
        (
            self.index.len(),
            self.text_index.len(),
            self.sem_text_index.as_ref().map(VectorTable::len),
        )
    }

    /// `snapshotEngineB`.
    pub fn snapshot_engine_b(&self) -> bool {
        self.snapshot_engine_b
    }

    /// `shownVectors()`: the audio rows of tracks the library shows.
    fn shown_vectors(&self) -> usize {
        if self.not_shown.is_empty() {
            self.index.len()
        } else {
            self.index.len()
                - self
                    .not_shown
                    .iter()
                    .filter(|id| self.index.contains(id))
                    .count()
        }
    }

    /// `warmSmart()`: builds the next press's snapshot (and, under `backgroundHub`, its hub
    /// penalty) ahead of the press. Nothing when the kept hub already fits the audio rows, or
    /// when a press would plan from metadata. A snapshot nobody had cached is dropped again: the
    /// warm-up keeps no memory a press would not keep. (The Kotlin's out-of-memory refusal has no
    /// counterpart: Rust aborts on allocation failure.)
    pub fn warm_smart(&mut self) {
        if !self.config.background_hub || !self.ready {
            return;
        }
        // The desktop keeps the snapshot it warms (the phone drops it to spare memory): the
        // next press uses it when that press's history would add no row to it, so the press
        // finds it ready (see `snapshot_for`).
        if self.snapshot_cache_valid() {
            return;
        }
        if self.shown_vectors() < required_audio_corpus(self.known.tracks.len()) {
            return;
        }
        let _ = self.snapshot_for(&[]);
        if let Some(cache) = self.snapshot_cache.as_mut() {
            cache.warm = true;
        }
    }

    /// Whether the cached snapshot is the one a press would use now.
    fn snapshot_cache_valid(&mut self) -> bool {
        let want_engine_b = self.engine_b_ready();
        self.snapshot_cache
            .as_ref()
            .is_some_and(|c| c.revision == self.index_revision && c.want_engine_b == want_engine_b)
    }

    /// Whether `history` names a track the snapshot would add a row for: one SMART holds a sound
    /// row for that is neither a known track nor one not shown (`snapshot_for`'s extra rows).
    fn history_adds_rows(&self, history: &[SmartHistoryEvent]) -> bool {
        history.iter().any(|event| {
            let id: &str = event.track_id.0.as_ref();
            !self.known.at.contains_key(id)
                && !self.not_shown.contains(id)
                && self.index.contains(id)
        })
    }

    /// Reads the stored rows again (the analysis, in another process, wrote new ones): the audio,
    /// text and Engine B rows, the energies and the remembered failures are restored as at
    /// [`Self::initialize`]; the library, the tracks not shown and the cached walks are kept.
    /// The desktop's addition: the phone's engine analyses in its own process and never reloads.
    pub fn reload_stored_rows(&mut self) {
        self.index.clear();
        self.audio_identities.clear();
        self.audio_failures.clear();
        self.text_index.clear();
        self.text_identities.clear();
        if let Some(s) = self.sem_text_index.as_mut() {
            s.clear();
        }
        self.sem_text_identities.clear();
        self.sem_coverage = None;
        self.energies.clear();
        self.energy_identities.clear();
        self.ready = false;
        self.index_revision += 1;
        self.audio_revision += 1;
        self.snapshot_cache = None;
        self.initialize();
        // Rows of tracks whose file changed since are dropped as `synchronizeLibrary` drops them.
        let known = self.known.tracks.clone();
        if !known.is_empty() {
            let not_shown = self.not_shown.clone();
            self.synchronize_library(&known, false, &not_shown);
        }
    }

    /// `initialize()`: restores the stored rows, energies and text rows; idempotent.
    ///
    /// While the process may run reading helpers ([`lj_analysis::store::spawn_helper`]) they
    /// read the two text tables as the audio rows are read here; what no helper took is read here
    /// afterwards. Each table is filled by its own store's rows in that store's order, exactly as
    /// one after another, and the revisions move as they would in that order.
    pub fn initialize(&mut self) {
        if self.ready {
            return;
        }
        let _st = crate::stage::t("initialize (store load)");
        let text = self
            .stores
            .text
            .as_mut()
            .filter(|_| self.text_index.is_empty())
            .map(|store| TextRestore {
                stage: "  text rows",
                version: TEXT_INDEX_VERSION.to_string(),
                store: store.as_mut(),
                table: &mut self.text_index,
                identities: &mut self.text_identities,
                needs_identity: false,
            });
        let mut sem_restored = false;
        let sem = self
            .sem_text_index
            .as_mut()
            .filter(|table| table.is_empty())
            .and_then(|table| {
                let store = self.stores.sem_text.as_mut()?;
                sem_restored = true;
                Some(TextRestore {
                    stage: "  sem text rows",
                    version: sem_text_index_version(),
                    store: store.as_mut(),
                    table,
                    identities: &mut self.sem_text_identities,
                    needs_identity: true,
                })
            });
        let audio = AudioRestore {
            store: self.stores.audio.as_mut(),
            version: &self.config.model_version,
            table: &mut self.index,
            identities: &mut self.audio_identities,
            failures: &mut self.audio_failures,
        };
        let texts = [Mutex::new(text), Mutex::new(sem)];
        let restore_texts = || {
            for text in &texts {
                let next = text.lock().unwrap_or_else(PoisonError::into_inner).take();
                if let Some(restore) = next {
                    restore.run();
                }
            }
        };
        let moved = std::thread::scope(|scope| {
            let helpers = [(); 2].map(|()| lj_analysis::store::spawn_helper(scope, restore_texts));
            let moved = {
                let _s = crate::stage::t("  audio rows");
                audio.run()
            };
            restore_texts();
            for helper in helpers.into_iter().flatten() {
                helper
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            }
            moved
        });
        let sem_rows = sem_restored && self.sem_text_index.as_ref().is_some_and(|t| !t.is_empty());
        // `restorePersistedIndex`'s revisions, then `restoreEnergies` and the encoder, then the
        // Engine B table's revision, as the phone orders them (the trusted text moves none).
        self.audio_revision += moved.audio_revision;
        self.index_revision += moved.index_revision;
        self.restore_energies();
        self.text_encoder_loaded = self.text_encoder.as_mut().is_some_and(|e| e.load());
        if sem_rows {
            self.index_revision += 1;
            self.snapshot_cache = None;
        }
        // Sized by the stored rows; a store that could not tell them grew its table by doubling,
        // up to twice the rows.
        self.index.shrink_to_fit();
        self.text_index.shrink_to_fit();
        if let Some(table) = self.sem_text_index.as_mut() {
            table.shrink_to_fit();
        }
        self.ready = true;
    }

    /// `restoreEnergies()`: stored energies computed from the vectors the index holds now.
    fn restore_energies(&mut self) {
        let Some(store) = self.stores.energy.as_mut() else {
            return;
        };
        let Ok(Some(stored)) = store.load_snapshot(&energy_version(&self.config.model_version))
        else {
            return;
        };
        for row in stored.rows {
            let Some(identity) = row.identity else {
                continue;
            };
            if row.vector.len() != 1
                || !row.vector[0].is_finite()
                || !self.audio_identities.matches_stored(&row.id, &identity)
            {
                continue;
            }
            self.energies.insert(row.id.clone(), row.vector[0]);
            self.energy_identities.insert(row.id, identity);
        }
    }

    fn audio_identity(track: &TrackDescriptor) -> String {
        audio_vector_identity(
            track.audio_uri.as_deref(),
            track.duration_ms,
            track.source_revision.as_deref(),
        )
    }

    fn failure_identity(track: &TrackDescriptor) -> String {
        audio_failure_identity(
            track.audio_uri.as_deref(),
            track.duration_ms,
            track.source_revision.as_deref(),
        )
    }

    /// `textString(includeArtist)`.
    fn text_string(&self, track: &TrackDescriptor, include_artist: bool) -> String {
        text_string_of(&self.text, track, include_artist)
    }
}

/// `restorePersistedIndex()`'s parts: the audio store, the model version, the audio table and
/// the identities it fills.
struct AudioRestore<'a> {
    store: &'a mut (dyn IndexStore + Send),
    version: &'a str,
    table: &'a mut VectorTable,
    identities: &'a mut IdentityDigests,
    failures: &'a mut IdentityDigests,
}

/// How far `restorePersistedIndex()` moved the engine's revisions.
#[derive(Default)]
struct RevisionsMoved {
    audio_revision: i64,
    index_revision: i64,
}

impl AudioRestore<'_> {
    /// `restorePersistedIndex()`: the stored audio rows and remembered failures.
    fn run(self) -> RevisionsMoved {
        let mut moved = RevisionsMoved::default();
        if !self.table.is_empty() {
            return moved;
        }
        let table = &mut *self.table;
        let identities = &mut *self.identities;
        let mut adopted = 0usize;
        table.reserve(self.store.stored_rows(self.version, table.dim()));
        let loaded = self
            .store
            .load_rows(self.version, &mut |id, vector, identity| {
                if table.contains(&id) {
                    return;
                }
                if table.upsert(&id, &vector).is_ok() {
                    adopted += 1;
                    if let Some(identity) = identity {
                        identities.put_persisted(&id, &identity);
                    }
                }
            });
        let failed = match loaded {
            Ok(Some(failed)) => failed,
            _ => {
                // No usable snapshot, or a failed read: nothing this load restored stays.
                moved.audio_revision += 1;
                self.table.clear();
                self.identities.clear();
                return moved;
            }
        };
        for (id, identity) in failed {
            if !self.table.contains(&id)
                && !self.failures.contains(&id)
                && !identity.trim().is_empty()
            {
                self.failures.put_persisted(&id, &identity);
            }
        }
        if !self.table.is_empty() {
            moved.index_revision += 1;
        }
        if adopted > 0 {
            moved.audio_revision += 1;
        }
        moved
    }
}

/// One text table's restore: the trusted rows (`textStore`) or Engine B's (`semTextStore`).
struct TextRestore<'a> {
    stage: &'static str,
    version: String,
    store: &'a mut (dyn IndexStore + Send),
    table: &'a mut VectorTable,
    identities: &'a mut IdentityDigests,
    /// Engine B's rows are taken only with the identity they were made under.
    needs_identity: bool,
}

impl TextRestore<'_> {
    /// The stored rows into the table; nothing stays when the load fails.
    fn run(self) {
        let _s = crate::stage::t(self.stage);
        let (table, identities) = (self.table, self.identities);
        table.reserve(self.store.stored_rows(&self.version, table.dim()));
        let restored = self
            .store
            .load_rows(&self.version, &mut |id, vector, identity| {
                if self.needs_identity && identity.is_none() {
                    return;
                }
                if table.upsert(&id, &vector).is_ok() {
                    if let Some(identity) = identity {
                        identities.put_persisted(&id, &identity);
                    }
                }
            });
        if !matches!(restored, Ok(Some(_))) {
            table.clear();
            identities.clear();
        }
    }
}

/// [`SmartEngine::text_string`] from the engine's text state alone.
fn text_string_of(text: &EngineText, track: &TrackDescriptor, include_artist: bool) -> String {
    let facts = text.trusted_pack_facts(track);
    metadata_string(
        track.genre.as_deref(),
        track.artist.as_deref(),
        track.title.as_deref(),
        track.year,
        track.original_year,
        track.language.as_deref(),
        facts.as_ref().and_then(|f| f.language),
        facts.as_ref().and_then(|f| f.decade),
        include_artist,
    )
}

impl SmartEngine {
    /// `synchronizeLibrary(library, pruneMissing, notShown)`: drops rows of tracks gone from the
    /// device or changed since, remembers the library; returns the audio rows dropped.
    pub fn synchronize_library(
        &mut self,
        library: &[TrackDescriptor],
        prune_missing: bool,
        not_shown: &HashSet<String>,
    ) -> usize {
        let library: Vec<&TrackDescriptor> = library.iter().collect();
        self.synchronize_library_vouched(&library, &|_| prune_missing, not_shown)
    }

    /// [`synchronize_library`](Self::synchronize_library) where a track not in the library is
    /// taken as gone from the device only when `gone` says so (a scan's
    /// `lj_core::ScanReach::vouches_gone`): one in a folder away for the scan keeps its rows.
    /// The library is lent: only a track new or changed is copied.
    pub fn synchronize_library_vouched(
        &mut self,
        library: &[&TrackDescriptor],
        gone: &dyn Fn(&str) -> bool,
        not_shown: &HashSet<String>,
    ) -> usize {
        if !self.ready {
            return 0;
        }
        let _st = crate::stage::t("synchronize_library");
        let live: HashSet<&str> = library.iter().map(|t| t.id.as_str()).collect();
        let named: HashSet<String> = if not_shown.iter().any(|id| live.contains(id.as_str())) {
            not_shown
                .iter()
                .filter(|id| !live.contains(id.as_str()))
                .cloned()
                .collect()
        } else {
            not_shown.clone()
        };
        // Named now, or named before and not vouched gone since.
        let out_of_sight: HashSet<String> = self
            .not_shown
            .iter()
            .filter(|id| !gone(id))
            .chain(named.iter())
            .filter(|id| !live.contains(id.as_str()))
            .cloned()
            .collect();
        if out_of_sight != self.not_shown {
            self.not_shown = out_of_sight;
            self.index_revision += 1;
            self.snapshot_cache = None;
        }
        let on_device =
            |id: &str, not_shown: &HashSet<String>| live.contains(id) || not_shown.contains(id);
        let stale = |ids: Vec<String>, not_shown: &HashSet<String>| -> Vec<String> {
            ids.into_iter()
                .filter(|id| !on_device(id, not_shown) && gone(id))
                .collect()
        };
        let stale_audio = stale(self.index.ids(), &self.not_shown);
        let stale_text = stale(self.text_index.ids(), &self.not_shown);
        let stale_sem = stale(
            self.sem_text_index
                .as_ref()
                .map(VectorTable::ids)
                .unwrap_or_default(),
            &self.not_shown,
        );
        let stale_failures = stale(self.audio_failures.ids(), &self.not_shown);

        let changed_text: Vec<String> = library
            .iter()
            .filter(|t| {
                self.text_index.contains(&t.id)
                    && !self
                        .text_identities
                        .matches(&t.id, &text_vector_identity(&self.text_string(t, true)))
            })
            .map(|t| t.id.clone())
            .collect();
        let changed_sem: Vec<String> = library
            .iter()
            .filter(|t| {
                self.sem_text_index
                    .as_ref()
                    .is_some_and(|s| s.contains(&t.id))
                    && !self.sem_text_identities.matches(
                        &t.id,
                        &semantic_text_vector_identity(&self.text_string(t, false)),
                    )
            })
            .map(|t| t.id.clone())
            .collect();
        let changed_audio: Vec<String> = library
            .iter()
            .filter(|t| {
                self.index.contains(&t.id)
                    && !self
                        .audio_identities
                        .matches(&t.id, &Self::audio_identity(t))
            })
            .map(|t| t.id.clone())
            .collect();
        let changed_failures: Vec<String> = library
            .iter()
            .filter(|t| {
                self.audio_failures.contains(&t.id)
                    && !self
                        .audio_failures
                        .matches(&t.id, &Self::failure_identity(t))
            })
            .map(|t| t.id.clone())
            .collect();

        for id in stale_audio.iter().chain(&changed_audio) {
            self.index.remove(id);
            self.audio_identities.remove(id);
            self.energies.remove(id);
            self.energy_identities.remove(id);
        }
        for id in stale_text.iter().chain(&changed_text) {
            self.text_index.remove(id);
            self.text_identities.remove(id);
        }
        for id in stale_sem.iter().chain(&changed_sem) {
            if let Some(s) = self.sem_text_index.as_mut() {
                s.remove(id);
            }
            self.sem_text_identities.remove(id);
        }
        for id in stale_failures.iter().chain(&changed_failures) {
            self.audio_failures.remove(id);
        }
        let keep = |id: &str| live.contains(id) || !gone(id);
        if !self.known.tracks.iter().all(|t| keep(&t.id)) {
            self.known.retain(keep);
            self.sem_coverage = None;
        }
        if !stale_audio.is_empty()
            || !stale_text.is_empty()
            || !stale_sem.is_empty()
            || !changed_audio.is_empty()
            || !changed_text.is_empty()
            || !changed_sem.is_empty()
        {
            self.index_revision += 1;
            self.snapshot_cache = None;
        }
        if !stale_audio.is_empty() || !changed_audio.is_empty() {
            self.audio_revision += 1;
        }
        self.remember_tracks(library);
        let mut dropped: HashSet<&String> = HashSet::new();
        dropped.extend(stale_audio.iter());
        dropped.extend(changed_audio.iter());
        dropped.len()
    }

    /// `rememberTracks(tracks)`.
    fn remember_tracks<T: Borrow<TrackDescriptor>>(&mut self, tracks: &[T]) {
        for track in tracks.iter().map(Borrow::borrow) {
            if self.known.get(&track.id) != Some(track) {
                self.known.set(track);
                self.index_revision += 1;
                self.snapshot_cache = None;
            }
        }
    }

    /// `semTextCoverageLocked()`.
    fn sem_text_coverage(&mut self) -> SemTextCoverage {
        if let Some(c) = self
            .sem_coverage
            .filter(|c| c.revision == self.index_revision)
        {
            return c;
        }
        let mut expected = 0;
        let mut current = 0;
        for track in &self.known.tracks {
            if self.not_shown.contains(&track.id) {
                continue;
            }
            let text = self.text_string(track, false);
            if !text.trim().is_empty() {
                expected += 1;
                if self
                    .sem_text_index
                    .as_ref()
                    .is_some_and(|s| s.contains(&track.id))
                    && self
                        .sem_text_identities
                        .matches(&track.id, &semantic_text_vector_identity(&text))
                {
                    current += 1;
                }
            }
        }
        let c = SemTextCoverage {
            revision: self.index_revision,
            expected,
            current,
        };
        self.sem_coverage = Some(c);
        c
    }

    /// `engineBReadyLocked()`.
    fn engine_b_ready(&mut self) -> bool {
        self.config.engine_b
            && self.sem_text_index.is_some()
            && self.sem_text_coverage().ready(self.snapshot_engine_b)
    }

    /// `encodeMetadataEntry` for the trusted text (`semantic` false) or Engine B's rows.
    fn index_text_vector(&mut self, track: &TrackDescriptor, semantic: bool) -> bool {
        if self.text_encoder.is_none() {
            return false;
        }
        let present = if semantic {
            match &self.sem_text_index {
                None => return false,
                Some(s) => s.contains(&track.id),
            }
        } else {
            self.text_index.contains(&track.id)
        };
        if present {
            return false;
        }
        let metadata = self.text_string(track, !semantic);
        if metadata.trim().is_empty() {
            return false;
        }
        let cached = match self
            .text_encode_cache
            .iter()
            .position(|(k, _)| *k == metadata)
        {
            Some(at) => {
                let hit = self.text_encode_cache.remove(at);
                let v = hit.1.clone();
                self.text_encode_cache.push(hit);
                Some(v)
            }
            None => None,
        };
        let vector = match cached {
            Some(v) => v,
            None => {
                let Some(v) = self.text_encoder.as_mut().and_then(|e| e.encode(&metadata)) else {
                    return false;
                };
                if v.len() == TEXT_DIM {
                    self.text_encode_cache.retain(|(k, _)| *k != metadata);
                    self.text_encode_cache.push((metadata.clone(), v.clone()));
                    if self.text_encode_cache.len() > TEXT_ENCODE_CACHE {
                        self.text_encode_cache.remove(0);
                    }
                }
                v
            }
        };
        self.put_text_row(track, &metadata, &vector, semantic)
    }

    /// Stores the text vector of `metadata`, `track`'s string, in the table `semantic` names.
    fn put_text_row(
        &mut self,
        track: &TrackDescriptor,
        metadata: &str,
        vector: &[f32],
        semantic: bool,
    ) -> bool {
        if vector.len() != TEXT_DIM {
            return false;
        }
        // A kept snapshot reads the trusted text's rows in place: let it go before the write,
        // which would otherwise copy the whole table to leave the snapshot its rows.
        if !semantic {
            self.snapshot_cache = None;
        }
        let (table, identities, identity) = if semantic {
            let Some(s) = self.sem_text_index.as_mut() else {
                return false;
            };
            (
                s,
                &mut self.sem_text_identities,
                semantic_text_vector_identity(metadata),
            )
        } else {
            (
                &mut self.text_index,
                &mut self.text_identities,
                text_vector_identity(metadata),
            )
        };
        if table.upsert(&track.id, vector).is_err() {
            return false;
        }
        identities.put(&track.id, &identity);
        self.index_revision += 1;
        self.snapshot_cache = None;
        true
    }

    /// `validateAndUpsert(track, vector)`.
    fn validate_and_upsert(&mut self, track: &TrackDescriptor, vector: &[f32]) -> bool {
        if vector.len() as i64 != i64::from(self.config.embedding_dim) {
            return false;
        }
        let mut norm_squared = 0.0f64;
        for &c in vector {
            if !c.is_finite() {
                return false;
            }
            norm_squared += f64::from(c) * f64::from(c);
        }
        if !norm_squared.is_finite() || norm_squared <= 1e-12 {
            return false;
        }
        // A kept snapshot reads the sound table's rows in place: let it go before the write,
        // which would otherwise copy the whole table to leave the snapshot its rows.
        if self.index.accepts(vector) {
            self.snapshot_cache = None;
        }
        if self.index.upsert(&track.id, vector).is_err() {
            return false;
        }
        self.audio_identities
            .put(&track.id, &Self::audio_identity(track));
        self.audio_failures.remove(&track.id);
        self.energies.remove(&track.id);
        self.energy_identities.remove(&track.id);
        self.index_revision += 1;
        self.audio_revision += 1;
        self.snapshot_cache = None;
        true
    }

    /// `smartQueue(seed, library, length, history, companionGroups)`.
    pub fn smart_queue<T: Borrow<TrackDescriptor>>(
        &mut self,
        seed: &TrackDescriptor,
        library: &[T],
        length: i32,
        history: &[SmartHistoryEvent],
        companion_groups: &[Vec<String>],
    ) -> QueuePlan {
        self.plan_queue(
            seed,
            library,
            length,
            history,
            companion_groups,
            false,
            &[],
            None,
        )
    }

    /// `continueSmartQueue(seed, library, length, history, companionGroups, precedingTrackIds,
    /// personal)`.
    #[allow(clippy::too_many_arguments)]
    pub fn continue_smart_queue<T: Borrow<TrackDescriptor>>(
        &mut self,
        seed: &TrackDescriptor,
        library: &[T],
        length: i32,
        history: &[SmartHistoryEvent],
        companion_groups: &[Vec<String>],
        preceding_track_ids: &[String],
        personal: Option<PersonalInputs>,
    ) -> QueuePlan {
        self.plan_queue(
            seed,
            library,
            length,
            history,
            companion_groups,
            true,
            preceding_track_ids,
            personal,
        )
    }

    /// `planQueue`: [`Self::plan_audio_queue`] with the call's label, Engine B flag and
    /// personal-changed report.
    #[allow(clippy::too_many_arguments)]
    fn plan_queue<T: Borrow<TrackDescriptor>>(
        &mut self,
        seed: &TrackDescriptor,
        library: &[T],
        length: i32,
        history: &[SmartHistoryEvent],
        companion_groups: &[Vec<String>],
        continue_walk: bool,
        preceding: &[String],
        personal: Option<PersonalInputs>,
    ) -> QueuePlan {
        self.printed = None;
        self.audio_plan_empty = false;
        self.embed_attempts = 0;
        let reported: Arc<Mutex<Option<Vec<String>>>> = Arc::new(Mutex::new(None));
        let personal = personal.map(|mut p| {
            let forward = p.on_personal_changed.clone();
            let record = Arc::clone(&reported);
            p.on_personal_changed = Some(Arc::new(move |ids: &[TrackId]| {
                if let Ok(mut r) = record.lock() {
                    *r = Some(ids.iter().map(|id| id.0.to_string()).collect());
                }
                if let Some(f) = &forward {
                    f(ids);
                }
            }));
            p
        });
        let ids = self.plan_audio_queue(
            seed,
            library,
            length,
            history,
            companion_groups,
            continue_walk,
            preceding,
            personal,
        );
        let label = match self.printed {
            Some(l) => l,
            None if self.embed_attempts > 0 => QueueLabel::MetadataSeedUnanalysed,
            None => QueueLabel::Unlabelled,
        };
        let personal_changed = reported.lock().ok().and_then(|r| r.clone());
        QueuePlan {
            ids,
            label,
            engine_b: self.snapshot_engine_b,
            personal_changed,
            seed_embed_attempts: self.embed_attempts,
            audio_plan_empty: self.audio_plan_empty,
        }
    }

    fn metadata_fallback<T: Borrow<TrackDescriptor>>(
        &self,
        seed: &TrackDescriptor,
        library: &[T],
        length: i32,
        history: &[SmartHistoryEvent],
        companion_groups: &[Vec<String>],
    ) -> Vec<String> {
        let rows = TableRows(&self.text_index);
        metadata_fallback::build(
            seed,
            library,
            length,
            Some(&rows),
            history,
            companion_groups,
        )
    }

    /// `planAudioQueue`.
    #[allow(clippy::too_many_arguments)]
    fn plan_audio_queue<T: Borrow<TrackDescriptor>>(
        &mut self,
        seed: &TrackDescriptor,
        library: &[T],
        length: i32,
        history: &[SmartHistoryEvent],
        companion_groups: &[Vec<String>],
        continue_walk: bool,
        preceding: &[String],
        personal: Option<PersonalInputs>,
    ) -> Vec<String> {
        if !self.ready {
            return Vec::new();
        }
        let _st = crate::stage::t("plan_audio_queue total");
        let _st0 = crate::stage::t("  remember+eligible set");
        self.remember_tracks(library);
        self.remember_tracks(std::slice::from_ref(seed));
        self.index_text_vector(seed, false);
        self.index_text_vector(seed, true);

        if !self.index.contains(&seed.id) {
            if self
                .audio_failures
                .matches(&seed.id, &Self::failure_identity(seed))
            {
                return self.metadata_fallback(seed, library, length, history, companion_groups);
            }
            if seed
                .audio_uri
                .as_deref()
                .is_none_or(|u| u.trim().is_empty())
            {
                self.audio_failures
                    .put(&seed.id, &Self::failure_identity(seed));
                return self.metadata_fallback(seed, library, length, history, companion_groups);
            }
            let timed_out_before =
                self.seed_timeouts.get(&seed.id) == Some(&Self::audio_identity(seed));
            let mut vector: Option<Vec<f32>> = None;
            if !timed_out_before {
                let loaded = self.audio_model_loaded || {
                    let ok = self.backend.load_model().is_ok();
                    self.audio_model_loaded = ok;
                    ok
                };
                if loaded {
                    self.embed_attempts += 1;
                    match self.backend.embed(seed) {
                        Ok(v) => vector = Some(v),
                        Err(error) => {
                            if matches!(error, EngineError::InvalidAudio { .. }) {
                                self.audio_failures
                                    .put(&seed.id, &Self::failure_identity(seed));
                            }
                            if error.is_analysis_timeout() {
                                self.seed_timeouts
                                    .insert(seed.id.clone(), Self::audio_identity(seed));
                            }
                        }
                    }
                }
            }
            let Some(vector) = vector else {
                return self.metadata_fallback(seed, library, length, history, companion_groups);
            };
            if !self.validate_and_upsert(seed, &vector) {
                return self.metadata_fallback(seed, library, length, history, companion_groups);
            }
            for (row, semantic) in self.backend.text_rows().into_iter().zip([false, true]) {
                let table = if semantic {
                    self.sem_text_index.as_ref()
                } else {
                    Some(&self.text_index)
                };
                if let Some(row) = row.filter(|_| table.is_some_and(|t| !t.contains(&seed.id))) {
                    let metadata = self.text_string(seed, !semantic);
                    self.put_text_row(seed, &metadata, &row, semantic);
                }
            }
        }

        // `library.mapTo(LinkedHashSet()) { it.id }.apply { add(seed.id) }`.
        // Borrowed ids: the set is the Kotlin's, without a copy of every id per press.
        let mut eligible: HashSet<&str> = library.iter().map(|t| t.borrow().id.as_str()).collect();
        eligible.insert(seed.id.as_str());
        let required = required_audio_corpus(eligible.len());
        // Only whether `required` rows are indexed matters: counting stops there.
        let indexed_eligible = eligible
            .iter()
            .filter(|id| self.index.contains(id))
            .take(required)
            .count();
        if indexed_eligible < required {
            self.printed = Some(QueueLabel::Metadata);
            return self.metadata_fallback(seed, library, length, history, companion_groups);
        }

        drop(_st0);
        let Some(snapshot) = self.snapshot_for(history) else {
            return self.metadata_fallback(seed, library, length, history, companion_groups);
        };
        let active_engine_b = self.snapshot_engine_b;
        let eligible_rows: Vec<bool> = snapshot
            .snapshot()
            .tracks()
            .iter()
            .map(|t| eligible.contains(t.id.as_str()))
            .collect();
        self.printed = Some(QueueLabel::AudioGeometry);
        let judged = self.config.judged_scoring && self.config.continue_after_exhaustion;
        let resume = if continue_walk
            && self.config.continue_after_exhaustion
            && (companion_groups.is_empty() || judged)
        {
            self.continued_walk(&seed.id, preceding, companion_groups, &eligible)
        } else {
            None
        };
        let run_penalty = if judged { self.artist_run_penalty } else { 0.0 };
        let personal_term = personal.map(|p| PersonalTerm::new(snapshot.row_ids(), p));
        let tuning: EngineTuning = if judged {
            ChainTuning {
                continue_after_exhaustion: true,
                neighbourhood_bonus: 0.0,
                rerank_weights: self.config.judged_correction.then(|| {
                    self.config
                        .correction_weights
                        .clone()
                        .unwrap_or_else(|| JUDGED_WEIGHTS.to_vec())
                }),
                sound_floor: SOUND_FLOOR,
                artist_run_penalty: run_penalty,
                artist_queue_cap: run_penalty > 0.0,
                queue_classes: (self.config.queue_class_penalty > 0.0)
                    .then(|| QueueClasses::new(self.config.queue_class_penalty)),
                theme: self.config.theme_weights.as_ref().and_then(|w| {
                    let base =
                        ThemePool::new(w, self.config.theme_slots, self.config.theme_bonus).ok()?;
                    Some(if active_engine_b {
                        base.without_energy_gap()
                    } else {
                        base
                    })
                }),
                companion_points: Some(COMPANION_POINTS),
                personal: personal_term,
                engine_b: active_engine_b,
                ..ChainTuning::default()
            }
        } else {
            ChainTuning {
                continue_after_exhaustion: self.config.continue_after_exhaustion,
                personal: personal_term,
                ..ChainTuning::default()
            }
        };
        let planner = SmartChain::new(
            &snapshot,
            Some(eligible_rows),
            self.config.typicality_weight,
            companion_groups,
            tuning,
        );
        let mut trace = self.trace.take();
        let plan = |walk: Option<&ChainWalk>, trace: &mut Option<TraceSink>| -> ChainResult {
            match trace.as_mut() {
                Some(sink) => {
                    let mut hook = |t: PickTrace| sink(traced_pick(&snapshot, &seed.id, &t));
                    planner.build(&seed.id, length, history, walk, Some(&mut hook))
                }
                None => planner.build(&seed.id, length, history, walk, None),
            }
        };
        let _st3 = crate::stage::t("  chain build");
        let mut continued = resume;
        let mut chain = plan(continued.as_ref().map(|r| &r.walk), &mut trace);
        if continued.is_some() && chain.rows.is_empty() {
            continued = None;
            chain = plan(None, &mut trace);
        }
        self.trace = trace;
        drop(_st3);
        let _st4 = crate::stage::t("  journey+walk");
        let continued_from = if continued.is_some() {
            snapshot.row_of(&seed.id)
        } else {
            None
        };
        let rows = if companion_groups.is_empty() {
            JourneySequencer::order(
                &*snapshot,
                &chain.rows,
                continued_from,
                run_penalty,
                None,
                0.0,
            )
        } else if judged {
            let ids: Vec<&str> = snapshot
                .snapshot()
                .tracks()
                .iter()
                .map(|t| t.id.as_str())
                .collect();
            let companions = CompanionMembership::build(&ids, companion_groups);
            JourneySequencer::order(
                &*snapshot,
                &chain.rows,
                continued_from,
                run_penalty,
                Some(&companions as &dyn CompanionWeights),
                COMPANION_POINTS.together,
            )
        } else {
            chain.rows.clone()
        };
        let ids: Vec<String> = rows
            .iter()
            .filter_map(|&r| snapshot.id(r).map(str::to_string))
            .collect();
        if let Some(walk) = chain.walk.as_ref().map(|w| w.following_order(&ids)) {
            if !ids.is_empty() {
                let through = continued
                    .map(|c| c.through)
                    .unwrap_or_else(|| vec![seed.id.clone()]);
                self.remember_walk(through, &ids, walk, companion_groups);
            }
        }
        if ids.is_empty() {
            // The label above named the audio plan; the phone says which queue is given instead.
            self.audio_plan_empty = true;
            return self.metadata_fallback(seed, library, length, history, companion_groups);
        }
        ids
    }

    /// `snapshotFor(history)`: the cached snapshot when nothing it read changed, else a new one.
    fn snapshot_for(&mut self, history: &[SmartHistoryEvent]) -> Option<Arc<ChainSnapshot>> {
        let want_engine_b = self.engine_b_ready();
        // A warmed snapshot was built with no history: it is the snapshot this press would
        // build exactly when the press's history adds no row (the rows, their order, the
        // centring and the hub penalty all come from the same state otherwise). Then the press
        // takes it as the phone's press takes the snapshot it built itself; else it is rebuilt.
        if self.snapshot_cache.as_ref().is_some_and(|c| c.warm) {
            if self.history_adds_rows(history) {
                self.snapshot_cache = None;
            } else if let Some(cache) = self.snapshot_cache.as_mut() {
                cache.warm = false;
            }
        }
        if let Some(cache) = self
            .snapshot_cache
            .as_ref()
            .filter(|c| c.revision == self.index_revision && c.want_engine_b == want_engine_b)
        {
            let (snapshot, engine_b) = (Arc::clone(&cache.snapshot), cache.engine_b);
            self.note_snapshot_engine(engine_b);
            return Some(snapshot);
        }
        self.snapshot_cache = None;
        let _st = crate::stage::t("snapshot_for (build)");
        let _st1 = crate::stage::t("  rows+metas");

        // The rows' vectors, read out of the tables for the build (the Kotlin reads them in
        // place): the known tracks' sound and text rows each into one buffer, row after row
        // (one allocation the system takes back whole; row by row, the freed 4 KB pieces stayed
        // with the process: 380 MB at 100,000 tracks), the rows of history tracks outside the
        // library on their own.
        let known = &self.known.tracks;
        let (index, text_index, text_state) = (&self.index, &self.text_index, &*self.text);
        let present: Vec<&TrackDescriptor> =
            known.iter().filter(|t| index.contains(&t.id)).collect();
        let count = present.len();
        // A half table's rows are handed over in place, in its shared buffer
        // (`AudioRow::Shared`: the snapshot keeps reading them there); only a float table's are
        // copied out.
        let shared = index.shared_halves();
        let mut audio_rows = vec![
            0f32;
            if shared.is_some() {
                0
            } else {
                count * AUDIO_DIM
            }
        ];
        crate::parallel::fill_chunks(&mut audio_rows, 256 * AUDIO_DIM, |start, chunk| {
            for (j, out) in chunk.as_chunks_mut::<AUDIO_DIM>().0.iter_mut().enumerate() {
                index.copy_into(&present[start / AUDIO_DIM + j].id, out);
            }
        });
        // The text table's rows are handed over in place as well, in its shared buffer: the
        // snapshot reads them there (`ScaledRows::new_in`) instead of keeping a copy.
        let lent_text = text_index.shared_floats();
        let text_of = |id: &str| -> Option<&[f32]> {
            let buffer = lent_text.as_ref()?;
            let start = text_index.float_row_start(id)?;
            buffer.get(start..start + TEXT_DIM)
        };
        // Each known track's metadata and Engine B row depend on that track alone (the album
        // guess is built once, from all of them, whichever thread asks first), so they are
        // worked out on the scan workers in chunks and put back in library order.
        let mut metas: Vec<TrackMeta> = Vec::with_capacity(count);
        // Engine B's rows are read in place too: where each starts in its half table's buffer.
        let shared_sem = self
            .sem_text_index
            .as_ref()
            .and_then(VectorTable::shared_halves);
        let sem_row = |start: Option<usize>| -> Option<AudioRow<'_>> {
            Some(AudioRow::Shared {
                buffer: shared_sem.as_ref()?,
                start: start?,
                len: TEXT_DIM,
            })
        };
        let mut sems: Vec<Option<usize>> = Vec::with_capacity(count);
        {
            let guess = AlbumGuess::new(known);
            let (sem_index, sem_identities) =
                (self.sem_text_index.as_ref(), &self.sem_text_identities);
            let read = crate::parallel::map_ranges(count, 512, |part| {
                present[part]
                    .iter()
                    .map(|track| {
                        let sem = if want_engine_b {
                            current_sem_text_start_of(text_state, sem_index, sem_identities, track)
                        } else {
                            None
                        };
                        (text_state.track_meta_of(track, &guess), sem)
                    })
                    .collect::<Vec<_>>()
            });
            for (meta, sem) in read.into_iter().flatten() {
                metas.push(meta);
                sems.push(sem);
            }
        }
        // History tracks SMART holds a sound row for, outside the library and not hidden.
        struct Extra {
            id: String,
            audio: Vec<f32>,
            sem: Option<usize>,
        }
        let known_ids: HashSet<&str> = present.iter().map(|t| t.id.as_str()).collect();
        let mut extras: Vec<Extra> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        for event in history {
            let id: &str = event.track_id.0.as_ref();
            if !seen.insert(id) || known_ids.contains(id) || self.not_shown.contains(id) {
                continue;
            }
            if !self.index.contains(id) {
                continue;
            }
            extras.push(Extra {
                id: id.to_string(),
                audio: if shared.is_some() {
                    Vec::new()
                } else {
                    self.index.vector(id).unwrap_or_default()
                },
                sem: if want_engine_b {
                    self.sem_text_index
                        .as_ref()
                        .and_then(|s| s.half_row_start(id))
                } else {
                    None
                },
            });
            metas.push(TrackMeta::new(TrackMetaFields::default()));
        }
        let mut tracks: Vec<SmartTrack<'_>> = Vec::with_capacity(count + extras.len());
        for (i, track) in present.iter().enumerate() {
            tracks.push(SmartTrack {
                id: &track.id,
                audio: match (&shared, index.half_row_start(&track.id)) {
                    (Some(buffer), Some(start)) => AudioRow::Shared {
                        buffer,
                        start,
                        len: AUDIO_DIM,
                    },
                    _ => AudioRow::Floats(&audio_rows[i * AUDIO_DIM..(i + 1) * AUDIO_DIM]),
                },
                text: text_of(&track.id),
                descriptor: None,
                energy: track.energy.unwrap_or(f32::NAN),
                sem_text: sem_row(sems[i]),
            });
        }
        for extra in &extras {
            tracks.push(SmartTrack {
                id: &extra.id,
                audio: match (&shared, index.half_row_start(&extra.id)) {
                    (Some(buffer), Some(start)) => AudioRow::Shared {
                        buffer,
                        start,
                        len: AUDIO_DIM,
                    },
                    _ => AudioRow::Floats(&extra.audio),
                },
                text: text_of(&extra.id),
                descriptor: None,
                energy: f32::NAN,
                sem_text: sem_row(extra.sem),
            });
        }
        drop(_st1);
        let tracks = snapshot_rows(tracks.into_iter().map(Some), &[], &HashSet::new(), |_| None);
        let known_of: HashMap<&str, &TrackDescriptor> = self
            .known
            .tracks
            .iter()
            .map(|t| (t.id.as_str(), t))
            .collect();
        let is_known: HashSet<&str> = known_ids;
        let knowledge = self.knowledge.clone();
        let foreign = |track: &TrackDescriptor| -> bool {
            knowledge.as_ref().is_some_and(|k| {
                k.facts(
                    track.artist.as_deref(),
                    track.artists.first().map(String::as_str),
                )
                .is_some_and(|f| {
                    lj_analysis::text::foreign_entity(f.language, track.title.as_deref())
                })
            })
        };
        // Lent, not copied: with the text rows' bits copied, 30,000 keys were 46 MB for a moment.
        type DescriptorKey<'a> = (Option<&'a str>, Option<&'a str>, bool, Option<RowBits<'a>>);
        let key_of = |row: &SmartTrack<'_>| -> Option<DescriptorKey<'_>> {
            if !is_known.contains(row.id) {
                return None;
            }
            let track = known_of.get(row.id)?;
            Some((
                track.artist.as_deref(),
                track.artists.first().map(String::as_str),
                foreign(track),
                // The row's own text: `row.text` is this very slice.
                text_of(&track.id).map(RowBits),
            ))
        };
        let descriptor_of = |row: &SmartTrack<'_>| -> Option<Vec<f32>> {
            if !is_known.contains(row.id) {
                return None;
            }
            let track = known_of.get(row.id)?;
            let k = knowledge.as_ref()?;
            if foreign(track) {
                k.adapter_descriptor(row.text)
            } else {
                k.descriptor(
                    track.artist.as_deref(),
                    track.artists.first().map(String::as_str),
                    row.text,
                )
            }
        };
        let semantics: HashMap<String, f32> = HashMap::new();
        let _st2 = crate::stage::t("  build_press_snapshot");
        let built = build_press_snapshot(
            tracks.clone(),
            PressInputs {
                semantics: &semantics,
                stored_energies: &self.energies,
                kernel: Arc::new(Portable),
                descriptor_key_of: Some(&key_of),
                descriptor_of: Some(&descriptor_of),
                background_hub: self.config.background_hub,
                audio_revision: self.audio_revision,
                hub_cache: self.hub_cache.as_ref(),
                text_rows: lent_text.clone(),
            },
        )?;
        drop(_st2);
        let usable_metas: Vec<TrackMeta> = tracks
            .iter()
            .zip(metas)
            .filter(|(t, _)| t.audio.usable())
            .map(|(_, m)| m)
            .collect();
        if let Some(hub) = built.new_hub_cache {
            self.hub_cache = Some(hub);
        }
        let snapshot = Arc::new(ChainSnapshot::from_parts(built.snapshot, usable_metas)?);
        let active_engine_b = want_engine_b && snapshot.snapshot().semantic_text().is_some();
        self.snapshot_cache = Some(SnapshotCache {
            revision: self.index_revision,
            snapshot: Arc::clone(&snapshot),
            want_engine_b,
            engine_b: active_engine_b,
            warm: false,
        });
        self.note_snapshot_engine(active_engine_b);
        Some(snapshot)
    }

    /// `noteSnapshotEngine(engineB)`: switching engines forgets the walks.
    fn note_snapshot_engine(&mut self, engine_b: bool) {
        if engine_b != self.snapshot_engine_b {
            self.walks.clear();
        }
        self.snapshot_engine_b = engine_b;
    }

    /// `rememberWalk(through, ids, walk, companionGroups)`.
    fn remember_walk(
        &mut self,
        through: Vec<String>,
        ids: &[String],
        walk: ChainWalk,
        companion_groups: &[Vec<String>],
    ) {
        let Some(last_track) = ids.last().cloned() else {
            return;
        };
        let through_len = through.len();
        let mut all = through;
        all.extend(ids.iter().cloned());
        let start = all.len().saturating_sub(WALK_WINDOW + 1);
        let order: Vec<String> = all[start..].to_vec();
        let planned_at = (through_len as i64 - 1 - start as i64).max(0) as usize;
        self.walks.retain(|(k, _)| *k != last_track);
        self.walks.push((
            last_track,
            CachedWalk {
                walk,
                order,
                companion_groups: companion_groups.to_vec(),
                planned_at,
            },
        ));
        while self.walks.len() > WALKS_KEPT {
            self.walks.remove(0);
        }
    }

    /// `continuedWalk(seed, precedingTrackIds, companionGroups, offered)`.
    fn continued_walk(
        &self,
        seed: &str,
        preceding: &[String],
        companion_groups: &[Vec<String>],
        offered: &HashSet<&str>,
    ) -> Option<ResumedWalk> {
        let cached = self.walks.iter().rev().map(|(_, c)| c).find(|c| {
            match c.order.iter().position(|id| id == seed) {
                Some(at) => {
                    at > c.planned_at && continues_smart_plan(&c.order[c.planned_at..at], preceding)
                }
                None => false,
            }
        })?;
        let walk = cached
            .walk
            .resumed_at(seed, preceding, &|id: &str| offered.contains(id));
        let marked = joins_marked_playlist(seed, &cached.companion_groups, companion_groups);
        let at = cached.order.iter().position(|id| id == seed)?;
        Some(ResumedWalk {
            walk: if marked {
                walk.reanchored_at(seed)
            } else {
                walk
            },
            through: cached.order[..=at].to_vec(),
        })
    }
}

/// `joinsMarkedPlaylist(track, before, after)`: whether `track` is in a marked playlist of
/// `after` it was not in under `before` (playlists compare as sets).
fn joins_marked_playlist(track: &str, before: &[Vec<String>], after: &[Vec<String>]) -> bool {
    fn as_set(g: &[String]) -> Vec<&String> {
        let mut v: Vec<&String> = g.iter().collect();
        v.sort();
        v.dedup();
        v
    }
    let before_sets: Vec<Vec<&String>> = before.iter().map(|g| as_set(g)).collect();
    let after_sets: Vec<Vec<&String>> = after.iter().map(|g| as_set(g)).collect();
    if before_sets == after_sets {
        return false;
    }
    let held: Vec<&Vec<&String>> = before_sets
        .iter()
        .filter(|g| g.iter().any(|id| *id == track))
        .collect();
    after_sets
        .iter()
        .any(|g| g.iter().any(|id| *id == track) && !held.contains(&g))
}

/// A lent row compared by its floats' bits, as `contentHashCode`/`contentEquals` of a copy would.
#[derive(Clone, Copy)]
struct RowBits<'a>(&'a [f32]);

impl PartialEq for RowBits<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len()
            && self
                .0
                .iter()
                .zip(other.0)
                .all(|(a, b)| a.to_bits() == b.to_bits())
    }
}

impl Eq for RowBits<'_> {}

impl std::hash::Hash for RowBits<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        state.write_usize(self.0.len());
        for x in self.0 {
            state.write_u32(x.to_bits());
        }
    }
}

/// `currentSemTextRow(track)`: where the track's Engine B row starts in its table's buffer, if
/// its text has not changed since.
fn current_sem_text_start_of(
    text_state: &EngineText,
    sem_text_index: Option<&VectorTable>,
    identities: &IdentityDigests,
    track: &TrackDescriptor,
) -> Option<usize> {
    let target = sem_text_index?;
    let text = text_string_of(text_state, track, false);
    if text.trim().is_empty() {
        return None;
    }
    if !identities.matches(&track.id, &semantic_text_vector_identity(&text)) {
        return None;
    }
    target.half_row_start(&track.id)
}

#[cfg(test)]
mod row_bits_tests {
    use super::RowBits;
    use std::collections::HashSet;

    #[test]
    fn lent_rows_are_one_key_exactly_when_their_bits_are() {
        let rows: [&[f32]; 6] = [
            &[0.0, 1.0],
            &[-0.0, 1.0],
            &[0.0],
            &[1.0, 0.0],
            &[],
            &[f32::NAN],
        ];
        for (i, a) in rows.iter().enumerate() {
            for (j, b) in rows.iter().enumerate() {
                assert_eq!(RowBits(a) == RowBits(b), i == j, "rows {i} and {j}");
            }
        }
        // A copy elsewhere in memory is the same key.
        let copies: Vec<Vec<f32>> = rows.iter().map(|r| r.to_vec()).collect();
        let keys: HashSet<RowBits<'_>> = rows.into_iter().map(RowBits).collect();
        assert_eq!(keys.len(), rows.len());
        assert!(copies.iter().all(|c| keys.contains(&RowBits(c))));
    }
}
