// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! How each playback instance began, and SMART's provenance of queued rows (port of
//! `PlaybackStarts.kt`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::model::{PlaybackStart, SmartChoice, StartCause, TrackDescriptor, TrackId};

/// A command's announced intent: it will make `target` current because of `cause`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Announcement {
    cause: StartCause,
    target: TrackId,
}

/// A return to `target`; `sequence` is the number of the interrupted play, `None` when unknown.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Return {
    target: TrackId,
    sequence: Option<i64>,
}

/// Record, owned by the thread that drives the player, of how the playback instance at the
/// playhead began.
///
/// A transport command knows why the track it selects will play, but the player reports the
/// resulting transition later, next to transitions no in-app command caused (a track ending, a
/// media key). Commands therefore [`announce`](Self::announce) their intent, and whatever observes
/// the player calls [`begin`](Self::begin) when a new instance starts, passing its own reading of
/// the transition for the rest.
#[derive(Clone, Debug, Default)]
pub struct PlaybackStartLedger {
    sequence: i64,
    announced: Option<Announcement>,
    returning: Option<Return>,
    unchosen: Option<TrackId>,
    current: Option<PlaybackStart>,
    /// Tracks the listener queued by hand that have not begun since (issue #24). Kept per track,
    /// like SMART's plan positions, because a queue edit names a track that plays later, after any
    /// number of other transitions, where an announcement lasts only until the next one.
    queued_by_hand: HashSet<TrackId>,
}

impl PlaybackStartLedger {
    pub fn new() -> PlaybackStartLedger {
        PlaybackStartLedger::default()
    }

    /// The track `from` is known as `to` from now on (desktop: a file opened from outside the
    /// library that a scan has since found in it): the start under way, the announcements and
    /// the hand-queued mark carry over, so the play is not taken for a new one.
    pub fn rename(&mut self, from: &TrackId, to: &TrackId) {
        if let Some(c) = self.current.as_mut().filter(|c| &c.track_id == from) {
            c.track_id = to.clone();
        }
        if let Some(a) = self.announced.as_mut().filter(|a| &a.target == from) {
            a.target = to.clone();
        }
        if let Some(r) = self.returning.as_mut().filter(|r| &r.target == from) {
            r.target = to.clone();
        }
        if self.unchosen.as_ref() == Some(from) {
            self.unchosen = Some(to.clone());
        }
        if self.queued_by_hand.remove(from) {
            self.queued_by_hand.insert(to.clone());
        }
    }

    /// The start of the instance at the playhead; `None` until the first one begins.
    pub fn current(&self) -> Option<&PlaybackStart> {
        self.current.as_ref()
    }

    /// The command about to run will make `target` current because of `cause`.
    pub fn announce(&mut self, cause: StartCause, target: TrackId) {
        self.announced = Some(Announcement { cause, target });
    }

    /// The listener put `track_id` in the queue's way: Play next, Add to queue, or a row moved
    /// closer to the playhead. When playback reaches it by itself, it begins as
    /// [`StartCause::Queued`].
    pub fn queued_by_hand(&mut self, track_id: TrackId) {
        self.queued_by_hand.insert(track_id);
    }

    /// Whether the listener queued `track_id` by hand and it has not begun since.
    pub fn is_queued_by_hand(&self, track_id: &TrackId) -> bool {
        self.queued_by_hand.contains(track_id)
    }

    /// `track_id` left the queue; a later row of it is not the one the listener queued.
    pub fn unqueued(&mut self, track_id: &TrackId) {
        self.queued_by_hand.remove(track_id);
    }

    /// A new queue replaced the one the listener edited.
    pub fn forget_queued(&mut self) {
        self.queued_by_hand.clear();
        // A move announced for a row of the old queue names nothing in the new one.
        self.unchosen = None;
    }

    /// The command about to run puts the playhead back on `target`, which was playing before and
    /// did not finish: a chain of unreadable rows moved playback off it, found nothing to play, and
    /// returns. `earlier` is the start it had then, when known. See [`begin`](Self::begin).
    pub fn announce_return(&mut self, target: TrackId, earlier: Option<&PlaybackStart>) {
        let sequence = earlier
            .filter(|start| start.track_id == target)
            .map(|start| start.sequence);
        self.returning = Some(Return { target, sequence });
    }

    /// The command about to run makes `target` current though nobody chose it and nothing played
    /// up to it: its row takes the place of the playing one, which is being taken out of the
    /// queue. It begins with no cause, as where the player makes that move by itself
    /// ([`playlist_changed`](Self::playlist_changed)).
    pub fn announce_unchosen(&mut self, target: TrackId) {
        self.unchosen = Some(target);
    }

    /// A new playback instance of `track_id` began. An announcement naming this track wins over
    /// `observed`; either way the announcement is spent, so one that never came true (Next pressed
    /// just as the track ended on its own) cannot label a later transition. An automatic advance
    /// onto a track the listener queued by hand is [`StartCause::Queued`]; any start spends that
    /// mark.
    ///
    /// A return ([`announce_return`](Self::announce_return)) naming this track is no new
    /// instance: the interrupted play is re-described, under the number it had (a new one when that
    /// is not known) and with no cause, since nobody chose the track again. The rest, heard after
    /// the return, then counts as the same listen.
    pub fn begin(&mut self, track_id: TrackId, observed: Option<StartCause>) -> PlaybackStart {
        let back = self.returning.take();
        let nobodys = self.unchosen.take();
        if let Some(back) = back.filter(|back| back.target == track_id) {
            self.announced = None;
            let sequence = match back.sequence {
                Some(sequence) => sequence,
                None => self.next_sequence(),
            };
            return self.set_current(PlaybackStart {
                sequence,
                track_id,
                cause: None,
            });
        }
        let queued = self.queued_by_hand.remove(&track_id);
        if nobodys.as_ref() == Some(&track_id) {
            self.announced = None;
            let sequence = self.next_sequence();
            return self.set_current(PlaybackStart {
                sequence,
                track_id,
                cause: None,
            });
        }
        let announced = self
            .announced
            .as_ref()
            .filter(|a| a.target == track_id)
            .map(|a| a.cause);
        let cause = match announced.or(observed) {
            Some(StartCause::AutoAdvance) if queued => Some(StartCause::Queued),
            other => other,
        };
        self.announced = None;
        let sequence = self.next_sequence();
        self.set_current(PlaybackStart {
            sequence,
            track_id,
            cause,
        })
    }

    /// The playlist changed and `track_id` is now current. The same track still at the playhead
    /// with no command announcing a new start is the playing instance re-described (a queue edit
    /// around it, a generated cover), so it keeps its start; anything else began a new play.
    pub fn playlist_changed(&mut self, track_id: TrackId) {
        let same = self.current.as_ref().map(|c| &c.track_id) == Some(&track_id);
        let announced_here = self.announced.as_ref().map(|a| &a.target) == Some(&track_id);
        if same && !announced_here {
            return;
        }
        self.begin(track_id, None);
    }

    /// A queue-row tap that seeks within the current item emits no item transition.
    pub fn restart_if_announced(&mut self, track_id: TrackId) -> Option<PlaybackStart> {
        let pick = self.announced.as_ref()?;
        if pick.target != track_id || pick.cause != StartCause::UserPick {
            return None;
        }
        Some(self.begin(track_id, None))
    }

    fn next_sequence(&mut self) -> i64 {
        self.sequence = self.sequence.wrapping_add(1);
        self.sequence
    }

    fn set_current(&mut self, start: PlaybackStart) -> PlaybackStart {
        self.current = Some(start.clone());
        start
    }
}

/// Whether moving a queue row from `from` to `to` (its index after the move) asked to hear it
/// sooner: it lands ahead of the row playing at `current` and either moved up, or came from the
/// rows already played, which playback would otherwise never reach again. A row moved later, or
/// behind the playhead, is not. Taking a played row out moves the playing one up a place, so from
/// there the row right after it is index `current` itself.
pub fn moved_toward_playhead(from: i32, to: i32, current: Option<i32>) -> bool {
    match current {
        None => false,
        Some(current) if from == current => false,
        Some(current) if from < current => to >= current,
        Some(current) => to >= current.wrapping_add(1) && to < from,
    }
}

/// Reads a jump between queue rows that no in-app command announced (a media key, a system media
/// control). Landing where the transport's Next or Previous would have gone is that skip; anywhere
/// else was chosen directly.
pub fn seek_start_cause(
    to_index: i32,
    next_index: Option<i32>,
    previous_index: Option<i32>,
) -> StartCause {
    if Some(to_index) == next_index {
        StartCause::SkipNext
    } else if Some(to_index) == previous_index {
        StartCause::SkipPrevious
    } else {
        StartCause::UserPick
    }
}

/// The row of `queue` that playback will start on when a controller outside the app installs it,
/// and so the track that controller picked. `start_index` `None` leaves the choice to the player,
/// which begins on the first row, or on a random one when it shuffles several. That draw cannot be
/// named in advance, so none is: a wrong guess could stay announced and label a later start of the
/// guessed track.
pub fn external_queue_start<T: Clone>(
    queue: &[T],
    start_index: Option<i32>,
    shuffled: bool,
) -> Option<T> {
    match start_index {
        Some(index) => usize::try_from(index)
            .ok()
            .and_then(|index| queue.get(index))
            .cloned(),
        None if shuffled && queue.len() > 1 => None,
        None => queue.first().cloned(),
    }
}

/// Books the row SMART just appended for `track_id`: `choice`'s plan position when SMART
/// recommended it. A continuation (`choice` `None`) is no recommendation, so it clears any position
/// the same track left behind in an earlier row.
pub fn record_smart_plan_position(
    positions: &mut HashMap<TrackId, i32>,
    track_id: TrackId,
    choice: Option<&SmartChoice>,
) {
    match choice.and_then(|choice| choice.plan_position) {
        Some(position) => {
            positions.insert(track_id, position);
        }
        None => {
            positions.remove(&track_id);
        }
    }
}

/// The listener queued `track_id` by hand, so that play is theirs. Plan positions are kept per
/// track, not per row: without this, an earlier SMART pick played again through Play next or Add
/// to queue would reach the listening log as SMART's recommendation. Continuation labels are kept
/// per track the same way, so the track stops wearing the filler badge and stops counting against
/// SMART's continuation budget. An earlier removal of the track from this queue
/// ([`crate::smart_queue::record_smart_removal`]) is withdrawn: the listener wants it now.
pub fn release_smart_provenance(
    positions: &mut HashMap<TrackId, i32>,
    continuation_ids: &mut HashSet<TrackId>,
    removed_ids: &mut HashSet<TrackId>,
    track_id: &TrackId,
) {
    positions.remove(track_id);
    continuation_ids.remove(track_id);
    removed_ids.remove(track_id);
}

/// Published SMART plan positions, rebuilt only after structural queue edits: the same contract
/// as [`crate::pending_work::PlaybackContinuationSnapshot`]. A row that left the queue takes its
/// position with it, so a track the listener later queues by hand is not mistaken for SMART's pick.
///
/// Kotlin compares the queue by identity (`===`); here the queue is an `Arc` compared with
/// `Arc::ptr_eq`, and the snapshot keeps that `Arc` alive so an equal pointer is the same queue.
#[derive(Clone, Debug, Default)]
pub struct PlaybackPlanPositionSnapshot {
    last_queue: Option<Arc<Vec<TrackDescriptor>>>,
    last_positions: Arc<HashMap<TrackId, i32>>,
}

impl PlaybackPlanPositionSnapshot {
    pub fn new() -> PlaybackPlanPositionSnapshot {
        PlaybackPlanPositionSnapshot::default()
    }

    pub fn get(
        &mut self,
        queue: &Arc<Vec<TrackDescriptor>>,
        positions: &mut HashMap<TrackId, i32>,
    ) -> Arc<HashMap<TrackId, i32>> {
        let same_queue = self
            .last_queue
            .as_ref()
            .is_some_and(|last| Arc::ptr_eq(last, queue));
        if same_queue && *positions == *self.last_positions {
            return Arc::clone(&self.last_positions);
        }
        if !positions.is_empty() {
            let queued: HashSet<&TrackId> = queue.iter().map(|t| &t.id).collect();
            positions.retain(|id, _| queued.contains(id));
        }
        self.last_queue = Some(Arc::clone(queue));
        self.last_positions = Arc::new(positions.clone());
        Arc::clone(&self.last_positions)
    }
}

#[cfg(test)]
mod tests;
