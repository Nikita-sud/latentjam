// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What became of each track a SMART plan offered (port of `SmartOutcomeTracker.kt`). Pure and in
//! memory; the outcomes it returns go to the impression log.

use std::collections::HashSet;

use crate::linked::LinkedMap;
use crate::normalization;
use crate::smart_log::{SmartImpression, SmartOutcome, SmartOutcomeKind};
use crate::types::{ListenEvent, TrackId};

struct Row {
    impression: SmartImpression,
    served: bool,
    seen_in_queue: bool,
    started: bool,
    /// The first half of a listen closed at a pause, not judged yet.
    paused: Option<ListenEvent>,
}

impl Row {
    fn new(impression: SmartImpression) -> Self {
        Row {
            impression,
            served: false,
            seen_in_queue: false,
            started: false,
            paused: None,
        }
    }
}

/// `SmartOutcomeTracker`: holds the open rows of recent plans, at most `max_rows`.
pub struct SmartOutcomeTracker {
    max_rows: usize,
    rows: LinkedMap<TrackId, Row>,
    queue: Option<String>,
}

impl Default for SmartOutcomeTracker {
    fn default() -> Self {
        Self::new(500)
    }
}

fn outcome(
    row: &Row,
    kind: SmartOutcomeKind,
    at_ms: i64,
    elapsed_ms: Option<i64>,
    fraction: Option<f64>,
) -> SmartOutcome {
    let it = &row.impression;
    SmartOutcome {
        at_ms,
        queue: it.queue.clone(),
        plan: it.plan,
        hop: it.hop,
        track: it.track.clone(),
        kind,
        elapsed_ms,
        fraction,
    }
}

fn listened(row: &Row, event: &ListenEvent, at_ms: i64) -> SmartOutcome {
    let fraction = event
        .track_duration_ms
        .filter(|d| *d > 0)
        .map(|d| (event.played_ms as f64 / d as f64).clamp(0.0, 1.0));
    let kind = if event.skipped {
        SmartOutcomeKind::Skipped
    } else {
        SmartOutcomeKind::Played
    };
    outcome(
        row,
        kind,
        at_ms,
        Some(event.effective_listened_ms()),
        fraction,
    )
}

impl SmartOutcomeTracker {
    pub fn new(max_rows: usize) -> Self {
        SmartOutcomeTracker {
            max_rows,
            rows: LinkedMap::new(),
            queue: None,
        }
    }

    /// Open rows (tests).
    pub fn open_rows(&self) -> usize {
        self.rows.len()
    }

    /// A new plan's rows; earlier rows of the queue that were never served are superseded.
    pub fn on_plan(
        &mut self,
        planned: &[(TrackId, SmartImpression)],
        at_ms: i64,
    ) -> Vec<SmartOutcome> {
        let mut out = Vec::new();
        let new_queue = planned
            .first()
            .map(|(_, impression)| impression.queue.clone());
        let queue = self.queue.clone();
        self.rows.retain(|_, row| {
            let superseded = (!row.served && !row.started)
                || (new_queue.is_some() && new_queue != queue && !row.started);
            if superseded {
                out.push(outcome(row, SmartOutcomeKind::Unreached, at_ms, None, None));
            }
            !superseded
        });
        if new_queue.is_some() {
            self.queue = new_queue;
        }
        for (id, impression) in planned {
            if let Some(old) = self.rows.remove(id) {
                if let Some(paused) = &old.paused {
                    out.push(listened(&old, paused, at_ms));
                } else if !old.started {
                    out.push(outcome(
                        &old,
                        SmartOutcomeKind::Unreached,
                        at_ms,
                        None,
                        None,
                    ));
                }
            }
            self.rows.insert(id.clone(), Row::new(impression.clone()));
        }
        while self.rows.len() > self.max_rows {
            self.rows.remove_first();
        }
        out
    }

    /// The chooser handed [id] to the queue.
    pub fn on_served(&mut self, id: &TrackId) {
        if let Some(row) = self.rows.get_mut(id) {
            row.served = true;
        }
    }

    /// One playback snapshot: what plays, what the queue holds, and whether the listener just
    /// started [current] themselves.
    pub fn on_snapshot(
        &mut self,
        current: Option<&TrackId>,
        queue_ids: &HashSet<TrackId>,
        user_pick: bool,
        at_ms: i64,
    ) -> Vec<SmartOutcome> {
        let mut out = Vec::new();
        if let Some(current) = current {
            // Other music plays: a paused listen is judged by what was heard of it.
            self.rows.retain(|id, row| match &row.paused {
                Some(paused) if id != current => {
                    out.push(listened(row, paused, at_ms));
                    false
                }
                _ => true,
            });
        }
        let playing = current.and_then(|c| self.rows.get_mut(c));
        if let Some(playing) = playing {
            playing.served = true;
            playing.started = true;
        } else if user_pick && current.is_some() {
            // Other music, chosen by the listener: nothing waiting here will be reached through it.
            self.rows.retain(|_, row| {
                if row.started {
                    return true;
                }
                out.push(outcome(row, SmartOutcomeKind::Replaced, at_ms, None, None));
                false
            });
            return out;
        }
        if queue_ids.is_empty() {
            return out;
        }
        self.rows.retain(|id, row| {
            if row.started {
                return true;
            }
            if queue_ids.contains(id) {
                row.seen_in_queue = true;
                true
            } else if row.seen_in_queue {
                out.push(outcome(row, SmartOutcomeKind::Removed, at_ms, None, None));
                false
            } else {
                true
            }
        });
        out
    }

    /// A listen from the history recorder; [ended_by_pause] when the recorder closed it at a pause.
    pub fn on_listen(
        &mut self,
        event: &ListenEvent,
        at_ms: i64,
        ended_by_pause: bool,
    ) -> Vec<SmartOutcome> {
        let Some(row) = self.rows.get(&event.track_id).filter(|r| r.started) else {
            return Vec::new();
        };
        let whole = match &row.paused {
            None => event.clone(),
            Some(paused)
                if normalization::resumes(paused, normalization::listen_end(paused), event) =>
            {
                normalization::join(paused, event)
            }
            Some(paused) => {
                // Another playback of the track: the paused one ended where it was left.
                let result = listened(row, paused, at_ms);
                self.rows.remove(&event.track_id);
                return vec![result];
            }
        };
        if ended_by_pause && whole.skipped {
            if let Some(row) = self.rows.get_mut(&event.track_id) {
                row.paused = Some(whole);
            }
            return Vec::new();
        }
        let result = listened(row, &whole, at_ms);
        self.rows.remove(&event.track_id);
        vec![result]
    }
}
