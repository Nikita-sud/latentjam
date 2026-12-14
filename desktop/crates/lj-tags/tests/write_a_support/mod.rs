// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: CodecAssertions.kt, plus small builders the write tests share.

#![allow(dead_code)]

use lj_tags::tag_codec::Codec;
use lj_tags::tag_io::Bytes;
use lj_tags::tag_model::TagEdits;
use lj_tags::tag_verification;
use lj_tags::write_plan::{self, WritePlan};

/// Kotlin's `CodecAssertions.assertWriteMatchesExpectation`: plans `edits`, applies the plan,
/// and checks the result with `TagVerification.verify`.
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
        .unwrap_or_else(|e| panic!("stream failed: {e}"))
        .unwrap_or_else(|| panic!("plan was refused: {plan:?}"));
    assert_eq!(
        Vec::<tag_verification::Failure>::new(),
        tag_verification::verify(codec, &source, &Bytes(&out), edits),
        "verification"
    );
    out
}

pub fn plan(codec: Codec, file: &[u8], edits: &TagEdits) -> WritePlan {
    codec.plan_from(&Bytes(file), edits)
}

pub fn s(text: &str) -> Option<String> {
    Some(text.to_string())
}

/// The block types of a FLAC file, in order (Kotlin `FlacFixtures.blockTypes`).
pub fn flac_block_types(file: &[u8]) -> Vec<u8> {
    let mut types = Vec::new();
    let mut position = 4;
    loop {
        let header = file[position];
        types.push(header & 0x7F);
        let length = (usize::from(file[position + 1]) << 16)
            | (usize::from(file[position + 2]) << 8)
            | usize::from(file[position + 3]);
        position += 4 + length;
        if header & 0x80 != 0 {
            return types;
        }
    }
}
