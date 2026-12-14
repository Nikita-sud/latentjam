// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Fences for playback work that waits on SMART, and the continuation-label snapshot (port of
//! `PlaybackPendingWork.kt`).
//!
//! The Kotlin suspends while SMART plans and checks the coroutine's cancellation around it. Here
//! the wait is split into explicit steps: a pending Next takes a [`PendingAdvanceTicket`] before
//! planning starts and hands it back with [`PendingPlaybackAdvance::complete`] once planning is
//! over, saying whether the work was cancelled meanwhile.

use std::cell::Cell;
use std::collections::HashSet;
use std::sync::Arc;

use crate::model::{TrackDescriptor, TrackId};

/// The revision a pending Next was requested at; see [`PendingPlaybackAdvance::request`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingAdvanceTicket {
    revision: i64,
}

/// Fence, owned by the thread that drives the player, for a Next command that must wait for SMART
/// planning. The revision is a [`Cell`] so the planning step may itself invalidate the fence.
#[derive(Debug, Default)]
pub struct PendingPlaybackAdvance {
    revision: Cell<i64>,
}

impl PendingPlaybackAdvance {
    pub fn new() -> PendingPlaybackAdvance {
        PendingPlaybackAdvance::default()
    }

    /// A newer transport action or item transition supersedes the pending command.
    pub fn invalidate(&self) {
        self.revision.set(self.revision.get().wrapping_add(1));
    }

    /// A Next that has to wait for planning: the revision it was asked at.
    pub fn request(&self) -> PendingAdvanceTicket {
        PendingAdvanceTicket {
            revision: self.revision.get(),
        }
    }

    /// Planning for `ticket` is over. Runs `advance` unless the work was `cancelled` meanwhile
    /// (even when the planner swallowed the cancellation) or a newer action invalidated the fence.
    /// Returns whether it advanced.
    pub fn complete(
        &self,
        ticket: PendingAdvanceTicket,
        cancelled: bool,
        advance: impl FnOnce(),
    ) -> bool {
        if cancelled || ticket.revision != self.revision.get() {
            return false;
        }
        advance();
        true
    }

    /// Kotlin's `afterPlanning` for a planner that runs to its end on this thread: `plan` runs
    /// between [`request`](Self::request) and [`complete`](Self::complete), uncancelled.
    pub fn after_planning(&self, plan: impl FnOnce(), advance: impl FnOnce()) -> bool {
        let ticket = self.request();
        plan();
        self.complete(ticket, false, advance)
    }
}

/// Why a recommendation came back without a track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecommendationError {
    /// The request became obsolete; this must not be read as an abstention.
    Cancelled,
    /// Inference failed (an unavailable model, a bad input): an abstention.
    Failed(String),
}

/// The recommendation request was cancelled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cancelled;

/// Failed inference is an abstention (`Ok(None)`); cancelled inference must never append a
/// fallback row (`Err(Cancelled)`). `is_cancelled` is read before and after `recommend`, where
/// Kotlin checks the coroutine's state; a cancelled request does not call `recommend` at all.
pub fn await_playback_recommendation<T>(
    is_cancelled: impl Fn() -> bool,
    recommend: impl FnOnce() -> Result<Option<T>, RecommendationError>,
) -> Result<Option<T>, Cancelled> {
    if is_cancelled() {
        return Err(Cancelled);
    }
    let chosen = match recommend() {
        Ok(chosen) => chosen,
        Err(RecommendationError::Cancelled) => return Err(Cancelled),
        Err(RecommendationError::Failed(_)) => None,
    };
    if is_cancelled() {
        return Err(Cancelled);
    }
    Ok(chosen)
}

/// Continuation labels reused by progress ticks; queue work happens only after structural edits.
///
/// Kotlin compares the queue by identity (`===`); here the queue is an `Arc` compared with
/// `Arc::ptr_eq`, and the snapshot keeps that `Arc` alive so an equal pointer is the same queue.
/// The published set is an `Arc`, which stays as it was after later edits.
#[derive(Clone, Debug, Default)]
pub struct PlaybackContinuationSnapshot {
    last_queue: Option<Arc<Vec<TrackDescriptor>>>,
    last_ids: Arc<HashSet<TrackId>>,
}

impl PlaybackContinuationSnapshot {
    pub fn new() -> PlaybackContinuationSnapshot {
        PlaybackContinuationSnapshot::default()
    }

    pub fn get(
        &mut self,
        queue: &Arc<Vec<TrackDescriptor>>,
        continuation_ids: &mut HashSet<TrackId>,
    ) -> Arc<HashSet<TrackId>> {
        let same_queue = self
            .last_queue
            .as_ref()
            .is_some_and(|last| Arc::ptr_eq(last, queue));
        if same_queue && *continuation_ids == *self.last_ids {
            return Arc::clone(&self.last_ids);
        }
        if !continuation_ids.is_empty() {
            let queued: HashSet<&TrackId> = queue.iter().map(|t| &t.id).collect();
            continuation_ids.retain(|id| queued.contains(id));
        }
        self.last_queue = Some(Arc::clone(queue));
        self.last_ids = Arc::new(continuation_ids.clone());
        Arc::clone(&self.last_ids)
    }
}

#[cfg(test)]
mod tests;
