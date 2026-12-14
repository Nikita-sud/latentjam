// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `SegmentCompletionTest.kt`.

use super::*;

// Four minutes at 44,1 kHz, a second of tolerance.
const END: i64 = 10_584_000;
const SECOND: i64 = 44_100;

/// Kotlin's `meaning` helper with its defaults.
#[derive(Clone, Copy)]
struct Facts {
    token_current: bool,
    engine_running: bool,
    rendered_frame: i64,
    current_item: bool,
    playing: bool,
    pause_fading: bool,
    overlap_sounding: bool,
}

const D: Facts = Facts {
    token_current: true,
    engine_running: true,
    rendered_frame: END,
    current_item: true,
    playing: true,
    pause_fading: false,
    overlap_sounding: false,
};

fn meaning(f: Facts) -> CompletionMeaning {
    completion_meaning(
        f.token_current,
        f.engine_running,
        f.rendered_frame,
        END,
        SECOND,
        f.current_item,
        f.playing,
        f.pause_fading,
        f.overlap_sounding,
    )
}

#[test]
fn a_segment_replaced_here_means_nothing_whatever_else_holds() {
    for running in [true, false] {
        for playing in [true, false] {
            for rendered in [0, END] {
                assert_eq!(
                    CompletionMeaning::Ignore,
                    meaning(Facts {
                        token_current: false,
                        engine_running: running,
                        playing,
                        rendered_frame: rendered,
                        ..D
                    })
                );
            }
        }
    }
}

#[test]
fn a_track_that_played_out_while_playing_moves_on() {
    assert_eq!(CompletionMeaning::Advance, meaning(D));
    // A file whose audio stops short of its stated length ends where it ends: the engine ran, so it played.
    assert_eq!(
        CompletionMeaning::Advance,
        meaning(Facts {
            rendered_frame: END - 30 * SECOND,
            ..D
        })
    );
}

#[test]
fn the_end_of_a_row_no_longer_at_the_playhead_means_nothing() {
    assert_eq!(
        CompletionMeaning::Ignore,
        meaning(Facts {
            current_item: false,
            ..D
        })
    );
    assert_eq!(
        CompletionMeaning::Ignore,
        meaning(Facts {
            current_item: false,
            engine_running: false,
            playing: false,
            ..D
        })
    );
}

#[test]
fn inside_a_pauses_fade_the_overlaps_track_takes_over_and_a_track_alone_is_remembered_as_ended() {
    assert_eq!(
        CompletionMeaning::Advance,
        meaning(Facts {
            playing: false,
            pause_fading: true,
            overlap_sounding: true,
            ..D
        })
    );
    assert_eq!(
        CompletionMeaning::RememberEnded,
        meaning(Facts {
            playing: false,
            pause_fading: true,
            overlap_sounding: false,
            ..D
        })
    );
}

#[test]
fn an_end_that_arrives_after_the_pause_is_remembered_not_dropped() {
    // The listener's pause, or an interruption's, landed a moment before the notice: the engine is paused.
    assert_eq!(
        CompletionMeaning::RememberEnded,
        meaning(Facts {
            engine_running: false,
            playing: false,
            ..D
        })
    );
    assert_eq!(
        CompletionMeaning::RememberEnded,
        meaning(Facts {
            engine_running: false,
            playing: false,
            rendered_frame: END - SECOND,
            ..D
        })
    );
    assert_eq!(
        CompletionMeaning::RememberEnded,
        meaning(Facts {
            engine_running: true,
            playing: false,
            ..D
        })
    );
}

#[test]
fn an_end_with_the_output_stopped_under_a_playing_track_is_remembered_until_the_output_is_back() {
    // Moving on now would load the next track into an output that will not start.
    assert_eq!(
        CompletionMeaning::RememberEnded,
        meaning(Facts {
            engine_running: false,
            playing: true,
            ..D
        })
    );
    assert_eq!(
        CompletionMeaning::RememberEnded,
        meaning(Facts {
            engine_running: false,
            playing: true,
            overlap_sounding: true,
            ..D
        })
    );
}

#[test]
fn a_node_the_system_emptied_in_the_middle_of_a_track_has_not_ended_and_is_cued_again() {
    for playing in [true, false] {
        assert_eq!(
            CompletionMeaning::CueAgain,
            meaning(Facts {
                engine_running: false,
                playing,
                rendered_frame: 60 * SECOND,
                ..D
            })
        );
        assert_eq!(
            CompletionMeaning::CueAgain,
            meaning(Facts {
                engine_running: false,
                playing,
                rendered_frame: END - SECOND - 1,
                ..D
            })
        );
    }
}

#[test]
fn the_two_halves_of_the_table() {
    assert_eq!(
        SegmentEnd::Stale,
        segment_end(false, true, END, END, SECOND)
    );
    assert_eq!(
        SegmentEnd::PlayedOut,
        segment_end(true, true, 0, END, SECOND)
    );
    assert_eq!(
        SegmentEnd::PlayedOut,
        segment_end(true, false, END - SECOND, END, SECOND)
    );
    assert_eq!(
        SegmentEnd::Flushed,
        segment_end(true, false, END - SECOND - 1, END, SECOND)
    );
    // The Music-library player has no engine to stop: its output always counts as running.
    assert_eq!(
        ItemEnd::Advance,
        item_end(true, true, false, true, false, false)
    );
    assert_eq!(
        ItemEnd::Remember,
        item_end(true, false, false, true, false, false)
    );
    assert_eq!(
        ItemEnd::Ignore,
        item_end(false, true, false, true, false, false)
    );
}

#[test]
fn a_track_held_to_its_end_is_remembered_as_ended_instead_of_moving_on() {
    // The sleep timer's end of track: the row plays out with playback still meant, and stops there.
    assert_eq!(
        ItemEnd::Remember,
        item_end(true, true, false, true, false, true)
    );
    // Not held, it moves on as ever; and the hold says nothing about a row no longer at the playhead.
    assert_eq!(
        ItemEnd::Advance,
        item_end(true, true, false, true, false, false)
    );
    assert_eq!(
        ItemEnd::Ignore,
        item_end(false, true, false, true, false, true)
    );
}

#[test]
fn a_next_with_nothing_ahead_changes_nothing_and_an_end_with_nothing_ahead_stops() {
    assert!(!stops_with_nothing_ahead(StartCause::SkipNext));
    assert!(stops_with_nothing_ahead(StartCause::AutoAdvance));
}

#[test]
fn a_play_on_a_row_remembered_as_ended_moves_on_when_there_is_something_to_move_on_to() {
    assert!(plays_out_remembered_end(true, false, false, 1));
    assert!(plays_out_remembered_end(true, true, false, 0));
    // SMART plans the next row when the end is reported.
    assert!(plays_out_remembered_end(true, false, true, 0));
}

#[test]
fn at_the_end_of_the_queue_or_with_no_end_remembered_a_play_is_what_it_always_was() {
    assert!(!plays_out_remembered_end(true, false, false, 0));
    assert!(!plays_out_remembered_end(false, true, true, 5));
}
