// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `LibraryLoudJumpTest.kt`.

use super::library_loud_jump;
use crate::equalizer::EqualizerOutputKind;
use crate::preamp_routes::EqualizerPreampRoutes;

fn iems() -> String {
    EqualizerPreampRoutes::key_for(Some(EqualizerOutputKind::Usb), Some("CX31993"))
}

fn speaker() -> String {
    EqualizerPreampRoutes::key_for(Some(EqualizerOutputKind::Speaker), None)
}

#[test]
fn after_the_apps_own_engine_a_library_song_on_a_quiet_output_is_a_jump() {
    let iems = iems();
    assert!(library_loud_jump(-1800, Some(&iems), false, Some(&iems)));
    // Nothing was heard yet: the first sound of the session is as loud a surprise.
    assert!(library_loud_jump(-1800, Some(&iems), false, None));
}

#[test]
fn after_a_library_song_heard_on_the_same_output_the_next_one_is_no_jump() {
    let iems = iems();
    assert!(!library_loud_jump(-1800, Some(&iems), true, Some(&iems)));
}

#[test]
fn a_library_song_heard_on_another_output_does_not_excuse_this_one() {
    let iems = iems();
    // Apple's player sounded on the speaker; the sensitive pair was plugged in since.
    assert!(library_loud_jump(
        -1800,
        Some(&iems),
        true,
        Some(&speaker())
    ));
    // The same kind of device is not the same device.
    let other = EqualizerPreampRoutes::key_for(Some(EqualizerOutputKind::Usb), Some("Big Amp"));
    assert!(library_loud_jump(-1800, Some(&iems), true, Some(&other)));
}

#[test]
fn a_start_that_was_only_asked_for_excuses_nothing() {
    let iems = iems();
    // The caller says "heard" only once Apple's player confirmed the start.
    assert!(library_loud_jump(-1800, Some(&iems), false, Some(&iems)));
}

#[test]
fn an_output_that_is_not_known_is_never_the_same_output() {
    let iems = iems();
    assert!(library_loud_jump(-1800, None, true, None));
    assert!(library_loud_jump(-1800, Some(&iems), true, None));
    assert!(library_loud_jump(-1800, None, true, Some(&iems)));
}

#[test]
fn an_output_less_than_six_decibels_down_is_never_guarded() {
    let iems = iems();
    let speaker = speaker();
    for heard in [true, false] {
        for on in [Some(iems.as_str()), Some(speaker.as_str()), None] {
            assert!(!library_loud_jump(0, Some(&iems), heard, on));
            assert!(!library_loud_jump(-599, Some(&iems), heard, on));
        }
    }
    assert!(library_loud_jump(-600, Some(&iems), false, None));
    assert!(library_loud_jump(-600, Some(&iems), true, Some(&speaker)));
    assert!(!library_loud_jump(-600, Some(&iems), true, Some(&iems)));
}
