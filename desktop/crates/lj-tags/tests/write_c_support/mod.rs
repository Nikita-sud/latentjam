// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TestImages (PicturesTest.kt), CodecAssertions.kt, `updateId3Tag` and
// Id3TestTags.rawSizeFieldOf, for the ID3 write tests.

#![allow(dead_code)]

use lj_tags::id3_codec;
use lj_tags::id3_model::Id3Version;
use lj_tags::id3_tags;
use lj_tags::tag_codec::Codec;
use lj_tags::tag_io::Bytes;
use lj_tags::tag_model::{CoverEdit, TagEdits};
use lj_tags::tag_verification;
use lj_tags::write_plan::{self, WritePlan};

fn be16(v: i32) -> [u8; 2] {
    [(v >> 8) as u8, v as u8]
}

fn be32(v: i32) -> [u8; 4] {
    v.to_be_bytes()
}

/// `TestImages.png(width, height, filler = 64)`.
pub fn png_with(width: i32, height: i32, filler: usize) -> Vec<u8> {
    let mut out = vec![0x89u8, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    out.extend_from_slice(&be32(13));
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&be32(width));
    out.extend_from_slice(&be32(height));
    out.extend_from_slice(&[8, 6, 0, 0, 0]);
    out.extend_from_slice(&be32(0));
    out.extend((0..filler).map(|i| (i % 97) as u8));
    out
}

pub fn png(width: i32, height: i32) -> Vec<u8> {
    png_with(width, height, 64)
}

/// `TestImages.jpeg(width, height, filler = 64)`.
pub fn jpeg_with(width: i32, height: i32, filler: usize) -> Vec<u8> {
    let mut out = vec![0xFFu8, 0xD8];
    out.extend_from_slice(&[0xFF, 0xE0, 0, 16]);
    out.extend_from_slice(b"JFIF");
    out.extend_from_slice(&[0, 1, 1, 0, 0, 1, 0, 1, 0, 0]);
    out.extend_from_slice(&[0xFF, 0xC0, 0, 17, 8]);
    out.extend_from_slice(&be16(height));
    out.extend_from_slice(&be16(width));
    out.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    out.extend((0..filler).map(|i| (i % 89) as u8));
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

pub fn jpeg(width: i32, height: i32) -> Vec<u8> {
    jpeg_with(width, height, 64)
}

pub const JPEG: &str = "image/jpeg";
pub const PNG: &str = "image/png";

pub fn replace(bytes: Vec<u8>, mime: &str) -> CoverEdit {
    CoverEdit::Replace {
        bytes,
        mime: mime.to_string(),
    }
}

pub fn s(text: &str) -> Option<String> {
    Some(text.to_string())
}

/// Kotlin's `updateId3Tag(original, edits)`, version 2.3 for a new tag.
pub fn update(original: &[u8], edits: &TagEdits) -> Option<Vec<u8>> {
    id3_tags::update_tag(original, edits, Id3Version::V2_3)
}

pub fn update_v(original: &[u8], edits: &TagEdits, version: Id3Version) -> Option<Vec<u8>> {
    id3_tags::update_tag(original, edits, version)
}

/// `CodecAssertions.assertWriteMatchesExpectation`.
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

/// The plan of `codec` for `edits` over `bytes`.
pub fn plan(codec: Codec, bytes: &[u8], edits: &TagEdits) -> WritePlan {
    codec.plan_from(&Bytes(bytes), edits)
}

/// `WritePlans.applyInMemory`, a refusal as `None`.
pub fn apply(bytes: &[u8], plan: &WritePlan) -> Option<Vec<u8>> {
    write_plan::apply_in_memory(bytes, plan).expect("stream")
}

/// The four raw size bytes of the first frame with `id` in a serialized tag.
pub fn raw_size_field_of(data: &[u8], id: &str) -> Vec<u8> {
    let header = id3_codec::HEADER_SIZE as usize;
    let frame_header = id3_codec::FRAME_HEADER_SIZE as usize;
    let mut pos = header;
    let end = header + id3_codec::read_syncsafe(data, 6).expect("bad header") as usize;
    while pos + frame_header <= end {
        if &data[pos..pos + 4] == id.as_bytes() {
            return data[pos + 4..pos + 8].to_vec();
        }
        let major = data[3];
        let size = if major >= 4 {
            id3_codec::read_syncsafe(data, (pos + 4) as i32).expect("bad size") as usize
        } else {
            id3_codec::read_u32_be(data, (pos + 4) as i32).expect("bad size") as usize
        };
        pos += frame_header + size;
    }
    panic!("frame {id} not found")
}
