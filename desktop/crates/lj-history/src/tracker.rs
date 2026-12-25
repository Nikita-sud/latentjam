// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Pure state machine turning now-playing snapshots into listens (port of
//! `HistorySessionTracker.kt`). Feed it every observed snapshot; it emits a [ListenEvent] exactly
//! when playback moves off a track.

use std::sync::Arc;

use crate::types::{
    saturating_duration_add, ListenEvent, ListenOrigin, ListenStart, PickSurface, TrackId,
};

const RESTART_OPENING_WINDOW_MS: i64 = 5_000;
const RESTART_MIN_REWIND_MS: i64 = 30_000;
const RESTART_MIN_PROGRESS: f64 = 0.75;
const MAX_TRANSITION_TAIL_MS: i64 = 1_000;
const MIN_HEARD_AT_END_MS: i64 = 2 * MAX_TRANSITION_TAIL_MS;
const MAX_POSITION_DRIFT_MS: i64 = 1_000;

/// A player's report of how the playback instance of [track_id] began; [sequence] rises with every
/// instance the player reports (`ListenStartSignal`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListenStartSignal {
    pub sequence: i64,
    pub track_id: TrackId,
    /// None when the player saw the instance begin but could not tell how.
    pub start: Option<ListenStart>,
    /// Where the listener picked the track, for a [`ListenStart::UserPick`] (desktop: the player
    /// knows; the phone finds it by the time of the tap, `PersonalSignals`).
    pub pick_surface: Option<PickSurface>,
}

impl ListenStartSignal {
    pub fn new(sequence: i64, track_id: TrackId, start: Option<ListenStart>) -> Self {
        ListenStartSignal {
            sequence,
            track_id,
            start,
            pick_surface: None,
        }
    }

    pub fn picked_on(mut self, surface: Option<PickSurface>) -> Self {
        self.pick_surface = surface;
        self
    }
}

/// One now-playing snapshot: the arguments of the Kotlin `onSnapshot`, with the same defaults
/// (playing, no start signal, no plan position, no parent).
#[derive(Clone, Debug)]
pub struct Snapshot<'a> {
    pub track_id: Option<&'a TrackId>,
    pub position_ms: i64,
    pub track_duration_ms: i64,
    pub shuffle_mode: Option<&'a str>,
    pub now_ms: i64,
    pub is_playing: bool,
    pub start: Option<&'a ListenStartSignal>,
    pub smart_plan_position: Option<i32>,
    /// Whether the listener's habits changed SMART's pick, when known.
    pub personal_changed: Option<bool>,
    pub parent_id: Option<&'a str>,
}

impl<'a> Snapshot<'a> {
    pub fn new(
        track_id: Option<&'a TrackId>,
        position_ms: i64,
        track_duration_ms: i64,
        shuffle_mode: Option<&'a str>,
        now_ms: i64,
    ) -> Self {
        Snapshot {
            track_id,
            position_ms,
            track_duration_ms,
            shuffle_mode,
            now_ms,
            is_playing: true,
            start: None,
            smart_plan_position: None,
            personal_changed: None,
            parent_id: None,
        }
    }

    pub fn playing(mut self, is_playing: bool) -> Self {
        self.is_playing = is_playing;
        self
    }

    pub fn start(mut self, signal: &'a ListenStartSignal) -> Self {
        self.start = Some(signal);
        self
    }

    pub fn plan(mut self, position: i32) -> Self {
        self.smart_plan_position = Some(position);
        self
    }

    pub fn personal_changed(mut self, changed: Option<bool>) -> Self {
        self.personal_changed = changed;
        self
    }

    pub fn parent(mut self, parent_id: &'a str) -> Self {
        self.parent_id = Some(parent_id);
        self
    }
}

#[derive(Clone, Debug)]
struct FlushedListen {
    track_id: TrackId,
    position_ms: i64,
    instance_start: Option<ListenStart>,
}

/// `HistorySessionTracker`: completed = furthest position ≥ [completion_threshold] of the
/// duration; skipped = not completed and fewer than [skip_threshold_ms] heard.
#[derive(Clone, Debug)]
pub struct HistorySessionTracker {
    completion_threshold: f64,
    skip_threshold_ms: i64,
    current_track_id: Option<TrackId>,
    started_at_ms: i64,
    max_position_ms: i64,
    opening_position_ms: i64,
    last_position_ms: i64,
    last_snapshot_at_ms: i64,
    last_snapshot_was_playing: bool,
    last_snapshot_was_forward_seek: bool,
    listened_ms: i64,
    duration_ms: Option<i64>,
    shuffle_mode: Option<Arc<str>>,
    start: Option<ListenStart>,
    start_bound: bool,
    last_bound_start_sequence: i64,
    smart_plan_position: Option<i32>,
    personal_changed: Option<bool>,
    pick_surface: Option<PickSurface>,
    parent_id: Option<Arc<str>>,
    instance_start: Option<ListenStart>,
    flushed: Option<FlushedListen>,
    resumed_from: Option<FlushedListen>,
}

impl Default for HistorySessionTracker {
    fn default() -> Self {
        Self::new(0.85, 30_000)
    }
}

impl HistorySessionTracker {
    pub fn new(completion_threshold: f64, skip_threshold_ms: i64) -> Self {
        HistorySessionTracker {
            completion_threshold,
            skip_threshold_ms,
            current_track_id: None,
            started_at_ms: 0,
            max_position_ms: 0,
            opening_position_ms: 0,
            last_position_ms: 0,
            last_snapshot_at_ms: 0,
            last_snapshot_was_playing: false,
            last_snapshot_was_forward_seek: false,
            listened_ms: 0,
            duration_ms: None,
            shuffle_mode: None,
            start: None,
            start_bound: false,
            last_bound_start_sequence: i64::MIN,
            smart_plan_position: None,
            personal_changed: None,
            pick_surface: None,
            parent_id: None,
            instance_start: None,
            flushed: None,
            resumed_from: None,
        }
    }

    /// Observes one snapshot; returns the finished session's listen when the track changed
    /// (including to nothing).
    pub fn on_snapshot(&mut self, snapshot: &Snapshot<'_>) -> Option<ListenEvent> {
        let finished = self.observe(snapshot);
        // After any session change, so a session opened by this snapshot can bind its signal.
        self.bind_start(snapshot.start);
        finished
    }

    fn observe(&mut self, s: &Snapshot<'_>) -> Option<ListenEvent> {
        if s.track_id == self.current_track_id.as_ref() {
            if s.track_id.is_some() && self.is_playback_restart(s.position_ms, s.start) {
                self.accumulate_transition_tail(s.now_ms);
                let finished = self.finish_current();
                if s.is_playing {
                    self.start_session(s);
                } else {
                    self.current_track_id = None;
                }
                return finished;
            }
            self.accumulate_listening(s.position_ms, s.now_ms);
            if s.position_ms > self.max_position_ms {
                self.max_position_ms = s.position_ms;
            }
            if s.track_duration_ms > 0 {
                self.duration_ms = Some(s.track_duration_ms);
            }
            self.last_position_ms = s.position_ms.max(0);
            self.last_snapshot_at_ms = s.now_ms;
            self.last_snapshot_was_playing = s.is_playing;
            return None;
        }
        self.accumulate_transition_tail(s.now_ms);
        let finished = self.finish_current();
        // A parked track (restored at launch, never started) must not open a session.
        if s.track_id.is_some() && !s.is_playing {
            self.current_track_id = None;
            return finished;
        }
        if s.track_id.is_some() {
            self.start_session(s);
        }
        finished
    }

    /// Flushes the in-progress session (call on shutdown or when the app goes to the background).
    pub fn flush(&mut self, now_ms: Option<i64>) -> Option<ListenEvent> {
        let track_id = self.current_track_id.clone()?;
        if let Some(now) = now_ms {
            self.accumulate_transition_tail(now);
        }
        self.flushed = if self.start_bound {
            Some(FlushedListen {
                track_id,
                position_ms: self.last_position_ms,
                instance_start: self.instance_start,
            })
        } else {
            None
        };
        let finished = self.finish_current();
        self.current_track_id = None;
        finished
    }

    /// The track in progress is known as `to` from now on (desktop: a file opened from outside
    /// the library, played under a temporary id, that a scan has since found in the library).
    /// The listen goes on as one, from its real start, and is written under `to`. Returns
    /// whether the track in progress was `from`.
    pub fn rename_current(&mut self, from: &TrackId, to: &TrackId) -> bool {
        for flushed in [self.flushed.as_mut(), self.resumed_from.as_mut()]
            .into_iter()
            .flatten()
        {
            if &flushed.track_id == from {
                flushed.track_id = to.clone();
            }
        }
        match self.current_track_id.as_mut() {
            Some(id) if id == from => {
                *id = to.clone();
                true
            }
            _ => false,
        }
    }

    /// The track in progress sounds on for `ms`, to its end at most, under the one that has come in
    /// (desktop: a crossfade moves on to the next track as it begins; the phone when the leaving
    /// one is over). Only its place moves on: the time the two share is counted for the next one,
    /// so a listener's hour stays an hour. Call it before the snapshot of the next track.
    pub fn sounded_on(&mut self, ms: i64, now_ms: i64) {
        if self.current_track_id.is_none() || !self.last_snapshot_was_playing {
            return;
        }
        let left = (self.duration_ms).map_or(i64::MAX, |d| (d - self.last_position_ms).max(0));
        let tail = self.transition_tail(now_ms).min(left);
        let ms = saturating_duration_add(ms.max(0), tail).min(left);
        self.listened_ms = saturating_duration_add(self.listened_ms, tail);
        self.last_position_ms = saturating_duration_add(self.last_position_ms, ms);
        self.max_position_ms = self.max_position_ms.max(self.last_position_ms);
        self.last_snapshot_at_ms = now_ms;
    }

    /// The track of the session in progress and when it started: which listen it is.
    pub fn current(&self) -> Option<(&TrackId, i64)> {
        let track_id = self.current_track_id.as_ref()?;
        Some((track_id, self.started_at_ms))
    }

    /// The session in progress as it stands at [now_ms] (what [flush] would return), with nothing
    /// closed and nothing changed.
    pub fn in_progress(&self, now_ms: Option<i64>) -> Option<ListenEvent> {
        let track_id = self.current_track_id.clone()?;
        let tail = now_ms.map(|now| self.transition_tail(now)).unwrap_or(0);
        self.describe(track_id, saturating_duration_add(self.listened_ms, tail))
    }

    fn finish_current(&mut self) -> Option<ListenEvent> {
        let track_id = self.current_track_id.take()?;
        self.describe(track_id, self.listened_ms)
    }

    fn completion_mark(&self, duration: i64) -> i64 {
        // Long * Double, truncated (and saturated) back to Long.
        (duration as f64 * self.completion_threshold) as i64
    }

    fn describe(&self, track_id: TrackId, listened_ms: i64) -> Option<ListenEvent> {
        let duration = self.duration_ms;
        let completed =
            duration.is_some_and(|d| d > 0 && self.max_position_ms >= self.completion_mark(d));
        // A session that opened past the completion mark and heard nothing is the moment a
        // finished, stopped track shows as playing before the player moves on.
        if completed
            && self.opening_position_ms >= self.completion_mark(duration.unwrap_or(0))
            && listened_ms < MIN_HEARD_AT_END_MS
        {
            return None;
        }
        let skipped = !completed && listened_ms < self.skip_threshold_ms;
        Some(ListenEvent {
            track_id,
            started_at_ms: self.started_at_ms,
            played_ms: self.max_position_ms,
            track_duration_ms: duration,
            completed,
            skipped,
            shuffle_mode: self.shuffle_mode.clone(),
            listened_ms: Some(listened_ms),
            origin: Some(ListenOrigin {
                start: self.start,
                smart_plan_position: self.smart_plan_position,
                parent_id: self.parent_id.clone(),
                pick_surface: self.pick_surface,
                // Said of SMART's picks only.
                personal_changed: (self.personal_changed)
                    .filter(|_| self.smart_plan_position.is_some()),
            }),
            // A clock that reads a little less is no step back, and 0 is also what a player that
            // stopped reports.
            left_at_ms: Some(self.last_position_ms)
                .filter(|at| *at > 0 && self.max_position_ms - *at > MAX_POSITION_DRIFT_MS),
        })
    }

    fn is_playback_restart(&self, position_ms: i64, signal: Option<&ListenStartSignal>) -> bool {
        let opening_position = position_ms.max(0);
        if opening_position > RESTART_OPENING_WINDOW_MS {
            return false;
        }
        if let Some(signal) = signal {
            if self.start_bound
                && Some(&signal.track_id) == self.current_track_id.as_ref()
                && signal.start.is_some()
                && signal.sequence > self.last_bound_start_sequence
            {
                return true;
            }
        }
        let Some(duration) = self.duration_ms else {
            return false;
        };
        self.max_position_ms >= (duration as f64 * RESTART_MIN_PROGRESS) as i64
            && self.max_position_ms.wrapping_sub(opening_position) >= RESTART_MIN_REWIND_MS
    }

    fn start_session(&mut self, s: &Snapshot<'_>) {
        let Some(track_id) = s.track_id else { return };
        self.current_track_id = Some(track_id.clone());
        self.started_at_ms = s.now_ms;
        self.max_position_ms = s.position_ms.max(0);
        self.opening_position_ms = self.max_position_ms;
        self.last_position_ms = self.max_position_ms;
        self.last_snapshot_at_ms = s.now_ms;
        self.last_snapshot_was_playing = true;
        self.last_snapshot_was_forward_seek = false;
        self.listened_ms = 0;
        self.duration_ms = (s.track_duration_ms > 0).then_some(s.track_duration_ms);
        self.shuffle_mode = s.shuffle_mode.map(Arc::from);
        self.start = None;
        self.start_bound = false;
        self.instance_start = None;
        // A rewind may be a new selection whose start signal has not arrived yet.
        let last_position = self.last_position_ms;
        self.resumed_from = self
            .flushed
            .take()
            .filter(|f| &f.track_id == track_id && last_position >= f.position_ms);
        // The log rejects a plan position or parent it could not reload.
        self.smart_plan_position = s.smart_plan_position.filter(|p| *p >= 1);
        self.personal_changed = s.personal_changed;
        self.pick_surface = None;
        self.parent_id = s.parent_id.filter(|p| !p.is_empty()).map(Arc::from);
    }

    fn bind_start(&mut self, signal: Option<&ListenStartSignal>) {
        let Some(track_id) = &self.current_track_id else {
            return;
        };
        let Some(signal) = signal else { return };
        if self.start_bound || &signal.track_id != track_id {
            return;
        }
        if signal.sequence <= self.last_bound_start_sequence {
            // The flushed half already claimed this signal; the resumed half began no new playback.
            let Some(resumed) = &self.resumed_from else {
                return;
            };
            if signal.sequence != self.last_bound_start_sequence {
                return;
            }
            // At zero, a resume and a fresh selection look identical.
            if self.last_position_ms == 0 {
                return;
            }
            self.instance_start = resumed.instance_start;
            if self.instance_start == Some(ListenStart::UserPick) {
                self.smart_plan_position = None;
            }
            self.start_bound = true;
            return;
        }
        self.start = signal.start;
        self.instance_start = signal.start;
        // A direct choice of a planned queue row is the listener's intent.
        if self.start == Some(ListenStart::UserPick) {
            self.smart_plan_position = None;
            self.pick_surface = signal.pick_surface;
        }
        self.start_bound = true;
        self.last_bound_start_sequence = signal.sequence;
    }

    /// Counts only forward progress made while the previous snapshot said playback was active,
    /// capped by the elapsed wall time.
    fn accumulate_listening(&mut self, position_ms: i64, now_ms: i64) {
        if !self.last_snapshot_was_playing {
            self.last_snapshot_was_forward_seek = false;
            return;
        }
        let elapsed_ms = now_ms.wrapping_sub(self.last_snapshot_at_ms).max(0);
        let position_delta_ms = position_ms
            .max(0)
            .wrapping_sub(self.last_position_ms)
            .max(0);
        let heard_ms = position_delta_ms.min(elapsed_ms);
        self.listened_ms = saturating_duration_add(self.listened_ms, heard_ms);
        self.last_snapshot_was_forward_seek =
            position_delta_ms > elapsed_ms.wrapping_add(MAX_POSITION_DRIFT_MS);
    }

    fn accumulate_transition_tail(&mut self, now_ms: i64) {
        self.listened_ms = saturating_duration_add(self.listened_ms, self.transition_tail(now_ms));
    }

    /// The sound between the last snapshot and [now_ms] that no snapshot saw: at most one ticker
    /// interval.
    fn transition_tail(&self, now_ms: i64) -> i64 {
        if !self.last_snapshot_was_playing || self.last_snapshot_was_forward_seek {
            return 0;
        }
        now_ms
            .wrapping_sub(self.last_snapshot_at_ms)
            .clamp(0, MAX_TRANSITION_TAIL_MS)
    }
}
