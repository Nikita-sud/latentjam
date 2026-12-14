// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: CodecAssertions.kt, OggTagCodecTest.kt (OggFixtures.assertPagesAreSound)

#![allow(dead_code)]

use lj_tags::ogg_pages;
use lj_tags::tag_codec::Codec;
use lj_tags::tag_io::Bytes;
use lj_tags::tag_model::TagEdits;
use lj_tags::tag_verification;
use lj_tags::write_plan;

/// Plans `edits`, applies the plan, and checks the result with the verification.
pub fn assert_write_matches_expectation(
    codec: Codec,
    original: &[u8],
    edits: &TagEdits,
) -> Vec<u8> {
    let source = Bytes(original);
    assert_eq!(
        None,
        codec.read_from(&source).refusal,
        "fixture must be editable"
    );
    let plan = codec.plan_from(&source, edits);
    let out = write_plan::apply_in_memory(original, &plan)
        .unwrap_or_else(|e| panic!("the plan failed to stream: {e}"))
        .unwrap_or_else(|| panic!("plan was refused: {plan:?}"));
    assert_eq!(
        Vec::<tag_verification::Failure>::new(),
        tag_verification::verify(codec, &source, &Bytes(&out), edits),
        "verification"
    );
    out
}

/// Every page in `file`, checked: valid CRC and consecutive sequence numbers.
pub fn assert_pages_are_sound(file: &[u8]) {
    let source = Bytes(file);
    let mut offset = 0i64;
    let mut expected = 0;
    while offset < file.len() as i64 {
        let page =
            ogg_pages::read_at(&source, offset).unwrap_or_else(|| panic!("no page at {offset}"));
        assert!(page.crc_valid, "bad CRC at {offset}");
        assert_eq!(expected, page.sequence);
        expected += 1;
        offset += page.size();
    }
}
