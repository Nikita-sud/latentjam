// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `FadeEntryTest.kt`.

use super::*;
use crate::crossfade::{deck_envelope, FadeEdges};

/// Stereo at 1 kHz, fed in odd-sized chunks; `level_db` gives each second's level in dBFS.
fn end_of(length_s: i32, level_db: impl Fn(f64) -> Option<f64>) -> Option<FadeEnd> {
    let mut tracker = FadeEndTracker::new(1000, 2);
    let frames = length_s * 1000;
    let mut frame = 0;
    let mut chunk = Vec::new();
    while frame < frames {
        let count = 173.min(frames - frame);
        chunk.clear();
        chunk.extend((0..count * 2).map(|i| {
            let f = frame + i / 2;
            let amplitude = match level_db(f as f64 / 1000.0) {
                None => 0.0,
                Some(db) => 10.0f64.powf(db / 20.0) as f32,
            };
            if f % 2 == 0 {
                amplitude
            } else {
                -amplitude
            }
        }));
        tracker.add(&chunk, count);
        frame += count;
    }
    tracker.finish()
}

#[test]
fn a_fade_out_gets_both_starts_and_its_last_sound() {
    // 120 s at -10 dBFS, a 20 s dB-linear fade to -70, then 5 s of silence.
    let end = end_of(145, |t| {
        if t < 120.0 {
            Some(-10.0)
        } else if t < 140.0 {
            Some(-10.0 - 3.0 * (t - 120.0))
        } else {
            None
        }
    })
    .unwrap();
    // The last sound is where the fade crosses -50 dBFS (40 dB down: 13.3 s in).
    assert!((133_000..=134_000).contains(&end.last_sound_ms), "{end:?}");
    let knee = end.knee_lead_ms.unwrap_or_else(|| panic!("{end:?}"));
    let visible = end.visible_lead_ms.unwrap_or_else(|| panic!("{end:?}"));
    // The knee sits at the fade's start; the visible start a dB or so of fall later.
    assert!((12_000..=15_000).contains(&knee), "{end:?}");
    assert!((1_000..=knee).contains(&visible), "{end:?}");
}

#[test]
fn a_cold_end_gets_no_fade_entry() {
    let end = end_of(150, |_| Some(-12.0)).unwrap();
    assert_eq!(150_000, end.last_sound_ms);
    assert_eq!(None, end.knee_lead_ms);
    assert_eq!(None, end.visible_lead_ms);
}

#[test]
fn a_track_with_no_sound_has_no_ending() {
    assert_eq!(None, end_of(30, |_| None));
}

#[test]
fn the_entry_is_capped_and_too_short_ones_keep_the_crossfade() {
    let fade = FadeEnd {
        last_sound_ms: 200_000,
        knee_lead_ms: Some(30_000),
        visible_lead_ms: Some(800),
    };
    assert_eq!(
        Some(FADE_ENTRY_MAX_MS),
        fade_entry_overlap_ms(Some(fade), FadeEntryRule::Knee, 200_000, 240_000)
    );
    // A third of the incoming track at most.
    assert_eq!(
        Some(10_000),
        fade_entry_overlap_ms(Some(fade), FadeEntryRule::Knee, 200_000, 30_000)
    );
    // Under a second is no different from a crossfade.
    assert_eq!(
        None,
        fade_entry_overlap_ms(Some(fade), FadeEntryRule::Visible, 200_000, 240_000)
    );
    let unmeasured = FadeEnd {
        last_sound_ms: 200_000,
        knee_lead_ms: None,
        visible_lead_ms: None,
    };
    assert_eq!(
        None,
        fade_entry_overlap_ms(Some(unmeasured), FadeEntryRule::Knee, 200_000, 240_000)
    );
    assert_eq!(
        None,
        fade_entry_overlap_ms(None, FadeEntryRule::Knee, 200_000, 240_000)
    );
}

#[test]
fn a_fade_entry_holds_the_outgoing_track_to_its_end() {
    let at = |position_ms: i64, holds: bool| {
        deck_envelope(
            position_ms,
            200_000,
            6_000,
            FadeEdges::BOTH,
            0,
            false,
            15_000,
            0,
            190_000,
            holds,
        )
    };
    assert_eq!(1.0, at(185_000, true));
    assert!(at(185_000, false) < 0.8);
    assert_eq!(0.0, at(191_000, true));
}
