// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: EditedCopyTest.kt
//
// A tag edit written as a new file: the same bytes the in-place writers produce, the source only
// read.

#[path = "mp4_support/mod.rs"]
mod mp4;

use lj_tags::edited_copy::{stream_patched, write_edited_copy};
use lj_tags::mp4_tag_codec;
use lj_tags::tag_io::{ByteArraySource, Bytes};
use lj_tags::tag_model::TagEdits;
use lj_tags::write_plan::{apply_in_memory, ByteWrite, InPlacePatch, WritePlan};

fn named() -> TagEdits {
    TagEdits {
        title: Some("A talk".into()),
        artist: Some("The speaker".into()),
        album: Some("Evenings".into()),
        ..Default::default()
    }
}

fn copy_of(file: &[u8], edits: &TagEdits) -> Vec<u8> {
    let mut sink = Vec::new();
    assert!(write_edited_copy(&ByteArraySource::new(file), edits, &mut sink).expect("no error"));
    sink
}

fn applied(file: &[u8], plan: &WritePlan) -> Vec<u8> {
    apply_in_memory(file, plan)
        .expect("stream")
        .expect("not refused")
}

#[test]
fn a_file_whose_tags_grow_at_its_end_is_copied_with_them() {
    // What a muxer writes: the audio first, the index last, no tags at all.
    let file = mp4::file(
        None,
        &mp4::Opts {
            moov_first: false,
            ..Default::default()
        },
    );
    let plan = mp4_tag_codec::plan(&Bytes(&file), &named());
    let WritePlan::InPlacePatch(patch) = &plan else {
        panic!("not in place: {plan:?}");
    };
    assert!(patch.new_length() > file.len() as i64);

    let copy = copy_of(&file, &named());

    assert_eq!(applied(&file, &plan), copy);
    let read = mp4_tag_codec::read(&Bytes(&copy));
    assert_eq!(Some("A talk".to_string()), read.title);
    assert_eq!(Some("The speaker".to_string()), read.artist);
    assert_eq!(Some("Evenings".to_string()), read.album);
}

#[test]
fn a_file_that_has_to_be_laid_out_anew_is_copied_with_its_tags() {
    let file = mp4::file(None, &mp4::Opts::default());
    let plan = mp4_tag_codec::plan(&Bytes(&file), &named());
    assert!(
        matches!(plan, WritePlan::StreamingRewrite(_)),
        "not a rewrite: {plan:?}"
    );

    let copy = copy_of(&file, &named());

    assert_eq!(applied(&file, &plan), copy);
    assert_eq!(
        Some("A talk".to_string()),
        mp4_tag_codec::read(&Bytes(&copy)).title
    );
}

#[test]
fn an_edit_that_changes_nothing_copies_the_file_as_it_is() {
    let file = mp4::file(
        Some(&[mp4::text(b"\xA9nam", "Song")]),
        &mp4::Opts::default(),
    );
    assert_eq!(file, copy_of(&file, &TagEdits::default()));
    assert_eq!(
        file,
        copy_of(
            &file,
            &TagEdits {
                title: Some("Song".into()),
                ..Default::default()
            }
        )
    );
}

#[test]
fn a_file_no_codec_knows_is_not_copied() {
    let mut sink = Vec::new();
    let unknown = vec![7u8; 300];
    assert!(
        !write_edited_copy(&ByteArraySource::new(&unknown), &named(), &mut sink).expect("no error")
    );
    assert!(sink.is_empty());
}

#[test]
fn a_refused_edit_writes_nothing() {
    let mut sink = Vec::new();
    let file = mp4::file(None, &mp4::Opts::default());
    let edits = TagEdits {
        track_number: Some("none".into()),
        ..Default::default()
    };
    assert!(!write_edited_copy(&ByteArraySource::new(&file), &edits, &mut sink).expect("no error"));
    assert!(sink.is_empty());
}

#[test]
fn a_patch_is_streamed_in_file_order_with_the_source_between_its_writes() {
    let file: Vec<u8> = (0..40u8).map(|i| i + 1).collect();
    let neg = |v: &[i8]| v.iter().map(|&b| b as u8).collect::<Vec<u8>>();
    // Out of order on purpose, one write inside the file, one over its end, and a cut tail.
    let shorter = InPlacePatch::new(
        vec![
            ByteWrite::new(20, neg(&[-1, -2, -3])),
            ByteWrite::new(4, neg(&[-9])),
        ],
        30,
    )
    .expect("valid");
    let longer = InPlacePatch::new(
        vec![
            ByteWrite::new(38, neg(&[-1, -2, -3, -4])),
            ByteWrite::new(50, neg(&[-5])),
        ],
        52,
    )
    .expect("valid");
    for patch in [shorter, longer] {
        let mut sink = Vec::new();
        assert!(stream_patched(&Bytes(&file), &patch, &mut sink).expect("no error"));
        assert_eq!(applied(&file, &WritePlan::InPlacePatch(patch)), sink);
    }
}

#[test]
fn a_patch_whose_writes_overlap_is_not_streamed() {
    let file: Vec<u8> = (0..40u8).collect();
    let patch = InPlacePatch::new(
        vec![
            ByteWrite::new(10, vec![0; 8]),
            ByteWrite::new(14, vec![0; 8]),
        ],
        40,
    )
    .expect("valid");
    let mut sink = Vec::new();
    assert!(!stream_patched(&Bytes(&file), &patch, &mut sink).expect("no error"));
    assert!(sink.is_empty());
}
