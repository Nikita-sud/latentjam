// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TagCodecsTest.kt

#[path = "id3b_support/mod.rs"]
mod support;
#[path = "write_a_support/mod.rs"]
mod write_support;

use lj_tags::tag_codec;
use lj_tags::tag_model::TagEdits;
use lj_tags::write_plan::WritePlan;
use lj_tags::{ByteArraySource, TagFormat, TagRefusal};
use support::{build, cat, flac, latin1_body, mp3_payload, mp4, ogg, pairs, TestFrame};

fn files() -> Vec<(TagFormat, Vec<u8>)> {
    vec![
        (
            TagFormat::Mp3,
            cat(&[
                &build(3, &[TestFrame::new("TIT2", latin1_body("t"))], 0),
                &mp3_payload(),
            ]),
        ),
        (
            TagFormat::Flac,
            flac::file(&[(flac::VORBIS_COMMENT, flac::comments(&[("TITLE", "t")]))]),
        ),
        (TagFormat::Opus, ogg::opus(&pairs(&[("TITLE", "t")]))),
        (TagFormat::Vorbis, ogg::vorbis(&pairs(&[("TITLE", "t")]))),
        (
            TagFormat::Mp4,
            mp4::file(Some(&[mp4::text("\u{a9}nam", "t")])),
        ),
    ]
}

#[test]
fn each_format_is_read_by_its_own_codec() {
    for (format, file) in files() {
        let snapshot = tag_codec::read(&ByteArraySource::new(&file)).expect("io");
        assert_eq!(Some(format), snapshot.as_ref().map(|s| s.format));
        assert_eq!(Some("t".to_string()), snapshot.and_then(|s| s.title));
    }
}

#[test]
fn an_empty_edit_is_no_change_everywhere() {
    for (format, file) in files() {
        let plan = tag_codec::plan(&ByteArraySource::new(&file), &TagEdits::default()).expect("io");
        assert!(matches!(plan, WritePlan::NoChange), "{format:?}: {plan:?}");
    }
}

#[test]
fn an_edit_is_written_correctly_everywhere() {
    for (_, file) in files() {
        let codec = tag_codec::for_source(&ByteArraySource::new(&file))
            .expect("io")
            .expect("a codec");
        write_support::assert_write_matches_expectation(
            codec,
            &file,
            &TagEdits {
                title: Some("Новое".into()),
                track_number: Some("2".into()),
                ..Default::default()
            },
        );
    }
}

#[test]
fn unknown_containers_are_refused() {
    let wav = cat(&[b"RIFF", &[0; 4], b"WAVEfmt ", &[0; 100]]);
    assert!(tag_codec::read(&ByteArraySource::new(&wav))
        .expect("io")
        .is_none());
    let plan = tag_codec::plan(
        &ByteArraySource::new(&wav),
        &TagEdits {
            title: Some("x".into()),
            ..Default::default()
        },
    )
    .expect("io");
    assert!(
        matches!(plan, WritePlan::Refused(TagRefusal::UnsupportedFormat)),
        "{plan:?}"
    );
    assert!(tag_codec::read(&ByteArraySource::new(&[]))
        .expect("io")
        .is_none());
}

#[test]
fn id3_in_front_of_flac_is_refused_not_misread() {
    let flac_file = files()
        .into_iter()
        .find(|(f, _)| *f == TagFormat::Flac)
        .expect("flac")
        .1;
    let file = cat(&[
        &build(3, &[TestFrame::new("TIT2", latin1_body("t"))], 0),
        &flac_file,
    ]);
    assert_eq!(
        Some(TagRefusal::Id3BeforeOtherContainer),
        tag_codec::read(&ByteArraySource::new(&file))
            .expect("io")
            .and_then(|s| s.refusal)
    );
}
