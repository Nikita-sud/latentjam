// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TrackNumbersTest.kt

use lj_tags::track_numbers::{self, TrackPosition};

fn position(disc_number: Option<i32>, track_number: Option<i32>) -> TrackPosition {
    TrackPosition {
        disc_number,
        track_number,
    }
}

#[test]
fn media_store_encodes_the_disc_in_the_thousands() {
    assert_eq!(position(None, Some(7)), track_numbers::from_media_store(7));
    assert_eq!(
        position(Some(1), Some(12)),
        track_numbers::from_media_store(1012)
    );
    assert_eq!(
        position(Some(2), Some(5)),
        track_numbers::from_media_store(2005)
    );
    assert_eq!(
        position(Some(2), None),
        track_numbers::from_media_store(2000)
    );
}

#[test]
fn media_store_zero_or_negative_means_untagged() {
    assert_eq!(TrackPosition::default(), track_numbers::from_media_store(0));
    assert_eq!(
        TrackPosition::default(),
        track_numbers::from_media_store(-1)
    );
}

#[test]
fn tag_values_keep_their_leading_number() {
    assert_eq!(Some(3), track_numbers::parse(Some("3")));
    assert_eq!(Some(3), track_numbers::parse(Some("03")));
    assert_eq!(Some(3), track_numbers::parse(Some(" 3/12")));
    assert_eq!(Some(3), track_numbers::parse(Some("3 of 12")));
}

#[test]
fn tag_values_without_a_usable_number_are_untagged() {
    assert_eq!(None, track_numbers::parse(None));
    assert_eq!(None, track_numbers::parse(Some("")));
    assert_eq!(None, track_numbers::parse(Some("0")));
    assert_eq!(None, track_numbers::parse(Some("A1")));
    assert_eq!(None, track_numbers::parse(Some("9999")));
    assert_eq!(None, track_numbers::parse(Some("12345678901")));
}
