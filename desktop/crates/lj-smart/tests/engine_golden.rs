// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The engine against the Kotlin golden run (`smart-golden-2026-12-15`, written by
//! `SmartGoldenExport.kt`): every scenario replayed on a fresh engine as the export drove the
//! production one, every call compared (ids, label, Engine B, personal changes), every chooser
//! queue compared pick by pick with its plan positions, and every traced pick compared candidate
//! by candidate at the hook's 1e-4 rounding.
//!
//! Release only (the debug build is too slow for 1,468 plans), and skipped with a note when the
//! folder is absent; `LJ_SMART_GOLDEN` names another location.

mod personal_support;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lj_analysis::store::{IndexStore, LoadResult, RowSink, SaveError, Snapshot};
use lj_analysis::text::EntityIndex;
use lj_history::history::{ListeningHistory, MemoryHistoryStore};
use lj_smart::chain::engine_types::EngineError;
use lj_smart::engine::chooser::{ChooserInputs, EngineNextTrackChooser, QueuePlanner};
use lj_smart::engine::{
    EmbeddingBackend, EngineStores, QueueLabel, QueuePlan, SmartEngine, TextEncoder, TracedPick,
};
use lj_smart::golden::inputs::{read_text_encoder, read_vectors};
use lj_smart::golden::model::{Call, ScenarioKind};
use lj_smart::golden::{Golden, ScenarioReplay, VectorFile};
use lj_smart::personal::model::PersonalModel;
use lj_smart::personal::term::PersonalInputs;
use lj_smart::personal::PersonalModelCache;
use lj_smart::text::SmartKnowledge;
use lj_smart::{SmartHistoryEvent, TrackDescriptor};
use personal_support::berlin_day;

/// A vector file read once, served to every engine that restores it (a read-only `IndexStore`).
struct FileRows(Arc<VectorFile>);

impl IndexStore for FileRows {
    fn load_rows(&mut self, version: &str, row: &mut RowSink<'_>) -> LoadResult {
        if version != self.0.version {
            return Ok(None);
        }
        for r in &self.0.rows {
            row(r.id.clone(), r.vector.clone(), r.identity.clone());
        }
        Ok(Some(self.0.failed.clone()))
    }

    fn save_snapshot(&mut self, _version: &str, _snapshot: &Snapshot) -> Result<(), SaveError> {
        Ok(())
    }

    fn clear(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The export's backend: no audio encoder, every embed fails.
struct NoAudio(Rc<RefCell<u32>>);

impl EmbeddingBackend for NoAudio {
    fn load_model(&mut self) -> Result<(), EngineError> {
        Ok(())
    }

    fn embed(&mut self, _track: &TrackDescriptor) -> Result<Vec<f32>, EngineError> {
        *self.0.borrow_mut() += 1;
        Err(EngineError::BackendFailure {
            message: "golden: no audio encoder".into(),
            cause: None,
        })
    }
}

/// The export's text encoder: the vectors of the strings the engine asked for, by string.
struct Lookup {
    vectors: Arc<HashMap<String, Vec<f32>>>,
    misses: Rc<RefCell<u32>>,
}

impl TextEncoder for Lookup {
    fn load(&mut self) -> bool {
        true
    }

    fn encode(&mut self, metadata: &str) -> Option<Vec<f32>> {
        let v = self.vectors.get(metadata).cloned();
        if v.is_none() {
            *self.misses.borrow_mut() += 1;
        }
        v
    }
}

/// What the replay reads once and shares between scenarios.
struct Shared {
    golden: Golden,
    knowledge: Arc<SmartKnowledge>,
    files: HashMap<String, Arc<VectorFile>>,
    encoders: HashMap<String, Arc<HashMap<String, Vec<f32>>>>,
    histories: HashMap<String, Vec<String>>,
    /// The desktop's warm-up (`warm_smart`, under `backgroundHub`) runs before every press, as
    /// the service runs it whenever it is idle: the outputs must not change.
    warm: bool,
}

impl Shared {
    fn file(&mut self, path: &str, version: &str) -> Arc<VectorFile> {
        let golden = &self.golden;
        self.files
            .entry(path.to_string())
            .or_insert_with(|| Arc::new(read_vectors(golden, path, version).expect(path)))
            .clone()
    }

    fn encoder(&mut self, library: &str) -> Arc<HashMap<String, Vec<f32>>> {
        let golden = &self.golden;
        self.encoders
            .entry(library.to_string())
            .or_insert_with(|| {
                let data =
                    read_text_encoder(golden, &format!("inputs/{library}/text")).expect(library);
                let mut map = HashMap::new();
                for (i, s) in data.strings.iter().enumerate() {
                    map.insert(s.clone(), data.vector(i).unwrap_or_default().to_vec());
                }
                Arc::new(map)
            })
            .clone()
    }

    fn history_lines(&mut self, path: &str) -> Vec<String> {
        let golden = &self.golden;
        self.histories
            .entry(path.to_string())
            .or_insert_with(|| {
                let bytes = std::fs::read(golden.path(path).expect(path)).expect(path);
                String::from_utf8(bytes)
                    .expect(path)
                    .lines()
                    .filter(|l| !l.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .clone()
    }
}

/// The tallies of one replay.
#[derive(Default)]
struct Tally {
    calls: usize,
    exact: usize,
    plans: usize,
    plans_exact: usize,
    queues: usize,
    queues_exact: usize,
    traces: usize,
    traces_exact: usize,
    mismatches: Vec<String>,
    /// Planning time of each call on the 3,030-track library.
    big_library: Vec<Duration>,
    encoder_misses: u32,
    embeds: u32,
}

impl Tally {
    fn note(&mut self, line: String) {
        if self.mismatches.len() < 40 {
            self.mismatches.push(line);
        }
    }
}

/// The engine's answer against one recorded call; true when every compared field is equal.
fn compare_call(t: &mut Tally, call: &Call, got: &QueuePlan, engine_b: bool) -> bool {
    t.calls += 1;
    let label = match got.label {
        QueueLabel::AudioGeometry => "audio-geometry",
        QueueLabel::Metadata => "metadata",
        QueueLabel::MetadataSeedUnanalysed => "metadata-seed-unanalysed",
        QueueLabel::Unlabelled => "none",
    };
    let got_engine_b = (got.label == QueueLabel::AudioGeometry).then_some(engine_b);
    let mut problems = Vec::new();
    if got.ids != call.out.ids {
        let first = got
            .ids
            .iter()
            .zip(&call.out.ids)
            .position(|(a, b)| a != b)
            .unwrap_or(got.ids.len().min(call.out.ids.len()));
        problems.push(format!(
            "ids differ at {first} ({} vs {} ids)",
            got.ids.len(),
            call.out.ids.len()
        ));
    }
    if label != call.out.label.name() {
        problems.push(format!("label {label} vs {}", call.out.label.name()));
    }
    if got_engine_b != call.out.engine_b {
        problems.push(format!(
            "engineB {got_engine_b:?} vs {:?}",
            call.out.engine_b
        ));
    }
    if got.personal_changed != call.out.personal_changed {
        problems.push(format!(
            "personalChanged {:?} vs {:?}",
            got.personal_changed, call.out.personal_changed
        ));
    }
    if i64::from(got.seed_embed_attempts) != i64::from(call.seed_embed_attempts) {
        problems.push(format!(
            "embeds {} vs {}",
            got.seed_embed_attempts, call.seed_embed_attempts
        ));
    }
    if problems.is_empty() {
        t.exact += 1;
        true
    } else {
        t.note(format!(
            "{} seq {} seed {}: {}",
            call.scenario,
            call.seq,
            call.seed,
            problems.join("; ")
        ));
        false
    }
}

/// The traced picks of one call against the recorded ones.
fn compare_traces(t: &mut Tally, seq: i64, got: &[TracedPick], replay: &ScenarioReplay) {
    let want: Vec<_> = replay.traces.iter().filter(|r| r.seq == seq).collect();
    if got.len() != want.len() {
        t.note(format!(
            "{} seq {seq}: {} traced picks vs {}",
            replay.scenario.scenario,
            got.len(),
            want.len()
        ));
    }
    for (g, w) in got.iter().zip(&want) {
        t.traces += 1;
        let mut same = g.seed == w.seed
            && g.pick == w.pick
            && g.position as i64 == i64::from(w.position)
            && g.candidates.len() == w.candidates.len();
        if same {
            for (gc, wc) in g.candidates.iter().zip(&w.candidates) {
                let mut want_values = vec![wc.score as f32, wc.correction as f32];
                want_values.extend(wc.features.iter().map(|&x| x as f32));
                if gc.0 != wc.id
                    || gc.1.iter().zip(&want_values).any(|(a, b)| {
                        !lj_smart::kt::same_bits_f32(*a, *b) && !(*a == 0.0 && *b == 0.0)
                    })
                {
                    same = false;
                    t.note(format!(
                        "{} seq {seq} pick {}: candidate {} {:?} vs {} {:?}",
                        replay.scenario.scenario, w.position, gc.0, gc.1, wc.id, want_values
                    ));
                    break;
                }
            }
        } else {
            t.note(format!(
                "{} seq {seq}: trace {} at {} ({} candidates) vs {} at {} ({})",
                replay.scenario.scenario,
                g.pick,
                g.position,
                g.candidates.len(),
                w.pick,
                w.position,
                w.candidates.len()
            ));
        }
        if same {
            t.traces_exact += 1;
        }
    }
    let _ = t.traces;
}

/// A fresh engine for `replay`, restored and synchronised as `buildEngine` does.
fn engine_for(
    shared: &mut Shared,
    replay: &ScenarioReplay,
    embeds: Rc<RefCell<u32>>,
    misses: Rc<RefCell<u32>>,
) -> SmartEngine {
    let s = &replay.scenario;
    let files = &s.files;
    let audio = shared.file(&files.audio.path, &files.audio.version);
    let energy = shared.file(&files.energy.path, &files.energy.version);
    let text = shared.file(&files.text.path, &files.text.version);
    let sem = files
        .engine_b_text
        .as_ref()
        .map(|f| shared.file(&f.path, &f.version));
    let stores = EngineStores {
        audio: Box::new(FileRows(audio)),
        text: Some(Box::new(FileRows(text))),
        energy: Some(Box::new(FileRows(energy))),
        sem_text: sem.map(|f| Box::new(FileRows(f)) as Box<dyn IndexStore + Send>),
    };
    let encoder = Lookup {
        vectors: shared.encoder(&s.library),
        misses,
    };
    let mut config = s.engine_config.clone();
    if shared.warm {
        // The warm-up runs only under `backgroundHub`, whose kept hub is the computed one.
        config.background_hub = true;
    }
    let mut engine = SmartEngine::new(
        config,
        stores,
        Box::new(NoAudio(embeds)),
        Some(Box::new(encoder)),
        Some(Arc::clone(&shared.knowledge)),
    );
    engine.initialize();
    engine.synchronize_library(&replay.library.tracks, true, &HashSet::new());
    engine
}

/// Records each `continueSmartQueue` the chooser makes, with the engine's flag after it.
struct Recorder<'a> {
    engine: &'a mut SmartEngine,
    made: Vec<(QueuePlan, bool, Vec<TracedPick>, Duration)>,
    traced: Rc<RefCell<Vec<TracedPick>>>,
}

impl QueuePlanner for Recorder<'_> {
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
        self.traced.borrow_mut().clear();
        let started = Instant::now();
        let plan = self.engine.continue_smart_queue(
            seed,
            library,
            length,
            history,
            companion_groups,
            preceding_track_ids,
            personal,
        );
        let took = started.elapsed();
        let traces = std::mem::take(&mut *self.traced.borrow_mut());
        self.made
            .push((plan.clone(), self.engine.snapshot_engine_b(), traces, took));
        plan
    }
}

/// The export's chooser wiring (`topupScenario`).
struct Inputs {
    library: Vec<TrackDescriptor>,
    groups: Vec<Vec<String>>,
    personal: bool,
    use_favourites: bool,
    favourites: Vec<String>,
    playlists: Vec<Vec<String>>,
    history: ListeningHistory<MemoryHistoryStore>,
    base: Arc<Vec<SmartHistoryEvent>>,
    cache: PersonalModelCache,
    now: Arc<AtomicI64>,
}

impl ChooserInputs for Inputs {
    fn companion_groups(&self) -> Vec<Vec<String>> {
        self.groups.clone()
    }

    fn learn_from_habits(&self) -> bool {
        self.personal
    }

    fn library(&self) -> Arc<[TrackDescriptor]> {
        self.library.clone().into()
    }

    fn personal_model(&mut self, library: &[TrackDescriptor]) -> Option<Arc<PersonalModel>> {
        self.cache
            .model(&self.history, library, false)
            .expect("personal model")
    }

    fn favourites(&self) -> Vec<String> {
        self.favourites.clone()
    }

    fn use_favourites(&self) -> bool {
        self.use_favourites
    }

    fn personal_playlists(&self) -> Vec<Vec<String>> {
        self.playlists.clone()
    }

    fn smart_history(&mut self, current: &TrackDescriptor) -> Vec<SmartHistoryEvent> {
        let mut events = self.base.as_ref().clone();
        let newest = events.last().map_or(i64::MIN, |e| e.started_at_ms);
        events.push(SmartHistoryEvent {
            track_id: lj_history::types::TrackId::new(&current.id),
            started_at_ms: self.now.load(Ordering::SeqCst).max(newest.wrapping_add(1)),
            played_fraction: 1.0,
            completed: true,
            skipped: false,
        });
        events
    }
}

fn replay_start(shared: &mut Shared, replay: &ScenarioReplay, t: &mut Tally) {
    let embeds = Rc::new(RefCell::new(0));
    let misses = Rc::new(RefCell::new(0));
    let mut engine = engine_for(shared, replay, embeds.clone(), misses.clone());
    let traced: Rc<RefCell<Vec<TracedPick>>> = Rc::new(RefCell::new(Vec::new()));
    let big = replay.library.tracks.len() == 3030;
    for rc in &replay.calls {
        let call = &rc.call;
        let library: Vec<TrackDescriptor> = rc
            .library_rows
            .iter()
            .map(|&r| replay.library.tracks[r].clone())
            .collect();
        let seed = &replay.library.tracks[rc.seed_row];
        let history: Vec<SmartHistoryEvent> = rc.history().cloned().collect();
        traced.borrow_mut().clear();
        if call.traced {
            let sink = traced.clone();
            engine.set_trace_sink(Some(Box::new(move |p| sink.borrow_mut().push(p))));
        } else {
            engine.set_trace_sink(None);
        }
        if shared.warm {
            engine.warm_smart();
        }
        let started = Instant::now();
        let plan = engine.smart_queue(
            seed,
            &library,
            call.length,
            &history,
            &call.companion_groups,
        );
        if big {
            t.big_library.push(started.elapsed());
        }
        compare_call(t, call, &plan, engine.snapshot_engine_b());
        let got = std::mem::take(&mut *traced.borrow_mut());
        compare_traces(t, call.seq, &got, replay);
    }
    t.embeds += *embeds.borrow();
    t.encoder_misses += *misses.borrow();
}

fn replay_chooser(shared: &mut Shared, replay: &ScenarioReplay, t: &mut Tally) {
    let s = &replay.scenario;
    let ScenarioKind::Chooser {
        personal_layers,
        use_favourites,
        recent_window,
        hops,
        press_gap_ms,
        ..
    } = s.settings.kind.clone()
    else {
        return;
    };
    let embeds = Rc::new(RefCell::new(0));
    let misses = Rc::new(RefCell::new(0));
    let mut engine = engine_for(shared, replay, embeds.clone(), misses.clone());
    let traced: Rc<RefCell<Vec<TracedPick>>> = Rc::new(RefCell::new(Vec::new()));
    let lines = match &s.history.log {
        Some(log) => shared.history_lines(log),
        None => Vec::new(),
    };
    let base: Arc<Vec<SmartHistoryEvent>> = replay
        .calls
        .first()
        .map(|c| c.history_base.clone())
        .unwrap_or_default();
    let now = Arc::new(AtomicI64::new(s.clock_ms));
    let text = engine.text();
    let clock = now.clone();
    let cache = PersonalModelCache::new(
        Box::new(move |track: &TrackDescriptor| Ok(text.artist_keys_of(track))),
        Box::new(berlin_day),
        Box::new(move || clock.load(Ordering::SeqCst)),
    );
    let mut inputs = Inputs {
        library: replay.library.tracks.clone(),
        groups: s.companion_groups.clone(),
        personal: personal_layers,
        use_favourites,
        favourites: s.favourites.clone(),
        playlists: s.personal_playlists.clone(),
        history: ListeningHistory::new(MemoryHistoryStore::new(lines)),
        base,
        cache,
        now: now.clone(),
    };
    let mut chooser = EngineNextTrackChooser::new();
    let big = replay.library.tracks.len() == 3030;
    let mut calls = replay.calls.iter();
    let row_of: HashMap<&str, usize> = replay
        .library
        .tracks
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id.as_str(), i))
        .collect();
    for queue in &replay.queues {
        t.queues += 1;
        assert_eq!(queue.clock_ms, now.load(Ordering::SeqCst), "{}", s.scenario);
        let seed = replay.library.tracks[row_of[queue.seed.as_str()]].clone();
        let mut played = vec![seed];
        let mut picks: Vec<(String, usize, bool)> = Vec::new();
        let mut stopped = "hops";
        for _ in 0..hops {
            let queued: HashSet<&str> = played.iter().map(|t| t.id.as_str()).collect();
            let candidates: Vec<TrackDescriptor> = replay
                .library
                .tracks
                .iter()
                .filter(|t| !queued.contains(t.id.as_str()))
                .cloned()
                .collect();
            let before = played.len() - 1;
            let start = before.saturating_sub(recent_window as usize);
            let recent: Vec<String> = played[start..before].iter().map(|t| t.id.clone()).collect();
            let current = played[before].clone();
            if shared.warm {
                engine.warm_smart();
            }
            let mut recorder = Recorder {
                engine: &mut engine,
                made: Vec::new(),
                traced: traced.clone(),
            };
            let tracing = calls.clone().next().is_some_and(|c| c.call.traced);
            if tracing {
                let sink = traced.clone();
                recorder
                    .engine
                    .set_trace_sink(Some(Box::new(move |p| sink.borrow_mut().push(p))));
            } else {
                recorder.engine.set_trace_sink(None);
            }
            let choice = chooser.choose(&mut recorder, &mut inputs, &current, &recent, &candidates);
            let planned = !recorder.made.is_empty();
            for (plan, engine_b, traces, took) in recorder.made {
                t.plans += 1;
                if big {
                    t.big_library.push(took);
                }
                match calls.next() {
                    Some(rc) => {
                        let call = &rc.call;
                        let mut ok = call.seed == current.id
                            && call.preceding_track_ids.as_deref() == Some(&recent[..])
                            && call.library.count as usize == candidates.len();
                        if !ok {
                            t.note(format!(
                                "{} seq {}: inputs differ (seed {} vs {}, preceding {:?} vs {:?})",
                                s.scenario,
                                call.seq,
                                current.id,
                                call.seed,
                                recent,
                                call.preceding_track_ids
                            ));
                        }
                        ok &= compare_call(t, call, &plan, engine_b);
                        compare_traces(t, call.seq, &traces, replay);
                        if ok {
                            t.plans_exact += 1;
                        }
                    }
                    None => t.note(format!("{}: a plan beyond the recorded calls", s.scenario)),
                }
            }
            match choice {
                Some(c) => {
                    picks.push((c.track.id.clone(), c.plan_position, planned));
                    played.push(c.track);
                }
                None => {
                    stopped = "abstained";
                    break;
                }
            }
        }
        let same = stopped == queue.stopped
            && picks.len() == queue.picks.len()
            && picks.iter().zip(&queue.picks).all(|(g, w)| {
                g.0 == w.id
                    && g.1 as i64 == i64::from(w.plan_position)
                    && g.2 == w.planned_by.is_some()
            });
        if same {
            t.queues_exact += 1;
        } else {
            let first = picks
                .iter()
                .zip(&queue.picks)
                .position(|(g, w)| g.0 != w.id || g.1 as i64 != i64::from(w.plan_position));
            t.note(format!(
                "{} seed {} press {}: queue differs (first at {first:?}, {} vs {} picks, {stopped} vs {})",
                s.scenario,
                queue.seed,
                queue.press,
                picks.len(),
                queue.picks.len(),
                queue.stopped
            ));
        }
        now.fetch_add(press_gap_ms, Ordering::SeqCst);
    }
    if calls.next().is_some() {
        t.note(format!("{}: recorded calls left over", s.scenario));
    }
    t.embeds += *embeds.borrow();
    t.encoder_misses += *misses.borrow();
}

fn knowledge() -> Option<SmartKnowledge> {
    let dir = lj_analysis::assets::models_dir();
    let pack = std::fs::read(dir.join("artist_knowledge.bin")).ok()?;
    let entities = EntityIndex::parse(std::fs::read(dir.join("music_entities_250k.bin")).ok()?)?;
    let adapter = std::fs::read(dir.join("artist_adapter.bin")).ok();
    Some(SmartKnowledge::new(
        Some(entities),
        Some(pack),
        adapter.as_deref(),
    ))
}

#[test]
#[cfg_attr(debug_assertions, ignore = "release only: run with --release")]
fn every_golden_call_queue_and_trace_matches_the_kotlin_engine() {
    replay_every_scenario(false);
}

/// The desktop keeps the snapshot its warm-up builds and hands it to the next press when that
/// press's history adds no row to it: every call, plan, queue and trace stays the Kotlin's with
/// the warm-up run before every press (and `backgroundHub` on in every scenario).
#[test]
#[cfg_attr(debug_assertions, ignore = "release only: run with --release")]
fn the_warm_up_before_every_press_changes_no_output() {
    replay_every_scenario(true);
}

fn replay_every_scenario(warm: bool) {
    let Some(golden) = Golden::locate() else {
        eprintln!("skipped: no golden folder (set LJ_SMART_GOLDEN)");
        return;
    };
    let Some(knowledge) = knowledge() else {
        eprintln!("skipped: the artist assets are missing");
        return;
    };
    let mut shared = Shared {
        golden: golden.clone(),
        knowledge: Arc::new(knowledge),
        files: HashMap::new(),
        encoders: HashMap::new(),
        histories: HashMap::new(),
        warm,
    };
    let started = Instant::now();
    let mut t = Tally::default();
    let mut scenarios = 0;
    let mut recorded_queues = 0;
    let mut recorded_traces = 0;
    let mut recorded_calls = 0;
    for replay in golden.stream().expect("golden stream") {
        let replay = replay.expect("scenario");
        scenarios += 1;
        recorded_calls += replay.calls.len();
        recorded_queues += replay.queues.len();
        recorded_traces += replay.traces.len();
        match replay.scenario.settings.kind {
            ScenarioKind::SmartQueue { .. } => replay_start(&mut shared, &replay, &mut t),
            ScenarioKind::Chooser { .. } => replay_chooser(&mut shared, &replay, &mut t),
        }
    }
    let elapsed = started.elapsed();
    let mut big = t.big_library.clone();
    big.sort();
    let median = big.get(big.len() / 2).copied().unwrap_or_default();
    let worst = big.last().copied().unwrap_or_default();
    eprintln!(
        "golden replay{}: {scenarios} scenarios, calls {}/{} exact ({recorded_calls} recorded), chooser plans {}/{}, \
         queues {}/{} ({recorded_queues} recorded), traced picks {}/{} ({recorded_traces} recorded), \
         embeds {}, encoder misses {}, {:.1} s; 3,030-track library: {} plans, median {:.1} ms, worst {:.1} ms",
        if warm { " (warm-up before every press)" } else { "" },
        t.exact,
        t.calls,
        t.plans_exact,
        t.plans,
        t.queues_exact,
        t.queues,
        t.traces_exact,
        t.traces,
        t.embeds,
        t.encoder_misses,
        elapsed.as_secs_f64(),
        big.len(),
        median.as_secs_f64() * 1000.0,
        worst.as_secs_f64() * 1000.0,
    );
    for m in &t.mismatches {
        eprintln!("  {m}");
    }
    assert_eq!(scenarios, 55);
    assert_eq!(recorded_calls, 1468);
    assert_eq!(t.calls, recorded_calls, "every recorded call was made");
    assert_eq!(t.queues, recorded_queues);
    assert_eq!(t.traces, recorded_traces, "every recorded trace was made");
    assert_eq!(t.embeds, 8, "the export's embed count");
    assert_eq!(t.encoder_misses, 0);
    assert!(t.mismatches.is_empty(), "{} mismatches", t.mismatches.len());
    assert_eq!(t.exact, recorded_calls);
    assert_eq!(t.queues_exact, recorded_queues);
    assert_eq!(t.traces_exact, recorded_traces);
}
