// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Feeds SMART's impression log (port of `SmartLogRecorder.kt` and `launchFavoriteRecorder`):
//! impressions from the chooser's plans, outcomes from [`SmartOutcomeTracker`] fed with the
//! history recorder's player states and finished listens, and hearts.
//!
//! It follows the "Listening history" switch ([`SmartLogRecorder::set_enabled`]): with it off
//! nothing is logged, as nothing is played into the history either. The log stays on this
//! computer; it leaves it only through the listener's own export.
//!
//! Not ported: the press freshness kept beside the log (`recentPresses`, `engagedKeys`), which
//! nothing on the phone reads, and the phone's write queue: the log is written by the caller's
//! thread (the SMART thread for plans, the player's thread for outcomes), never the sound's.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::smart_log::{
    FileSmartLogStore, SmartFavoriteEvent, SmartImpression, SmartImpressionLog, SmartLogStore,
    SmartOutcome,
};
use crate::smart_outcome::SmartOutcomeTracker;
use crate::types::{ListenEvent, TrackId};

/// The header of an exported log (`exportSmartLogText`).
pub const EXPORT_HEADER: &str = "# LatentJam SMART impression log; si1 = offered track, so1 = its outcome (see SmartImpressionLog.kt)\n";

/// One planned row as the chooser hands it to the log (`SmartPlanRow`).
#[derive(Clone, Debug, PartialEq)]
pub struct SmartPlanRow {
    pub track_id: TrackId,
    /// The content hash of the track's content key (`SaltedKey.contentHash`).
    pub track_key: String,
    pub score: f64,
    pub probability: f64,
    pub tie: bool,
    pub source: String,
}

/// How the playing track was started, as the player reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartSeen {
    /// The start's sequence number: a new number is a new start.
    pub sequence: i64,
    /// The listener started it themselves (`StartCause.USER_PICK`), and it is the playing track.
    pub user_pick: bool,
}

struct State {
    tracker: SmartOutcomeTracker,
    last_start: Option<i64>,
}

/// `SmartLogRecorder`.
pub struct SmartLogRecorder<S: SmartLogStore = FileSmartLogStore> {
    log: SmartImpressionLog<S>,
    enabled: AtomicBool,
    state: Mutex<State>,
}

impl SmartLogRecorder<FileSmartLogStore> {
    /// The log `smart_impressions.log` in `data_dir` (the phone's name and format).
    pub fn in_directory(data_dir: &std::path::Path) -> Self {
        Self::new(SmartImpressionLog::new(FileSmartLogStore::in_directory(
            data_dir,
        )))
    }
}

impl<S: SmartLogStore> SmartLogRecorder<S> {
    /// Records into `log`; on until told otherwise.
    pub fn new(log: SmartImpressionLog<S>) -> Self {
        SmartLogRecorder {
            log,
            enabled: AtomicBool::new(true),
            state: Mutex::new(State {
                tracker: SmartOutcomeTracker::default(),
                last_start: None,
            }),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The "Listening history" switch.
    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Release);
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    /// A plan of queue `queue` (`plan` = its index in the queue); its first row sits
    /// `rank_offset` + 1 rows after the queue's start (`planned`).
    pub fn planned(
        &self,
        queue: &str,
        plan: i32,
        rank_offset: i32,
        model: &str,
        rows: &[SmartPlanRow],
        at_ms: i64,
    ) {
        if rows.is_empty() || !self.enabled() {
            return;
        }
        let impressions: Vec<(TrackId, SmartImpression)> = rows
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let hop = i as i32 + 1;
                (
                    r.track_id.clone(),
                    SmartImpression {
                        at_ms,
                        queue: queue.to_owned(),
                        plan,
                        hop,
                        track: r.track_key.clone(),
                        rank: rank_offset + hop,
                        score: r.score,
                        probability: r.probability,
                        tie: r.tie,
                        source: r.source.clone(),
                        model: model.to_owned(),
                    },
                )
            })
            .collect();
        let outcomes = self.state().tracker.on_plan(&impressions, at_ms);
        if !outcomes.is_empty() {
            self.log.record_outcomes(&outcomes);
        }
        let lines: Vec<SmartImpression> = impressions.into_iter().map(|(_, i)| i).collect();
        self.log.record_impressions(&lines);
    }

    /// The chooser handed `id` to the queue (`served`).
    pub fn served(&self, id: &TrackId) {
        self.state().tracker.on_served(id);
    }

    /// One player state (`onNowPlaying`): what plays, how it was started, and the queue's ids,
    /// asked for only while rows are open.
    pub fn on_now_playing<'q>(
        &self,
        current: Option<&TrackId>,
        start: Option<StartSeen>,
        at_ms: i64,
        queue_ids: impl FnOnce() -> &'q HashSet<TrackId>,
    ) {
        let outcomes = {
            let mut st = self.state();
            let sequence = start.map(|s| s.sequence);
            let user_pick = start.is_some_and(|s| s.user_pick && Some(s.sequence) != st.last_start);
            st.last_start = sequence;
            if st.tracker.open_rows() == 0 || !self.enabled() {
                return;
            }
            st.tracker
                .on_snapshot(current, queue_ids(), user_pick, at_ms)
        };
        self.emit(&outcomes);
    }

    /// A listen the history recorder just wrote; `ended_by_pause` when a pause (or Stop) closed
    /// it and it may go on later (`onListen`).
    pub fn on_listen(&self, event: &ListenEvent, ended_by_pause: bool, at_ms: i64) {
        let outcomes = self.state().tracker.on_listen(event, at_ms, ended_by_pause);
        self.emit(&outcomes);
    }

    /// Hearts given and taken back (`launchFavoriteRecorder`), by content hash.
    pub fn favourites_changed(&self, added: &[String], removed: &[String], at_ms: i64) {
        if !self.enabled() || (added.is_empty() && removed.is_empty()) {
            return;
        }
        let events: Vec<SmartFavoriteEvent> = added
            .iter()
            .map(|k| (k, true))
            .chain(removed.iter().map(|k| (k, false)))
            .map(|(k, favourite)| SmartFavoriteEvent {
                at_ms,
                track: k.clone(),
                favourite,
            })
            .collect();
        self.log.record_favorites(&events);
    }

    /// Clear listening history: the open rows go, and so does the log (`forgetAll`).
    pub fn forget_all(&self) -> std::io::Result<()> {
        let mut st = self.state();
        st.tracker = SmartOutcomeTracker::default();
        self.log.clear()
    }

    /// The log as one text for the listener's export: a header naming the format, then every
    /// line, oldest first (`exportSmartLogText`). Bounded by the log's cap.
    pub fn export_text(&self) -> std::io::Result<String> {
        export_text(&self.log)
    }

    fn emit(&self, outcomes: &[SmartOutcome]) {
        if !outcomes.is_empty() {
            self.log.record_outcomes(outcomes);
        }
    }
}

/// `exportSmartLogText` over any log; an error when not every line could be read.
pub fn export_text<S: SmartLogStore>(log: &SmartImpressionLog<S>) -> std::io::Result<String> {
    let mut out = String::from(EXPORT_HEADER);
    log.for_each_line(&mut |line| {
        out.push_str(line);
        out.push('\n');
    })?;
    Ok(out)
}

/// What a favourites change added and removed, in `after`'s / `before`'s order
/// (`favoriteChanges`).
pub fn favourite_changes(before: &[String], after: &[String]) -> (Vec<String>, Vec<String>) {
    let was: HashSet<&String> = before.iter().collect();
    let now: HashSet<&String> = after.iter().collect();
    let mut seen = HashSet::new();
    let added = after
        .iter()
        .filter(|id| !was.contains(id) && seen.insert(*id))
        .cloned()
        .collect();
    let mut seen = HashSet::new();
    let removed = before
        .iter()
        .filter(|id| !now.contains(id) && seen.insert(*id))
        .cloned()
        .collect();
    (added, removed)
}
