// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: FlacTagCodecTest.kt

#[path = "xiph_support/mod.rs"]
mod support;

use lj_tags::flac_tag_codec as codec;
use lj_tags::tag_codec::HEAD_BYTES;
use lj_tags::tag_io::Bytes;
use lj_tags::tag_model::{CoverInfo, TagFormat, TagRefusal};
use support::flac::{self, APPLICATION, PADDING, PICTURE, SEEKTABLE, VORBIS_COMMENT};

fn tagged(padding: usize) -> Vec<u8> {
    let mut application = b"riff".to_vec();
    application.extend_from_slice(&[1u8; 20]);
    flac::file(&[
        (SEEKTABLE, vec![5u8; 18]),
        (
            VORBIS_COMMENT,
            flac::comments(&[
                ("TITLE", "Title"),
                ("ARTIST", "Artist"),
                ("REPLAYGAIN_TRACK_GAIN", "-7.1 dB"),
                ("TRACKNUMBER", "3"),
                ("TRACKTOTAL", "12"),
            ]),
        ),
        (PICTURE, flac::picture(4, &[9, 9])),
        (PICTURE, flac::picture(3, &[1, 2, 3])),
        (APPLICATION, application),
        (PADDING, vec![0u8; padding]),
    ])
}

#[test]
fn recognizes_only_flac() {
    let file = tagged(1000);
    assert!(codec::recognizes(&file[..HEAD_BYTES as usize]));
    let mut id3 = b"ID3".to_vec();
    id3.extend_from_slice(&[0u8; 61]);
    assert!(!codec::recognizes(&id3));
}

#[test]
fn read_returns_fields_cover_and_other_pictures() {
    let snapshot = codec::read(&Bytes(&tagged(1000)));
    assert_eq!(TagFormat::Flac, snapshot.format);
    assert_eq!(Some("Title".to_string()), snapshot.title);
    assert_eq!(Some(3), snapshot.track_number);
    assert_eq!(Some(12), snapshot.track_total);
    assert_eq!(Some(CoverInfo::of(&[1, 2, 3], "image/png")), snapshot.cover);
    assert_eq!(1, snapshot.other_pictures);
}

// Read part only: the edits that follow in Kotlin are write path.
#[test]
fn a_lyrics_edit_replaces_lyrics_stored_under_the_spaced_name() {
    let file = flac::file(&[
        (
            VORBIS_COMMENT,
            flac::comments(&[("TITLE", "t"), ("UNSYNCED LYRICS", "old words")]),
        ),
        (PADDING, vec![0u8; 500]),
    ]);
    assert_eq!(
        Some("old words".to_string()),
        codec::read(&Bytes(&file)).lyrics
    );
}

// Read part only: the cover replacement that follows in Kotlin is write path.
#[test]
fn type_zero_picture_is_the_cover_when_no_front_cover_exists() {
    let file = flac::file(&[
        (PICTURE, flac::picture(4, &[1])),
        (PICTURE, flac::picture(0, &[2])),
        (PADDING, vec![0u8; 2000]),
    ]);
    assert_eq!(
        Some(CoverInfo::of(&[2], "image/png")),
        codec::read(&Bytes(&file)).cover
    );
}

#[test]
fn stream_info_not_first_is_refused() {
    let file = flac::file_with_first((PADDING, vec![0u8; 10]), &[]);
    assert_eq!(
        Some(TagRefusal::FlacStreaminfoNotFirst),
        codec::read(&Bytes(&file)).refusal
    );
}

// Read part only: the refused write plan is write path.
#[test]
fn truncated_metadata_is_refused() {
    let file = tagged(1000);
    let cut = &file[..flac::audio_start(&file) - 5];
    assert_eq!(
        Some(TagRefusal::Truncated),
        codec::read(&Bytes(cut)).refusal
    );
}

#[test]
fn a_second_comment_block_is_refused() {
    let file = flac::file(&[
        (VORBIS_COMMENT, flac::comments(&[("TITLE", "a")])),
        (VORBIS_COMMENT, flac::comments(&[("TITLE", "b")])),
    ]);
    assert_eq!(
        Some(TagRefusal::FlacMalformedMetadata),
        codec::read(&Bytes(&file)).refusal
    );
}
