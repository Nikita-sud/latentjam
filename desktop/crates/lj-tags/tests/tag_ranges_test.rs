// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TagRangesTest.kt

use lj_tags::tag_io::{Bytes, Source};
use lj_tags::tag_model::TagRefusal;
use lj_tags::write_plan::{self, crc32_range, OutputSegment, StreamError};

#[test]
fn byte_source_refuses_long_offsets_that_overflow() {
    let bytes = [1u8, 2, 3];
    let source = Bytes(&bytes);
    assert!(source.read(i64::MAX, 2).is_none());
    assert!(source.read(1i64 << 32, 1).is_none());
    assert!(source.read(0, -1).is_none());
}

#[test]
fn a_digest_of_a_range_past_the_end_is_none() {
    let bytes = [1u8, 2, 3];
    let source = Bytes(&bytes);
    assert_eq!(None, crc32_range(&source, i64::MAX, 2));
    assert_eq!(None, crc32_range(&source, 1, i64::MAX));
    assert_eq!(None, crc32_range(&source, 0, -1));
}

#[test]
fn invalid_copy_ranges_cannot_silently_produce_a_shorter_file() {
    for copy in [
        OutputSegment::Copy {
            source_offset: 0,
            length: -1,
        },
        OutputSegment::Copy {
            source_offset: i64::MAX,
            length: 2,
        },
    ] {
        let mut sink = Vec::new();
        let result = write_plan::stream(&Bytes(&[1]), &[copy], &mut sink);
        assert!(
            matches!(result, Err(StreamError::Refused(TagRefusal::Truncated))),
            "{result:?}"
        );
    }
}
