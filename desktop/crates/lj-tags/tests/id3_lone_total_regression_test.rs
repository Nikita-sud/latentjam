// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3LoneTotalRegressionTest.kt

#[path = "id3a_support/mod.rs"]
mod support;

use lj_tags::id3_tag_codec;
use lj_tags::tag_codec::Codec;
use lj_tags::tag_io::Bytes;
use lj_tags::tag_model::TagEdits;
use lj_tags::tag_verification;
use lj_tags::write_plan;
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
        let source = Bytes(&original);
        let before = id3_tag_codec::read(&source);
        assert_eq!(Some(2), before.disc_total);
        assert_eq!(Some(12), before.track_total);
        let edits = TagEdits {
            title: Some("New title".to_string()),
            artist: Some("New artist".to_string()),
            ..TagEdits::default()
        };
        let output = write_plan::apply_in_memory(&original, &id3_tag_codec::plan(&source, &edits))
            .expect("stream")
            .expect("the plan should apply");
        let after = id3_tag_codec::read(&Bytes(&output));
        let mut expected = before.clone();
        expected.title = Some("New title".to_string());
        expected.artist = Some("New artist".to_string());
        assert_eq!(expected, after);
        assert!(tag_verification::verify(Codec::Id3, &source, &Bytes(&output), &edits).is_empty());
    }
}
