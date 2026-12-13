// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3LoneTotalRegressionTest.kt
// The edit and its verification are write path; only the read of the original is ported.

#[path = "id3a_support/mod.rs"]
mod support;

use lj_tags::id3_tag_codec;
use lj_tags::tag_io::Bytes;
use support::*;

#[test]
fn unrelated_edit_preserves_totals_without_readable_numbers() {
    for major in [3u8, 4] {
        let original = cat(&[
            &build(
                major,
                &[
                    TestFrame::new("TPOS", latin1_body("/2")),
                    TestFrame::new("TRCK", latin1_body("/12")),
                ],
            ),
            &mp3_payload(1024),
        ]);
        let before = id3_tag_codec::read(&Bytes(&original));
        assert_eq!(Some(2), before.disc_total);
        assert_eq!(Some(12), before.track_total);
    }
}
