// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `SoundEdgesTest.kt`.

use super::*;
use crate::crossfade::{deck_envelope, overlap_in_gain, overlap_out_gain, FadeEdges};

/// Mono at 1 kHz: frames and ms are the same numbers. `level` gives each frame's amplitude.
fn span_of(length_ms: i32, level: impl Fn(i32) -> f32) -> Option<SoundSpan> {
    let mut tracker = SoundSpanTracker::new(1000, 1);
    let mut frame = 0;
    let mut chunk = Vec::new();
    while frame < length_ms {
        let count = 37.min(length_ms - frame); // chunks that do not line up with the windows
        chunk.clear();
        chunk.extend((0..count).map(|it| level(frame + it) * if it % 2 == 0 { 1.0 } else { -1.0 }));
        tracker.add(&chunk, count as usize);
        frame += count;
    }
    tracker.finish()
}

#[test]
fn two_releases_that_differ_only_in_trailing_silence_have_the_same_sound() {
    // The same audio until 234.97 s, then 0.66 s of silence on the CD and 2.66 s on the digital
    // release (declared lengths 2,004 ms apart).
    let music = |frame: i32| {
        if frame < 234_970 {
            0.2 + 0.1 * ((frame / 1_000) % 3) as f32
        } else {
            0.0
        }
    };
    let cd = span_of(235_636, music).unwrap();
    let digital = span_of(237_640, music).unwrap();
    assert_eq!(cd, digital);
    assert_eq!(235_000, digital.end_ms - digital.start_ms);
}

#[test]
fn leading_and_trailing_silence_lie_outside_the_span() {
    let span = span_of(10_000, |frame| {
        if (1_200..8_600).contains(&frame) {
            0.3
        } else {
            0.0
        }
    });
    assert_eq!(Some(SoundSpan::new(1_200, 8_600)), span);
}

#[test]
fn a_quiet_passage_and_a_hidden_bonus_track_stay_inside() {
    // Music, then a long gap, then a bonus track: the last sound is the bonus's end.
    let span = span_of(60_000, |frame| match frame {
        0..20_000 => 0.3,
        20_000..22_000 => 0.01, // -40 dBFS: quiet, but sound
        22_000..50_000 => 0.0,
        50_000..58_000 => 0.2,
        _ => 0.0,
    });
    assert_eq!(Some(SoundSpan::new(0, 58_000)), span);
}

#[test]
fn hiss_below_the_threshold_is_silence_and_a_file_with_no_sound_has_no_span() {
    assert_eq!(None, span_of(5_000, |_| 0.001)); // -60 dBFS
    assert_eq!(
        Some(SoundSpan::new(1_000, 2_000)),
        span_of(5_000, |frame| if (1_000..2_000).contains(&frame) {
            0.5
        } else {
            0.001
        })
    );
}

#[test]
fn an_overlap_meets_the_tracks_at_their_sound_keeping_a_guard() {
    let anchors = seam_anchors(
        200_000,
        Some(SoundSpan::new(0, 190_000)),
        Some(SoundSpan::new(1_500, 180_000)),
    );
    assert_eq!(
        SeamAnchors {
            outgoing_end_ms: 190_100,
            incoming_start_ms: 1_400
        },
        anchors
    );
    assert_eq!(9_900, anchors.trail_ms(200_000));
}

#[test]
fn short_edges_unmeasured_tracks_and_implausible_spans_keep_the_files_edges() {
    let as_before = SeamAnchors {
        outgoing_end_ms: 200_000,
        incoming_start_ms: 0,
    };
    assert_eq!(as_before, seam_anchors(200_000, None, None));
    // Silence shorter than the minimum is how the track was mastered.
    assert_eq!(
        as_before,
        seam_anchors(
            200_000,
            Some(SoundSpan::new(0, 199_800)),
            Some(SoundSpan::new(350, 180_000))
        )
    );
    // An end past the file, or a silence longer than any real one, is not trusted.
    assert_eq!(
        as_before,
        seam_anchors(
            200_000,
            Some(SoundSpan::new(0, 205_000)),
            Some(SoundSpan::new(45_000, 180_000))
        )
    );
    assert_eq!(
        as_before,
        seam_anchors(200_000, Some(SoundSpan::new(0, 120_000)), None)
    );
}

#[test]
fn a_deck_envelope_rises_from_the_first_sound_and_ends_at_the_last() {
    // The rise over 3 s from 1 s in; before it the track is silent anyway.
    let rising = deck_envelope(
        2_500,
        180_000,
        12_000,
        FadeEdges::BOTH,
        3_000,
        true,
        0,
        1_000,
        180_000,
        false,
    );
    assert_eq!(overlap_in_gain(0.5), rising);
    assert_eq!(
        1.0,
        deck_envelope(
            4_000,
            180_000,
            12_000,
            FadeEdges::BOTH,
            3_000,
            true,
            0,
            1_000,
            180_000,
            false
        )
    );
    // The out-curve over 3 s ending at 170 s; the trailing silence after it stays silent.
    let end = |position_ms: i64| {
        deck_envelope(
            position_ms,
            180_000,
            12_000,
            FadeEdges::BOTH,
            0,
            false,
            3_000,
            0,
            170_000,
            false,
        )
    };
    assert_eq!(1.0, end(160_000));
    assert_eq!(overlap_out_gain(0.5), end(168_500));
    assert_eq!(0.0, end(175_000));
}
