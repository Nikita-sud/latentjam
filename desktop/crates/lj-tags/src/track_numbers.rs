// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: library/TrackNumbers.kt

use crate::kt;

/// Where a track sits on its release: disc and position, each `None` when the tags say nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrackPosition {
    pub disc_number: Option<i32>,
    pub track_number: Option<i32>,
}

/// Far above any real release; rejects the "9999" placeholders some taggers write.
const MAX_NUMBER: i32 = 999;

/// MediaStore's `TRACK` column: `disc × 1000 + track`. Kept for parity with the phone code.
pub fn from_media_store(raw: i32) -> TrackPosition {
    if raw <= 0 {
        return TrackPosition::default();
    }
    let disc = raw / 1000;
    let track = raw % 1000;
    TrackPosition {
        disc_number: Some(disc).filter(|d| (1..=MAX_NUMBER).contains(d)),
        track_number: Some(track).filter(|t| (1..=MAX_NUMBER).contains(t)),
    }
}

/// A tag value: the leading number of "3", "03", "3/12" or "3 of 12". `None` for blanks, zero and
/// values that do not start with a number ("A1" vinyl sides stay unordered, not track 1).
pub fn parse(value: Option<&str>) -> Option<i32> {
    let text = kt::trim(value?);
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() || digits.len() > 6 {
        return None;
    }
    let number: i32 = digits.parse().ok()?;
    Some(number).filter(|n| (1..=MAX_NUMBER).contains(n))
}
