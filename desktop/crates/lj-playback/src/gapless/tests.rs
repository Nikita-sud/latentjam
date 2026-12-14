// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `GaplessJoinTest.kt`.

use super::*;

/// Kotlin's `wanted` helper: every condition met unless a test changes one.
struct Wanted {
    crossfade_ms: i64,
    repeat_one: bool,
    finishing_track: bool,
    file_backend: bool,
    next_is_local_file: bool,
    next_is_same_track: bool,
    continues_album: bool,
}

impl Default for Wanted {
    fn default() -> Self {
        Wanted {
            crossfade_ms: 0,
            repeat_one: false,
            finishing_track: false,
            file_backend: true,
            next_is_local_file: true,
            next_is_same_track: false,
            continues_album: true,
        }
    }
}

fn wanted(w: Wanted) -> bool {
    gapless_join_wanted(
        w.crossfade_ms,
        w.repeat_one,
        w.finishing_track,
        w.file_backend,
        w.next_is_local_file,
        w.next_is_same_track,
        w.continues_album,
    )
}

#[test]
fn the_next_track_of_an_album_that_runs_on_is_queued_behind_the_current_one() {
    assert!(wanted(Wanted::default()));
}

#[test]
fn every_other_case_keeps_the_plain_seam() {
    let d = Wanted::default;
    assert!(
        !wanted(Wanted {
            crossfade_ms: 4_000,
            ..d()
        }),
        "smooth transitions overlap instead"
    );
    assert!(
        !wanted(Wanted {
            repeat_one: true,
            ..d()
        }),
        "repeat-one starts the same track again"
    );
    assert!(
        !wanted(Wanted {
            finishing_track: true,
            ..d()
        }),
        "the sleep timer holds the player to the end of this track"
    );
    assert!(
        !wanted(Wanted {
            file_backend: false,
            ..d()
        }),
        "the Music library's player"
    );
    assert!(
        !wanted(Wanted {
            next_is_local_file: false,
            ..d()
        }),
        "a Music-library song next"
    );
    assert!(
        !wanted(Wanted {
            next_is_same_track: true,
            ..d()
        }),
        "the same track queued twice"
    );
    assert!(
        !wanted(Wanted {
            continues_album: false,
            ..d()
        }),
        "two unrelated tracks"
    );
}

#[test]
fn the_successor_is_queued_in_the_last_three_seconds_and_not_before() {
    assert!(!within_gapless_lead(100_000, 240_000));
    assert!(!within_gapless_lead(236_999, 240_000));
    assert!(within_gapless_lead(237_000, 240_000));
    assert!(within_gapless_lead(239_990, 240_000));
    // A track shorter than the lead is in it from its start; a length nobody knows is never near its end.
    assert!(within_gapless_lead(0, 2_000));
    assert!(!within_gapless_lead(5_000, 0));
}

#[test]
fn the_next_tracks_position_counts_from_the_seam() {
    // Played from its start: 10,584,000 frames, then frame 0 of the next file.
    let start = seam_segment_start(0, 10_584_000);
    assert_eq!(0, start + 10_584_000);
    assert_eq!(44_100, start + 10_628_100);
    // After a seek to frame 9,000,000 the clock began there: the seam comes 1,584,000 frames in.
    let after_seek = seam_segment_start(9_000_000, 10_584_000);
    assert_eq!(0, after_seek + 1_584_000);
    // And through a second seam: the clock still counts from the first track's cue.
    let third = seam_segment_start(start, 8_000_000);
    assert_eq!(0, third + 10_584_000 + 8_000_000);
}

#[test]
fn the_queued_row_is_adopted_only_when_it_is_still_the_one_that_follows() {
    assert_eq!(SeamAdoption::Adopt, seam_adoption(true, true, true));
    assert_eq!(SeamAdoption::Reload, seam_adoption(true, false, true));
    assert_eq!(SeamAdoption::Reload, seam_adoption(false, true, true));
    assert_eq!(SeamAdoption::Reload, seam_adoption(true, true, false));
}

#[test]
fn the_join_is_looked_at_often_near_the_seam_and_seldom_far_from_it() {
    assert_eq!(GAPLESS_IDLE_TICK_MS, gapless_tick_ms(0, 240_000));
    // Half a second before the lead begins: then.
    assert_eq!(500, gapless_tick_ms(236_500, 240_000));
    assert_eq!(GAPLESS_NEAR_TICK_MS, gapless_tick_ms(236_990, 240_000));
    assert_eq!(GAPLESS_NEAR_TICK_MS, gapless_tick_ms(239_000, 240_000));
    assert_eq!(GAPLESS_IDLE_TICK_MS, gapless_tick_ms(5_000, 0));
}
