// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: WriteFixtures.kt
//
// One small file per format and path, with an edit that sends it down that path. The bytes come
// from the other support dirs' ports of Id3TestTags (id3a), FlacFixtures and OggFixtures (xiph)
// and Mp4Fixtures (mp4).

use lj_tags::tag_codec;
use lj_tags::tag_io::ByteArraySource;
use lj_tags::tag_model::{CoverEdit, TagEdits};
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

/// A JPEG whose header probes as `width` × `height`, `filler` bytes long inside
/// (`TestImages.jpeg`).
fn jpeg(width: u16, height: u16, filler: usize) -> Vec<u8> {
    let mut out = vec![0xFFu8, 0xD8, 0xFF, 0xE0, 0, 16];
    out.extend_from_slice(b"JFIF");
    out.extend_from_slice(&[0, 1, 1, 0, 0, 1, 0, 1, 0, 0]);
    out.extend_from_slice(&[0xFF, 0xC0, 0, 17, 8]);
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    out.extend((0..filler).map(|i| (i % 89) as u8));
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

/// The editor's "Replace": a new cover.
fn new_cover(filler: usize) -> TagEdits {
    TagEdits {
        cover: CoverEdit::Replace {
            bytes: jpeg(640, 640, filler),
            mime: "image/jpeg".to_string(),
        },
        ..TagEdits::default()
    }
}

/// The editor's "Remove".
fn no_cover() -> TagEdits {
    TagEdits {
        cover: CoverEdit::Remove,
        ..TagEdits::default()
    }
}

fn mp4_cover() -> Vec<u8> {
    mp4::container(b"covr", &[mp4::data(13, &jpeg(300, 300, 400))])
}

/// Cover edits that fit where the tag is: the padding takes the new picture, or the removed
/// one's room becomes padding. Every format the editor writes covers into.
pub fn covers_in_place() -> Vec<Case> {
    let picture = xiph::ogg_fixtures::picture(3, &jpeg(300, 300, 400));
    vec![
        Case {
            name: "mp3 cover added",
            original: mp3(4_096, 1024),
            edits: new_cover(1_000),
        },
        Case {
            name: "mp3 cover removed",
            original: {
                let mut out = id3a::build_padded(
                    3,
                    &[
                        id3a::TestFrame::new("TIT2", id3a::latin1_body("Old")),
                        id3a::art_frame(2_000),
                    ],
                    256,
                );
                out.extend(id3a::mp3_payload(1024));
                out
            },
            edits: no_cover(),
        },
        Case {
            name: "flac cover added",
            original: xiph::flac::file(&[
                (4, xiph::flac::comments(&[("TITLE", "Old")])),
                (1, vec![0u8; 4_000]),
            ]),
            edits: new_cover(1_000),
        },
        Case {
            name: "flac cover removed",
            original: xiph::flac::file(&[
                (4, xiph::flac::comments(&[("TITLE", "Old")])),
                (6, xiph::flac::picture(3, &[7u8; 900])),
                (1, vec![0u8; 100]),
            ]),
            edits: no_cover(),
        },
        Case {
            name: "opus cover removed",
            original: xiph::ogg_fixtures::opus(
                &[("TITLE", "Old"), (picture.0.as_str(), picture.1.as_str())],
                200,
            ),
            edits: no_cover(),
        },
        Case {
            name: "m4a cover added",
            original: mp4::file(
                Some(&name_old()),
                &mp4::Opts {
                    free_after_ilst: 4_000,
                    ..mp4::Opts::default()
                },
            ),
            edits: new_cover(1_000),
        },
        Case {
            name: "m4a cover removed",
            original: mp4::file(
                Some(&[name_old(), vec![mp4_cover()]].concat()),
                &mp4::Opts {
                    free_after_ilst: 200,
                    ..mp4::Opts::default()
                },
            ),
            edits: no_cover(),
        },
    ]
}

/// Cover edits that do not fit: the file is written anew.
pub fn cover_rewrites() -> Vec<Case> {
    vec![
        Case {
            name: "mp3 cover added",
            original: mp3(0, 4_096),
            edits: new_cover(6_000),
        },
        Case {
            name: "flac cover added",
            original: xiph::flac::file(&[(4, xiph::flac::comments(&[("TITLE", "Old")]))]),
            edits: new_cover(6_000),
        },
        Case {
            name: "opus cover added",
            original: xiph::ogg_fixtures::opus(&[("TITLE", "Old")], 0),
            edits: new_cover(70_000),
        },
        Case {
            name: "vorbis cover added",
            original: xiph::ogg_fixtures::vorbis(&[("TITLE", "Old")], 0),
            edits: new_cover(6_000),
        },
        Case {
            name: "m4a cover added",
            original: mp4::file(Some(&name_old()), &mp4::Opts::default()),
            edits: new_cover(6_000),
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
