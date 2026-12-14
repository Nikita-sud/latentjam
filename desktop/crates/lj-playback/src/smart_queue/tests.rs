// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tests ported from `SmartQueueEligibilityTest.kt` and `SmartQueueExhaustionTest.kt`
//! (`SmartQueueExhaustionTest` and `SmartContinuationBudgetTest`).

use std::collections::HashSet;

use super::*;
use crate::temporary::{temporary_track_id, TEMPORARY_TRACK_ID_PREFIX};

fn track(id: &str) -> TrackDescriptor {
    TrackDescriptor::titled(id, &id.to_uppercase())
}

fn ids(tracks: &[&TrackDescriptor]) -> HashSet<TrackId> {
    tracks.iter().map(|t| t.id.clone()).collect()
}

// SmartQueueEligibilityTest (11).

#[test]
fn explicitly_empty_eligible_library_never_falls_back_to_the_unfiltered_pool() {
    let (a, b) = (track("a"), track("b"));
    assert_eq!(
        Vec::<TrackDescriptor>::new(),
        smart_candidate_pool(&[], &[a.clone(), b.clone()], true)
    );
    assert_eq!(
        vec![a.clone(), b.clone()],
        smart_candidate_pool(&[], &[a, b], false)
    );
}

#[test]
fn eligibility_refresh_keeps_history_and_current_track_but_prunes_the_future_tail() {
    let (a, b, c) = (track("a"), track("b"), track("c"));
    assert_eq!(
        vec![a.clone(), b.clone()],
        retain_eligible_smart_tail(&[a.clone(), b, c], 1, &ids(&[&a]), |_| true)
    );
}

#[test]
fn eligibility_refresh_leaves_a_row_smart_did_not_put_there() {
    // b was queued by hand and c picked by SMART; neither is in SMART's library any more. Hiding a
    // track from SMART says what SMART may pick, not what the listener may play.
    let (a, b, c) = (track("a"), track("b"), track("c"));
    assert_eq!(
        vec![a.clone(), b.clone()],
        retain_eligible_smart_tail(&[a.clone(), b, c.clone()], 0, &ids(&[&a]), |id| *id == c.id)
    );
}

#[test]
fn a_cued_seed_survives_before_the_platform_publishes_its_current_index() {
    let (a, b) = (track("a"), track("b"));
    assert_eq!(
        vec![a.clone()],
        retain_eligible_smart_tail(&[a, b], -1, &HashSet::new(), |_| true)
    );
}

#[test]
fn a_removal_made_before_smart_was_switched_on_stays_out_of_its_top_ups() {
    // Removed while the queue played in order; the controllers book it without asking the mode.
    let (a, b, c) = (track("a"), track("b"), track("c"));
    let mut removed_ids = HashSet::new();
    record_smart_removal(&mut removed_ids, b.id.clone());
    assert_eq!(
        vec![c.clone()],
        smart_top_up_candidates(&[a.clone(), b, c], &ids(&[&a]), &removed_ids)
    );
}

#[test]
fn a_removed_track_stays_out_of_the_top_up_candidates_even_though_the_universe_holds_it() {
    let (a, b, c) = (track("a"), track("b"), track("c"));
    assert_eq!(
        vec![c.clone()],
        smart_top_up_candidates(&[a.clone(), b.clone(), c], &ids(&[&a]), &ids(&[&b]))
    );
}

#[test]
fn repeated_removals_accumulate_without_duplicates_and_all_of_them_stay_out() {
    let (a, b, c) = (track("a"), track("b"), track("c"));
    let mut removed_ids = HashSet::new();
    record_smart_removal(&mut removed_ids, a.id.clone());
    record_smart_removal(&mut removed_ids, b.id.clone());
    record_smart_removal(&mut removed_ids, a.id.clone());
    assert_eq!(ids(&[&a, &b]), removed_ids);
    assert_eq!(removed_ids.len(), 2);

    assert_eq!(
        vec![c.clone()],
        smart_top_up_candidates(&[a, b, c], &HashSet::new(), &removed_ids)
    );
}

#[test]
fn an_empty_removal_set_only_filters_what_is_queued() {
    let (a, b, c) = (track("a"), track("b"), track("c"));
    assert_eq!(
        vec![b.clone(), c.clone()],
        smart_top_up_candidates(&[a.clone(), b, c], &ids(&[&a]), &HashSet::new())
    );
}

#[test]
fn a_temporary_track_is_never_a_smart_candidate() {
    let (a, b) = (track("a"), track("b"));
    let opened = track(&format!("{TEMPORARY_TRACK_ID_PREFIX}0123abcd"));
    assert_eq!(
        vec![a.clone(), b.clone()],
        smart_top_up_candidates(&[a, opened, b], &HashSet::new(), &HashSet::new())
    );
}

#[test]
fn smart_plans_onward_from_a_library_track_but_not_from_a_temporary_one() {
    assert!(smart_may_plan_from(&track("a").id));
    assert!(!smart_may_plan_from(&temporary_track_id("0123abcd")));
}

#[test]
fn only_the_temporary_prefix_marks_a_track_as_temporary() {
    assert!(temporary_track_id("ff").is_temporary());
    assert_eq!("ext:ff", temporary_track_id("ff").0);
    assert!(!TrackId("12345".into()).is_temporary());
    assert!(!TrackId("text:1".into()).is_temporary());
}

// SmartQueueExhaustionTest (5).

#[test]
fn a_queue_that_ran_dry_resumes_at_the_first_row_appended_after_it_ended() {
    assert_eq!(
        Some(12),
        smart_resume_index_after_exhaustion(12, 15, true, true)
    );
}

#[test]
fn an_abstaining_recommender_that_appended_nothing_leaves_the_transport_alone() {
    assert_eq!(
        None,
        smart_resume_index_after_exhaustion(12, 12, true, true)
    );
}

#[test]
fn a_top_up_while_playback_is_still_running_never_seeks() {
    assert_eq!(
        None,
        smart_resume_index_after_exhaustion(12, 15, false, true)
    );
}

#[test]
fn a_paused_transport_is_not_restarted_by_a_top_up() {
    // Launch restore parks a finished session at its last row with playback intent off. Growing
    // that queue must not start audio the listener never asked for.
    assert_eq!(
        None,
        smart_resume_index_after_exhaustion(12, 15, true, false)
    );
}

#[test]
fn an_empty_queue_has_nothing_to_resume() {
    assert_eq!(None, smart_resume_index_after_exhaustion(0, 0, true, true));
}

// SmartContinuationBudgetTest (6).

/// A queue of rows, each marked continuation (`c`) or recommendation (`r`).
fn may_continue(rows: &str, current_index: i32) -> bool {
    let rows = rows.as_bytes();
    smart_may_continue(rows.len() as i32, current_index, |index| {
        rows[index as usize] == b'c'
    })
}

#[test]
fn an_all_recommendation_queue_may_always_continue() {
    assert!(may_continue("rrrrr", 0));
}

#[test]
fn the_budget_fills_up_and_then_holds() {
    assert!(may_continue("rcc", 0));
    assert!(!may_continue("rccc", 0));
    assert!(!may_continue("rcccc", 0));
}

#[test]
fn continuations_already_heard_do_not_count_so_a_long_session_never_runs_out_of_budget() {
    // Three continuations behind the playhead; nothing queued ahead of it.
    assert!(may_continue("cccr", 3));
}

#[test]
fn the_row_being_played_is_behind_the_playhead_rather_than_ahead_of_it() {
    assert!(may_continue("ccc", 2));
    assert!(!may_continue("cccc", 0));
}

#[test]
fn a_queue_with_no_current_row_counts_its_whole_future() {
    assert!(!may_continue("ccc", -1));
}

#[test]
fn an_empty_queue_is_not_a_reason_to_refuse() {
    assert!(may_continue("", -1));
}
