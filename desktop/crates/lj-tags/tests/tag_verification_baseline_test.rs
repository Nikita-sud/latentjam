// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TagVerificationBaselineTest.kt

#[path = "id3b_support/mod.rs"]
mod support;

use lj_tags::tag_codec::{self, Codec};
use lj_tags::tag_io::{ByteArraySource, Bytes};
use lj_tags::tag_model::{TagEdits, TagRefusal};
use lj_tags::tag_verification::{self, Check, Failure};
use lj_tags::write_plan::{apply_in_memory, ByteWrite, WritePlan};
use support::{build, cat, latin1_body, mp3_payload, TestFrame};

fn original() -> Vec<u8> {
    cat(&[
        &build(3, &[TestFrame::new("TIT2", latin1_body("Old"))], 0),
        &mp3_payload(),
    ])
}

fn title(text: &str) -> TagEdits {
    TagEdits {
        title: Some(text.into()),
        ..Default::default()
    }
}

#[test]
fn a_correct_in_place_edit_verifies_without_an_audio_pass() {
    let codec = Codec::Id3;
    let original = original();
    let source = Bytes(&original);
    let baseline = tag_verification::baseline(codec, &source);
    let edits = title("New");
    let edited = apply_in_memory(&original, &codec.plan_from(&source, &edits))
        .expect("stream")
        .expect("not refused");
    assert_eq!(
        Vec::<Failure>::new(),
        tag_verification::verify_tags(codec, &baseline, &Bytes(&edited), &edits)
    );
}

#[test]
fn a_wrong_field_fails_the_tag_check() {
    let codec = Codec::Id3;
    let original = original();
    let baseline = tag_verification::baseline(codec, &Bytes(&original));
    let failures =
        tag_verification::verify_tags(codec, &baseline, &Bytes(&original), &title("New"));
    assert_eq!(1, failures.len(), "{failures:?}");
    assert_eq!(Check::ReadBack, failures[0].check);
}

#[test]
fn a_refused_original_never_verifies() {
    let mut broken = vec![b'I', b'D', b'3', 2, 0, 0, 0, 0, 0, 10];
    broken.extend_from_slice(&[0u8; 10]);
    let baseline = tag_verification::baseline(Codec::Id3, &Bytes(&broken));
    let failures =
        tag_verification::verify_tags(Codec::Id3, &baseline, &Bytes(&broken), &title("x"));
    assert_eq!(1, failures.len(), "{failures:?}");
    assert_eq!(Check::Editable, failures[0].check);
}

// Kotlin wraps Id3TagCodec in a codec whose plan builds an InPlacePatch with a write at -1, whose
// constructor throws, and checks planSafely turns that into a refusal. The Rust Codec is a closed
// enum, so no such codec can be built; the same invariant lives in WritePlan::patch, which is
// what the codecs call to build a patch.
#[test]
fn a_codec_that_throws_is_a_refusal_not_a_crash() {
    let plan = WritePlan::patch(vec![ByteWrite::new(-1, vec![1])], 10);
    assert!(
        matches!(plan, WritePlan::Refused(TagRefusal::PlanInconsistent)),
        "{plan:?}"
    );
    let original = original();
    assert!(!matches!(
        tag_codec::plan_safely(Codec::Id3, &ByteArraySource::new(&original), &title("x")),
        WritePlan::Refused(_)
    ));
}
