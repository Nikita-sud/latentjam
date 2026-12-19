// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Loudness tags survive a tag save. Neither the phone nor the desktop plays by ReplayGain, R128 or
//! iTunNORM tags (both measure each track themselves), so the writers must hand those tags back
//! exactly as they found them, for the players that do read them: ID3 TXXX / RVA2 / COMM iTunNORM
//! frames, FLAC and Ogg comments (REPLAYGAIN_*, Opus R128_*), the OpusHead's output gain, and MP4
//! freeform `----` items. Each file is saved once with a small edit (tag rewritten in place) and
//! once with an edit too big for its padding (tag rebuilt and the audio moved).

#[path = "id3b_support/mod.rs"]
mod support;
#[path = "write_a_support/mod.rs"]
mod write_support;

use lj_tags::tag_codec::Codec;
use lj_tags::tag_model::TagEdits;
use support::{build, cat, flac, latin1_body, mp3_payload, mp4, ogg, pairs, TestFrame};

fn small_edit() -> TagEdits {
    TagEdits {
        title: Some("A new title".into()),
        ..Default::default()
    }
}

/// Lyrics far larger than any fixture's padding, so the tag cannot be rewritten in place.
fn big_edit() -> TagEdits {
    TagEdits {
        title: Some("Новое название".into()),
        genre: Some("Jazz".into()),
        lyrics: Some("la la la, ".repeat(400)),
        ..Default::default()
    }
}

fn edits() -> [TagEdits; 2] {
    [small_edit(), big_edit()]
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// One Vorbis comment as it sits in the packet: little-endian length, then `KEY=value`.
fn comment_bytes(entry: &str) -> Vec<u8> {
    cat(&[&(entry.len() as u32).to_le_bytes(), entry.as_bytes()])
}

/// The bytes a frame occupies in an ID3v2.`major` tag (header with flags, then body).
fn frame_bytes(major: u8, frame: &TestFrame) -> Vec<u8> {
    let n = frame.body.len() as i32;
    let size = if major >= 4 {
        support::syncsafe(n)
    } else {
        support::plain(n)
    };
    cat(&[frame.id.as_bytes(), &size, &frame.flags, &frame.body])
}

fn txxx(description: &str, value: &str) -> TestFrame {
    TestFrame::new(
        "TXXX",
        cat(&[&latin1_body(description), &latin1_body(value)]),
    )
}

fn id3_loudness_frames() -> Vec<TestFrame> {
    let mut itunnorm = vec![0u8];
    itunnorm.extend_from_slice(b"eng");
    itunnorm.extend_from_slice(b"iTunNORM\0");
    itunnorm.extend_from_slice(b" 000003E8 00000429 000045C3 000052BA 00024CA8");
    // RVA2: identification "track", then master volume channel, adjustment +1.5 dB (Q9), no peak.
    let rva2 = cat(&[b"track\0", &[1, 0x03, 0x00, 0]]);
    vec![
        txxx("REPLAYGAIN_TRACK_GAIN", "-6.34 dB"),
        txxx("REPLAYGAIN_TRACK_PEAK", "0.988525"),
        txxx("replaygain_album_gain", "-7.02 dB"),
        txxx("replaygain_album_peak", "1.000000"),
        TestFrame::new("COMM", itunnorm),
        TestFrame::new("RVA2", rva2),
    ]
}

#[test]
fn id3_loudness_frames_are_kept_byte_for_byte() {
    for major in [3u8, 4] {
        let loudness = id3_loudness_frames();
        let mut frames = vec![TestFrame::new("TIT2", latin1_body("Old"))];
        frames.extend(id3_loudness_frames());
        let file = cat(&[&build(major, &frames, 256), &mp3_payload()]);
        for edits in edits() {
            let out = write_support::assert_write_matches_expectation(Codec::Id3, &file, &edits);
            for frame in &loudness {
                assert!(
                    contains(&out, &frame_bytes(major, frame)),
                    "v2.{major}: {} {:?} lost or changed",
                    frame.id,
                    String::from_utf8_lossy(&frame.body[..frame.body.len().min(30)])
                );
            }
        }
    }
}

const XIPH_LOUDNESS: [(&str, &str); 5] = [
    ("REPLAYGAIN_TRACK_GAIN", "-7.10 dB"),
    ("REPLAYGAIN_TRACK_PEAK", "0.977"),
    ("REPLAYGAIN_ALBUM_GAIN", "-6.80 dB"),
    ("REPLAYGAIN_ALBUM_PEAK", "0.999"),
    // A lower-case key, as some taggers write it: kept as written, not re-cased.
    ("replaygain_reference_loudness", "89.0 dB"),
];

fn assert_comments_kept(label: &str, out: &[u8], entries: &[(&str, &str)]) {
    for (key, value) in entries {
        let entry = format!("{key}={value}");
        assert!(
            contains(out, &comment_bytes(&entry)),
            "{label}: {entry} lost or changed"
        );
    }
}

#[test]
fn flac_loudness_comments_are_kept() {
    let mut comments = vec![("TITLE", "Old")];
    comments.extend(XIPH_LOUDNESS);
    let file = flac::file(&[
        (flac::VORBIS_COMMENT, flac::comments(&comments)),
        (flac::PADDING, vec![0u8; 300]),
    ]);
    for edits in edits() {
        let out = write_support::assert_write_matches_expectation(Codec::Flac, &file, &edits);
        assert_comments_kept("FLAC", &out, &XIPH_LOUDNESS);
    }
}

#[test]
fn ogg_vorbis_loudness_comments_are_kept() {
    let mut comments = vec![("TITLE", "Old")];
    comments.extend(XIPH_LOUDNESS);
    let file = ogg::vorbis(&pairs(&comments));
    for edits in edits() {
        let out = write_support::assert_write_matches_expectation(Codec::Ogg, &file, &edits);
        assert_comments_kept("Vorbis", &out, &XIPH_LOUDNESS);
    }
}

/// An OpusHead with an output gain of -3.5 dB (Q7.8: -896) and a pre-skip of 312.
fn opus_head_with_gain() -> Vec<u8> {
    let mut head = b"OpusHead".to_vec();
    head.push(1); // version
    head.push(2); // channels
    head.extend_from_slice(&312u16.to_le_bytes());
    head.extend_from_slice(&48_000u32.to_le_bytes());
    head.extend_from_slice(&(-896i16).to_le_bytes());
    head.push(0); // mapping family
    head
}

#[test]
fn opus_r128_comments_and_the_header_gain_are_kept() {
    let r128 = [
        ("R128_TRACK_GAIN", "-1792"),
        ("R128_ALBUM_GAIN", "-1536"),
        // Not RFC 7845's, but written by some taggers into Opus files too.
        ("REPLAYGAIN_TRACK_GAIN", "-7.10 dB"),
    ];
    let mut comments = vec![("TITLE", "Old")];
    comments.extend(r128);
    let head = opus_head_with_gain();
    let file = ogg::stream(
        &head,
        &[ogg::opus_tags(&pairs(&comments), &[0u8; 300])],
        5,
        ogg::SERIAL,
    );
    for edits in edits() {
        let out = write_support::assert_write_matches_expectation(Codec::Ogg, &file, &edits);
        assert_comments_kept("Opus", &out, &r128);
        // The identification page is not rewritten at all: its header gain, and the CRC over it,
        // stay exactly as they were.
        let first_page = 27 + 1 + head.len();
        assert_eq!(
            file[..first_page],
            out[..first_page],
            "the OpusHead page changed"
        );
    }
}

/// A freeform MP4 item: `----` holding `mean`, `name` and a UTF-8 `data` box.
fn freeform(name: &str, value: &str) -> Vec<u8> {
    mp4::boxed(
        "----",
        &[
            mp4::leaf("mean", &cat(&[&[0; 4], b"com.apple.iTunes"])),
            mp4::leaf("name", &cat(&[&[0; 4], name.as_bytes()])),
            mp4::data(1, value.as_bytes()),
        ],
    )
}

#[test]
fn mp4_freeform_loudness_items_are_kept_byte_for_byte() {
    let loudness = [
        freeform(
            "iTunNORM",
            " 000003E8 00000429 000045C3 000052BA 00024CA8 00024CA8",
        ),
        freeform("replaygain_track_gain", "-6.34 dB"),
        freeform("replaygain_track_peak", "0.988525"),
        freeform("replaygain_album_gain", "-7.02 dB"),
    ];
    let mut items = vec![mp4::text("\u{a9}nam", "Old")];
    items.extend(loudness.iter().cloned());
    let file = mp4::file(Some(&items));
    for edits in edits() {
        let out = write_support::assert_write_matches_expectation(Codec::Mp4, &file, &edits);
        for item in &loudness {
            assert!(
                contains(&out, item),
                "MP4: {:?} lost or changed",
                String::from_utf8_lossy(&item[..item.len().min(60)])
            );
        }
    }
}
