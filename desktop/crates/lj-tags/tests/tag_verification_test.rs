// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TagVerificationTest.kt

#[path = "id3b_support/mod.rs"]
mod support;

use std::collections::HashSet;

use lj_tags::tag_codec::Codec;
use lj_tags::tag_io::Bytes;
use lj_tags::tag_model::{CoverEdit, CoverInfo, TagEdits, TagFormat, TagSnapshot};
use lj_tags::tag_verification::{self, audio_matches, read_back_failures, Check, Failure};
use lj_tags::write_plan::apply_in_memory;
use support::{art_frame, build, cat, comment_frame, latin1_body, mp3_payload, TestFrame};

const CODEC: Codec = Codec::Id3;

fn file() -> Vec<u8> {
    cat(&[
        &build(
            3,
            &[
                TestFrame::new("TIT2", latin1_body("Title")),
                comment_frame("keep"),
                art_frame(200),
            ],
            1024,
        ),
        &mp3_payload(),
    ])
}

fn written(edits: &TagEdits) -> Vec<u8> {
    let file = file();
    apply_in_memory(&file, &CODEC.plan_from(&Bytes(&file), edits))
        .expect("stream")
        .expect("not refused")
}

fn checks(failures: &[Failure]) -> HashSet<Check> {
    failures.iter().map(|f| f.check).collect()
}

fn set(items: &[Check]) -> HashSet<Check> {
    items.iter().copied().collect()
}

fn title(text: &str) -> TagEdits {
    TagEdits {
        title: Some(text.into()),
        ..Default::default()
    }
}

#[test]
fn a_correct_write_verifies() {
    let edits = TagEdits {
        title: Some("New".into()),
        cover: CoverEdit::Remove,
        ..Default::default()
    };
    assert_eq!(
        Vec::<Failure>::new(),
        tag_verification::verify(CODEC, &Bytes(&file()), &Bytes(&written(&edits)), &edits)
    );
}

#[test]
fn a_read_back_that_misses_the_edit_fails() {
    let file = file();
    let failures = tag_verification::verify(CODEC, &Bytes(&file), &Bytes(&file), &title("New"));
    assert_eq!(set(&[Check::ReadBack]), checks(&failures));
}

#[test]
fn changed_audio_fails() {
    let edits = title("New");
    let mut out = written(&edits);
    let last = out.len() - 1;
    out[last] = out[last].wrapping_add(1);
    assert_eq!(
        set(&[Check::Audio]),
        checks(&tag_verification::verify(
            CODEC,
            &Bytes(&file()),
            &Bytes(&out),
            &edits
        ))
    );
}

#[test]
fn changed_unmanaged_data_fails() {
    let edits = title("New");
    let other = cat(&[
        &build(
            3,
            &[
                TestFrame::new("TIT2", latin1_body("New")),
                comment_frame("gone"),
                art_frame(200),
            ],
            1024,
        ),
        &mp3_payload(),
    ]);
    assert_eq!(
        set(&[Check::Inventory]),
        checks(&tag_verification::verify(
            CODEC,
            &Bytes(&file()),
            &Bytes(&other),
            &edits
        ))
    );
}

#[test]
fn a_null_digest_never_matches() {
    assert!(!audio_matches(None, None));
    assert!(!audio_matches(Some(7), None));
    assert!(audio_matches(Some(7), Some(7)));
}

#[test]
fn a_file_that_was_not_editable_never_verifies() {
    let flac = cat(&[
        &build(3, &[TestFrame::new("TIT2", latin1_body("t"))], 0),
        b"fLaC",
        &[0u8; 100],
    ]);
    let failures = tag_verification::verify(CODEC, &Bytes(&flac), &Bytes(&flac), &title("x"));
    assert_eq!(set(&[Check::Editable]), checks(&failures));
}

#[test]
fn an_untagged_mp3_may_gain_an_id3v23_tag_but_no_other_version() {
    let before = TagSnapshot::new(TagFormat::Mp3, "none");
    let edits = title("x");
    let with_title = |version: &str| TagSnapshot {
        title: Some("x".into()),
        ..TagSnapshot::new(TagFormat::Mp3, version)
    };
    assert_eq!(
        Vec::<Failure>::new(),
        read_back_failures(&before, &edits, &with_title("ID3v2.3"))
    );
    assert_eq!(
        set(&[Check::Version]),
        checks(&read_back_failures(&before, &edits, &with_title("ID3v2.4")))
    );
    assert_eq!(
        set(&[Check::Version]),
        checks(&read_back_failures(
            &TagSnapshot::new(TagFormat::Mp3, "ID3v2.4"),
            &edits,
            &with_title("ID3v2.3"),
        ))
    );
}

#[test]
fn which_picture_comes_next_after_a_removal_is_not_compared() {
    let cover = |size: i32| CoverInfo {
        mime: "image/jpeg".into(),
        size,
        crc32: i64::from(size),
    };
    let (a, b, c) = (cover(1), cover(2), cover(3));
    let before = TagSnapshot {
        cover: Some(a),
        next_cover: Some(b.clone()),
        other_pictures: 2,
        pictures: vec![1, 2, 3],
        ..TagSnapshot::new(TagFormat::Flac, "FLAC")
    };
    let after = TagSnapshot {
        cover: Some(b),
        next_cover: Some(c.clone()),
        other_pictures: 1,
        pictures: vec![2, 3],
        ..TagSnapshot::new(TagFormat::Flac, "FLAC")
    };
    assert_eq!(
        Vec::<Failure>::new(),
        read_back_failures(
            &before,
            &TagEdits {
                cover: CoverEdit::Remove,
                ..Default::default()
            },
            &after
        )
    );
    // After any other edit the next cover is still pinned.
    let retitled = TagSnapshot {
        title: Some("x".into()),
        next_cover: Some(c),
        ..before.clone()
    };
    assert_eq!(
        set(&[Check::ReadBack]),
        checks(&read_back_failures(&before, &title("x"), &retitled))
    );
}
