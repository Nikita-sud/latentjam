// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tests ported from `PlaybackStartsTest.kt`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::*;
use crate::model::StartCause::{AutoAdvance, Queued, Repeat, SkipNext, SkipPrevious, UserPick};

fn a() -> TrackId {
    TrackId("a".into())
}
fn b() -> TrackId {
    TrackId("b".into())
}
fn c() -> TrackId {
    TrackId("c".into())
}

fn start(sequence: i64, track_id: TrackId, cause: Option<StartCause>) -> PlaybackStart {
    PlaybackStart {
        sequence,
        track_id,
        cause,
    }
}

#[test]
fn a_return_to_the_row_an_error_chain_began_on_begins_no_new_play() {
    let mut ledger = PlaybackStartLedger::new();
    ledger.announce(UserPick, a());
    let picked = ledger.begin(a(), None);
    // A could no longer be read; the rows after it were tried in turn and none played.
    ledger.announce(AutoAdvance, b());
    ledger.begin(b(), Some(SkipNext));
    ledger.announce(AutoAdvance, c());
    ledger.begin(c(), Some(SkipNext));

    // The playhead goes back to A. The player reports the jump as a seek to a far row.
    ledger.announce_return(a(), Some(&picked));
    let returned = ledger.begin(a(), Some(UserPick));

    // The play that was interrupted, under its own number and with no cause.
    assert_eq!(start(picked.sequence, a(), None), returned);
    assert_eq!(Some(&returned), ledger.current());
    // What begins next is counted on from the rows the chain tried.
    assert_eq!(
        start(4, b(), Some(AutoAdvance)),
        ledger.begin(b(), Some(AutoAdvance))
    );
}

#[test]
fn a_return_to_a_row_whose_start_nobody_recorded_has_no_cause_either() {
    let mut ledger = PlaybackStartLedger::new();
    ledger.begin(b(), Some(AutoAdvance));

    ledger.announce_return(a(), None);
    assert_eq!(start(2, a(), None), ledger.begin(a(), Some(UserPick)));

    // An earlier start of another track is not this row's.
    ledger.announce_return(c(), Some(&start(1, b(), Some(AutoAdvance))));
    assert_eq!(start(3, c(), None), ledger.begin(c(), Some(SkipPrevious)));
}

#[test]
fn a_row_that_takes_the_place_of_one_taken_out_begins_with_no_cause() {
    let mut ledger = PlaybackStartLedger::new();
    ledger.begin(a(), Some(UserPick));
    ledger.queued_by_hand(b());

    // A is swiped out of the queue while it plays; the player is sent to B, reported as a skip.
    ledger.announce_unchosen(b());
    assert_eq!(start(2, b(), None), ledger.begin(b(), Some(SkipNext)));

    // As where the player makes that move by itself: the hand-queued mark is spent on it.
    assert_eq!(
        Some(AutoAdvance),
        ledger.begin(b(), Some(AutoAdvance)).cause
    );
}

#[test]
fn an_unchosen_move_that_never_came_true_labels_nothing_later() {
    let mut ledger = PlaybackStartLedger::new();
    ledger.announce_unchosen(b());
    ledger.begin(c(), Some(UserPick));

    assert_eq!(Some(SkipNext), ledger.begin(b(), Some(SkipNext)).cause);
}

#[test]
fn a_new_queue_forgets_an_unchosen_move_that_was_never_made() {
    let mut ledger = PlaybackStartLedger::new();
    ledger.announce_unchosen(b());
    ledger.forget_queued();

    assert_eq!(Some(UserPick), ledger.begin(b(), Some(UserPick)).cause);
}

#[test]
fn a_return_that_never_came_true_labels_nothing_later() {
    let mut ledger = PlaybackStartLedger::new();
    let first = ledger.begin(a(), Some(UserPick));
    ledger.announce_return(a(), Some(&first));

    // Another row became current instead; a later pick of A is a pick.
    ledger.begin(b(), Some(SkipNext));
    assert_eq!(
        start(3, a(), Some(UserPick)),
        ledger.begin(a(), Some(UserPick))
    );
}

#[test]
fn a_return_leaves_a_track_queued_by_hand_marked_for_when_it_plays() {
    let mut ledger = PlaybackStartLedger::new();
    ledger.queued_by_hand(a());
    ledger.announce_return(a(), None);
    ledger.begin(a(), Some(UserPick));

    assert_eq!(Some(Queued), ledger.begin(a(), Some(AutoAdvance)).cause);
}

#[test]
fn an_announced_start_labels_the_track_it_named() {
    let mut ledger = PlaybackStartLedger::new();
    ledger.announce(UserPick, a());

    assert_eq!(start(1, a(), Some(UserPick)), ledger.begin(a(), None));
}

#[test]
fn a_different_track_falls_back_to_what_the_player_observed() {
    let mut ledger = PlaybackStartLedger::new();
    // Next was pressed for B, but the current track ended and A began first.
    ledger.announce(SkipNext, b());

    assert_eq!(
        Some(AutoAdvance),
        ledger.begin(a(), Some(AutoAdvance)).cause
    );
}

#[test]
fn an_automatic_advance_onto_a_track_queued_by_hand_is_queued_only_once() {
    let mut ledger = PlaybackStartLedger::new();
    ledger.queued_by_hand(b());
    ledger.begin(a(), Some(AutoAdvance));

    assert_eq!(Some(Queued), ledger.begin(b(), Some(AutoAdvance)).cause);
    // The queued row played; the same track coming round again is an ordinary advance.
    assert_eq!(
        Some(AutoAdvance),
        ledger.begin(b(), Some(AutoAdvance)).cause
    );
}

#[test]
fn any_other_start_of_a_queued_track_keeps_its_own_cause_and_spends_the_mark() {
    let mut ledger = PlaybackStartLedger::new();
    ledger.queued_by_hand(b());
    assert_eq!(Some(SkipNext), ledger.begin(b(), Some(SkipNext)).cause);
    assert_eq!(
        Some(AutoAdvance),
        ledger.begin(b(), Some(AutoAdvance)).cause
    );

    ledger.queued_by_hand(c());
    ledger.announce(UserPick, c());
    assert_eq!(Some(UserPick), ledger.begin(c(), Some(AutoAdvance)).cause);
    assert_eq!(
        Some(AutoAdvance),
        ledger.begin(c(), Some(AutoAdvance)).cause
    );
}

#[test]
fn an_announced_advance_onto_a_queued_track_is_queued_too() {
    // A row that would not open was passed over; the next one is still the listener's queued track.
    let mut ledger = PlaybackStartLedger::new();
    ledger.queued_by_hand(b());
    ledger.announce(AutoAdvance, b());
    assert_eq!(Some(Queued), ledger.begin(b(), None).cause);
}

#[test]
fn a_queued_track_that_left_the_queue_or_whose_queue_was_replaced_is_not_queued() {
    let mut ledger = PlaybackStartLedger::new();
    ledger.queued_by_hand(b());
    ledger.queued_by_hand(c());
    ledger.unqueued(&b());
    assert_eq!(
        Some(AutoAdvance),
        ledger.begin(b(), Some(AutoAdvance)).cause
    );

    ledger.forget_queued();
    assert_eq!(
        Some(AutoAdvance),
        ledger.begin(c(), Some(AutoAdvance)).cause
    );
}

#[test]
fn a_track_is_known_as_queued_by_hand_until_it_begins_or_leaves_the_queue() {
    let mut ledger = PlaybackStartLedger::new();
    assert!(!ledger.is_queued_by_hand(&b()));
    ledger.queued_by_hand(b());
    ledger.queued_by_hand(c());
    assert!(ledger.is_queued_by_hand(&b()));
    ledger.begin(b(), Some(AutoAdvance));
    assert!(!ledger.is_queued_by_hand(&b()));
    assert!(ledger.is_queued_by_hand(&c()));
    ledger.unqueued(&c());
    assert!(!ledger.is_queued_by_hand(&c()));
}

#[test]
fn a_row_moved_up_or_brought_back_ahead_of_the_playhead_is_asked_for_sooner() {
    // Playing row 2: row 6 moved to 3 is promoted; moved to 7, or behind the playhead, is not.
    assert!(moved_toward_playhead(6, 3, Some(2)));
    assert!(!moved_toward_playhead(3, 6, Some(2)));
    assert!(!moved_toward_playhead(6, 1, Some(2)));
    assert!(!moved_toward_playhead(6, 2, Some(2)));
    assert!(!moved_toward_playhead(6, 3, None));
    // A row already played, dragged ahead of the playhead, is asked for again.
    assert!(moved_toward_playhead(1, 4, Some(2)));
    // Rows 0..4 playing 2: row 1 taken out makes the playing row 1, so index 2 is right after it.
    assert!(moved_toward_playhead(1, 2, Some(2)));
    assert!(!moved_toward_playhead(1, 1, Some(2)));
    // The playing row itself is not queued by moving it.
    assert!(!moved_toward_playhead(2, 4, Some(2)));
    assert!(!moved_toward_playhead(1, 0, Some(2)));
}

#[test]
fn an_announcement_that_did_not_come_true_cannot_label_a_later_start() {
    let mut ledger = PlaybackStartLedger::new();
    ledger.announce(SkipPrevious, b());
    ledger.begin(a(), Some(AutoAdvance));

    assert_eq!(None, ledger.begin(b(), None).cause);
}

#[test]
fn every_start_is_newer_than_the_last_even_when_the_same_track_repeats() {
    let mut ledger = PlaybackStartLedger::new();
    let first = ledger.begin(a(), Some(UserPick));
    let repeat = ledger.begin(a(), Some(Repeat));

    assert!(repeat.sequence > first.sequence);
    assert_eq!(Some(&repeat), ledger.current());
}

#[test]
fn a_playlist_change_around_the_same_playing_track_continues_its_play() {
    let mut ledger = PlaybackStartLedger::new();
    let picked = ledger.begin(a(), Some(UserPick));
    // A generated cover replaced the current row's metadata; nothing started again.
    ledger.playlist_changed(a());

    assert_eq!(Some(&picked), ledger.current());
}

#[test]
fn a_playlist_change_a_command_announced_is_a_new_play() {
    let mut ledger = PlaybackStartLedger::new();
    ledger.begin(a(), Some(AutoAdvance));
    // The listener tapped the track that was already playing.
    ledger.announce(UserPick, a());
    ledger.playlist_changed(a());

    assert_eq!(Some(&start(2, a(), Some(UserPick))), ledger.current());
}

#[test]
fn a_playlist_change_to_another_track_is_a_new_play_nobody_explained() {
    let mut ledger = PlaybackStartLedger::new();
    ledger.begin(a(), Some(UserPick));
    // The playing row was removed and the next one took its place.
    ledger.playlist_changed(b());

    assert_eq!(Some(&start(2, b(), None)), ledger.current());
}

#[test]
fn an_unannounced_jump_reads_as_the_skip_it_matches_and_anywhere_else_as_a_direct_pick() {
    assert_eq!(SkipNext, seek_start_cause(4, Some(4), Some(2)));
    assert_eq!(SkipPrevious, seek_start_cause(2, Some(4), Some(2)));
    assert_eq!(UserPick, seek_start_cause(9, Some(4), Some(2)));
    // The last row with repeat off has no successor; the first row is then a direct choice.
    assert_eq!(UserPick, seek_start_cause(0, None, Some(5)));
}

#[test]
fn a_queue_set_from_outside_the_app_starts_on_the_row_its_controller_asked_for() {
    assert_eq!(
        Some(b()),
        external_queue_start(&[a(), b(), c()], Some(1), false)
    );
    // A given row wins over shuffle: the player starts there, whatever order follows.
    assert_eq!(
        Some(b()),
        external_queue_start(&[a(), b(), c()], Some(1), true)
    );
}

#[test]
fn a_queue_set_from_outside_without_a_start_row_begins_on_its_first() {
    assert_eq!(Some(a()), external_queue_start(&[a(), b()], None, false));
    // One row comes first in any order.
    assert_eq!(Some(a()), external_queue_start(&[a()], None, true));
}

#[test]
fn a_shuffled_queue_set_from_outside_without_a_start_row_names_no_track() {
    // The player draws its first row at random. A guess at row 0 could outlive the change and
    // label a later start of that track as a pick.
    assert_eq!(None, external_queue_start(&[a(), b()], None, true));
}

#[test]
fn a_queue_set_from_outside_that_cannot_start_names_no_track() {
    // The row asked for did not resolve, and the player rejects a start past its end.
    assert_eq!(None, external_queue_start(&[a()], Some(1), false));
    assert_eq!(None, external_queue_start::<TrackId>(&[], None, false));
}

#[test]
fn an_appended_recommendation_keeps_its_plan_position_and_a_continuation_has_none() {
    let mut positions = HashMap::new();
    let choice = SmartChoice {
        track: TrackDescriptor::new(a()),
        plan_position: Some(2),
    };
    record_smart_plan_position(&mut positions, a(), Some(&choice));
    assert_eq!(HashMap::from([(a(), 2)]), positions);

    // Later SMART abstained and A came back as a labelled continuation.
    record_smart_plan_position(&mut positions, a(), None);
    assert_eq!(HashMap::new(), positions);
}

#[test]
fn a_track_queued_by_hand_loses_the_plan_position_an_earlier_smart_row_left() {
    let mut positions = HashMap::from([(a(), 3), (b(), 4)]);
    let mut removals = HashSet::from([a(), b()]);
    // SMART played A from slot 3 earlier; the listener now queues A again with Play next.
    release_smart_provenance(&mut positions, &mut HashSet::new(), &mut removals, &a());

    assert_eq!(HashMap::from([(b(), 4)]), positions);
    // The listener wants A now, so an earlier removal of it is withdrawn with the position.
    assert_eq!(HashSet::from([b()]), removals);
}

#[test]
fn a_track_queued_by_hand_is_no_longer_labelled_as_the_filler_smart_fell_back_to() {
    let mut positions = HashMap::from([(b(), 4)]);
    let mut continuations = HashSet::from([a(), b()]);
    let mut removals = HashSet::from([a()]);
    // SMART found nothing better and queued A as a labelled continuation; the listener now queues
    // A with Add to queue.
    release_smart_provenance(&mut positions, &mut continuations, &mut removals, &a());

    assert_eq!(HashSet::from([b()]), continuations);
    assert_eq!(HashMap::from([(b(), 4)]), positions);
    assert_eq!(HashSet::new(), removals);
}

#[test]
fn a_row_that_left_the_queue_takes_its_plan_position_with_it() {
    let mut snapshot = PlaybackPlanPositionSnapshot::new();
    let mut positions = HashMap::from([(a(), 1), (b(), 2)]);

    let queue = Arc::new(vec![TrackDescriptor::new(a())]);
    assert_eq!(
        HashMap::from([(a(), 1)]),
        *snapshot.get(&queue, &mut positions)
    );
    // Pruned at the source too: B queued again by hand later is not SMART's pick.
    assert_eq!(HashMap::from([(a(), 1)]), positions);
}

// Extra: the snapshot is reused while neither the queue nor the positions changed.

#[test]
fn the_plan_position_snapshot_is_reused_until_the_queue_or_positions_change() {
    let mut snapshot = PlaybackPlanPositionSnapshot::new();
    let mut positions = HashMap::from([(a(), 1)]);
    let queue = Arc::new(vec![TrackDescriptor::new(a()), TrackDescriptor::new(b())]);
    let first = snapshot.get(&queue, &mut positions);
    assert!(Arc::ptr_eq(&first, &snapshot.get(&queue, &mut positions)));

    positions.insert(b(), 2);
    let second = snapshot.get(&queue, &mut positions);
    assert!(!Arc::ptr_eq(&first, &second));
    assert_eq!(HashMap::from([(a(), 1), (b(), 2)]), *second);
    assert_eq!(HashMap::from([(a(), 1)]), *first);
}
