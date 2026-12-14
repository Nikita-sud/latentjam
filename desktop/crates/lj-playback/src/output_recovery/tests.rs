// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `FileOutputRecoveryTest.kt` and `MediaLibraryIdTest.kt`.

use super::*;

fn speaker() -> OutputPort {
    OutputPort::new("Speaker", true)
}
fn headphones() -> OutputPort {
    OutputPort::new("Wired Headphones", false)
}
fn air_pods() -> OutputPort {
    OutputPort::new("AA-BB-tacl", false)
}
fn car_kit() -> OutputPort {
    OutputPort::new("CC-DD-tacl", false)
}

#[test]
fn headphones_pulled_out_are_an_output_lost() {
    assert!(private_output_lost(&[headphones()], &[speaker()]));
    assert!(private_output_lost(&[air_pods()], &[speaker()]));
    // Falling over to another device is still the one that was playing going away.
    assert!(private_output_lost(&[air_pods()], &[car_kit()]));
    assert!(private_output_lost(&[headphones()], &[]));
}

#[test]
fn a_device_joining_or_the_same_route_in_another_format_is_no_output_lost() {
    assert!(!private_output_lost(&[speaker()], &[air_pods()]));
    assert!(!private_output_lost(&[speaker()], &[headphones()]));
    assert!(!private_output_lost(&[headphones()], &[headphones()]));
    assert!(!private_output_lost(&[speaker()], &[speaker()]));
    // A route never noted loses nothing that is known.
    assert!(!private_output_lost(&[], &[speaker()]));
    assert!(!private_output_lost(&[], &[]));
}

#[test]
fn a_graph_the_system_stopped_under_a_playing_track_is_restarted_not_reported_paused() {
    assert_eq!(
        FileOutputCheck::Recover,
        file_output_check(true, false, false, false, true)
    );
    // The node may go on saying it plays on a stopped engine.
    assert_eq!(
        FileOutputCheck::Recover,
        file_output_check(true, true, false, false, true)
    );
}

#[test]
fn a_recovery_under_way_is_left_to_finish_and_one_tried_too_often_ends_in_a_pause() {
    assert_eq!(
        FileOutputCheck::Nothing,
        file_output_check(true, false, false, true, true)
    );
    assert_eq!(
        FileOutputCheck::Pause,
        file_output_check(true, false, false, false, false)
    );
}

#[test]
fn a_sound_player_and_a_paused_one_need_nothing_and_a_node_silent_on_a_running_engine_is_a_pause() {
    assert_eq!(
        FileOutputCheck::Nothing,
        file_output_check(true, true, true, false, true)
    );
    for node in [true, false] {
        for engine in [true, false] {
            assert_eq!(
                FileOutputCheck::Nothing,
                file_output_check(false, node, engine, false, true)
            );
        }
    }
    assert_eq!(
        FileOutputCheck::Pause,
        file_output_check(true, false, true, false, true)
    );
}

/// The Kotlin test's `resume(...)` with its defaults: everything speaks for a resume.
struct Resume {
    playing: bool,
    same_item: bool,
    file_backend: bool,
    interrupted: bool,
    other_audio_playing: bool,
    output_ready: bool,
    private_output_lost: bool,
}

const RESUME: Resume = Resume {
    playing: true,
    same_item: true,
    file_backend: true,
    interrupted: false,
    other_audio_playing: false,
    output_ready: true,
    private_output_lost: false,
};

fn resume(r: Resume) -> OutputResume {
    resume_after_output_change(
        r.playing,
        r.same_item,
        r.file_backend,
        r.interrupted,
        r.other_audio_playing,
        r.output_ready,
        r.private_output_lost,
    )
}

#[test]
fn the_track_cued_again_starts_again_when_nothing_speaks_against_it() {
    assert_eq!(OutputResume::Resume, resume(RESUME));
}

#[test]
fn a_pause_that_came_meanwhile_or_a_newer_item_is_left_alone() {
    let leave = OutputResume::Leave;
    assert_eq!(
        leave,
        resume(Resume {
            playing: false,
            ..RESUME
        })
    );
    assert_eq!(
        leave,
        resume(Resume {
            same_item: false,
            ..RESUME
        })
    );
    assert_eq!(
        leave,
        resume(Resume {
            file_backend: false,
            ..RESUME
        })
    );
    // Already paused by the device going away: nothing is added to it.
    assert_eq!(
        leave,
        resume(Resume {
            playing: false,
            private_output_lost: true,
            ..RESUME
        })
    );
    assert_eq!(
        leave,
        resume(Resume {
            playing: false,
            interrupted: true,
            ..RESUME
        })
    );
}

#[test]
fn a_device_that_went_away_an_interruption_another_apps_sound_or_a_dead_output_pause_instead() {
    let pause = OutputResume::Pause;
    assert_eq!(
        pause,
        resume(Resume {
            private_output_lost: true,
            ..RESUME
        })
    );
    assert_eq!(
        pause,
        resume(Resume {
            interrupted: true,
            ..RESUME
        })
    );
    assert_eq!(
        pause,
        resume(Resume {
            other_audio_playing: true,
            ..RESUME
        })
    );
    assert_eq!(
        pause,
        resume(Resume {
            output_ready: false,
            ..RESUME
        })
    );
}

#[test]
fn an_output_that_keeps_stopping_is_restarted_three_times_in_ten_seconds_and_no_more() {
    assert!(output_recovery_allowed(&[], 50_000));
    assert!(output_recovery_allowed(&[49_000, 49_500], 50_000));
    assert!(!output_recovery_allowed(&[48_000, 49_000, 49_500], 50_000));
    // Old attempts no longer count, nor do times from before a clock that restarted.
    assert!(output_recovery_allowed(&[10_000, 39_999, 49_500], 50_000));
    assert!(output_recovery_allowed(&[90_000, 91_000, 92_000], 50_000));
}

// MediaLibraryIdTest.kt

#[test]
fn a_music_library_track_id_gives_its_persistent_id() {
    assert_eq!(
        Some(1234567890123456789u64),
        media_library_persistent_id("ios-media:1234567890123456789")
    );
    // Persistent ids use all 64 bits: the largest is no overflow.
    assert_eq!(
        Some(u64::MAX),
        media_library_persistent_id("ios-media:18446744073709551615")
    );
    assert_eq!(Some(7u64), media_library_persistent_id("ios-media:7"));
}

#[test]
fn anything_else_gives_none() {
    assert_eq!(None, media_library_persistent_id("Imported/song.mp3"));
    assert_eq!(None, media_library_persistent_id("ios-media:"));
    assert_eq!(None, media_library_persistent_id("ios-media:12a4"));
    assert_eq!(None, media_library_persistent_id("ios-media:-5"));
    assert_eq!(None, media_library_persistent_id("ios-media:+5"));
    assert_eq!(None, media_library_persistent_id("ios-media: 5"));
    assert_eq!(
        None,
        media_library_persistent_id("ios-media:18446744073709551616")
    );
    assert_eq!(None, media_library_persistent_id("7"));
}
