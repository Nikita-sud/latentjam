// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `PlaybackQueueTransitionsTest.kt`.

use std::collections::{HashMap, HashSet};

use super::*;
use crate::model::{
    RepeatMode, ShuffleMode, TrackDescriptor, TrackId, PREVIOUS_RESTART_THRESHOLD_MS,
};
use crate::smart_queue::smart_may_continue;

fn track(id: &str) -> TrackDescriptor {
    TrackDescriptor::titled(id, id)
}

fn a() -> TrackDescriptor {
    track("a")
}
fn b() -> TrackDescriptor {
    track("b")
}
fn c() -> TrackDescriptor {
    track("c")
}
fn manual() -> TrackDescriptor {
    track("manual")
}

fn ids(tracks: &[TrackDescriptor]) -> HashSet<TrackId> {
    tracks.iter().map(|t| t.id.clone()).collect()
}

fn no_ids() -> HashSet<TrackId> {
    HashSet::new()
}

fn no_positions() -> HashMap<TrackId, i32> {
    HashMap::new()
}

fn some_rows<T: Clone>(rows: &[T]) -> Vec<Option<T>> {
    rows.iter().cloned().map(Some).collect()
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| s.to_string()).collect()
}

#[test]
fn provisional_session_metadata_makes_an_external_current_track_visible() {
    let track = provisional_track_descriptor(
        "external-42",
        Some("External track"),
        Some("Artist"),
        Some("Album"),
        Some("Genre"),
        Some(123_000),
        Some("content://media/external-42"),
        Some("content://art/external-42"),
        Some(2026),
    );

    assert_eq!(
        Some(TrackId("external-42".into())),
        track.as_ref().map(|t| t.id.clone())
    );
    assert_eq!(
        Some("content://media/external-42"),
        track.as_ref().and_then(|t| t.audio_uri.as_deref())
    );
    assert_eq!(Some(123_000), track.as_ref().and_then(|t| t.duration_ms));
    assert_eq!(
        None,
        provisional_track_descriptor("", None, None, None, None, None, None, None, None)
    );
}

#[test]
fn library_removal_retains_the_exact_current_duplicate_occurrence() {
    assert_eq!(
        1,
        retained_queue_index(&[a(), b(), a(), c()], 2, &ids(&[a(), c()]))
    );
}

#[test]
fn library_removal_skips_deleted_rows_without_skipping_surviving_next_tracks() {
    assert_eq!(
        0,
        retained_queue_index(&[a(), b(), c(), manual()], 1, &ids(&[c(), manual()]))
    );
    assert_eq!(0, retained_queue_index(&[a(), b()], 1, &ids(&[a()])));
    assert_eq!(-1, retained_queue_index(&[a(), b()], 0, &no_ids()));
    assert_eq!(-1, retained_queue_index(&[], -1, &ids(&[a()])));
}

#[test]
fn shuffle_off_restores_source_order_when_current_belongs_to_source() {
    assert_eq!(
        PlaybackQueueOrder {
            tracks: vec![a(), b(), c()],
            current_index: 1
        },
        source_order_keeping_current(&[a(), b(), c()], &b()),
    );
}

#[test]
fn shuffle_off_keeps_an_out_of_pool_current_item_at_the_playhead() {
    assert_eq!(
        PlaybackQueueOrder {
            tracks: vec![manual(), a(), b(), c()],
            current_index: 0
        },
        source_order_keeping_current(&[a(), b(), c()], &manual()),
    );
}

#[test]
fn seamless_source_restoration_splices_rows_around_the_existing_current_item() {
    assert_eq!(
        Some(PlaybackQueueSplice {
            before_current: vec![a()],
            current: b(),
            after_current: vec![c()],
        }),
        playback_queue_splice(&PlaybackQueueOrder {
            tracks: vec![a(), b(), c()],
            current_index: 1
        }),
    );
    assert_eq!(
        Some(PlaybackQueueSplice {
            before_current: vec![c(), a()],
            current: manual(),
            after_current: vec![],
        }),
        playback_queue_splice(&PlaybackQueueOrder {
            tracks: vec![c(), a(), manual()],
            current_index: 2
        }),
    );
}

#[test]
fn saved_shuffled_traversal_restores_without_randomizing_rows_again() {
    let saved = vec![c(), a(), manual(), b()];
    let snapshot = playback_queue_snapshot(
        &some_rows(&saved),
        &restored_on_identity_traversal(saved.len() as i32),
        2,
    );
    assert_eq!(saved, snapshot.rows);
    assert_eq!(2, snapshot.current_row_index);
    assert_eq!(
        b(),
        snapshot.rows[(snapshot.current_row_index + 1) as usize]
    );
    assert_eq!(Vec::<i32>::new(), restored_on_identity_traversal(-1));
}

#[test]
fn smart_to_off_requests_the_complete_source_queue_at_the_current_track() {
    assert_eq!(
        Some(PlaybackQueueOrder {
            tracks: vec![a(), b(), c()],
            current_index: 1
        }),
        source_order_for_shuffle_transition(
            ShuffleMode::Smart,
            ShuffleMode::Off,
            &[a(), b(), c()],
            Some(&b()),
        ),
    );
}

#[test]
fn resume_retains_the_complete_smart_queue_and_its_independent_playlist_source() {
    assert_eq!(
        PlaybackResumePlan {
            live_queue: vec![a(), manual(), c()],
            source_queue: vec![a(), b(), c()],
            current_index: 1,
            smart_continuation_ids: no_ids(),
            smart_plan_positions: no_positions(),
        },
        playback_resume_plan(
            &[a(), manual(), c()],
            1,
            Some(&[a(), b(), c()]),
            &no_ids(),
            &no_positions(),
        ),
    );
}

#[test]
fn legacy_resume_treats_the_saved_live_queue_as_its_source() {
    assert_eq!(
        PlaybackResumePlan {
            live_queue: vec![a(), b()],
            source_queue: vec![a(), b()],
            current_index: 1,
            smart_continuation_ids: no_ids(),
            smart_plan_positions: no_positions(),
        },
        playback_resume_plan(&[a(), b()], 99, None, &no_ids(), &no_positions()),
    );
}

#[test]
fn restored_continuations_consume_the_budget_before_the_first_top_up() {
    let live = vec![a(), b(), c(), manual()];
    let mut saved_ids = ids(&[b(), c(), manual()]);
    let resumed = playback_resume_plan(&live, 0, Some(&[a()]), &saved_ids, &no_positions());
    saved_ids.clear();

    assert_eq!(ids(&[b(), c(), manual()]), resumed.smart_continuation_ids);
    assert!(!smart_may_continue(
        live.len() as i32,
        resumed.current_index,
        |index| {
            resumed
                .smart_continuation_ids
                .contains(&live[index as usize].id)
        }
    ));
    assert!(smart_may_continue(live.len() as i32, 1, |index| {
        resumed
            .smart_continuation_ids
            .contains(&live[index as usize].id)
    }));
}

#[test]
fn resume_drops_continuation_labels_for_deleted_and_source_only_rows() {
    let resumed = playback_resume_plan(
        &[a(), manual()],
        0,
        Some(&[a(), b()]),
        &ids(&[b(), c(), manual()]),
        &no_positions(),
    );
    assert_eq!(ids(&[manual()]), resumed.smart_continuation_ids);
}

#[test]
fn resume_keeps_smarts_plan_positions_only_for_rows_still_in_the_live_queue() {
    let positions: HashMap<TrackId, i32> = [(b().id, 2), (c().id, 3)].into_iter().collect();
    let resumed = playback_resume_plan(&[a(), b()], 0, Some(&[a()]), &no_ids(), &positions);
    let expected: HashMap<TrackId, i32> = [(b().id, 2)].into_iter().collect();
    assert_eq!(expected, resumed.smart_plan_positions);
}

#[test]
fn resume_preserves_a_known_source_that_became_empty_after_deletion() {
    assert_eq!(
        PlaybackResumePlan {
            live_queue: vec![manual()],
            source_queue: vec![],
            current_index: 0,
            smart_continuation_ids: no_ids(),
            smart_plan_positions: no_positions(),
        },
        playback_resume_plan(&[manual()], 0, Some(&[]), &no_ids(), &no_positions()),
    );
}

#[test]
fn smart_recommendation_remains_current_ahead_of_restored_source_queue() {
    assert_eq!(
        Some(PlaybackQueueOrder {
            tracks: vec![manual(), a(), b(), c()],
            current_index: 0
        }),
        source_order_for_shuffle_transition(
            ShuffleMode::Smart,
            ShuffleMode::Off,
            &[a(), b(), c()],
            Some(&manual()),
        ),
    );
}

#[test]
fn smart_to_off_with_a_deleted_empty_source_keeps_only_current() {
    assert_eq!(
        Some(PlaybackQueueOrder {
            tracks: vec![manual()],
            current_index: 0
        }),
        source_order_for_shuffle_transition(
            ShuffleMode::Smart,
            ShuffleMode::Off,
            &[],
            Some(&manual())
        ),
    );
}

#[test]
fn ordinary_shuffle_off_restores_canonical_source_after_a_materialized_resume() {
    assert_eq!(
        Some(PlaybackQueueOrder {
            tracks: vec![a(), b(), c()],
            current_index: 1
        }),
        source_order_for_shuffle_transition(
            ShuffleMode::On,
            ShuffleMode::Off,
            &[a(), b(), c()],
            Some(&b()),
        ),
    );
}

#[test]
fn play_next_becomes_part_of_source_order_immediately_after_current() {
    assert_eq!(
        vec![a(), b(), manual(), c()],
        source_queue_after_manual_insert(
            &[a(), b(), c()],
            Some(&b().id),
            &manual(),
            SourceQueueInsertion::PlayNext,
        ),
    );
}

#[test]
fn play_next_appends_when_current_is_external_and_never_duplicates_an_existing_id() {
    assert_eq!(
        vec![a(), b(), manual()],
        source_queue_after_manual_insert(
            &[a(), b()],
            Some(&TrackId("external".into())),
            &manual(),
            SourceQueueInsertion::PlayNext,
        ),
    );
    let renamed_b = TrackDescriptor {
        title: Some("new metadata".into()),
        ..b()
    };
    assert_eq!(
        vec![a(), b()],
        source_queue_after_manual_insert(
            &[a(), b(), a()],
            Some(&a().id),
            &renamed_b,
            SourceQueueInsertion::PlayNext,
        ),
    );
}

#[test]
fn add_to_queue_appends_a_missing_identity_to_source_order() {
    assert_eq!(
        vec![a(), b(), manual()],
        source_queue_after_manual_insert(
            &[a(), b()],
            Some(&a().id),
            &manual(),
            SourceQueueInsertion::Append,
        ),
    );
}

#[test]
fn off_reorder_becomes_canonical_source_order() {
    assert_eq!(
        vec![c(), a(), b()],
        source_queue_after_visible_reorder(&[a(), b(), c()], &[c(), a(), b()], ShuffleMode::Off),
    );
}

#[test]
fn smart_reorder_does_not_replace_the_original_source_with_generated_traversal() {
    assert_eq!(
        vec![a(), b(), c()],
        source_queue_after_visible_reorder(
            &[a(), b(), c()],
            &[c(), manual(), a()],
            ShuffleMode::Smart
        ),
    );
}

#[test]
fn smart_retains_actual_shuffled_history_through_current() {
    // Physical [a,b,c,manual], actual traversal [c,a,manual,b], current manual.
    assert_eq!(
        vec![c(), a(), manual()],
        traversal_history_through_current(&[c(), a(), manual(), b()], 2),
    );
    assert_eq!(
        Vec::<TrackDescriptor>::new(),
        traversal_history_through_current(&[a(), b()], -1),
    );
}

#[test]
fn smart_policy_invalidation_preserves_history_and_current_but_removes_future() {
    assert_eq!(
        vec![a(), b(), c()],
        smart_history_through_current(&[a(), b(), c(), manual()], 2),
    );
    assert_eq!(vec![a()], smart_history_through_current(&[a(), b()], -1));
    assert_eq!(
        Vec::<TrackDescriptor>::new(),
        smart_history_through_current::<TrackDescriptor>(&[], -1)
    );
}

#[test]
fn restored_smart_queue_invokes_chooser_only_when_its_saved_future_is_short() {
    assert!(!smart_queue_needs_top_up(21, 0, 20));
    assert!(smart_queue_needs_top_up(20, 0, 20));
    assert!(smart_queue_needs_top_up(21, 1, 20));
    assert!(!smart_queue_needs_top_up(0, -1, 20));
}

#[test]
fn smart_append_commits_only_against_the_exact_queue_snapshot() {
    let queue = vec![a(), b()];
    let guard = SmartAppendGuard {
        queue_generation: 7,
        queue_size: 2,
        tail_id: b().id,
    };

    assert!(can_commit_smart_append(
        ShuffleMode::Smart,
        7,
        &queue,
        &guard,
        &c().id
    ));
    assert!(!can_commit_smart_append(
        ShuffleMode::Off,
        7,
        &queue,
        &guard,
        &c().id
    ));
    assert!(!can_commit_smart_append(
        ShuffleMode::Smart,
        8,
        &queue,
        &guard,
        &c().id
    ));
    assert!(!can_commit_smart_append(
        ShuffleMode::Smart,
        7,
        &[a()],
        &guard,
        &c().id
    ));
    assert!(!can_commit_smart_append(
        ShuffleMode::Smart,
        7,
        &[b(), a()],
        &guard,
        &c().id
    ));
    assert!(!can_commit_smart_append(
        ShuffleMode::Smart,
        7,
        &queue,
        &guard,
        &a().id
    ));
}

#[test]
fn load_traversal_skips_forward_without_wrapping() {
    assert_eq!(vec![1, 2, 3], playback_queue_traversal(4, 1, 1, false));
}

#[test]
fn load_traversal_wraps_once_and_remains_bounded() {
    assert_eq!(vec![3, 0, 1, 2], playback_queue_traversal(4, 3, 1, true));
    assert_eq!(vec![3, 2, 1, 0], playback_queue_traversal(4, -1, -1, true));
}

#[test]
#[should_panic(expected = "direction must be -1 or 1")]
fn load_traversal_rejects_an_invalid_direction() {
    playback_queue_traversal(4, 0, 0, false);
}

#[test]
fn error_recovery_advances_once_through_remaining_rows() {
    assert_eq!(
        vec![2, 3],
        playback_error_recovery_traversal(4, 1, false, None)
    );
    assert_eq!(
        vec![3, 0, 1],
        playback_error_recovery_traversal(4, 2, true, None)
    );
    assert_eq!(
        vec![0, 3, 1],
        playback_error_recovery_traversal(4, 2, true, Some(&[2, 0, 3, 1])),
    );
    assert_eq!(
        Vec::<i32>::new(),
        playback_error_recovery_traversal(1, 0, true, None)
    );
}

#[test]
fn error_recovery_remembers_failed_identities_across_reordered_indices() {
    let failed: HashSet<String> = strings(&["a", "b"]).into_iter().collect();
    assert_eq!(
        Some(3),
        next_playback_error_recovery_index(
            &strings(&["d", "a", "b", "c"]),
            1,
            true,
            &[1, 2, 3, 0],
            &failed
        ),
    );
    assert_eq!(
        None,
        next_playback_error_recovery_index(&strings(&["a", "b"]), 0, true, &[0, 1], &failed),
    );
}

#[test]
fn linked_shuffle_traversal_becomes_a_bounded_permutation() {
    let successors: HashMap<i32, i32> = [(2, 0), (0, 3), (3, 1), (1, -1)].into_iter().collect();

    assert_eq!(
        vec![2, 0, 3, 1],
        bounded_queue_order(4, 2, |it| successors.get(&it).copied().unwrap_or(-1)),
    );
}

#[test]
fn malformed_linked_shuffle_traversal_falls_back_to_natural_order() {
    assert_eq!(vec![0, 1, 2, 3], bounded_queue_order(4, 2, |_| 2));
    assert_eq!(vec![0, 1, 2, 3], bounded_queue_order(4, 9, |_| -1));
}

#[test]
fn queue_snapshot_maps_shuffled_rows_back_to_physical_media_indices() {
    let snapshot =
        playback_queue_snapshot(&[Some(a()), None, Some(b()), Some(c())], &[2, 0, 3, 1], 3);

    assert_eq!(vec![b(), a(), c()], snapshot.rows);
    assert_eq!(vec![2, 0, 3], snapshot.media_item_indices);
    assert_eq!(2, snapshot.current_row_index);
}

#[test]
fn play_next_extends_shuffle_order_immediately_after_current() {
    assert_eq!(
        vec![2, 0, 4, 3, 1],
        shuffle_order_appending_next(&[2, 0, 3, 1], 0)
    );
}

#[test]
fn fresh_shuffle_starts_at_its_selected_song_and_retains_every_remaining_row() {
    let native_order = vec![2, 0, 3, 1];
    let anchored = shuffle_order_starting_at(&native_order, 3);
    assert_eq!(vec![3, 1, 2, 0], anchored);
    assert_eq!(vec![2, 0, 3, 1], native_order);
    let source = some_rows(&[a(), b(), c(), manual()]);
    let first = playback_queue_snapshot(&source, &anchored, 3);
    assert_eq!(0, first.current_row_index);
    assert_eq!(vec![manual(), b(), c(), a()], first.rows);
    // Advancing follows the same native order. Do not move each new current song to the top.
    let next = playback_queue_snapshot(&source, &anchored, 1);
    assert_eq!(first.rows, next.rows);
    assert_eq!(1, next.current_row_index);
}

#[test]
fn fresh_shuffle_can_start_at_every_position_including_native_last() {
    let original = [4, 1, 3, 0, 2];
    let original_set: HashSet<i32> = original.iter().copied().collect();
    for seed in original {
        let order = shuffle_order_starting_at(&original, seed);
        assert_eq!(seed, order[0]);
        assert_eq!(
            original_set,
            order.iter().copied().collect::<HashSet<i32>>()
        );
        assert_eq!(original.len(), order.len());
    }
}

#[test]
fn fresh_shuffle_retains_duplicate_song_occurrences_by_their_physical_indices() {
    let order = shuffle_order_starting_at(&[0, 2, 1], 2);
    let snapshot = playback_queue_snapshot(&some_rows(&[a(), b(), a()]), &order, 2);
    assert_eq!(0, snapshot.current_row_index);
    assert_eq!(vec![a(), b(), a()], snapshot.rows);
    assert_eq!(vec![2, 1, 0], snapshot.media_item_indices);
}

#[test]
fn fresh_shuffle_safely_normalizes_invalid_orders_and_missing_selections() {
    assert_eq!(vec![2, 0, 1], shuffle_order_starting_at(&[1, 1, 8], 2));
    assert_eq!(vec![1, 0], shuffle_order_starting_at(&[1, 0], -1));
    assert_eq!(vec![0], shuffle_order_starting_at(&[0], 0));
    assert_eq!(Vec::<i32>::new(), shuffle_order_starting_at(&[], 0));
}

#[test]
fn append_in_shuffle_preserves_every_existing_row_and_puts_new_occurrence_last() {
    let old = vec![2, 0, 3, 1];
    let appended = shuffle_order_appending_next(&old, -1);
    assert_eq!(vec![2, 0, 3, 1, 4], appended);
    let snapshot =
        playback_queue_snapshot(&some_rows(&[a(), b(), c(), manual(), a()]), &appended, 0);
    assert_eq!(1, snapshot.current_row_index);
    assert_eq!(vec![c(), a(), manual(), b(), a()], snapshot.rows);
    assert_eq!(vec![2, 0, 3, 1], old);
    assert_eq!(vec![0], shuffle_order_appending_next(&[], -1));
}

#[test]
fn shuffle_reorder_preserves_the_loaded_occurrence_including_duplicate_tracks() {
    let rows = some_rows(&[a(), b(), a(), c()]);
    let old = vec![2, 0, 3, 1];
    let reordered = shuffle_order_moving_row(&old, 1, 0);
    assert_eq!(vec![2, 1, 0, 3], reordered);
    let snapshot = playback_queue_snapshot(&rows, &reordered, 0);
    assert_eq!(2, snapshot.current_row_index);
    assert_eq!(vec![a(), b(), a(), c()], snapshot.rows);
    assert_eq!(old, shuffle_order_moving_row(&reordered, 1, 3));
    assert_eq!(old, shuffle_order_moving_row(&old, -1, 0));
    assert_eq!(old, shuffle_order_moving_row(&old, 2, 2));
}

#[test]
fn all_shuffled_moves_retain_a_complete_permutation_and_the_selected_occurrence() {
    let original = [3, 1, 4, 0, 2];
    let original_set: HashSet<i32> = original.iter().copied().collect();
    let physical: Vec<Option<i32>> = (0..original.len() as i32).map(Some).collect();
    for from in original {
        for to in original {
            for current in original {
                let result = shuffle_order_moving_row(&original, from, to);
                assert_eq!(
                    original_set,
                    result.iter().copied().collect::<HashSet<i32>>()
                );
                assert_eq!(original.len(), result.len());
                let snapshot = playback_queue_snapshot(&physical, &result, current);
                assert_eq!(current, snapshot.rows[snapshot.current_row_index as usize]);
            }
        }
    }
}

#[test]
fn play_next_normalizes_a_malformed_existing_shuffle_order() {
    assert_eq!(
        vec![0, 1, 3, 2],
        shuffle_order_appending_next(&[0, 0, 2], 1)
    );
}

#[test]
fn a_consumed_audio_segment_restarts_but_a_paused_segment_resumes() {
    assert!(!should_restart_consumed_segment(41, 100));
    assert!(should_restart_consumed_segment(100, 100));
}

#[test]
fn a_graph_the_system_stopped_stays_at_the_last_frame_it_rendered() {
    // Played from its start, three minutes in at 44,1 kHz; then a call takes the render clock away.
    let rendered = playhead_frame(Some(7_938_000), 0, 0, None, 10_000_000);
    assert_eq!(7_938_000, rendered);
    assert_eq!(
        7_938_000,
        playhead_frame(None, 0, 0, Some(rendered), 10_000_000)
    );
}

#[test]
fn a_paused_or_freshly_cued_player_is_where_it_was_put() {
    // Nothing rendered since the seek: the seek's target, not an older frame.
    assert_eq!(500, playhead_frame(None, 500, 500, None, 1_000));
    assert_eq!(620, playhead_frame(Some(120), 500, 500, None, 1_000));
    // The node's clock runs on past a finished segment; the playhead stays inside the file.
    assert_eq!(1_000, playhead_frame(Some(900), 500, 500, Some(990), 1_000));
}

#[test]
fn an_output_that_cannot_start_cues_the_picked_row_paused_and_tries_no_other_row() {
    // On a call: every row would be refused the same way.
    let mut attempts: Vec<(i32, bool)> = Vec::new();
    let mut reported: Vec<i32> = Vec::new();
    let candidates: Vec<i32> = (0..4_998).map(|it| it + 3).collect();
    let loaded = load_first_playable_row(
        &candidates,
        true,
        |index, auto_play| {
            attempts.push((index, auto_play));
            if auto_play {
                RowLoad::NoOutput
            } else {
                RowLoad::Loaded
            }
        },
        |index, _| reported.push(index),
    );
    assert!(loaded);
    assert_eq!(vec![(3, true), (3, false)], attempts);
    assert!(reported.is_empty());
}

#[test]
fn after_the_output_refused_once_later_rows_are_not_asked_to_start_it_again() {
    let mut attempts: Vec<(i32, bool)> = Vec::new();
    let mut reported: Vec<(i32, bool)> = Vec::new();
    let loaded = load_first_playable_row(
        &[0, 1, 2],
        true,
        |index, auto_play| {
            attempts.push((index, auto_play));
            if auto_play {
                RowLoad::NoOutput
            } else if index == 0 {
                RowLoad::Unreadable
            } else {
                RowLoad::Loaded
            }
        },
        |index, unsupported| reported.push((index, unsupported)),
    );
    assert!(loaded);
    assert_eq!(vec![(0, true), (0, false), (1, false)], attempts);
    assert_eq!(vec![(0, false)], reported);
}

#[test]
fn rows_whose_file_is_at_fault_are_passed_over_and_named_with_the_reason() {
    let mut reported: Vec<(i32, bool)> = Vec::new();
    let results: HashMap<i32, RowLoad> = [
        (4, RowLoad::Unreadable),
        (5, RowLoad::Unsupported),
        (6, RowLoad::Loaded),
    ]
    .into_iter()
    .collect();
    let mut attempts: Vec<i32> = Vec::new();
    assert!(load_first_playable_row(
        &[4, 5, 6, 7],
        true,
        |index, _| {
            attempts.push(index);
            results[&index]
        },
        |index, unsupported| reported.push((index, unsupported)),
    ));
    assert_eq!(vec![4, 5, 6], attempts);
    assert_eq!(vec![(4, false), (5, true)], reported);
}

#[test]
fn a_queue_with_no_row_that_opens_loads_nothing_and_an_output_dead_even_for_a_paused_cue_ends_the_walk(
) {
    let mut reported: Vec<i32> = Vec::new();
    assert!(!load_first_playable_row(
        &[0, 1],
        false,
        |_, _| RowLoad::Unreadable,
        |index, _| reported.push(index),
    ));
    assert_eq!(vec![0, 1], reported);
    let mut attempts: Vec<i32> = Vec::new();
    assert!(!load_first_playable_row(
        &[0, 1],
        true,
        |index, _| {
            attempts.push(index);
            RowLoad::NoOutput
        },
        |_, _| {},
    ));
    assert_eq!(vec![0, 0], attempts);
}

#[test]
fn only_the_current_playback_item_generation_may_publish_completion() {
    assert!(is_current_playback_item_generation(9, 9));
    assert!(!is_current_playback_item_generation(8, 9));
}

#[test]
fn previous_wraps_at_the_first_row_only_for_repeat_all() {
    assert_eq!(2, previous_playback_queue_index(3, 0, 0, RepeatMode::All));
    assert_eq!(0, previous_playback_queue_index(3, 0, 0, RepeatMode::Off));
    assert_eq!(0, previous_playback_queue_index(3, 0, 0, RepeatMode::One));
    assert_eq!(0, previous_playback_queue_index(1, 0, 0, RepeatMode::All));
}

#[test]
fn previous_restarts_only_after_the_shared_position_threshold() {
    for mode in [RepeatMode::Off, RepeatMode::All, RepeatMode::One] {
        assert_eq!(
            0,
            previous_playback_queue_index(3, 1, PREVIOUS_RESTART_THRESHOLD_MS, mode)
        );
        assert_eq!(
            1,
            previous_playback_queue_index(3, 1, PREVIOUS_RESTART_THRESHOLD_MS + 1, mode)
        );
    }
    assert_eq!(
        0,
        previous_playback_queue_index(3, 0, PREVIOUS_RESTART_THRESHOLD_MS + 1, RepeatMode::All)
    );
}

#[test]
fn previous_ignores_empty_and_stale_queue_positions() {
    assert_eq!(-1, previous_playback_queue_index(0, -1, 0, RepeatMode::All));
    assert_eq!(-1, previous_playback_queue_index(3, -1, 0, RepeatMode::All));
    assert_eq!(-1, previous_playback_queue_index(3, 3, 0, RepeatMode::All));
}

#[test]
fn smart_entry_keeps_only_the_immediate_window() {
    // Tap row 900 of a library queue and reach SMART (the UI cycles through ON): neither the
    // source layout above the row nor a freshly minted shuffle permutation is played history.
    let rows: Vec<String> = (0..=900).map(|it| format!("t{it}")).collect();
    let kept = smart_retained_history(&rows, 900, 10);
    assert_eq!(rows[rows.len() - 11..].to_vec(), kept);
    assert_eq!("t900", kept.last().unwrap());
}

#[test]
fn smart_entry_short_history_stays_whole() {
    let rows = vec!["a", "b", "c"];
    let kept = smart_retained_history(&rows, 2, 10);
    assert_eq!(rows, kept);
}

#[test]
fn smart_entry_with_unresolved_current_keeps_nothing() {
    assert_eq!(
        Vec::<&str>::new(),
        smart_retained_history(&["a", "b"], -1, 10)
    );
}

/// What a policy change drops of `rows` while the row at `current` plays, by name.
fn dropped<'a>(rows: &[&'a str], current: i32, smart: &[&str], by_hand: &[&str]) -> Vec<&'a str> {
    let owned = |id: &str| smart.contains(&id);
    let queued = |id: &str| by_hand.contains(&id);
    smart_future_rows_to_drop(rows, current, owned, queued)
        .into_iter()
        .map(|row| rows[row as usize])
        .collect()
}

const NONE: [&str; 0] = [];

#[test]
fn policy_change_keeps_the_rest_of_a_curated_start() {
    // Playing r1 of a For You row (r1..r3) with SMART rows s1, s2 after it: only SMART's own
    // future goes.
    let smart = ["s1", "s2"];
    let rows = ["r1", "r2", "r3", "s1", "s2"];
    assert_eq!(dropped(&rows, 0, &smart, &[]), ["s2", "s1"]);
    // Its last song taken out, or moved up: the rest of the row stays all the same.
    assert_eq!(dropped(&["r1", "r2", "s1"], 0, &smart, &[]), ["s1"]);
    assert_eq!(dropped(&["r1", "r3", "r2"], 0, &smart, &["r3"]), NONE);
    // Once the row is behind the playhead, SMART's later rows go as usual.
    assert_eq!(dropped(&rows, 3, &smart, &[]), ["s2"]);
}

#[test]
fn policy_change_leaves_the_rows_the_listener_queued_by_hand() {
    // Playing cur in SMART with a Play next row, two SMART rows and an Add to queue row at the
    // tail: a moved slider replaces SMART's rows and nothing the listener put there.
    let rows = ["cur", "next", "s1", "s2", "added"];
    let smart = ["s1", "s2"];
    let by_hand = ["next", "added"];
    assert_eq!(dropped(&rows, 0, &smart, &by_hand), ["s2", "s1"]);
    // After a restart nobody remembers what was queued by hand; SMART's own marks were saved.
    assert_eq!(dropped(&rows, 0, &smart, &[]), ["s2", "s1"]);
    // A pick of SMART's that the listener moved up is theirs.
    assert_eq!(dropped(&rows, 0, &smart, &["s1"]), ["s2"]);
}

#[test]
fn policy_change_never_takes_history_or_the_current_row() {
    let rows = ["s1", "s2", "s3"];
    assert_eq!(dropped(&rows, 1, &rows, &[]), ["s3"]);
    // No current row yet: the first one is kept.
    assert_eq!(dropped(&rows, -1, &rows, &[]), ["s3", "s2"]);
    assert_eq!(dropped(&[], -1, &rows, &[]), NONE);
}

#[test]
fn removing_the_playing_row_behaves_like_its_track_ending() {
    let row = |index, keeps_playing| RowAfterRemoval {
        index,
        keeps_playing,
    };
    // [A, B, C] with B playing, B removed: C lies in its place and plays.
    assert_eq!(row(1, true), row_after_removing_current(2, 1, false));
    // C playing, C removed: nothing is after it. The queue has ended; it rests on B and does not start it.
    assert_eq!(row(1, false), row_after_removing_current(2, 2, false));
    // Under repeat-all the end leads to the first row.
    assert_eq!(row(0, true), row_after_removing_current(2, 2, true));
    // The first of three, and the only other row left.
    assert_eq!(row(0, true), row_after_removing_current(2, 0, false));
    assert_eq!(row(0, false), row_after_removing_current(1, 1, false));
}

#[test]
fn the_player_is_sent_on_before_its_row_is_removed_only_where_its_own_move_would_be_wrong() {
    fn only(rows: &'static [i32]) -> impl Fn(i32) -> bool {
        move |it| rows.contains(&it)
    }
    // The player's own move is the right one: the row is not the playing one, another row follows, or all go.
    assert_eq!(
        None,
        move_before_removing_current(3, 1, only(&[0]), RepeatMode::One)
    );
    assert_eq!(
        None,
        move_before_removing_current(3, 1, only(&[1]), RepeatMode::Off)
    );
    assert_eq!(
        None,
        move_before_removing_current(3, 2, only(&[2]), RepeatMode::All)
    );
    assert_eq!(
        None,
        move_before_removing_current(2, 0, only(&[0, 1]), RepeatMode::One)
    );
    assert_eq!(
        None,
        move_before_removing_current(3, -1, only(&[1]), RepeatMode::One)
    );

    // Repeat one: the player's "next" is the removed row itself, and it would end on the first row instead.
    assert_eq!(
        Some(MoveBeforeRemoval {
            row: 2,
            keeps_playing: true
        }),
        move_before_removing_current(3, 1, only(&[1]), RepeatMode::One),
    );
    // Several rows go at once (deleted files): the first that stays after the playing one.
    assert_eq!(
        Some(MoveBeforeRemoval {
            row: 3,
            keeps_playing: true
        }),
        move_before_removing_current(4, 1, only(&[1, 2]), RepeatMode::One),
    );
    // The last row, no repeat-all: the queue has ended and rests on the last row that is left.
    assert_eq!(
        Some(MoveBeforeRemoval {
            row: 1,
            keeps_playing: false
        }),
        move_before_removing_current(3, 2, only(&[2]), RepeatMode::Off),
    );
    assert_eq!(
        Some(MoveBeforeRemoval {
            row: 0,
            keeps_playing: false
        }),
        move_before_removing_current(3, 2, only(&[1, 2]), RepeatMode::One),
    );
}

// Extra: edges of the Rust signatures that the Kotlin tests do not reach.

#[test]
fn a_whitespace_only_media_id_is_blank_as_in_kotlin() {
    for id in [" ", "\t\n", "\u{1C}", "\u{A0}", "\u{3000}"] {
        assert_eq!(
            None,
            provisional_track_descriptor(id, None, None, None, None, None, None, None, None),
            "{id:?}"
        );
    }
    // U+0085 is not whitespace to Kotlin.
    assert!(
        provisional_track_descriptor("\u{85}", None, None, None, None, None, None, None, None)
            .is_some()
    );
    let zero = provisional_track_descriptor("x", None, None, None, None, Some(0), None, None, None)
        .unwrap();
    assert_eq!(None, zero.duration_ms);
}

#[test]
fn an_error_traversal_that_is_not_a_permutation_falls_back_to_natural_order() {
    assert_eq!(
        vec![3, 0, 1],
        playback_error_recovery_traversal(4, 2, true, Some(&[2, 2, 3, 1]))
    );
    assert_eq!(
        vec![3, 0, 1],
        playback_error_recovery_traversal(4, 2, true, Some(&[0, 1]))
    );
}
