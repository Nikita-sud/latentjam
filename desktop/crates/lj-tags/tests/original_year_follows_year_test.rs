// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: OriginalYearFollowsYearTest.kt
//
// Only the tests that read a file or use expected_after are here; the rest write files, and the
// writers are not ported.

#[path = "misc_support/mod.rs"]
mod support;

use lj_tags::tag_io::Bytes;
use lj_tags::tag_model::TagEdits;
use lj_tags::{id3_tag_codec, mp4_tag_codec, OriginalDate};
use support::{id3, mp4};

fn id3_file(major: u8, frames: &[(&str, &str)]) -> Vec<u8> {
    let frames: Vec<(&str, Vec<u8>)> = frames
        .iter()
        .map(|&(id, text)| (id, id3::latin1_body(text)))
        .collect();
    [id3::build(major, &frames), id3::mp3_payload()].concat()
}

#[test]
fn the_expectation_of_an_edit_that_keeps_originals_keeps_them() {
    let file = id3_file(4, &[("TDRC", "1999"), ("TDOR", "1999")]);
    let snapshot = id3_tag_codec::read(&Bytes(&file));
    let keep = TagEdits {
        year: Some("2004".to_string()),
        original_follows_year: false,
        ..TagEdits::default()
    };
    assert_eq!(
        snapshot.original_dates,
        snapshot.expected_after(&keep).original_dates
    );
    let follow = TagEdits {
        year: Some("2004".to_string()),
        ..TagEdits::default()
    };
    assert_eq!(
        vec![OriginalDate {
            value: "2004".to_string(),
            year_only: false,
        }],
        snapshot.expected_after(&follow).original_dates
    );
}

#[test]
fn keeping_originals_alone_is_no_edit_on_its_own() {
    assert!(TagEdits {
        original_follows_year: false,
        ..TagEdits::default()
    }
    .is_empty());
}

#[test]
fn mp4_freeform_items_of_another_namespace_are_not_originals() {
    // Read half only: the write half needs the MP4 writer.
    let other = mp4::container(
        "----",
        &[
            mp4::leaf("mean", &[&[0u8; 4][..], b"org.example"].concat()),
            mp4::leaf("name", &[&[0u8; 4][..], b"ORIGINALYEAR"].concat()),
            mp4::data(1, b"1999"),
        ],
    );
    let file = mp4::file(Some(&[mp4::text("©day", "1999"), other]), true);
    assert!(mp4_tag_codec::read(&Bytes(&file)).original_dates.is_empty());
}
