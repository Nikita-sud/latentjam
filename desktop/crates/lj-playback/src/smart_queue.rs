// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! SMART queue eligibility and exhaustion rules (port of `SmartQueueEligibility.kt` and
//! `SmartQueueExhaustion.kt`).

use std::collections::HashSet;

use crate::model::{TrackDescriptor, TrackId};
use crate::temporary::TemporaryTrackIdExt;

/// Chooses the candidate universe without confusing an explicitly empty eligible library with an
/// uninitialized one: falling back whenever the eligible list is empty would bring back every
/// excluded track when the listener excludes their whole library.
pub fn smart_candidate_pool(
    eligible_library: &[TrackDescriptor],
    fallback_pool: &[TrackDescriptor],
    eligible_library_supplied: bool,
) -> Vec<TrackDescriptor> {
    if eligible_library_supplied {
        eligible_library.to_vec()
    } else {
        fallback_pool.to_vec()
    }
}

/// What one SMART top-up may append: `universe` ([`smart_candidate_pool`]) less every queued track
/// (it would play twice), every track the listener removed from this queue
/// ([`record_smart_removal`]), and any temporary track: a file opened from another app is no part
/// of the library SMART chooses from, even while the pool of the queue it replaced still names it.
pub fn smart_top_up_candidates(
    universe: &[TrackDescriptor],
    queued_ids: &HashSet<TrackId>,
    removed_ids: &HashSet<TrackId>,
) -> Vec<TrackDescriptor> {
    universe
        .iter()
        .filter(|t| {
            !queued_ids.contains(&t.id) && !removed_ids.contains(&t.id) && !t.id.is_temporary()
        })
        .cloned()
        .collect()
}

/// Whether SMART may plan onward from the queue's last row `tail_id`. Not from a temporary track:
/// it was asked for alone, has no place in what SMART knows, and a plan seeded by it would reach
/// the personal signals of the picks it served. Its queue simply ends with it.
pub fn smart_may_plan_from(tail_id: &TrackId) -> bool {
    !tail_id.is_temporary()
}

/// Books the listener's removal of a `track_id` row, whatever the shuffle mode. The track stays out
/// of SMART's top-ups for the rest of this queue: the engine replans from where the queue now ends,
/// and that plan, or the walk it resumes, would otherwise bring it straight back. A queue played in
/// order or shuffled counts too: switched to SMART, it resumes the walk it came from. A new queue
/// forgets the removals, and so does queueing the track by hand
/// ([`crate::starts::release_smart_provenance`]).
pub fn record_smart_removal(removed_ids: &mut HashSet<TrackId>, track_id: TrackId) {
    removed_ids.insert(track_id);
}

/// Keeps history and the current row, but removes ineligible rows from the generated tail: the
/// later rows SMART put there itself (`smart_owned`: a row with a plan position or a continuation
/// mark; Kotlin's default is `|_| true`). A row the listener queued by hand, or one of a start
/// they chose, stays and plays.
pub fn retain_eligible_smart_tail(
    queue: &[TrackDescriptor],
    current_index: i32,
    eligible_ids: &HashSet<TrackId>,
    smart_owned: impl Fn(&TrackId) -> bool,
) -> Vec<TrackDescriptor> {
    if queue.is_empty() {
        return Vec::new();
    }
    // A prepared or cued queue can briefly report no current index. Its first row is still the
    // listener's explicit seed and must survive an eligibility refresh.
    let last_index = queue.len() as i64 - 1;
    let keep_through = (current_index as i64).clamp(0, last_index);
    queue
        .iter()
        .enumerate()
        .filter(|(index, track)| {
            (*index as i64) <= keep_through
                || eligible_ids.contains(&track.id)
                || !smart_owned(&track.id)
        })
        .map(|(_, track)| track.clone())
        .collect()
}

/// How many unplayed continuation rows a SMART queue may hold at once.
///
/// A continuation is not a recommendation, so it fills the gap rather than the lookahead. The
/// limit is on the queue, not on one top-up pass: a pass-local cap lets consecutive passes stack
/// continuations until the whole lookahead is made of them. Three keeps the music going while
/// leaving the recommender first in line the moment it can answer.
pub const SMART_CONTINUATION_BATCH: i32 = 3;

/// Whether the queue has room for another continuation row. Only what is still ahead of the
/// playhead counts: continuations already heard are history, and holding them against the budget
/// would eventually silence a long session.
pub fn smart_may_continue(
    queue_size: i32,
    current_index: i32,
    is_continuation: impl Fn(i32) -> bool,
) -> bool {
    if queue_size <= 0 {
        return true;
    }
    let first_unplayed = current_index.wrapping_add(1).clamp(0, queue_size);
    let mut unplayed_continuations = 0;
    for index in first_unplayed..queue_size {
        if is_continuation(index) {
            unplayed_continuations += 1;
            if unplayed_continuations >= SMART_CONTINUATION_BATCH {
                return false;
            }
        }
    }
    true
}

/// Where playback resumes after a SMART queue that had already run dry gained rows.
///
/// SMART tops up on queue transitions, so a moment where the recommender cannot answer ends the
/// queue, and nothing transitions afterwards. Retrying once playback has ended reopens the walk,
/// but the transport is then parked past the last row: appending alone plays nothing, so the new
/// first row has to be selected explicitly.
///
/// Returns the index to seek to, or `None` when nothing should move: playback still running (the
/// ordinary top-up), a pass that appended nothing, and a transport with no playback intent, so a
/// restored finished session cannot start audio the listener never asked for.
pub fn smart_resume_index_after_exhaustion(
    queue_size_before: i32,
    queue_size_after: i32,
    playback_ended: bool,
    play_when_ready: bool,
) -> Option<i32> {
    if !playback_ended
        || !play_when_ready
        || queue_size_before <= 0
        || queue_size_after <= queue_size_before
    {
        None
    } else {
        Some(queue_size_before)
    }
}

#[cfg(test)]
mod tests;
