// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3FieldsTest.kt
// Almost every test here edits a tag (write path). Only the read assertions of two
// tests are ported.

#[path = "id3a_support/mod.rs"]
mod support;

use lj_tags::id3_tags::{self, Id3Fields};
use lj_tags::tag_model::CoverInfo;
use support::*;

fn file(major: u8, frames: &[TestFrame]) -> Vec<u8> {
    cat(&[&build_padded(major, frames, 0), &mp3_payload(1024)])
}

fn fields(bytes: &[u8]) -> Id3Fields {
    id3_tags::read_fields(bytes, &[]).expect("fields should read")
}

fn picture(kind: u8, data: &[u8], mime: &str) -> TestFrame {
    TestFrame::new("APIC", cat(&[&[0], mime.as_bytes(), &[0, kind, 0], data]))
}

fn txxx(description: &str, value: &str) -> TestFrame {
    TestFrame::new(
        "TXXX",
        cat(&[&[0], description.as_bytes(), &[0], value.as_bytes()]),
    )
}

#[test]
fn type_zero_picture_is_the_cover_when_no_front_cover_exists() {
    // Read half only: the cover before any edit.
    let back = picture(4, &[1], "image/png");
    let other = picture(0, &[2], "image/png");
    let before = file(3, &[back, other]);
    assert_eq!(
        Some(CoverInfo::of(&[2], "image/png")),
        fields(&before).cover
    );
}

#[test]
fn credited_artists_are_rewritten_on_artist_edit() {
    // Read half only: the credited names before any edit.
    let base = file(
        4,
        &[
            TestFrame::new("TPE1", latin1_body("A; B")),
            txxx("ARTISTS", "A\0B"),
        ],
    );
    assert_eq!(
        vec!["A".to_string(), "B".to_string()],
        fields(&base).artists
    );
}
