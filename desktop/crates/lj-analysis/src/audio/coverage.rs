// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What a window decoded short of its 10 s becomes (`WindowCoverage.kt`): used as decoded when at
//! most 100 ms short, repeated from its start when it holds all the audio the file may have or at
//! least half the window, dropped otherwise.

/// 100 ms at 32 kHz: a resampler's flush, not missing music.
pub const FULL_SLACK_SAMPLES: usize = 3200;
/// Below this share, a window a longer track should fill is dropped.
pub const MIN_PARTIAL_COVERAGE: f64 = 0.5;

/// How a window is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowUse {
    /// Exactly as decoded.
    AsDecoded,
    /// Its audio repeated to the window's length.
    Repeated,
    /// Not used.
    Dropped,
}

/// How a window with `valid` of `size` samples is used.
pub fn use_window(valid: usize, size: usize, may_be_short: bool) -> WindowUse {
    if valid as i64 >= size as i64 - FULL_SLACK_SAMPLES as i64 {
        WindowUse::AsDecoded
    } else if valid == 0 {
        WindowUse::Dropped
    } else if may_be_short || valid as f64 >= size as f64 * MIN_PARTIAL_COVERAGE {
        WindowUse::Repeated
    } else {
        WindowUse::Dropped
    }
}

/// `samples[i] = samples[i % valid]` past `valid`, by block copies.
pub fn repeat(samples: &mut [f32], valid: usize) {
    assert!(
        valid >= 1 && valid <= samples.len(),
        "valid samples {valid} of {}",
        samples.len()
    );
    let mut at = valid;
    while at < samples.len() {
        let count = valid.min(samples.len() - at);
        samples.copy_within(0..count, at);
        at += count;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::is_single_window;

    const SIZE: usize = 320_000;

    // WindowCoverageTest
    #[test]
    fn a_window_within_the_slack_is_used_as_decoded() {
        assert_eq!(WindowUse::AsDecoded, use_window(SIZE, SIZE, false));
        assert_eq!(WindowUse::AsDecoded, use_window(SIZE - 3_200, SIZE, false));
        assert_eq!(WindowUse::Repeated, use_window(SIZE - 3_201, SIZE, false));
    }

    #[test]
    fn a_long_tracks_window_under_half_is_dropped_and_a_short_tracks_is_repeated() {
        assert_eq!(WindowUse::Repeated, use_window(SIZE / 2, SIZE, false));
        assert_eq!(WindowUse::Dropped, use_window(SIZE / 2 - 1, SIZE, false));
        assert_eq!(WindowUse::Repeated, use_window(1, SIZE, true));
        assert_eq!(WindowUse::Dropped, use_window(0, SIZE, true));
    }

    #[test]
    fn repeating_fills_the_window_with_the_audio_from_its_start() {
        let mut samples = [1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        repeat(&mut samples, 3);
        assert_eq!(samples, [1.0, 2.0, 3.0, 1.0, 2.0, 3.0, 1.0, 2.0]);
        let mut full = [4.0, 5.0];
        repeat(&mut full, 2);
        assert_eq!(full, [4.0, 5.0]);
    }

    #[test]
    fn one_window_tracks_are_the_unknown_and_the_short_ones() {
        assert!(is_single_window(None));
        assert!(is_single_window(Some(-1)));
        assert!(is_single_window(Some(10_000)));
        assert!(!is_single_window(Some(10_001)));
    }
}
