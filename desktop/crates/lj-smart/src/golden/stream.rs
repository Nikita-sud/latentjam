// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The golden scenario by scenario, as a replay needs it: each scenario (one fresh engine) with
//! its library, its calls in execution order with their inputs resolved, its chooser queues and
//! its traces. The outputs are streamed: one scenario's records are held at a time.

use std::collections::HashMap;
use std::iter::Peekable;
use std::sync::Arc;

use super::inputs::{read_all, Jsonl};
use super::model::{Call, Queue, Scenario, SmartHistoryEvent, Trace, TrackDescriptor};
use super::{Golden, GoldenError, Result};

/// `out/scenarios.jsonl`.
pub const SCENARIOS: &str = "out/scenarios.jsonl";
/// `out/calls.jsonl`.
pub const CALLS: &str = "out/calls.jsonl";
/// `out/queues.jsonl`.
pub const QUEUES: &str = "out/queues.jsonl";
/// `out/traces.jsonl`.
pub const TRACES: &str = "out/traces.jsonl";

/// A library as the engine got it: its rows in `library.jsonl` order and their positions.
#[derive(Debug, Clone)]
pub struct Library {
    /// The file, relative to the golden folder.
    pub file: String,
    /// The rows, in engine row order.
    pub tracks: Vec<TrackDescriptor>,
    row_of: HashMap<String, usize>,
}

impl Library {
    /// Reads `relative`; a repeated id is an error.
    pub fn read(golden: &Golden, relative: &str) -> Result<Library> {
        let tracks: Vec<TrackDescriptor> = read_all(golden, relative)?;
        let mut row_of = HashMap::with_capacity(tracks.len());
        for (i, t) in tracks.iter().enumerate() {
            if row_of.insert(t.id.clone(), i).is_some() {
                return Err(GoldenError::at(
                    relative,
                    i + 1,
                    format!("track {} repeated", t.id),
                ));
            }
        }
        Ok(Library {
            file: relative.to_string(),
            tracks,
            row_of,
        })
    }

    /// The position of `id`.
    pub fn row_of(&self, id: &str) -> Option<usize> {
        self.row_of.get(id).copied()
    }

    /// The audio rows the engine keeps, as `(library position, row)` in library order: rows whose
    /// stored identity equals `audioVectorIdentity` of the track's descriptor (others are stale
    /// and dropped; in the golden, 30 short tracks of L01 carry the long-track identity).
    pub fn current_audio_rows<'a>(
        &self,
        file: &'a super::inputs::VectorFile,
    ) -> Vec<(usize, &'a lj_analysis::store::StoredRow)> {
        let mut by_row: Vec<Option<&lj_analysis::store::StoredRow>> = vec![None; self.tracks.len()];
        for r in &file.rows {
            let Some(at) = self.row_of(&r.id) else {
                continue;
            };
            let t = &self.tracks[at];
            let want = lj_analysis::identity::audio_vector_identity(
                t.audio_uri.as_deref(),
                t.duration_ms,
                t.source_revision.as_deref(),
            );
            if r.identity.as_deref() == Some(want.as_str()) {
                by_row[at] = Some(r);
            }
        }
        by_row
            .into_iter()
            .enumerate()
            .filter_map(|(i, r)| r.map(|r| (i, r)))
            .collect()
    }

    /// Whether `id` is in the library.
    pub fn contains(&self, id: &str) -> bool {
        self.row_of.contains_key(id)
    }
}

/// One call with its inputs resolved against the scenario's files.
#[derive(Debug, Clone)]
pub struct ResolvedCall {
    /// The call as recorded (inputs and expected output).
    pub call: Call,
    /// The library handed to the engine: positions in [`ScenarioReplay::library`], in order (the
    /// whole library minus `excluded`).
    pub library_rows: Vec<usize>,
    /// The seed's position in the library.
    pub seed_row: usize,
    /// The base history (`smart_history_events.jsonl`), shared; empty without one.
    pub history_base: Arc<Vec<SmartHistoryEvent>>,
    /// The event of the playing seed, appended after the base: played fraction 1, completed.
    pub current_event: SmartHistoryEvent,
}

impl ResolvedCall {
    /// The history the engine got: the base events, then the current one.
    pub fn history(&self) -> impl Iterator<Item = &SmartHistoryEvent> {
        self.history_base
            .iter()
            .chain(std::iter::once(&self.current_event))
    }

    /// The marked playlists (companion groups) of the call.
    pub fn companion_groups(&self) -> &[Vec<String>] {
        &self.call.companion_groups
    }
}

/// One scenario: a fresh engine and everything it was asked and answered.
#[derive(Debug, Clone)]
pub struct ScenarioReplay {
    /// The scenario line.
    pub scenario: Scenario,
    /// Its library (shared between consecutive scenarios over the same file).
    pub library: Arc<Library>,
    /// Its calls, in execution order (`seq` ascending).
    pub calls: Vec<ResolvedCall>,
    /// Its chooser queues, in file order.
    pub queues: Vec<Queue>,
    /// Its traces, in file order.
    pub traces: Vec<Trace>,
}

/// The scenarios in file order, each with its calls, queues and traces; see [`Golden::stream`].
pub struct GoldenStream {
    golden: Golden,
    scenarios: std::vec::IntoIter<Scenario>,
    calls: Peekable<Jsonl<Call>>,
    queues: Peekable<Jsonl<Queue>>,
    traces: Peekable<Jsonl<Trace>>,
    library: Option<Arc<Library>>,
    history: Option<(String, Arc<Vec<SmartHistoryEvent>>)>,
    last_seq: i64,
    done: bool,
}

impl Golden {
    /// Every scenario line.
    pub fn scenarios(&self) -> Result<Vec<Scenario>> {
        read_all(self, SCENARIOS)
    }

    /// The scenarios one at a time with their records (see [`GoldenStream`]).
    pub fn stream(&self) -> Result<GoldenStream> {
        Ok(GoldenStream {
            golden: self.clone(),
            scenarios: self.scenarios()?.into_iter(),
            calls: Jsonl::open(self, CALLS)?.peekable(),
            queues: Jsonl::open(self, QUEUES)?.peekable(),
            traces: Jsonl::open(self, TRACES)?.peekable(),
            library: None,
            history: None,
            last_seq: 0,
            done: false,
        })
    }

    /// `smart_history_events.jsonl` at `relative`.
    pub fn smart_events(&self, relative: &str) -> Result<Vec<SmartHistoryEvent>> {
        read_all(self, relative)
    }
}

/// Takes the records of `engine` from the front of `records`.
fn take_engine<T>(
    records: &mut Peekable<impl Iterator<Item = Result<T>>>,
    engine: &str,
    engine_of: impl Fn(&T) -> &str,
) -> Result<Vec<T>> {
    let mut out = Vec::new();
    loop {
        match records.peek() {
            Some(Ok(r)) if engine_of(r) == engine => {}
            Some(Ok(_)) | None => return Ok(out),
            Some(Err(_)) => {
                return Err(match records.next() {
                    Some(Err(e)) => e,
                    _ => GoldenError::new("?", "lost an error"),
                })
            }
        }
        if let Some(Ok(r)) = records.next() {
            out.push(r);
        }
    }
}

impl GoldenStream {
    fn library(&mut self, relative: &str) -> Result<Arc<Library>> {
        if let Some(l) = &self.library {
            if l.file == relative {
                return Ok(l.clone());
            }
        }
        let l = Arc::new(Library::read(&self.golden, relative)?);
        self.library = Some(l.clone());
        Ok(l)
    }

    fn history(&mut self, relative: &str) -> Result<Arc<Vec<SmartHistoryEvent>>> {
        if let Some((file, h)) = &self.history {
            if file == relative {
                return Ok(h.clone());
            }
        }
        let h = Arc::new(self.golden.smart_events(relative)?);
        self.history = Some((relative.to_string(), h.clone()));
        Ok(h)
    }

    fn resolve(
        &mut self,
        scenario: &Scenario,
        library: &Library,
        call: Call,
    ) -> Result<ResolvedCall> {
        let fail = |m: String| GoldenError::new(CALLS, format!("call {}: {m}", call.seq));
        if call.scenario != scenario.scenario {
            return Err(fail(format!(
                "scenario {:?} under engine {} of {:?}",
                call.scenario, call.engine, scenario.scenario
            )));
        }
        if call.seq <= self.last_seq {
            return Err(fail(format!("seq after {}", self.last_seq)));
        }
        self.last_seq = call.seq;
        if call.library.base != "all" {
            return Err(fail(format!("library base {:?}", call.library.base)));
        }
        let seed_row = library
            .row_of(&call.seed)
            .ok_or_else(|| fail(format!("seed {} not in the library", call.seed)))?;
        let mut excluded = vec![false; library.tracks.len()];
        for id in &call.library.excluded {
            let row = library
                .row_of(id)
                .ok_or_else(|| fail(format!("excluded {id} not in the library")))?;
            if excluded[row] {
                return Err(fail(format!("excluded {id} twice")));
            }
            excluded[row] = true;
        }
        let library_rows: Vec<usize> = (0..library.tracks.len())
            .filter(|&r| !excluded[r])
            .collect();
        if library_rows.len() as i64 != call.library.count {
            return Err(fail(format!(
                "library count {} but {} rows remain",
                call.library.count,
                library_rows.len()
            )));
        }
        let history_base = match &call.history.base {
            None => Arc::new(Vec::new()),
            Some(file) => self.history(file)?,
        };
        if history_base.len() as i64 != call.history.base_count {
            return Err(fail(format!(
                "history baseCount {} but {} events",
                call.history.base_count,
                history_base.len()
            )));
        }
        if call.history.current.track_id != call.seed {
            return Err(fail("the current event is not the seed's".into()));
        }
        let current_event = SmartHistoryEvent {
            track_id: lj_history::types::TrackId::new(&call.seed),
            started_at_ms: call.history.current.started_at_ms,
            played_fraction: 1.0,
            completed: true,
            skipped: false,
        };
        Ok(ResolvedCall {
            call,
            library_rows,
            seed_row,
            history_base,
            current_event,
        })
    }

    fn next_scenario(&mut self, scenario: Scenario) -> Result<ScenarioReplay> {
        let library = self.library(&scenario.library_file.clone())?;
        if library.tracks.len() as i64 != scenario.library_rows {
            return Err(GoldenError::new(
                SCENARIOS,
                format!(
                    "{}: libraryRows {} but {} rows",
                    scenario.scenario,
                    scenario.library_rows,
                    library.tracks.len()
                ),
            ));
        }
        let engine = scenario.engine.clone();
        let calls = take_engine(&mut self.calls, &engine, |c: &Call| &c.engine)?;
        let mut resolved = Vec::with_capacity(calls.len());
        for call in calls {
            resolved.push(self.resolve(&scenario, &library, call)?);
        }
        let queues = take_engine(&mut self.queues, &engine, |q: &Queue| &q.engine)?;
        let traces = take_engine(&mut self.traces, &engine, |t: &Trace| &t.engine)?;
        for q in &queues {
            if q.scenario != scenario.scenario {
                return Err(GoldenError::new(
                    QUEUES,
                    format!("queue of {:?} under {engine}", q.scenario),
                ));
            }
        }
        for t in &traces {
            if t.scenario != scenario.scenario {
                return Err(GoldenError::new(
                    TRACES,
                    format!("trace of {:?} under {engine}", t.scenario),
                ));
            }
        }
        Ok(ScenarioReplay {
            scenario,
            library,
            calls: resolved,
            queues,
            traces,
        })
    }

    fn leftovers(&mut self) -> Result<()> {
        let left = |file: &str, engine: Option<String>| match engine {
            Some(e) => Err(GoldenError::new(
                file,
                format!(
                    "records of engine {e} after the last scenario that matches, or out of order"
                ),
            )),
            None => Ok(()),
        };
        let engine_of_call = self.calls.next().transpose()?.map(|c| c.engine);
        left(CALLS, engine_of_call)?;
        let engine_of_queue = self.queues.next().transpose()?.map(|q| q.engine);
        left(QUEUES, engine_of_queue)?;
        let engine_of_trace = self.traces.next().transpose()?.map(|t| t.engine);
        left(TRACES, engine_of_trace)
    }
}

impl Iterator for GoldenStream {
    type Item = Result<ScenarioReplay>;

    fn next(&mut self) -> Option<Result<ScenarioReplay>> {
        if self.done {
            return None;
        }
        match self.scenarios.next() {
            Some(s) => {
                let r = self.next_scenario(s);
                if r.is_err() {
                    self.done = true;
                }
                Some(r)
            }
            None => {
                self.done = true;
                match self.leftovers() {
                    Ok(()) => None,
                    Err(e) => Some(Err(e)),
                }
            }
        }
    }
}
