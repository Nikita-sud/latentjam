// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3TagsTest.kt
// Only the read path is ported; tests that rewrite a tag are left out, and partly
// write-based tests keep only their read assertions.

#[path = "id3a_support/mod.rs"]
mod support;

use lj_tags::genre_tags;
use lj_tags::id3_codec;
use lj_tags::id3_model::{Id3Refusal, Id3TagInfo};
use lj_tags::id3_tags;
use lj_tags::id3v1;
use lj_tags::tag_model::TagEdits;
use support::*;

const VERSIONS: [u8; 2] = [3, 4];

fn read(data: &[u8]) -> Id3TagInfo {
    id3_tags::read(data).expect("tag should parse")
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

// ---------------------------------------------------------------- text encoding

#[test]
fn existing_utf16_and_utf8_frames_are_read_correctly() {
    let title = "Всё идёт по плану";
    assert_eq!(
        Some(title.to_string()),
        read(&build(3, &[TestFrame::new("TIT2", utf16_body(title))])).title
    );
    assert_eq!(
        Some(title.to_string()),
        read(&build(4, &[TestFrame::new("TIT2", utf8_body(title))])).title
    );
    assert_eq!(
        Some(title.to_string()),
        read(&build(4, &[TestFrame::new("TIT2", utf16be_body(title))])).title
    );
}

// ---------------------------------------------------------------- frame sizes

#[test]
fn frames_longer_than127_bytes_parse_under_both_size_conventions() {
    for major in VERSIONS {
        let file = cat(&[
            &build(
                major,
                &[
                    art_frame(300),
                    TestFrame::new("TIT2", latin1_body("After the art")),
                ],
            ),
            &mp3_payload(1024),
        ]);
        let info = read(&file);
        assert_eq!(ids(&["APIC", "TIT2"]), info.frame_ids, "v2.{major}");
        assert_eq!(Some("After the art".to_string()), info.title, "v2.{major}");
    }
}

#[test]
fn v24_tag_written_with_plain_sizes_is_still_recovered() {
    let file = cat(&[
        &build_with(
            4,
            &[
                TestFrame::new("APIC", vec![1; 300]),
                TestFrame::new("TIT2", latin1_body("Recovered")),
            ],
            BuildOptions {
                sizes: FrameSizes::Plain,
                ..BuildOptions::default()
            },
        ),
        &mp3_payload(1024),
    ]);
    let info = id3_tags::read(&file).expect("plain-sized 2.4 tag should still be readable");
    assert_eq!(ids(&["APIC", "TIT2"]), info.frame_ids);
    assert_eq!(Some("Recovered".to_string()), info.title);
}

// ---------------------------------------------------------------- removal

#[test]
fn a_v24_genre_with_several_values_keeps_them_separate_when_edited() {
    // Read half only: the edit is write path.
    let file = cat(&[
        &build(
            4,
            &[
                TestFrame::new("TPE1", utf8_body("A\0B")),
                TestFrame::new("TCON", utf8_body("Rock\0Pop")),
            ],
        ),
        &mp3_payload(1024),
    ]);
    assert_eq!(Some("Rock; Pop".to_string()), read(&file).genre);
}

// ---------------------------------------------------------------- refusals

#[test]
fn a_truncated_tag_is_refused_rather_than_guessed_at() {
    let file = cat(&[&build(3, &[art_frame(4000)]), &mp3_payload(1024)]);
    let short = &file[..200];
    assert_eq!(Some(Id3Refusal::Truncated), id3_tags::refusal_of(short));
    assert!(id3_tags::read(short).is_none());
}

#[test]
fn a_tag_whose_frames_do_not_add_up_is_refused_wholesale() {
    let junk = [0x7Fu8; 40];
    let mut body = b"TIT2".to_vec();
    body.extend_from_slice(&plain(4));
    body.push(0);
    body.push(0);
    body.extend(latin1_body("ok").into_iter().take(4));
    body.extend_from_slice(&junk);
    let mut tag = vec![b'I', b'D', b'3', 3, 0, 0];
    tag.extend_from_slice(&syncsafe(body.len() as i32));
    tag.extend_from_slice(&body);

    assert_eq!(
        Some(Id3Refusal::MalformedFrames),
        id3_tags::refusal_of(&cat(&[&tag, &mp3_payload(1024)]))
    );
}

#[test]
fn non_zero_bytes_after_the_frames_are_refused_not_treated_as_padding() {
    let frames = [TestFrame::new("TIT2", latin1_body("Title"))];
    let good = build_padded(3, &frames, 32);
    let mut poisoned = good.clone();
    let at = poisoned.len() - 5;
    poisoned[at] = 0x41;
    assert_eq!(
        Some(Id3Refusal::MalformedFrames),
        id3_tags::refusal_of(&cat(&[&poisoned, &mp3_payload(1024)]))
    );
}

#[test]
fn a_tag_body_that_starts_with_padding_but_is_not_clean_is_refused() {
    let mut poisoned = build_padded(3, &[], 32);
    let at = poisoned.len() - 5;
    poisoned[at] = 0x41;
    assert_eq!(
        Some(Id3Refusal::MalformedFrames),
        id3_tags::refusal_of(&cat(&[&poisoned, &mp3_payload(1024)]))
    );

    // Clean padding with no frames at all is legal.
    let clean = build_padded(3, &[], 32);
    assert_eq!(
        None,
        id3_tags::refusal_of(&cat(&[&clean, &mp3_payload(1024)]))
    );
}

#[test]
fn a_tag_body_too_short_to_hold_a_frame_header_must_still_be_clean() {
    let junk = [0x41u8, 0x42, 0x43, 0x44];
    let mut tag = vec![b'I', b'D', b'3', 3, 0, 0];
    tag.extend_from_slice(&syncsafe(junk.len() as i32));
    tag.extend_from_slice(&junk);
    assert_eq!(
        Some(Id3Refusal::MalformedFrames),
        id3_tags::refusal_of(&cat(&[&tag, &mp3_payload(1024)]))
    );
}

#[test]
fn unsynchronised_tags_are_refused_rather_than_mangled() {
    let file = cat(&[
        &build_with(
            3,
            &[TestFrame::new("TIT2", latin1_body("Title")), art_frame(300)],
            BuildOptions {
                header_flags: 0x80,
                ..BuildOptions::default()
            },
        ),
        &mp3_payload(1024),
    ]);
    assert_eq!(
        Some(Id3Refusal::Unsynchronised),
        id3_tags::refusal_of(&file)
    );
}

#[test]
fn id3v22_and_future_versions_are_refused() {
    for major in [2u8, 5] {
        let file = cat(&[
            &build(major, &[TestFrame::new("TIT2", latin1_body("x"))]),
            &mp3_payload(1024),
        ]);
        assert_eq!(
            Some(Id3Refusal::UnsupportedVersion),
            id3_tags::refusal_of(&file),
            "v2.{major}"
        );
    }
}

#[test]
fn unknown_header_flags_are_refused() {
    let file = cat(&[
        &build_with(
            3,
            &[TestFrame::new("TIT2", latin1_body("x"))],
            BuildOptions {
                header_flags: 0x08,
                ..BuildOptions::default()
            },
        ),
        &mp3_payload(1024),
    ]);
    assert_eq!(
        Some(Id3Refusal::UnknownHeaderFlags),
        id3_tags::refusal_of(&file)
    );
}

#[test]
fn every_truncation_of_a_real_tag_is_handled_without_throwing() {
    // Read half only: every prefix must be read without a panic.
    let file = cat(&[
        &build_padded(
            4,
            &[
                TestFrame::new("TIT2", utf8_body("Название")),
                art_frame(900),
                comment_frame("hi"),
            ],
            16,
        ),
        &mp3_payload(64),
    ]);
    for length in 0..=file.len() {
        let prefix = &file[..length];
        let _ = id3_tags::read(prefix);
        let _ = id3_tags::tag_length(prefix);
        let _ = id3_tags::refusal_of(prefix);
    }
}

// ---------------------------------------------------------------- exotic headers

#[test]
fn a_v23_extended_header_is_skipped_and_dropped() {
    let ext = cat(&[&plain(6), &[0, 0], &plain(0)]);
    let file = cat(&[
        &build_with(
            3,
            &[TestFrame::new("TIT2", latin1_body("Old")), art_frame(300)],
            BuildOptions {
                header_flags: 0x40,
                extended_header: Some(ext),
                ..BuildOptions::default()
            },
        ),
        &mp3_payload(1024),
    ]);
    let info = id3_tags::read(&file).expect("extended header should not defeat the parse");
    assert_eq!(ids(&["TIT2", "APIC"]), info.frame_ids);
}

#[test]
fn a_v24_extended_header_is_skipped_and_dropped() {
    let ext = cat(&[&syncsafe(6), &[1, 0]]);
    let file = cat(&[
        &build_with(
            4,
            &[TestFrame::new("TIT2", utf8_body("Old")), art_frame(300)],
            BuildOptions {
                header_flags: 0x40,
                extended_header: Some(ext),
                ..BuildOptions::default()
            },
        ),
        &mp3_payload(1024),
    ]);
    assert_eq!(ids(&["TIT2", "APIC"]), read(&file).frame_ids);
}

#[test]
fn an_implausible_extended_header_is_refused() {
    let ext = cat(&[&plain(9999), &[0, 0]]);
    let file = cat(&[
        &build_with(
            3,
            &[TestFrame::new("TIT2", latin1_body("x"))],
            BuildOptions {
                header_flags: 0x40,
                extended_header: Some(ext),
                ..BuildOptions::default()
            },
        ),
        &mp3_payload(1024),
    ]);
    assert_eq!(
        Some(Id3Refusal::BadExtendedHeader),
        id3_tags::refusal_of(&file)
    );
}

#[test]
fn a_v24_footer_is_accounted_for_so_the_audio_is_not_clipped() {
    let audio = mp3_payload(1024);
    let file = cat(&[
        &build_with(
            4,
            &[TestFrame::new("TIT2", utf8_body("Old")), art_frame(200)],
            BuildOptions {
                with_footer: true,
                ..BuildOptions::default()
            },
        ),
        &audio,
    ]);
    let tag_length = id3_tags::tag_length(&file).expect("tag length");
    assert_eq!(
        (file.len() - audio.len()) as i32,
        tag_length,
        "the footer counts towards the tag length"
    );
}

#[test]
fn a_v24_footer_flag_without_a_footer_is_refused_instead_of_deleting_audio() {
    let mut tag = build(4, &[TestFrame::new("TIT2", utf8_body("Old"))]);
    tag[5] |= 0x10;
    let audio = mp3_payload(1024);
    let file = cat(&[&tag, &audio]);

    assert_eq!(
        Some(tag.len() as i32 + id3_codec::FOOTER_SIZE),
        id3_tags::tag_length(&file)
    );
    assert_eq!(Some(Id3Refusal::BadFooter), id3_tags::refusal_of(&file));
    assert_eq!(audio.as_slice(), &file[tag.len()..]);
}

#[test]
fn an_inconsistent_v24_footer_is_refused() {
    let file = cat(&[
        &build_with(
            4,
            &[TestFrame::new("TIT2", utf8_body("Old"))],
            BuildOptions {
                with_footer: true,
                ..BuildOptions::default()
            },
        ),
        &mp3_payload(1024),
    ]);
    let footer =
        (id3_tags::tag_length(&file).expect("tag length") - id3_codec::FOOTER_SIZE) as usize;
    let mut corrupt = file.clone();
    corrupt[footer + 9] ^= 1;
    assert_eq!(Some(Id3Refusal::BadFooter), id3_tags::refusal_of(&corrupt));
}

// ---------------------------------------------------------------- id3v1 trailer

#[test]
fn stacked_id3v1_trailers_all_go_together() {
    // Read half only: the trailer count.
    let audio = mp3_payload(1024);
    let file = cat(&[
        &build(3, &[TestFrame::new("TIT2", latin1_body("Old"))]),
        &audio,
        &v1_trailer("Older", "Older artist", "Old v1 album", "1999", "", 17),
        &v1_trailer("Newer", "Newer artist", "Old v1 album", "1999", "", 17),
    ]);
    assert_eq!(2 * id3v1::TRAILER_SIZE, id3v1::trailer_length(&file));
}

#[test]
fn stacking_deeper_than_the_cap_is_reported_up_to_the_cap() {
    let audio = mp3_payload(1024);
    let mut file = cat(&[
        &build(3, &[TestFrame::new("TIT2", latin1_body("Old"))]),
        &audio,
    ]);
    for _ in 0..id3v1::MAX_STACKED_TRAILERS + 1 {
        file.extend(v1_trailer_default());
    }
    assert_eq!(
        id3v1::MAX_STACKED_TRAILERS * id3v1::TRAILER_SIZE,
        id3v1::trailer_length(&file)
    );
    assert_eq!(
        id3v1::trailer_length(&file),
        id3v1::trailer_length(&file[file.len() - id3v1::MAX_TRAILER_SIZE..]),
        "the tail alone must answer the same as the whole file"
    );
}

#[test]
fn a_tag_plus_block_with_no_trailer_behind_it_is_not_touched() {
    // Read half only: the orphan block is no trailer.
    let audio = mp3_payload(1024);
    let orphan = v1_extended_trailer();
    let file = cat(&[
        &build(3, &[TestFrame::new("TIT2", latin1_body("Old"))]),
        &audio,
        &orphan,
    ]);
    assert_eq!(0, id3v1::trailer_length(&file));
}

#[test]
fn a_trailer_that_would_overlap_the_tag_is_ignored_rather_than_cut_audio() {
    // Read half only: the fixture and the trailer probe.
    let tag = build(3, &[TestFrame::new("TXXX", vec![1; 300])]);
    let audio = mp3_payload(60);
    let mut file = cat(&[&tag, &audio]);
    let at = file.len() - id3v1::TRAILER_SIZE;
    assert!(
        (id3_codec::HEADER_SIZE as usize..tag.len()).contains(&at),
        "fixture must put the match inside the tag"
    );
    file[at..at + 3].copy_from_slice(b"TAG");
    assert_eq!(
        id3v1::TRAILER_SIZE,
        id3v1::trailer_length(&file),
        "the coincidence does look like a trailer"
    );
}

// ---------------------------------------------------------------- api shape

#[test]
fn tag_length_reports_zero_for_an_untagged_file_and_null_when_too_short() {
    assert_eq!(Some(0), id3_tags::tag_length(&mp3_payload(1024)));
    assert_eq!(None, id3_tags::tag_length(&[0u8; 2]));
    assert_eq!(None, id3_tags::tag_length(b"ID3"));
}

#[test]
fn refusal_is_null_for_healthy_and_untagged_input() {
    assert_eq!(None, id3_tags::refusal_of(&mp3_payload(1024)));
    assert_eq!(
        None,
        id3_tags::refusal_of(&cat(&[
            &build(3, &[TestFrame::new("TIT2", latin1_body("x"))]),
            &mp3_payload(1024),
        ]))
    );
}

#[test]
fn tag_edits_knows_when_it_is_empty() {
    assert!(TagEdits::default().is_empty());
    assert!(!TagEdits {
        title: Some(String::new()),
        ..TagEdits::default()
    }
    .is_empty());
}

#[test]
fn a_byte_order_mark_before_each_utf16_value_is_not_part_of_the_value() {
    let tag = build(
        4,
        &[
            TestFrame::new("TPE1", utf16_body("Gorillaz\0\u{FEFF}Bootie Brown")),
            TestFrame::new("TCON", utf16_body("Rock\0\u{FEFF}Pop")),
        ],
    );
    assert_eq!(
        vec!["Gorillaz".to_string(), "Bootie Brown".to_string()],
        id3_tags::text_values(&tag, "TPE1")
    );
    assert_eq!(
        Some(vec!["Rock".to_string(), "Pop".to_string()]),
        genre_tags::id3_genres(&tag)
    );
}
