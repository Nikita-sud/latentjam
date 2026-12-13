// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3v1MigrationTest.kt

#[path = "id3b_support/mod.rs"]
mod support;

use lj_tags::id3_tag_codec;
use lj_tags::id3_tags;
use lj_tags::id3v1;
use lj_tags::tag_io::Bytes;
use lj_tags::{TagRefusal, TagSnapshot};
use support::{
    build, cat, latin1_body, mp3_payload, v1_extended_trailer, v1_trailer, TestFrame, V1Trailer,
};

/// ID3v1.2's TAG+ in front of its TAG block.
fn enhanced() -> Vec<u8> {
    cat(&[&v1_extended_trailer(), &v1_trailer()])
}

/// One TAG block more than a rewrite removes, so the oldest would be left standing.
fn over_stacked() -> Vec<u8> {
    (0..=id3v1::MAX_STACKED_TRAILERS)
        .flat_map(|_| v1_trailer())
        .collect()
}

fn titled(title: &str) -> Vec<u8> {
    build(3, &[TestFrame::new("TIT2", latin1_body(title))], 256)
}

/// `titled` with a stray byte in its padding: a tag refused as ID3_MALFORMED_FRAMES.
fn malformed() -> Vec<u8> {
    let mut tag = titled("Old");
    let at = tag.len() - 5;
    tag[at] = 0x41;
    tag
}

fn read(file: &[u8]) -> TagSnapshot {
    id3_tag_codec::read(&Bytes(file))
}

/// `text`'s UTF-8 bytes as one char per byte, which is how the v1 trailer fixture takes raw bytes.
fn utf8_bytes(text: &str) -> String {
    text.as_bytes().iter().map(|&b| b as char).collect()
}

// Only the read before the edit: the edit and what follows are write path.
#[test]
fn legacy_fields_survive_a_title_only_edit_and_verification_reads_them() {
    let mut trailer = V1Trailer {
        artist: "Legacy artist",
        album: "Legacy album",
        comment: "Keep this comment",
        ..V1Trailer::default()
    }
    .bytes();
    trailer[125] = 0;
    trailer[126] = 7;
    let original = cat(&[&mp3_payload(), &trailer]);
    let before = read(&original);
    assert_eq!(Some("Legacy artist".to_string()), before.artist);
    assert_eq!(Some(7), before.track_number);
}

// Only the read before the edit: the edit and what follows are write path.
#[test]
fn a_v1_field_stored_as_utf8_is_carried_over_as_the_text_it_spells() {
    let album = utf8_bytes("Gr\u{fc}\u{df}e");
    let comment = utf8_bytes("\u{0421}\u{043f}\u{043b}\u{0438}\u{043d}");
    for major in [3u8, 4] {
        let trailer = V1Trailer {
            artist: "Caf\u{e9} Tacvba",
            album: &album,
            comment: &comment,
            ..V1Trailer::default()
        }
        .bytes();
        let original = cat(&[
            &build(major, &[TestFrame::new("TIT2", latin1_body("Old"))], 256),
            &mp3_payload(),
            &trailer,
        ]);
        assert_eq!(
            Some("Gr\u{fc}\u{df}e".to_string()),
            read(&original).album,
            "read before the edit (v2.{major})"
        );
    }
}

#[test]
fn a_trailer_that_cannot_be_migrated_reads_as_the_legacy_refusal() {
    for trailer in [enhanced(), over_stacked()] {
        assert_eq!(
            Some(TagRefusal::Id3UnsupportedLegacyTag),
            read(&cat(&[&titled("Old"), &mp3_payload(), &trailer])).refusal
        );
        assert_eq!(
            Some(TagRefusal::Id3UnsupportedLegacyTag),
            read(&cat(&[&mp3_payload(), &trailer])).refusal
        );
    }
}

// Only the read assertions: the plan ones are write path.
#[test]
fn a_malformed_tag_keeps_its_own_refusal_whatever_the_trailer() {
    for trailer in [Vec::new(), v1_trailer(), enhanced(), over_stacked()] {
        let file = cat(&[&malformed(), &mp3_payload(), &trailer]);
        assert_eq!(Some(TagRefusal::Id3MalformedFrames), read(&file).refusal);
    }
}

// Only the read assertions: the plan ones are write path.
#[test]
fn an_untagged_file_that_is_not_mpeg_reads_and_plans_as_it_did_without_a_trailer() {
    let riff = cat(&[b"RIFF", &[0; 600]]);
    let alone = read(&riff);
    for trailer in [v1_trailer(), enhanced(), over_stacked()] {
        assert_eq!(alone, read(&cat(&[&riff, &trailer])));
    }
}

#[test]
fn read_fields_fails_only_for_the_tag_itself_never_for_the_trailer() {
    // The trailer check belongs to the callers, each of which reports it as its own refusal.
    let tagged = cat(&[&titled("Old"), &mp3_payload()]);
    assert_eq!(
        Some("Old".to_string()),
        id3_tags::read_fields(&tagged, &enhanced())
            .expect("fields")
            .title
    );
    assert_eq!(
        Some("Old".to_string()),
        id3_tags::read_fields(&tagged, &over_stacked())
            .expect("fields")
            .title
    );
    assert!(id3_tags::read_fields(&cat(&[&malformed(), &mp3_payload()]), &v1_trailer()).is_none());
    assert!(id3_tags::read_fields(&cat(&[b"RIFF", &[0; 12]]), &v1_trailer()).is_none());
}
