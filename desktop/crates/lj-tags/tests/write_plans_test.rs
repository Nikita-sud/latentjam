// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: WritePlansTest.kt

use std::rc::Rc;

use lj_tags::checksums::{ogg_crc, Crc32};
use lj_tags::tag_io::{Bytes, Source};
use lj_tags::tag_model::TagRefusal;
use lj_tags::write_plan::{
    self, apply_in_memory, diff_writes, patch_or_no_change, ByteSink, ByteWrite, InPlacePatch,
    OutputSegment, StreamError, StreamPass, StreamTransform, WritePlan, COPY_CHUNK,
};

fn applied(original: &[u8], plan: &WritePlan) -> Vec<u8> {
    apply_in_memory(original, plan)
        .expect("stream")
        .expect("not refused")
}

#[test]
fn ogg_crc_matches_its_definition() {
    // CRC-32 with polynomial 0x04C11DB7, initial value 0, no reflection and no final XOR.
    assert_eq!(0x89A1_897F_u32, ogg_crc(b"123456789"));
}

#[test]
fn crc32_can_be_fed_in_chunks() {
    let data: Vec<u8> = (0..10_000u32).map(|i| (i * 31) as u8).collect();
    let mut chunked = Crc32::new();
    chunked.update(&data[..4_000]);
    chunked.update(&data[4_000..10_000]);
    assert_eq!(Crc32::of(&data), chunked.value());
}

#[test]
fn byte_array_source_refuses_out_of_range_reads() {
    let bytes = [1u8, 2, 3];
    let source = Bytes(&bytes);
    assert_eq!(Some(vec![2, 3]), source.read(1, 2));
    assert_eq!(None, source.read(2, 2));
    assert_eq!(None, source.read(-1, 1));
    assert_eq!(3, source.length());
}

#[test]
fn diff_of_identical_regions_is_empty() {
    let region: Vec<u8> = (0..500u32).map(|i| i as u8).collect();
    assert!(diff_writes(100, &region, &region.clone()).is_empty());
}

#[test]
fn diff_writes_only_the_changed_bytes_and_merges_close_runs() {
    let old = vec![0u8; 1000];
    let mut new = old.clone();
    new[10] = 1;
    new[20] = 1; // 10 bytes later: merged with the first run
    new[500] = 1; // far away: its own write
    let writes = diff_writes(4, &old, &new);
    assert_eq!(2, writes.len());
    assert_eq!(14, writes[0].offset);
    assert_eq!(11, writes[0].bytes.len());
    assert_eq!(504, writes[1].offset);
    assert_eq!(1, writes[1].bytes.len());
}

#[test]
fn diff_appends_bytes_past_the_old_end() {
    let old = vec![0u8; 100];
    let mut new = vec![0u8; 150];
    new[149] = 7;
    let writes = diff_writes(0, &old, &new);
    let plan = WritePlan::patch(writes, 150);
    assert_eq!(new, applied(&old, &plan));
}

#[test]
fn patch_or_no_change_reports_no_change_for_an_empty_diff_at_the_same_length() {
    let region = vec![0u8; 10];
    assert!(matches!(
        patch_or_no_change(0, &region, &region.clone(), 10, 10),
        WritePlan::NoChange
    ));
    assert!(matches!(
        patch_or_no_change(0, &region, &region.clone(), 8, 10),
        WritePlan::InPlacePatch(_)
    ));
}

#[test]
fn in_place_patch_writes_ranges_and_sets_the_length() {
    let original: Vec<u8> = (0..20u8).collect();
    let plan = WritePlan::InPlacePatch(
        InPlacePatch::new(vec![ByteWrite::new(2, vec![9, 9])], 18).expect("valid"),
    );
    let out = applied(&original, &plan);
    assert_eq!(18, out.len());
    assert_eq!(9, out[2]);
    assert_eq!(4, out[4]);
}

#[test]
fn streaming_rewrite_concatenates_segments() {
    let size = 3 * COPY_CHUNK as usize + 17;
    let original: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
    let segments = vec![
        OutputSegment::Bytes(vec![7, 7, 7]),
        OutputSegment::Copy {
            source_offset: 5,
            length: original.len() as i64 - 5,
        },
    ];
    let new_length = WritePlan::rewrite_length(&segments);
    let out = applied(&original, &WritePlan::StreamingRewrite(segments));
    assert_eq!(new_length, out.len() as i64);
    assert_eq!(vec![7u8, 7, 7], out[..3].to_vec());
    assert_eq!(original[5..].to_vec(), out[3..].to_vec());
}

struct PlusOne;

struct PlusOnePass;

impl StreamTransform for PlusOne {
    fn start(&self) -> Box<dyn StreamPass> {
        Box::new(PlusOnePass)
    }
}

impl StreamPass for PlusOnePass {
    fn process(&mut self, chunk: &[u8], sink: &mut dyn ByteSink) -> Result<(), StreamError> {
        let out: Vec<u8> = chunk.iter().map(|b| b.wrapping_add(1)).collect();
        sink.write(&out)?;
        Ok(())
    }

    fn finish(&mut self, _sink: &mut dyn ByteSink) -> Result<(), StreamError> {
        Ok(())
    }
}

#[test]
fn transformed_segments_pass_through_their_transform() {
    let original = vec![1u8; 2 * COPY_CHUNK as usize + 3];
    let plan = WritePlan::StreamingRewrite(vec![OutputSegment::Transformed {
        source_offset: 0,
        length: original.len() as i64,
        transform: Rc::new(PlusOne),
    }]);
    let out = applied(&original, &plan);
    assert!(out.iter().all(|&b| b == 2));
}

#[test]
fn copy_past_the_end_of_the_source_is_refused() {
    let plan = WritePlan::StreamingRewrite(vec![OutputSegment::Copy {
        source_offset: 0,
        length: 10,
    }]);
    let error = apply_in_memory(&[0u8; 5], &plan).expect_err("refused");
    assert!(matches!(error, StreamError::Refused(TagRefusal::Truncated)));
}

#[test]
fn refused_and_no_change_plans_are_handled() {
    let original = [1u8, 2];
    assert_eq!(
        None,
        apply_in_memory(&original, &WritePlan::Refused(TagRefusal::Truncated)).expect("no error")
    );
    assert_eq!(original.to_vec(), applied(&original, &WritePlan::NoChange));
}

struct Grows;

struct GrowsPass;

impl StreamTransform for Grows {
    fn start(&self) -> Box<dyn StreamPass> {
        Box::new(GrowsPass)
    }
}

impl StreamPass for GrowsPass {
    fn process(&mut self, chunk: &[u8], sink: &mut dyn ByteSink) -> Result<(), StreamError> {
        let mut out = chunk.to_vec();
        out.push(0);
        sink.write(&out)?;
        Ok(())
    }

    fn finish(&mut self, _sink: &mut dyn ByteSink) -> Result<(), StreamError> {
        Ok(())
    }
}

#[test]
fn a_transform_that_changes_the_length_is_refused_before_the_output_is_trusted() {
    let segments = vec![OutputSegment::Transformed {
        source_offset: 0,
        length: 4,
        transform: Rc::new(Grows),
    }];
    let mut sink = Vec::new();
    let refused =
        write_plan::stream(&Bytes(&[1, 2, 3, 4]), &segments, &mut sink).expect_err("refused");
    assert!(matches!(
        refused,
        StreamError::Refused(TagRefusal::PlanInconsistent)
    ));
}

#[test]
fn an_in_place_patch_cannot_write_outside_the_file_it_leaves() {
    // Kotlin throws IllegalArgumentException; the Rust constructor returns None.
    assert!(InPlacePatch::new(vec![ByteWrite::new(10, vec![1, 2, 3])], 12).is_none());
    assert!(InPlacePatch::new(vec![ByteWrite::new(-1, vec![1])], 12).is_none());
    assert!(InPlacePatch::new(Vec::new(), -1).is_none());
    assert!(InPlacePatch::new(vec![ByteWrite::new(9, vec![1, 2, 3])], 12).is_some());
}
