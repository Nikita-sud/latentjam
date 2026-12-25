// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3TagCodecTest.kt

#[path = "id3b_support/mod.rs"]
mod support;
#[path = "write_c_support/mod.rs"]
mod write_support;

use lj_tags::id3_tag_codec as codec;
use lj_tags::id3_tags;
use lj_tags::tag_codec::{Codec, HEAD_BYTES};
use lj_tags::tag_io::Bytes;
use lj_tags::tag_model::{CoverEdit, TagEdits};
use lj_tags::write_plan::WritePlan;
use lj_tags::{TagFormat, TagRefusal};
use support::{
    art_frame, build, build_full, cat, comment_frame, jpeg, latin1_body, mp3_payload, mp4,
    v1_trailer, FrameSizes, TestFrame,
};
use write_support::{replace, s, JPEG};

fn tagged(padding: usize, major: u8) -> Vec<u8> {
    let frames = [
        TestFrame::new("TIT2", latin1_body("Title")),
        TestFrame::new("TPE1", latin1_body("Artist")),
        TestFrame::new("TRCK", latin1_body("3/12")),
        comment_frame("keep"),
        art_frame(200),
    ];
    cat(&[&build(major, &frames, padding), &mp3_payload()])
}

/// Kotlin's `copyOf(size)`: cut or zero-padded to `size`.
fn copy_of(bytes: &[u8], size: usize) -> Vec<u8> {
    let mut out = bytes[..bytes.len().min(size)].to_vec();
    out.resize(size, 0);
    out
}

#[test]
fn recognizes_tagged_and_bare_mpeg_but_not_other_containers() {
    let head = HEAD_BYTES as usize;
    assert!(codec::recognizes(&copy_of(&tagged(0, 3), head)));
    assert!(codec::recognizes(&copy_of(&mp3_payload(), head)));
    assert!(!codec::recognizes(&cat(&[b"fLaC", &[0; 60]])));
    assert!(!codec::recognizes(&cat(&[b"OggS", &[0; 60]])));
}

#[test]
fn read_returns_every_field() {
    let file = tagged(0, 3);
    let snapshot = codec::read(&Bytes(&file));
    assert_eq!(TagFormat::Mp3, snapshot.format);
    assert_eq!("ID3v2.3", snapshot.version);
    assert_eq!(Some("Title".to_string()), snapshot.title);
    assert_eq!(Some(3), snapshot.track_number);
    assert_eq!(Some(12), snapshot.track_total);
    assert_eq!(Some(200), snapshot.cover.map(|c| c.size));
    assert_eq!(None, snapshot.refusal);
}

#[test]
fn untagged_mpeg_reads_as_version_none() {
    let file = mp3_payload();
    let snapshot = codec::read(&Bytes(&file));
    assert_eq!("none", snapshot.version);
    assert!(snapshot.editable());
}

#[test]
fn unsynchronised_tags_are_refused() {
    let tag = build_full(
        3,
        &[TestFrame::new("TIT2", latin1_body("t"))],
        0,
        0x80,
        FrameSizes::PerSpec,
        None,
        false,
        None,
    );
    let file = cat(&[&tag, &mp3_payload()]);
    assert_eq!(
        Some(TagRefusal::Id3Unsynchronised),
        codec::read(&Bytes(&file)).refusal
    );
}

fn plan(file: &[u8], edits: &TagEdits) -> WritePlan {
    codec::plan(&Bytes(file), edits)
}

fn write(original: &[u8], edits: &TagEdits) -> Vec<u8> {
    write_support::assert_write_matches_expectation(Codec::Id3, original, edits)
}

fn refusal_of(plan: WritePlan) -> TagRefusal {
    match plan {
        WritePlan::Refused(reason) => reason,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn lyrics(text: &str) -> TagEdits {
    TagEdits {
        lyrics: s(text),
        ..TagEdits::default()
    }
}

fn title(text: &str) -> TagEdits {
    TagEdits {
        title: s(text),
        ..TagEdits::default()
    }
}

#[test]
fn edit_inside_padding_is_an_in_place_patch_of_the_tag_only() {
    let file = tagged(4096, 3);
    let tag_length = id3_tags::tag_length(&file).expect("tag") as i64;
    let edits = title("A longer title than before");
    match plan(&file, &edits) {
        WritePlan::InPlacePatch(patch) => {
            assert_eq!(file.len() as i64, patch.new_length());
            assert!(patch
                .writes()
                .iter()
                .all(|w| w.offset + w.bytes.len() as i64 <= tag_length));
        }
        other => panic!("expected an in-place patch, got {other:?}"),
    }
    write(&file, &edits);
}

#[test]
fn edit_beyond_padding_is_a_streaming_rewrite_that_keeps_the_audio() {
    let edits = lyrics(&"x".repeat(5000));
    assert!(matches!(
        plan(&tagged(0, 3), &edits),
        WritePlan::StreamingRewrite(_)
    ));
    write(&tagged(0, 3), &edits);
}

#[test]
fn second_edit_after_a_rewrite_goes_in_place() {
    let first = write(&tagged(0, 3), &lyrics(&"x".repeat(5000)));
    assert!(matches!(
        plan(&first, &title("Again")),
        WritePlan::InPlacePatch(_)
    ));
}

#[test]
fn setting_the_same_values_writes_nothing() {
    let file = cat(&[&tagged(0, 3), &v1_trailer()]);
    let restate = TagEdits {
        title: s("Title"),
        track_number: s("3"),
        ..TagEdits::default()
    };
    assert!(matches!(plan(&file, &restate), WritePlan::NoChange));
    assert!(matches!(
        plan(&file, &TagEdits::default()),
        WritePlan::NoChange
    ));
}

#[test]
fn a_real_edit_drops_the_id3v1_trailer() {
    let file = cat(&[&tagged(512, 3), &v1_trailer()]);
    match plan(&file, &title("New")) {
        WritePlan::InPlacePatch(patch) => assert_eq!(file.len() as i64 - 128, patch.new_length()),
        other => panic!("expected an in-place patch, got {other:?}"),
    }
    write(&file, &title("New"));
}

#[test]
fn every_field_at_once_matches_the_expectation() {
    write(
        &tagged(0, 4),
        &TagEdits {
            title: s("Заголовок"),
            artist: s("X; Y"),
            album: s("Альбом"),
            album_artist: s("Various"),
            genre: s("Rock"),
            year: s("2004-05-06"),
            track_number: s("1"),
            track_total: s(""),
            disc_number: s("2"),
            disc_total: s("2"),
            lyrics: s("строка"),
            cover: replace(jpeg(30, 30), JPEG),
            ..TagEdits::default()
        },
    );
}

#[test]
fn a_latin1_value_that_also_reads_as_utf8_is_saved_and_verified() {
    // "É" + no-break space: as Latin-1 bytes (C9 A0) it would read back as "ɠ" and the save
    // would be refused by verification.
    let value = "LIBERTÉ\u{A0}!";
    for major in [3u8, 4] {
        write(
            &tagged(0, major),
            &TagEdits {
                title: s(value),
                artist: s(&format!("{value}; NOËL\u{A0}!")),
                album: s(value),
                genre: s(value),
                lyrics: s(value),
                ..TagEdits::default()
            },
        );
    }
}

#[test]
fn untagged_mpeg_gets_a_new_tag() {
    write(&mp3_payload(), &title("First"));
}

#[test]
fn a_nul_pasted_into_any_field_is_dropped_by_the_writer_and_the_expectation_alike() {
    write(
        &tagged(0, 3),
        &TagEdits {
            title: s("Ti\0tle"),
            album: s("A\0B"),
            album_artist: s("\0VA"),
            lyrics: s("x\0y"),
            ..TagEdits::default()
        },
    );
}

#[test]
fn an_untagged_mpeg_given_a_full_date_keeps_its_year() {
    write(
        &mp3_payload(),
        &TagEdits {
            year: s("2001-05-03"),
            ..TagEdits::default()
        },
    );
}

#[test]
fn a_total_alone_leaves_a_number_that_cannot_be_read() {
    let vinyl = cat(&[
        &build(3, &[TestFrame::new("TRCK", latin1_body("A1"))], 512),
        &mp3_payload(),
    ]);
    let total = |t: &str| TagEdits {
        track_total: s(t),
        title: s("New"),
        ..TagEdits::default()
    };
    let out = write(&vinyl, &total("12"));
    let track = |f: &[u8]| id3_tags::read_fields(f, &[]).unwrap().track;
    assert_eq!(s("A1/12"), track(&out));
    assert_eq!(s("A1/14"), track(&write(&out, &total("14"))));
    assert_eq!(s("A1"), track(&write(&out, &total(""))));
    assert_eq!(
        TagRefusal::InvalidNumber,
        refusal_of(plan(&tagged(0, 3), &total("1000")))
    );
    write(
        &vinyl,
        &TagEdits {
            track_number: s("1"),
            track_total: s("12"),
            ..TagEdits::default()
        },
    );
}

#[test]
fn a_total_entered_alone_is_stored_not_dropped() {
    let read = |f: &[u8]| codec::read(&Bytes(f));
    for major in [3u8, 4] {
        let bare = cat(&[
            &build(major, &[TestFrame::new("TIT2", latin1_body("Title"))], 512),
            &mp3_payload(),
        ]);
        let totals = TagEdits {
            track_total: s("12"),
            disc_total: s("2"),
            ..TagEdits::default()
        };
        let out = write(&bare, &totals);
        let after = read(&out);
        assert_eq!(None, after.track_number);
        assert_eq!(Some(12), after.track_total);
        assert_eq!(None, after.disc_number);
        assert_eq!(Some(2), after.disc_total);
        // A lone total can be changed, restating it writes nothing, and a number joins it.
        let changed = write(
            &out,
            &TagEdits {
                track_total: s("10"),
                ..TagEdits::default()
            },
        );
        assert_eq!(Some(10), read(&changed).track_total);
        assert!(matches!(plan(&out, &totals), WritePlan::NoChange));
        let numbered = read(&write(
            &out,
            &TagEdits {
                track_number: s("3"),
                ..TagEdits::default()
            },
        ));
        assert_eq!(Some(3), numbered.track_number);
        assert_eq!(Some(12), numbered.track_total);
        // Clearing the number keeps the total that stood beside it.
        let cleared = read(&write(
            &tagged(512, major),
            &TagEdits {
                track_number: s(""),
                ..TagEdits::default()
            },
        ));
        assert_eq!(None, cleared.track_number);
        assert_eq!(Some(12), cleared.track_total);
    }
    // An untagged file gets its first tag for a total alone.
    let first = write(
        &mp3_payload(),
        &TagEdits {
            track_total: s("12"),
            ..TagEdits::default()
        },
    );
    assert_eq!(Some(12), read(&first).track_total);
}

#[test]
fn a_lone_total_as_other_taggers_write_it_is_kept_when_restated() {
    let file = cat(&[
        &build(3, &[TestFrame::new("TRCK", latin1_body("/12"))], 0),
        &mp3_payload(),
    ]);
    let edits = TagEdits {
        track_total: s("12"),
        ..TagEdits::default()
    };
    assert!(matches!(plan(&file, &edits), WritePlan::NoChange));
}

#[test]
fn removing_lyrics_leaves_no_other_language_behind() {
    let uslt = |language: &str, text: &str| {
        TestFrame::new(
            "USLT",
            cat(&[&[0], language.as_bytes(), &[0], text.as_bytes()]),
        )
    };
    let file = cat(&[
        &build(
            3,
            &[
                uslt("eng", "Words"),
                comment_frame("keep"),
                uslt("deu", "Worte"),
            ],
            256,
        ),
        &mp3_payload(),
    ]);
    let out = write(&file, &lyrics(""));
    assert_eq!(None, codec::read(&Bytes(&out)).lyrics);
    // Another edit keeps the other language's frame, and verification still pins it.
    write(&file, &lyrics("New words"));
}

#[test]
fn restating_a_zero_padded_track_writes_nothing() {
    let file = cat(&[
        &build(3, &[TestFrame::new("TRCK", latin1_body("03/12"))], 0),
        &mp3_payload(),
    ]);
    let edits = TagEdits {
        track_number: s("3"),
        track_total: s("12"),
        ..TagEdits::default()
    };
    assert!(matches!(plan(&file, &edits), WritePlan::NoChange));
}

#[test]
fn a_growing_tag_is_not_written_in_front_of_an_unknown_container() {
    let quick_time = cat(&[
        &build(3, &[TestFrame::new("TIT2", latin1_body("t"))], 64),
        &mp4::leaf("wide", &[]),
        &mp4::leaf("mdat", &[7; 2000]),
    ]);
    // A small edit stays inside the tag: the bytes after it are never touched.
    write(&quick_time, &title("x"));
    assert_eq!(
        TagRefusal::Id3UnknownAudio,
        refusal_of(plan(&quick_time, &lyrics(&"x".repeat(5000))))
    );
}

#[test]
fn zeros_past_the_tag_before_the_first_frame_still_count_as_mpeg() {
    let file = cat(&[
        &build(3, &[TestFrame::new("TIT2", latin1_body("t"))], 0),
        &[0; 700],
        &mp3_payload(),
    ]);
    let edits = lyrics(&"x".repeat(5000));
    assert!(matches!(
        plan(&file, &edits),
        WritePlan::StreamingRewrite(_)
    ));
    write(&file, &edits);
}

#[test]
fn id3_in_front_of_flac_is_refused() {
    let file = cat(&[
        &build(3, &[TestFrame::new("TIT2", latin1_body("t"))], 0),
        b"fLaC",
        &[0; 100],
    ]);
    assert_eq!(
        Some(TagRefusal::Id3BeforeOtherContainer),
        codec::read(&Bytes(&file)).refusal
    );
    assert_eq!(
        TagRefusal::Id3BeforeOtherContainer,
        refusal_of(plan(&file, &title("x")))
    );
}

#[test]
fn invalid_numbers_and_images_are_refused_before_any_work() {
    let file = tagged(0, 3);
    assert_eq!(
        TagRefusal::InvalidNumber,
        refusal_of(plan(
            &file,
            &TagEdits {
                track_number: s("3/12"),
                ..TagEdits::default()
            }
        ))
    );
    assert_eq!(
        TagRefusal::UnsupportedImage,
        refusal_of(plan(
            &file,
            &TagEdits {
                cover: CoverEdit::Replace {
                    bytes: vec![0; 10],
                    mime: JPEG.to_string(),
                },
                ..TagEdits::default()
            }
        ))
    );
}
