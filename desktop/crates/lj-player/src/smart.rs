// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What the player asks of SMART and what comes back. The player owns SMART's queue (the phone's
//! `appendSmartNext`, PlaybackController.ios.kt:1570-1635): when a SMART queue runs short it asks
//! for one track at a time through a [`SmartPlanner`], off its own thread, and keeps playing
//! meanwhile. The answer comes back as [`crate::Command::SmartAnswer`] and is appended only if
//! the queue is still the one it was chosen for (`canCommitSmartAppend`).

use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

use lj_playback::adaptive_crossfade::TransitionFitSource;
use lj_playback::model::{TrackDescriptor, TrackId};

/// How many rows before the queue's tail the chooser is shown (`RECENT_WINDOW`,
/// PlaybackController.ios.kt).
pub const RECENT_WINDOW: usize = 10;

/// The SMART queue length the phone starts with (`DEFAULT_SMART_QUEUE_LENGTH`, AppSettings.kt).
pub const DEFAULT_SMART_LOOKAHEAD: i32 = 20;

/// The longest SMART queue length (`MAX_SMART_LOOKAHEAD`, PlaybackController.ios.kt).
pub const MAX_SMART_LOOKAHEAD: i32 = 100;

/// The queue lengths Settings offers (`SMART_QUEUE_LENGTH_OPTIONS`, AppSettings.kt).
pub const SMART_QUEUE_LENGTH_OPTIONS: [i32; 3] = [10, DEFAULT_SMART_LOOKAHEAD, 40];

/// One pass of the phone's top-up loop: the track after `seed` (the queue's last row).
#[derive(Clone, Debug)]
pub struct SmartRequest {
    /// Names the request; an answer with another token is stale and dropped.
    pub token: u64,
    /// The queue's last row, which SMART plans onward from.
    pub seed: TrackDescriptor,
    /// Up to [`RECENT_WINDOW`] rows before the seed, oldest first.
    pub recent_ids: Vec<TrackId>,
    /// Every queued track: none of them may be chosen again.
    pub queued: HashSet<TrackId>,
    /// Tracks the listener removed from this queue (`smartRemovedIds`).
    pub removed: HashSet<TrackId>,
    /// The list the queue was started from, given only while no eligible library has been
    /// supplied (`smartCandidatePool`'s fallback pool).
    pub pool: Option<Arc<[TrackDescriptor]>>,
    /// Whether a continuation may be appended when SMART abstains (`smartMayContinue`).
    pub may_continue: bool,
    /// The token of the last answer whose track joined the queue: a later one was dropped, and
    /// its track is still to come.
    pub taken: Option<u64>,
}

/// SMART's answer to a [`SmartRequest`].
#[derive(Clone, Debug, PartialEq)]
pub struct SmartAnswer {
    /// The request's token.
    pub token: u64,
    /// The chosen track; `None` when SMART had nothing to add.
    pub track: Option<TrackDescriptor>,
    /// The chosen track's 1-based position in the plan that chose it (`SmartChoice.planPosition`).
    pub plan_position: Option<i32>,
    /// Whether the listener's habits changed this pick of the plan (`personalChanged`); `None` for
    /// a track of no plan.
    pub personal_changed: Option<bool>,
    /// The track is a continuation, not a recommendation (`smartContinuationTrack`).
    pub continuation: bool,
}

impl SmartAnswer {
    /// An answer with nothing to add.
    pub fn nothing(token: u64) -> SmartAnswer {
        SmartAnswer {
            token,
            track: None,
            plan_position: None,
            personal_changed: None,
            continuation: false,
        }
    }
}

/// Where the player sends its requests. It must not block: the work happens elsewhere, and the
/// answer comes back as a command.
pub trait SmartPlanner: Send {
    /// Asks for the track after `request.seed`.
    fn plan(&mut self, request: SmartRequest);

    /// Where smart crossfade reads a seam's fit (`transitionFit`): a source that asks without
    /// waiting, its answer coming back as [`crate::Command::TransitionFit`]. `None`: no fits, every
    /// seam keeps the slider.
    fn transition_fits(&self) -> Option<Box<dyn TransitionFitSource + Send>> {
        None
    }
}

/// A [`SmartPlanner`] that hands requests to a channel; the SMART service reads the other end.
pub struct ChannelPlanner(Sender<SmartRequest>);

impl ChannelPlanner {
    /// The planner and the receiving end of its requests.
    pub fn new() -> (ChannelPlanner, Receiver<SmartRequest>) {
        let (tx, rx) = mpsc::channel();
        (ChannelPlanner(tx), rx)
    }
}

impl SmartPlanner for ChannelPlanner {
    fn plan(&mut self, request: SmartRequest) {
        // A service that has ended answers nothing; the queue then simply ends.
        let _ = self.0.send(request);
    }
}
