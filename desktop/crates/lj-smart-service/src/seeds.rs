// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The seed SMART plans from when it is not analysed yet. The phone's engine embeds it inside the
//! plan (`planAudioQueue`); here the analysis process does, ahead of everything else
//! ([`lj_app_analysis::Analysis::analyse_first`]), and SMART's thread waits for it, for a while:
//! the engine's [`EmbeddingBackend`]. Only a plan asks, never a row served from one, so a queue
//! that goes on asks once in twelve rows at most.

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use lj_app_analysis::{FirstReply, FirstRows};
use lj_smart::chain::engine_types::EngineError;
use lj_smart::engine::EmbeddingBackend;
use lj_smart::TrackDescriptor;

use crate::service::Input;

/// How long a SMART queue waits for its seed's sound before it is planned from the tags. The song
/// plays meanwhile, so the wait costs only what the listener sees: "choosing", and Next with
/// nowhere to go. A new analysis process with one song took 0.2-0.43 s on a busy Apple laptop;
/// this is over ten times that, for a slow computer. A vector that comes later still counts
/// ([`Input::SeedReady`]).
pub const SEED_WAIT: Duration = Duration::from_secs(5);

/// The same for a start that plays only once it is planned (For You, the Map): nothing new plays
/// meanwhile, so it waits just over twice the slowest measured start.
pub const PLANNED_START_WAIT: Duration = Duration::from_secs(1);

/// Asks the analysis for one song ([`lj_app_analysis::Analysis::analyse_first`]).
pub type AnalyseFirst = Arc<dyn Fn(lj_core::Track, FirstReply) + Send + Sync>;

/// Who waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Waiter {
    /// The player's queue ([`Input::Request`]).
    Queue,
    /// A planned start ([`Input::Plan`]).
    Start,
}

/// What an input does to a wait under way when it is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ends {
    /// The player's newer request: it gave up the one before.
    Queue,
    /// A newer planned start, SMART off, the analysis deleted, the end.
    Any,
}

/// Inputs sent and taken: more sent than taken means one waits behind the plan being made.
#[derive(Default)]
struct Waiting {
    sent: u64,
    taken: u64,
}

impl Waiting {
    fn any(&self) -> bool {
        self.sent > self.taken
    }
}

/// What an asked song's file was: a vector of another state of it is not used.
type Revision = (u64, i64);

#[derive(Default)]
struct State {
    analyse: Option<AnalyseFirst>,
    /// The seed of the plan being made, when its sound would be used.
    offered: Option<(lj_core::Track, Waiter)>,
    /// Songs asked for and not answered; true once a wait for one ran out: no plan waits again.
    asked: HashMap<String, bool>,
    /// The song waited for.
    waiting: Option<String>,
    /// The latest song's rows, until a plan takes them.
    ready: Option<(String, Revision, FirstRows)>,
    text: [Option<Vec<f32>>; 2],
    queue: Waiting,
    any: Waiting,
    /// The plan just made took a song's rows.
    adopted: bool,
}

pub(crate) struct Seeds {
    state: Mutex<State>,
    wake: Condvar,
    /// SMART's thread, told of rows that came after their wait.
    tx: Mutex<Sender<Input>>,
}

impl Seeds {
    pub(crate) fn new(tx: Sender<Input>) -> Seeds {
        Seeds {
            state: Mutex::default(),
            wake: Condvar::new(),
            tx: Mutex::new(tx),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn connect(&self, analyse: AnalyseFirst) {
        self.lock().analyse = Some(analyse);
    }

    /// `input` is about to be sent: a wait it ends, ends.
    pub(crate) fn sending(&self, input: &Input) {
        let mut s = self.lock();
        match input.ends() {
            Some(Ends::Queue) => s.queue.sent += 1,
            Some(Ends::Any) => s.any.sent += 1,
            None => return,
        }
        self.wake.notify_all();
    }

    pub(crate) fn taking(&self, input: &Input) {
        let mut s = self.lock();
        match input.ends() {
            Some(Ends::Queue) => s.queue.taken += 1,
            Some(Ends::Any) => s.any.taken += 1,
            None => {}
        }
    }

    /// The player gave up the request being answered: a newer one waits.
    pub(crate) fn given_up(&self) -> bool {
        self.lock().queue.any()
    }

    /// The plan made next is of `seed`; `None`: its sound would not be used.
    pub(crate) fn offer(&self, seed: Option<lj_core::Track>, waiter: Waiter) {
        let mut s = self.lock();
        s.offered = seed.map(|t| (t, waiter));
        s.adopted = false;
    }

    /// Whether the plan just made took rows the analysis had just made.
    pub(crate) fn adopted(&self) -> bool {
        self.lock().adopted
    }

    /// The analysis was deleted.
    pub(crate) fn forget(&self) {
        self.lock().ready = None;
    }

    /// The analysis answered for `id`.
    fn answered(&self, id: String, revision: Revision, rows: Option<FirstRows>) {
        let mut s = self.lock();
        s.asked.remove(&id);
        let late = rows.is_some() && s.waiting.as_ref() != Some(&id);
        if let Some(rows) = rows {
            s.ready = Some((id.clone(), revision, rows));
        }
        self.wake.notify_all();
        drop(s);
        if late {
            let tx = self.tx.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = tx.send(Input::SeedReady(id));
        }
    }
}

/// The backend the engine plans with.
pub(crate) struct AnalysedElsewhere(pub(crate) Arc<Seeds>);

impl AnalysedElsewhere {
    fn rows_of(&self, id: &str) -> Option<FirstRows> {
        let seeds = &self.0;
        let mut s = seeds.lock();
        let (track, waiter) = s.offered.take().filter(|(t, _)| t.id.0 == id)?;
        let revision = (track.file_size, track.mtime_ms);
        let ready = |s: &mut State| {
            let (_, _, rows) = s
                .ready
                .take_if(|(of, rev, _)| of == id && *rev == revision)?;
            s.adopted = true;
            Some(rows)
        };
        if let Some(rows) = ready(&mut s) {
            return Some(rows);
        }
        // Someone waited for it in vain already.
        if s.asked.get(id) == Some(&true) {
            return None;
        }
        let analyse = s.analyse.clone()?;
        s.waiting = Some(id.to_string());
        if !s.asked.contains_key(id) {
            s.asked.insert(id.to_string(), false);
            let (to, of) = (Arc::clone(seeds), id.to_string());
            let reply: FirstReply = Box::new(move |rows| to.answered(of, revision, rows));
            // Without the lock: the reply may come at once.
            drop(s);
            analyse(track, reply);
            s = seeds.lock();
        }
        let limit = match waiter {
            Waiter::Queue => SEED_WAIT,
            Waiter::Start => PLANNED_START_WAIT,
        };
        let until = Instant::now() + limit;
        let rows = loop {
            if let Some(rows) = ready(&mut s) {
                break Some(rows);
            }
            if !s.asked.contains_key(id)
                || s.any.any()
                || (waiter == Waiter::Queue && s.queue.any())
            {
                break None;
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                eprintln!("[smart] {id} is not analysed in time: planned from its tags for now");
                s.asked.insert(id.to_string(), true);
                break None;
            }
            s = seeds
                .wake
                .wait_timeout(s, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        };
        s.waiting = None;
        rows
    }
}

impl EmbeddingBackend for AnalysedElsewhere {
    fn load_model(&mut self) -> Result<(), EngineError> {
        Ok(())
    }

    fn embed(&mut self, track: &TrackDescriptor) -> Result<Vec<f32>, EngineError> {
        match self.rows_of(&track.id) {
            Some(rows) => {
                self.0.lock().text = [rows.text, rows.sem_text];
                Ok(rows.audio)
            }
            // Not remembered by the engine: the analysis knows what failed.
            None => Err(EngineError::AudioUnavailable {
                technical_detail: Some("not analysed by the analysis process".into()),
                track_local: false,
            }),
        }
    }

    fn text_rows(&mut self) -> [Option<Vec<f32>>; 2] {
        std::mem::take(&mut self.0.lock().text)
    }
}
