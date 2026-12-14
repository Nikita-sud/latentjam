// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: WriteFixtures.kt
//
// One small file per format and path, with an edit that sends it down that path. The bytes come
// from the other support dirs' ports of Id3TestTags (id3a), FlacFixtures and OggFixtures (xiph)
// and Mp4Fixtures (mp4).

use lj_tags::tag_codec;
use lj_tags::tag_io::ByteArraySource;
use lj_tags::tag_model::TagEdits;
use lj_tags::write_plan::{self, WritePlan};

use super::id3a;
use super::mp4;
use super::xiph;

pub struct Case {
    pub name: &'static str,
    pub original: Vec<u8>,
    pub edits: TagEdits,
}

fn title(value: &str) -> TagEdits {
    TagEdits {
        title: Some(value.to_string()),
        ..TagEdits::default()
    }
}

fn lyrics(value: String) -> TagEdits {
    TagEdits {
        lyrics: Some(value),
        ..TagEdits::default()
    }
}

fn long_lyrics() -> String {
    "la ".repeat(2_000)
}

fn mp3(padding: usize, audio: usize) -> Vec<u8> {
    let mut out = id3a::build_padded(
        3,
        &[id3a::TestFrame::new("TIT2", id3a::latin1_body("Old"))],
        padding,
    );
    out.extend(id3a::mp3_payload(audio));
    out
}

fn name_old() -> Vec<Vec<u8>> {
    vec![mp4::text(b"\xA9nam", "Old")]
}

// FLAC block types: 1 = PADDING, 4 = VORBIS_COMMENT.
pub fn in_place() -> Vec<Case> {
    let mut with_v1 = mp3(512, 1024);
    with_v1.extend(id3a::v1_trailer_default());
    vec![
        Case {
            name: "mp3",
            original: mp3(512, 1024),
            edits: title("New"),
        },
        Case {
            name: "mp3 losing its ID3v1 trailer",
            original: with_v1,
            edits: title("New"),
        },
        Case {
            name: "flac",
            original: xiph::flac::file(&[
                (4, xiph::flac::comments(&[("TITLE", "Old")])),
                (1, vec![0u8; 1_000]),
            ]),
            edits: title("New"),
        },
        Case {
            name: "opus",
            original: xiph::ogg_fixtures::opus(&[("TITLE", "Old")], 500),
            edits: title("New"),
        },
        Case {
            name: "m4a",
            original: mp4::file(
                Some(&name_old()),
                &mp4::Opts {
                    free_after_ilst: 2_000,
                    ..mp4::Opts::default()
                },
            ),
            edits: title("New"),
        },
        Case {
            name: "m4a whose last moov grows",
            original: mp4::file(
                Some(&name_old()),
                &mp4::Opts {
                    moov_first: false,
                    ..mp4::Opts::default()
                },
            ),
            edits: lyrics(long_lyrics()),
        },
    ]
}

pub fn rewrites() -> Vec<Case> {
    vec![
        Case {
            name: "mp3",
            original: mp3(0, 4_096),
            edits: lyrics(long_lyrics()),
        },
        Case {
            name: "flac",
            original: xiph::flac::file(&[(4, xiph::flac::comments(&[("TITLE", "Old")]))]),
            edits: lyrics(long_lyrics()),
        },
        Case {
            name: "opus",
            original: xiph::ogg_fixtures::opus(&[("TITLE", "Old")], 0),
            edits: lyrics("la ".repeat(30_000)),
        },
        Case {
            name: "m4a",
            original: mp4::file(Some(&name_old()), &mp4::Opts::default()),
            edits: lyrics(long_lyrics()),
        },
    ]
}

pub fn plan(case: &Case) -> WritePlan {
    tag_codec::plan(&ByteArraySource::new(&case.original), &case.edits).expect("plan")
}

/// `WritePlans.applyInMemory(original, plan)!!`.
pub fn apply(original: &[u8], plan: &WritePlan) -> Vec<u8> {
    write_plan::apply_in_memory(original, plan)
        .expect("stream")
        .expect("the plan was refused")
}

pub fn expected(case: &Case) -> Vec<u8> {
    apply(&case.original, &plan(case))
}

/// The planned length: Kotlin's `plan.newLength`, of a patch or a rewrite.
pub fn new_length(plan: &WritePlan) -> i64 {
    match plan {
        WritePlan::InPlacePatch(p) => p.new_length(),
        WritePlan::StreamingRewrite(segments) => WritePlan::rewrite_length(segments),
        other => panic!("no length: {other:?}"),
    }
}
