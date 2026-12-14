// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: CodecAssertions.kt
#![allow(dead_code)]

use lj_tags::tag_codec::Codec;
use lj_tags::tag_io::Bytes;
use lj_tags::tag_model::TagEdits;
use lj_tags::tag_verification;
use lj_tags::write_plan::{self, WritePlan};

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
        .expect("stream")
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

pub fn s(v: &str) -> Option<String> {
    Some(v.to_string())
}

/// Kotlin's test-local `Bytes`: a front-to-back stream over a byte array.
pub struct StreamBytes<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> StreamBytes<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        StreamBytes { bytes, position: 0 }
    }
}

impl lj_tags::genre_tags::ByteSource for StreamBytes<'_> {
    fn read(&mut self, count: i64) -> Option<Vec<u8>> {
        let end = self.position.checked_add(usize::try_from(count).ok()?)?;
        if end > self.bytes.len() {
            return None;
        }
        let out = self.bytes[self.position..end].to_vec();
        self.position = end;
        Some(out)
    }

    fn read_up_to(&mut self, count: i64) -> Vec<u8> {
        let end = self
            .bytes
            .len()
            .min(self.position + usize::try_from(count).unwrap_or(0));
        let out = self.bytes[self.position..end].to_vec();
        self.position = end;
        out
    }

    fn skip(&mut self, count: i64) -> bool {
        match usize::try_from(count) {
            Ok(n) if self.position + n <= self.bytes.len() => {
                self.position += n;
                true
            }
            _ => false,
        }
    }
}
