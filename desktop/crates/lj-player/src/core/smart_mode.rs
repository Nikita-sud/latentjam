// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The shuffle modes and SMART's queue, as the phone's playback controller keeps them
//! (PlaybackController.ios.kt: `applyShuffleMode` 1516-1564, `appendSmartNext` 1570-1635,
//! `startQueue` 866-957, `setSmartLibrary` / `setSmartQueueLength` / `invalidateSmartFuture`
//! 803-851, `setSmartAvailable` 1433-1439). The phone runs the chooser inside its top-up loop and
//! suspends; here each pass is a [`SmartRequest`] answered on SMART's own thread, and the player
//! goes on playing until the answer comes back as a command. Playback never waits for SMART.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lj_playback::model::{ShuffleMode, SmartChoice, StartCause, TrackDescriptor, TrackId};
use lj_playback::queue_transitions::{
    can_commit_smart_append, smart_future_rows_to_drop, smart_queue_needs_top_up,
    smart_retained_history, source_order_keeping_current, SmartAppendGuard,
};
use lj_playback::random::shuffle;
use lj_playback::session::Place;
use lj_playback::smart_queue::{
    record_smart_removal, retain_eligible_smart_tail, smart_may_continue, smart_may_plan_from,
    smart_resume_index_after_exhaustion,
};
use lj_playback::starts::{record_smart_plan_position, release_smart_provenance};
use lj_playback::temporary::is_temporary_track_id;

use super::PlayerCore;
use crate::smart::{
    SmartAnswer, SmartPlanner, SmartRequest, DEFAULT_SMART_LOOKAHEAD, MAX_SMART_LOOKAHEAD,
    RECENT_WINDOW,
};

/// The request SMART is answering, with what the queue looked like when it was asked.
struct InFlight {
    token: u64,
    guard: SmartAppendGuard,
    /// The row that was playing.
    row: i32,
}

/// SMART's part of the player's state.
pub(super) struct SmartQueue {
    /// SMART can be a mode (`smartAvailable`).
    pub(super) available: bool,
    /// Tracks kept ahead of the playing one (`smartLookahead`).
    pub(super) lookahead: i32,
    /// Rows added only to keep the music going (`smartContinuationIds`).
    pub(super) continuation_ids: HashSet<TrackId>,
    /// Each SMART-recommended track's plan position (`smartPlanPositions`).
    pub(super) plan_positions: HashMap<TrackId, i32>,
    /// Whether the listener's habits changed SMART's pick, for the tracks of `plan_positions` SMART
    /// said it of (`PersonalSignals.planned`). Not saved: after a restart it is unknown, as on
    /// the phone.
    personal_changed: HashMap<TrackId, bool>,
    /// Tracks the listener removed from this queue (`smartRemovedIds`).
    removed_ids: HashSet<TrackId>,
    /// The last row of a start that keeps its order in SMART: what SMART goes on from.
    curated_tail_id: Option<String>,
    /// The tracks SMART may recommend, once supplied (`smartLibrary`).
    eligible: Option<Arc<HashSet<TrackId>>>,
    /// Moves with every change of SMART's inputs that is not a queue change (the phone bumps
    /// `queueGeneration` for those too).
    epoch: u64,
    in_flight: Option<InFlight>,
    next_token: u64,
    /// The last answer whose track joined the queue.
    taken: Option<u64>,
    /// SMART had nothing to add after this tail at this generation while this row played: not
    /// asked again until one of them moves, or the queue is at its end. The phone asks at every
    /// new song too: SMART abstains for a while where the analysis has only begun.
    stalled: Option<(i64, TrackId, i32)>,
    /// Next was pressed at the end of the queue while SMART was choosing (`pendingAdvance`).
    advance_after_planning: bool,
    /// The queue ran out while playing: a track SMART adds next starts at once
    /// (`resumeExhaustedSmartQueue`).
    ended_while_playing: bool,
    /// A policy change found no SMART queue to prune (`smartFutureInvalidationPending`).
    future_invalidation_pending: bool,
    /// [`continuation_ids`](Self::continuation_ids) as the state shows them.
    continuations_shown: Arc<[TrackId]>,
    continuations_dirty: bool,
}

impl SmartQueue {
    pub(super) fn new() -> SmartQueue {
        SmartQueue {
            available: false,
            lookahead: DEFAULT_SMART_LOOKAHEAD,
            continuation_ids: HashSet::new(),
            plan_positions: HashMap::new(),
            personal_changed: HashMap::new(),
            removed_ids: HashSet::new(),
            curated_tail_id: None,
            eligible: None,
            epoch: 0,
            in_flight: None,
            next_token: 1,
            taken: None,
            stalled: None,
            advance_after_planning: false,
            ended_while_playing: false,
            future_invalidation_pending: false,
            continuations_shown: Arc::from(Vec::new()),
            continuations_dirty: false,
        }
    }

    /// Only the current track keeps its SMART labels (a mode change: the rows ahead are no
    /// longer SMART's).
    fn keep_labels_of(&mut self, current: &TrackId) {
        self.continuation_ids.retain(|id| id == current);
        self.plan_positions.retain(|id, _| id == current);
        self.continuations_dirty = true;
    }

    /// SMART's plan position of `id`, and whether the listener's habits changed that pick.
    pub(super) fn pick_of(&self, id: &TrackId) -> (Option<i32>, Option<bool>) {
        match self.plan_positions.get(id) {
            Some(&position) => (Some(position), self.personal_changed.get(id).copied()),
            None => (None, None),
        }
    }

    /// The continuation rows, sorted, for the state (rebuilt only after a change).
    pub(super) fn continuations(&mut self) -> Arc<[TrackId]> {
        if self.continuations_dirty {
            let mut ids: Vec<TrackId> = self.continuation_ids.iter().cloned().collect();
            ids.sort_by(|a, b| a.0.cmp(&b.0));
            self.continuations_shown = Arc::from(ids);
            self.continuations_dirty = false;
        }
        Arc::clone(&self.continuations_shown)
    }

    /// Restores the labels a saved queue carried.
    pub(super) fn restore_labels(
        &mut self,
        continuations: impl IntoIterator<Item = TrackId>,
        positions: impl IntoIterator<Item = (TrackId, i32)>,
    ) {
        self.continuation_ids = continuations.into_iter().collect();
        self.plan_positions = positions.into_iter().filter(|(_, p)| *p >= 1).collect();
        self.continuations_dirty = true;
    }

    /// The listener queued `id` by hand (`releaseSmartProvenance`).
    pub(super) fn release(&mut self, id: &TrackId) {
        release_smart_provenance(
            &mut self.plan_positions,
            &mut self.continuation_ids,
            &mut self.removed_ids,
            id,
        );
        self.continuations_dirty = true;
    }

    /// SMART put `id` into the queue: only those tracks have one of its marks.
    fn owns(&self, id: &TrackId) -> bool {
        self.plan_positions.contains_key(id) || self.continuation_ids.contains(id)
    }

    /// `id` is the plan's row `position` (an appended continuation).
    pub(super) fn set_plan_position(&mut self, id: TrackId, position: i32) {
        self.personal_changed.remove(&id);
        self.plan_positions.insert(id, position);
        self.continuations_dirty = true;
    }

    /// The listener removed a row of `id` (`recordSmartRemoval`).
    pub(super) fn removed(&mut self, id: TrackId) {
        record_smart_removal(&mut self.removed_ids, id);
    }

    /// The listener did something to playback: a queue that ran out stays where it is.
    pub(super) fn listener_acted(&mut self) {
        self.ended_while_playing = false;
        self.advance_after_planning = false;
    }

    /// The queue ran out while playing, and nobody has touched it since.
    pub(super) fn ended_while_playing(&self) -> bool {
        self.ended_while_playing
    }

    /// SMART is choosing.
    pub(super) fn planning(&self) -> bool {
        self.in_flight.is_some()
    }
}

/// The rows after `index` are all SMART's plan (each carries its place in it) and there is at
/// least one: the queue SMART would build from the seed, already built.
fn is_smart_plan(
    tracks: &[TrackDescriptor],
    index: usize,
    positions: &HashMap<TrackId, i32>,
) -> bool {
    let after = tracks.get(index + 1..).unwrap_or(&[]);
    !after.is_empty() && after.iter().all(|t| positions.contains_key(&t.id))
}

impl PlayerCore {
    /// Where SMART's requests go. Without a planner a SMART queue simply ends with its last row.
    pub fn set_smart_planner(&mut self, planner: Box<dyn SmartPlanner>) {
        self.planner = Some(planner);
        let fits = self.transition_fits();
        if let Some(s) = self.session.as_mut() {
            s.set_transition_fits(fits);
        }
        self.smart_top_up();
    }

    /// The queue as it is now, without copying it.
    pub(super) fn queue_view(&self) -> (&[TrackDescriptor], i32) {
        super::queue_of(&self.session, &self.pending)
    }

    /// The phone's `queueGeneration`: moves with every queue change and every change of what
    /// SMART plans with.
    fn smart_generation(&self) -> i64 {
        self.queue_generation.wrapping_add(self.smart.epoch) as i64
    }

    /// The rows are the same, what is known of their tracks is newer: an answer SMART is still
    /// choosing joins the queue all the same.
    pub(super) fn queue_refreshed(&mut self) {
        let before = self.smart_generation();
        self.queue_generation += 1;
        let after = self.smart_generation();
        let flight = self.smart.in_flight.as_mut().map(|f| &mut f.guard);
        if let Some(guard) = flight.filter(|g| g.queue_generation == before) {
            guard.queue_generation = after;
        }
    }

    /// `applyShuffleMode(requested)`.
    pub(super) fn apply_shuffle_mode(&mut self, requested: ShuffleMode) {
        if self.mode == requested {
            return;
        }
        // The song ended while SMART was choosing the next: that move is still owed.
        let ended = std::mem::take(&mut self.smart.ended_while_playing);
        let owed = ended && self.smart.planning();
        // An answer chosen under the old mode cannot land now.
        self.smart.epoch += 1;
        self.smart.advance_after_planning = false;
        self.smart.stalled = None;
        self.mode = requested;
        let (queue, index) = self.queue_and_index();
        let current = usize::try_from(index)
            .ok()
            .and_then(|i| queue.get(i))
            .cloned();
        match requested {
            ShuffleMode::Off => {
                if let Some(current) = current {
                    // Back to source order without changing the current row; a row the source
                    // does not hold stays at the playhead.
                    let order = source_order_keeping_current(&self.source_queue, &current);
                    self.smart.keep_labels_of(&current.id);
                    self.apply_queue(order.tracks, order.current_index);
                }
            }
            ShuffleMode::On => {
                if let Some(current) = current {
                    if self.source_queue.is_empty() {
                        self.source_queue = queue.clone();
                    }
                    if !self.source_queue.is_empty() {
                        self.smart.keep_labels_of(&current.id);
                        let mut rest: Vec<TrackDescriptor> = self
                            .source_queue
                            .iter()
                            .filter(|t| t.id != current.id)
                            .cloned()
                            .collect();
                        shuffle(&mut rest, &mut self.random);
                        let mut shuffled = Vec::with_capacity(rest.len() + 1);
                        shuffled.push(current);
                        shuffled.extend(rest);
                        self.apply_queue(shuffled, 0);
                    }
                }
            }
            ShuffleMode::Smart => {
                // The planned tail goes; of the rows above the playhead only the last few can
                // have just played (`smartRetainedHistory`).
                let history = smart_retained_history(&queue, index, RECENT_WINDOW as i32);
                if !history.is_empty() && history.len() != queue.len() {
                    let last = history.len() as i32 - 1;
                    self.apply_queue(history, last);
                }
                // The rows ahead are gone, and with them what the listener queued there.
                if let Some(ledger) = self.ledger_mut() {
                    ledger.forget_queued();
                }
                self.smart.future_invalidation_pending = false;
            }
        }
        // With no row to move on to (the last of an album) it stays owed: the next mode may have one.
        if owed {
            self.smart.ended_while_playing = !self.move_on_from_end();
        }
    }

    /// Plays the row after the one the queue ended on; false when there is none to play.
    fn move_on_from_end(&mut self) -> bool {
        let cause = self.cause_after_end(self.smart.advance_after_planning);
        let Some(s) = self.session.as_mut() else {
            return false;
        };
        let next = (s.index() + 1).max(0) as usize;
        if !s.now_playing_without_queue().paused_at_item_end || next >= s.queue().len() {
            return false;
        }
        s.play_row(next, Some(cause), true);
        s.is_playing()
    }

    /// Why the row after the one the queue ended on starts: `pressed`, Next was.
    fn cause_after_end(&self, pressed: bool) -> StartCause {
        if pressed {
            StartCause::SkipNext
        } else {
            StartCause::AutoAdvance
        }
    }

    /// The Next that waited for a row after the current one. It was pressed while music played: a
    /// file that broke since is no reason to load the row paused.
    fn make_owed_next(&mut self) -> bool {
        let Some(s) = self.session.as_mut() else {
            return false;
        };
        let next = (s.index() + 1).max(0) as usize;
        if next >= s.queue().len() {
            false
        } else if s.stopped_within() {
            s.play_row(next, Some(StartCause::SkipNext), true);
            s.is_playing()
        } else {
            s.skip_next()
        }
    }

    /// The listener put a row into the queue. When it follows the current one, what waited for
    /// SMART's next track, a queue that ran out or a Next at its end, takes this row instead.
    pub(super) fn row_put_in_queue(&mut self) {
        let moved = if self.smart.ended_while_playing {
            self.move_on_from_end()
        } else if self.smart.advance_after_planning {
            self.make_owed_next()
        } else {
            false
        };
        if moved {
            self.smart.listener_acted();
        }
    }

    /// SMART mode for a start that brings SMART's own plan ([`Command::PlayPlanned`] with
    /// `smart_mode`): the mode is set without reshaping the queue the start replaces at once.
    ///
    /// [`Command::PlayPlanned`]: crate::Command::PlayPlanned
    pub(super) fn enter_smart_for_plan(&mut self) {
        if self.mode == ShuffleMode::Smart {
            return;
        }
        self.smart.epoch += 1;
        self.smart.advance_after_planning = false;
        self.smart.stalled = None;
        self.mode = ShuffleMode::Smart;
    }

    /// `startQueue(tracks, startIndex, smartPlanPositions, keepOrderInSmart)`, from `position_ms`
    /// of the first track.
    pub(super) fn start_queue(
        &mut self,
        tracks: Vec<TrackDescriptor>,
        index: usize,
        position_ms: i64,
        positions: HashMap<TrackId, i32>,
        keep_order: bool,
    ) {
        if tracks.is_empty() {
            return;
        }
        let index = index.min(tracks.len() - 1);
        self.last_error = None;
        self.source_queue = tracks.clone();
        self.source_left_out = false;
        // New rows the listener chose, even if their ids were in the queue before.
        self.smart.continuation_ids.clear();
        let plan = is_smart_plan(&tracks, index, &positions);
        self.smart.plan_positions = positions;
        self.smart.personal_changed.clear();
        self.smart.removed_ids.clear();
        self.smart.continuations_dirty = true;
        self.smart.curated_tail_id = if keep_order {
            tracks.last().map(|t| t.id.0.clone())
        } else {
            None
        };
        self.smart.stalled = None;
        self.smart.listener_acted();
        let (queue, start) = match self.mode {
            // A curated start keeps its rows in order; SMART continues after the last one. So
            // does a start that is SMART's own plan (every row after the seed carries its place).
            ShuffleMode::Smart if keep_order || plan => (tracks, index),
            // SMART owns its queue: the tapped track alone, the chooser builds the path on.
            ShuffleMode::Smart => (vec![tracks[index].clone()], 0),
            ShuffleMode::On => (self.shuffled_from(&tracks, index), 0),
            ShuffleMode::Off => (tracks, index),
        };
        if self.mode == ShuffleMode::Smart {
            self.smart.future_invalidation_pending = false;
        }
        self.queue_generation += 1;
        self.queue_started = self.queue_generation;
        if let Some(s) = self.session.as_mut() {
            s.play_from(queue, start, position_ms);
            return;
        }
        let ledger = self.ledger_for_new_queue();
        self.pending = Some(super::Pending {
            queue,
            place: Place::new(start, position_ms, Some(StartCause::UserPick)),
            play: true,
            ledger,
        });
        self.ensure_session();
    }

    /// `setSmartAvailable(available)`: off, a SMART queue goes on in plain order.
    pub(super) fn set_smart_available(&mut self, available: bool) {
        self.smart.available = available;
        if !available && self.mode == ShuffleMode::Smart {
            self.apply_shuffle_mode(ShuffleMode::Off);
        }
    }

    /// `setSmartQueueLength(length)`, brought into 1..=[`MAX_SMART_LOOKAHEAD`].
    pub(super) fn set_smart_queue_length(&mut self, length: i32) {
        let sanitized = length.clamp(1, MAX_SMART_LOOKAHEAD);
        if self.smart.lookahead != sanitized {
            self.smart.lookahead = sanitized;
            self.smart.epoch += 1;
        }
    }

    /// `setSmartLibrary(tracks)`: SMART rows ahead that left the eligible tracks go.
    pub(super) fn set_smart_library(&mut self, eligible: Arc<HashSet<TrackId>>) {
        self.smart.epoch += 1;
        self.smart.stalled = None;
        self.smart.eligible = Some(Arc::clone(&eligible));
        if self.mode != ShuffleMode::Smart {
            return;
        }
        let (queue, index) = self.queue_view();
        if queue.is_empty() {
            return;
        }
        let smart = &self.smart;
        let kept = retain_eligible_smart_tail(queue, index, &eligible, |id| smart.owns(id));
        if kept.len() != queue.len() {
            self.apply_queue(kept, index);
        }
    }

    /// `invalidateSmartFuture()`: the rows ahead that SMART put there go, except those the listener
    /// has taken over; SMART plans them again.
    pub(super) fn invalidate_smart_future(&mut self) {
        self.smart.epoch += 1;
        self.smart.stalled = None;
        self.smart.future_invalidation_pending = true;
        if self.mode != ShuffleMode::Smart {
            return;
        }
        let (queue, index) = self.queue_and_index();
        if queue.is_empty() {
            return;
        }
        let ids: Vec<&str> = queue.iter().map(|t| t.id.0.as_str()).collect();
        let ledger = match (&self.session, &self.pending) {
            (Some(s), _) => Some(s.ledger()),
            (None, Some(p)) => p.ledger.as_ref(),
            (None, None) => None,
        };
        let owned = |id: &str| self.smart.owns(&TrackId(id.to_string()));
        let by_hand =
            |id: &str| ledger.is_some_and(|l| l.is_queued_by_hand(&TrackId(id.to_string())));
        let dropped: HashSet<i32> = smart_future_rows_to_drop(&ids, index, owned, by_hand)
            .into_iter()
            .collect();
        self.smart.future_invalidation_pending = false;
        if dropped.is_empty() {
            return;
        }
        let kept: Vec<TrackDescriptor> = queue
            .into_iter()
            .enumerate()
            .filter(|(i, _)| !dropped.contains(&(*i as i32)))
            .map(|(_, t)| t)
            .collect();
        let index = if (0..kept.len() as i32).contains(&index) {
            index
        } else {
            0
        };
        self.apply_queue(kept, index);
    }

    /// SMART's rows ahead were planned from `seed` before its sound was known, and now it is: they
    /// are planned again. Nothing once the listener has moved on: the rows then follow what they
    /// heard.
    pub(super) fn replan_smart_from(&mut self, seed: &TrackId) {
        if self.mode != ShuffleMode::Smart {
            return;
        }
        let (queue, index) = self.queue_view();
        let playing = usize::try_from(index).ok().and_then(|i| queue.get(i));
        let curated_tail = self.smart.curated_tail_id.as_ref() == Some(&seed.0)
            && queue
                .iter()
                .skip(index.max(0) as usize)
                .any(|t| t.id == *seed);
        if playing.is_some_and(|t| t.id == *seed) || curated_tail {
            self.invalidate_smart_future();
        }
    }

    /// One pass of `appendSmartNext`: asks SMART for the track after the queue's last row when a
    /// SMART queue has fewer than its length ahead and nothing is being chosen. Cheap when there
    /// is nothing to do (it runs after every command and tick).
    pub(super) fn smart_top_up(&mut self) {
        self.ask_smart();
        // Nothing is being chosen: neither a Next at the end nor a queue that ran out waits for
        // it any more. A track SMART adds much later is no answer to either.
        if !self.smart.planning() {
            self.smart.advance_after_planning = false;
            self.smart.ended_while_playing = false;
        }
    }

    fn ask_smart(&mut self) {
        if self.mode != ShuffleMode::Smart || self.planner.is_none() {
            return;
        }
        let generation = self.smart_generation();
        // An answer for a queue that has changed since cannot join it: SMART may be waiting for
        // that song's analysis, and a newer request ends the wait.
        if let Some(f) = &self.smart.in_flight {
            if f.guard.queue_generation == generation {
                return;
            }
            self.smart.in_flight = None;
        }
        let (queue, index) = self.queue_view();
        let size = queue.len() as i32;
        if !smart_queue_needs_top_up(size, index, self.smart.lookahead) {
            return;
        }
        let Some(tail) = queue.last() else {
            return;
        };
        // A file opened from outside the library is a queue of its own: it ends with it.
        if !smart_may_plan_from(&tail.id) {
            return;
        }
        if self
            .smart
            .stalled
            .as_ref()
            .is_some_and(|(g, id, row)| *g == generation && *id == tail.id && *row == index)
        {
            return;
        }
        let tail_index = queue.len() - 1;
        // A file opened from outside the library is no listening SMART may learn from either.
        let recent_ids: Vec<TrackId> = queue[tail_index.saturating_sub(RECENT_WINDOW)..tail_index]
            .iter()
            .filter(|t| !is_temporary_track_id(&t.id.0))
            .map(|t| t.id.clone())
            .collect();
        let mut queued: HashSet<TrackId> = queue.iter().map(|t| t.id.clone()).collect();
        // A merged copy still in the queue is the kept song: not the same recording twice.
        if let Some(history) = &self.history {
            queued.extend(history.kept_for(&queued));
        }
        let continuation_ids = &self.smart.continuation_ids;
        let may_continue = smart_may_continue(size, index, |i| {
            queue
                .get(i as usize)
                .is_some_and(|t| continuation_ids.contains(&t.id))
        });
        let seed = tail.clone();
        let pool = if self.smart.eligible.is_some() {
            None
        } else {
            Some(Arc::from(self.source_queue.as_slice()))
        };
        let token = self.smart.next_token;
        self.smart.next_token += 1;
        self.smart.in_flight = Some(InFlight {
            token,
            guard: SmartAppendGuard {
                queue_generation: generation,
                queue_size: size,
                tail_id: seed.id.clone(),
            },
            row: index,
        });
        let request = SmartRequest {
            token,
            seed,
            recent_ids,
            queued,
            removed: self.smart.removed_ids.clone(),
            pool,
            may_continue,
            taken: self.smart.taken,
        };
        if let Some(planner) = self.planner.as_mut() {
            planner.plan(request);
        }
    }

    /// SMART answered: the track joins the queue if the queue is still the one it was chosen for
    /// (`canCommitSmartAppend`); a queue that had run out starts it at once.
    pub(super) fn on_smart_answer(&mut self, answer: SmartAnswer) {
        let Some(flight) = self.smart.in_flight.take_if(|f| f.token == answer.token) else {
            return;
        };
        let advance = std::mem::take(&mut self.smart.advance_after_planning);
        let Some(track) = answer.track else {
            let guard = flight.guard;
            self.smart.stalled = Some((guard.queue_generation, guard.tail_id, flight.row));
            return;
        };
        // SMART may have chosen it before its tags were edited.
        let track = self.library_track(&track.id).unwrap_or(track);
        let (queue, index) = self.queue_view();
        if !can_commit_smart_append(
            self.mode,
            self.smart_generation(),
            queue,
            &flight.guard,
            &track.id,
        ) {
            return;
        }
        let before = queue.len() as i32;
        let mut grown = queue.to_vec();
        let id = track.id.clone();
        grown.push(track.clone());
        self.apply_queue(grown, index);
        self.smart.taken = Some(answer.token);
        if answer.continuation {
            self.smart.continuation_ids.insert(id.clone());
            self.smart.continuations_dirty = true;
        }
        let choice = (!answer.continuation).then_some(SmartChoice {
            track,
            plan_position: answer.plan_position,
        });
        match answer.personal_changed {
            Some(changed) => self.smart.personal_changed.insert(id.clone(), changed),
            None => self.smart.personal_changed.remove(&id),
        };
        record_smart_plan_position(&mut self.smart.plan_positions, id, choice.as_ref());
        let Some(s) = self.session.as_mut() else {
            return;
        };
        let ended = s.now_playing_without_queue().paused_at_item_end;
        if let Some(row) = smart_resume_index_after_exhaustion(
            before,
            before + 1,
            ended,
            self.smart.ended_while_playing,
        ) {
            self.smart.ended_while_playing = false;
            let cause = self.cause_after_end(advance);
            if let Some(s) = self.session.as_mut() {
                s.play_row(row as usize, Some(cause), true);
            }
        } else if advance {
            self.make_owed_next();
        }
    }

    /// Next at the end of a SMART queue: moves on as soon as SMART adds the next track, if it is
    /// choosing one ([`smart_top_up`](Self::smart_top_up)). `ran_out`: the queue had ended while
    /// playing, and the track plays as it would have without the press.
    pub(super) fn smart_next_at_end(&mut self, ran_out: bool) {
        if self.mode == ShuffleMode::Smart {
            self.smart.advance_after_planning = true;
            self.smart.ended_while_playing = ran_out;
            self.smart.stalled = None;
        }
    }

    /// Called after the session's news (by `hear_session` alone): a SMART queue that ran out while
    /// playing resumes with the next track SMART adds.
    pub(super) fn note_smart_queue_end(&mut self) {
        if self.mode != ShuffleMode::Smart || !self.state.playing {
            return;
        }
        if let Some(s) = self.session.as_ref() {
            if !s.is_playing() && s.now_playing_without_queue().paused_at_item_end {
                self.smart.ended_while_playing = true;
                self.smart.stalled = None;
            }
        }
    }
}
