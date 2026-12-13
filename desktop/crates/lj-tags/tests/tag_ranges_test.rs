// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TagRangesTest.kt

use lj_tags::tag_io::{Bytes, Source};

#[test]
fn byte_source_refuses_long_offsets_that_overflow() {
    let bytes = [1u8, 2, 3];
    let source = Bytes(&bytes);
    assert!(source.read(i64::MAX, 2).is_none());
    assert!(source.read(1i64 << 32, 1).is_none());
    assert!(source.read(0, -1).is_none());
}
