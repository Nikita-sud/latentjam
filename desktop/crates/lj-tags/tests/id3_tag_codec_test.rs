// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3TagCodecTest.kt

#[path = "id3b_support/mod.rs"]
mod support;

use lj_tags::id3_tag_codec as codec;
use lj_tags::tag_codec::HEAD_BYTES;
use lj_tags::tag_io::Bytes;
use lj_tags::{TagFormat, TagRefusal};
use support::{
    art_frame, build, build_full, cat, comment_frame, latin1_body, mp3_payload, FrameSizes,
    TestFrame,
};

fn tagged(padding: usize, major: u8) -> Vec<u8> {
    let frames = [
        TestFrame::new("TIT2", latin1_body("Title")),
        TestFrame::new("TPE1", latin1_body("Artist")),
        TestFrame::new("TRCK", latin1_body("3/12")),
        comment_frame("keep"),
        art_frame(200),
    ];
    cat(&[&build(major, &frames, padding), &mp3_payload()])
}

/// Kotlin's `copyOf(size)`: cut or zero-padded to `size`.
fn copy_of(bytes: &[u8], size: usize) -> Vec<u8> {
    let mut out = bytes[..bytes.len().min(size)].to_vec();
    out.resize(size, 0);
    out
}

#[test]
fn recognizes_tagged_and_bare_mpeg_but_not_other_containers() {
    let head = HEAD_BYTES as usize;
    assert!(codec::recognizes(&copy_of(&tagged(0, 3), head)));
    assert!(codec::recognizes(&copy_of(&mp3_payload(), head)));
    assert!(!codec::recognizes(&cat(&[b"fLaC", &[0; 60]])));
    assert!(!codec::recognizes(&cat(&[b"OggS", &[0; 60]])));
}

#[test]
fn read_returns_every_field() {
    let file = tagged(0, 3);
    let snapshot = codec::read(&Bytes(&file));
    assert_eq!(TagFormat::Mp3, snapshot.format);
    assert_eq!("ID3v2.3", snapshot.version);
    assert_eq!(Some("Title".to_string()), snapshot.title);
    assert_eq!(Some(3), snapshot.track_number);
    assert_eq!(Some(12), snapshot.track_total);
    assert_eq!(Some(200), snapshot.cover.map(|c| c.size));
    assert_eq!(None, snapshot.refusal);
}

#[test]
fn untagged_mpeg_reads_as_version_none() {
    let file = mp3_payload();
    let snapshot = codec::read(&Bytes(&file));
    assert_eq!("none", snapshot.version);
    assert!(snapshot.editable());
}

// Only the read half: the plan half is write path.
#[test]
fn id3_in_front_of_flac_is_refused() {
    let file = cat(&[
        &build(3, &[TestFrame::new("TIT2", latin1_body("t"))], 0),
        b"fLaC",
        &[0; 100],
    ]);
    assert_eq!(
        Some(TagRefusal::Id3BeforeOtherContainer),
        codec::read(&Bytes(&file)).refusal
    );
}

#[test]
fn unsynchronised_tags_are_refused() {
    let tag = build_full(
        3,
        &[TestFrame::new("TIT2", latin1_body("t"))],
        0,
        0x80,
        FrameSizes::PerSpec,
        None,
        false,
        None,
    );
    let file = cat(&[&tag, &mp3_payload()]);
    assert_eq!(
        Some(TagRefusal::Id3Unsynchronised),
        codec::read(&Bytes(&file)).refusal
    );
}
