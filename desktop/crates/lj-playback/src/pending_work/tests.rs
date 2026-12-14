// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tests ported from `PlaybackPendingWorkTest.kt`. The coroutine launches become explicit
//! `request` / `complete` steps in the order the Kotlin test scheduler runs them.

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::Arc;

use super::*;

#[test]
fn delayed_next_cannot_skip_a_replacement_track() {
    let pending = PendingPlaybackAdvance::new();
    let current_track = RefCell::new("original");
    // Next waits for SMART planning.
    let next = pending.request();
    pending.invalidate(); // The listener selects another song while SMART is working.
    *current_track.borrow_mut() = "replacement";
    // Planning completes.
    pending.complete(next, false, || {
        *current_track.borrow_mut() = "unexpected-next"
    });
    assert_eq!("replacement", *current_track.borrow());

    pending.after_planning(|| {}, || *current_track.borrow_mut() = "expected-next");
    assert_eq!("expected-next", *current_track.borrow());
}

#[test]
fn cancelled_next_never_commits_even_if_planner_swallows_cancellation() {
    let pending = PendingPlaybackAdvance::new();
    let mut advances = 0;
    let job = pending.request();
    // The job is cancelled; the planner swallows that and returns normally.
    pending.complete(job, true, || advances += 1);
    assert_eq!(0, advances);
}

#[test]
fn newer_next_supersedes_an_older_command_waiting_for_the_same_planner() {
    let pending = PendingPlaybackAdvance::new();
    let advances = RefCell::new(Vec::new());
    let old = pending.request();
    pending.invalidate();
    let latest = pending.request();
    // Planning completes; both waiting commands resume, the older first.
    pending.complete(old, false, || advances.borrow_mut().push("old"));
    pending.complete(latest, false, || advances.borrow_mut().push("latest"));
    assert_eq!(vec!["latest"], *advances.borrow());
}

#[test]
fn failed_recommendation_abstains_but_cancellation_propagates() {
    assert_eq!(
        Ok(None::<i32>),
        await_playback_recommendation(
            || false,
            || Err(RecommendationError::Failed(
                "Unavailable local model".into()
            ))
        )
    );
    assert_eq!(
        Err(Cancelled),
        await_playback_recommendation::<i32>(|| false, || Err(RecommendationError::Cancelled))
    );
}

#[test]
fn progress_ticks_reuse_metadata_and_queue_removal_prunes_continuation_labels() {
    let first = TrackDescriptor::new(TrackId("first".into()));
    let second = TrackDescriptor::new(TrackId("second".into()));
    let queue = Arc::new(vec![first.clone(), second.clone()]);
    let mut ids = HashSet::from([second.id.clone()]);
    let mut cache = PlaybackContinuationSnapshot::new();
    let initial = cache.get(&queue, &mut ids);
    for _ in 0..20 {
        assert!(Arc::ptr_eq(&initial, &cache.get(&queue, &mut ids)));
    }

    assert_eq!(HashSet::new(), *cache.get(&Arc::new(vec![first]), &mut ids));
    assert_eq!(HashSet::new(), ids);
    // Previously published state remains immutable after a removal.
    assert_eq!(HashSet::from([second.id]), *initial);
}

// Extra tests for the synchronous redesign.

#[test]
fn a_planner_that_invalidates_the_fence_itself_supersedes_its_own_next() {
    let pending = PendingPlaybackAdvance::new();
    let mut advanced = false;
    assert!(!pending.after_planning(|| pending.invalidate(), || advanced = true));
    assert!(!advanced);
}

#[test]
fn a_recommendation_cancelled_before_or_after_inference_is_cancelled() {
    let mut called = false;
    assert_eq!(
        Err(Cancelled),
        await_playback_recommendation(
            || true,
            || {
                called = true;
                Ok(Some(1))
            }
        )
    );
    assert!(!called);

    let checks = std::cell::Cell::new(0);
    let cancelled_after = || {
        checks.set(checks.get() + 1);
        checks.get() > 1
    };
    assert_eq!(
        Err(Cancelled),
        await_playback_recommendation(cancelled_after, || Ok(Some(1)))
    );
    assert_eq!(
        Ok(Some(7)),
        await_playback_recommendation(|| false, || Ok(Some(7)))
    );
}
