// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: FlacTagCodecTest.kt

#[path = "xiph_support/mod.rs"]
mod support;
#[path = "write_a_support/mod.rs"]
mod write_support;

use lj_tags::embedded_lyrics;
use lj_tags::flac_tag_codec as codec;
use lj_tags::pictures::ImageProbe;
use lj_tags::tag_codec::{Codec, HEAD_BYTES};
use lj_tags::tag_io::Bytes;
use lj_tags::tag_model::{CoverEdit, CoverInfo, TagEdits, TagFormat, TagRefusal};
use lj_tags::vorbis_comments::VorbisComments;
use lj_tags::write_plan::{WritePlan, SPARE_BYTES};
use support::flac::{self, APPLICATION, PADDING, PICTURE, SEEKTABLE, STREAMINFO, VORBIS_COMMENT};
use write_support::{assert_write_matches_expectation as assert_write, flac_block_types, plan, s};

const FLAC: Codec = Codec::Flac;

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

fn lyrics_text(file: &[u8]) -> Option<String> {
    embedded_lyrics::read(&lj_tags::ByteArraySource::new(file))
        .unwrap()
        .map(|l| l.text())
}

fn edits(f: impl FnOnce(&mut TagEdits)) -> TagEdits {
    let mut e = TagEdits::default();
    f(&mut e);
    e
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
    assert_eq!(s("Title"), snapshot.title);
    assert_eq!(Some(3), snapshot.track_number);
    assert_eq!(Some(12), snapshot.track_total);
    assert_eq!(Some(CoverInfo::of(&[1, 2, 3], "image/png")), snapshot.cover);
    assert_eq!(1, snapshot.other_pictures);
}

#[test]
fn a_multi_artist_edit_saves_over_an_artists_field_that_credits_nobody() {
    let file = flac::file(&[
        (
            VORBIS_COMMENT,
            flac::comments(&[("ARTIST", "X"), ("ARTISTS", "")]),
        ),
        (PADDING, vec![0u8; 500]),
    ]);
    let out = assert_write(FLAC, &file, &edits(|e| e.artist = s("A; B")));
    assert_eq!(s("A; B"), codec::read(&Bytes(&out)).artist);
    assert_write(FLAC, &file, &edits(|e| e.artist = s("Solo")));
}

#[test]
fn a_lyrics_edit_replaces_lyrics_stored_under_the_spaced_name() {
    let file = flac::file(&[
        (
            VORBIS_COMMENT,
            flac::comments(&[("TITLE", "t"), ("UNSYNCED LYRICS", "old words")]),
        ),
        (PADDING, vec![0u8; 500]),
    ]);
    assert_eq!(s("old words"), codec::read(&Bytes(&file)).lyrics);
    let out = assert_write(FLAC, &file, &edits(|e| e.lyrics = s("new words")));
    assert_eq!(s("new words"), lyrics_text(&out));
    let removed = assert_write(FLAC, &file, &edits(|e| e.lyrics = s("")));
    assert_eq!(None, lyrics_text(&removed));
}

#[test]
fn a_form_with_a_changed_total_beside_a_record_side_saves() {
    let file = flac::file(&[
        (
            VORBIS_COMMENT,
            flac::comments(&[("TITLE", "Old"), ("TRACKNUMBER", "A1/12")]),
        ),
        (PADDING, vec![0u8; 500]),
    ]);
    let out = assert_write(
        FLAC,
        &file,
        &edits(|e| {
            e.title = s("New");
            e.track_total = s("");
        }),
    );
    let read = codec::read(&Bytes(&out));
    assert_eq!((s("New"), None), (read.title, read.track_total));
}

#[test]
fn edit_within_padding_is_in_place_and_touches_only_metadata() {
    let file = tagged(1000);
    let e = edits(|e| e.title = s("A somewhat longer title"));
    let WritePlan::InPlacePatch(patch) = plan(FLAC, &file, &e) else {
        panic!("not in place");
    };
    assert_eq!(file.len() as i64, patch.new_length());
    let audio_start = flac::audio_start(&file) as i64;
    assert!(patch
        .writes()
        .iter()
        .all(|w| w.offset + w.bytes.len() as i64 <= audio_start));
    assert_write(FLAC, &file, &e);
}

#[test]
fn growth_without_padding_rewrites_with_spare_space_and_the_next_edit_goes_in_place() {
    // A padding block with an empty body: only its header is spare.
    let file = tagged(0);
    let e = edits(|e| e.lyrics = Some("x".repeat(2000)));
    assert!(matches!(
        plan(FLAC, &file, &e),
        WritePlan::StreamingRewrite(_)
    ));
    let out = assert_write(FLAC, &file, &e);
    assert!(flac::audio_start(&out) - flac::audio_start(&file) >= SPARE_BYTES as usize);
    assert!(matches!(
        plan(FLAC, &out, &edits(|e| e.title = s("Again"))),
        WritePlan::InPlacePatch(_)
    ));
    assert_eq!(flac::audio(), out[flac::audio_start(&out)..].to_vec());
}

#[test]
fn a_remainder_too_small_for_a_padding_header_forces_a_rewrite() {
    // Padding block: 4-byte header + 10 bytes = 14 spare. Growing the comment by 12 leaves 2.
    let file = tagged(10);
    let e = edits(|e| e.title = s("Title123456789012"));
    assert!(matches!(
        plan(FLAC, &file, &e),
        WritePlan::StreamingRewrite(_)
    ));
    assert_write(FLAC, &file, &e);
}

#[test]
fn a_remainder_of_exactly_zero_fits_without_padding() {
    // Growing the comment by exactly the padding block's 14 bytes consumes it entirely.
    let file = tagged(10);
    let e = edits(|e| e.title = s("Title12345678901234"));
    assert!(matches!(plan(FLAC, &file, &e), WritePlan::InPlacePatch(_)));
    let out = assert_write(FLAC, &file, &e);
    assert!(!flac_block_types(&out).contains(&PADDING));
}

#[test]
fn setting_the_same_values_writes_nothing() {
    let file = flac::file(&[
        (PADDING, vec![0u8; 100]),
        (VORBIS_COMMENT, flac::comments(&[("TITLE", "Title")])),
    ]);
    assert!(matches!(
        plan(FLAC, &file, &edits(|e| e.title = s("Title"))),
        WritePlan::NoChange
    ));
}

#[test]
fn cover_replace_keeps_other_pictures_in_order() {
    let out = assert_write(
        FLAC,
        &tagged(5000),
        &edits(|e| {
            e.cover = CoverEdit::Replace {
                bytes: support::jpeg(40, 40),
                mime: ImageProbe::JPEG.to_string(),
            }
        }),
    );
    assert_eq!(1, codec::read(&Bytes(&out)).other_pictures);
}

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
    assert_write(
        FLAC,
        &file,
        &edits(|e| {
            e.cover = CoverEdit::Replace {
                bytes: support::png(3, 3),
                mime: ImageProbe::PNG.to_string(),
            }
        }),
    );
}

#[test]
fn cover_is_added_after_the_comments_and_removed_again() {
    let file = flac::file(&[
        (VORBIS_COMMENT, flac::comments(&[("TITLE", "t")])),
        (PADDING, vec![0u8; 3000]),
    ]);
    let added = assert_write(
        FLAC,
        &file,
        &edits(|e| {
            e.cover = CoverEdit::Replace {
                bytes: support::png(5, 5),
                mime: ImageProbe::PNG.to_string(),
            }
        }),
    );
    assert_eq!(
        vec![STREAMINFO, VORBIS_COMMENT, PICTURE, PADDING],
        flac_block_types(&added)
    );
    assert_write(FLAC, &added, &edits(|e| e.cover = CoverEdit::Remove));
}

#[test]
fn a_file_without_comments_gets_a_block() {
    let file = flac::file(&[(PADDING, vec![0u8; 500])]);
    assert_write(
        FLAC,
        &file,
        &edits(|e| {
            e.title = s("Fresh");
            e.track_number = s("1");
        }),
    );
}

#[test]
fn every_field_at_once_matches_the_expectation() {
    assert_write(
        FLAC,
        &tagged(1000),
        &edits(|e| {
            e.title = s("Заголовок");
            e.artist = s("X");
            e.album = s("Альбом");
            e.album_artist = s("Various");
            e.genre = s("Rock");
            e.year = s("2004");
            e.track_number = s("");
            e.track_total = s("10");
            e.disc_number = s("1");
            e.disc_total = s("2");
            e.lyrics = s("строка");
            e.cover = CoverEdit::Remove;
        }),
    );
}

#[test]
fn long_non_latin_lyrics_round_trip() {
    let lyrics = "Ночь, улица, фонарь, аптека. 夜の街を歩く。\n"
        .repeat(400)
        .trim()
        .to_string();
    assert_write(FLAC, &tagged(1000), &edits(|e| e.lyrics = Some(lyrics)));
}

#[test]
fn the_vendor_string_is_preserved() {
    let out = assert_write(FLAC, &tagged(1000), &edits(|e| e.title = s("x")));
    let start = 4 + 4 + 34 + 4 + 18; // magic, STREAMINFO block, SEEKTABLE block
    assert_eq!(VORBIS_COMMENT, out[start] & 0x7F);
    let (comments, _) = VorbisComments::decode(&out[start + 4..], 0).expect("comments");
    assert_eq!(b"reference libFLAC".to_vec(), comments.vendor);
}

#[test]
fn stream_info_not_first_is_refused() {
    let file = flac::file_with_first((PADDING, vec![0u8; 10]), &[]);
    assert_eq!(
        Some(TagRefusal::FlacStreaminfoNotFirst),
        codec::read(&Bytes(&file)).refusal
    );
}

#[test]
fn truncated_metadata_is_refused() {
    let file = tagged(1000);
    let cut = &file[..flac::audio_start(&file) - 5];
    assert_eq!(
        Some(TagRefusal::Truncated),
        codec::read(&Bytes(cut)).refusal
    );
    assert!(matches!(
        plan(FLAC, cut, &edits(|e| e.title = s("x"))),
        WritePlan::Refused(_)
    ));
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

fn two_album_artists() -> Vec<u8> {
    flac::file(&[
        (
            VORBIS_COMMENT,
            flac::comments(&[("ALBUMARTIST", "A"), ("TITLE", "t"), ("ALBUMARTIST", "B")]),
        ),
        (PADDING, vec![0u8; 500]),
    ])
}

#[test]
fn a_file_with_several_album_artists_verifies_after_every_edit() {
    let file = two_album_artists();
    assert_eq!(s("A; B"), codec::read(&Bytes(&file)).album_artist);
    for e in [
        edits(|e| e.title = s("x")),
        edits(|e| e.album_artist = s("A; B")),
        edits(|e| e.album_artist = s("A; C")),
        edits(|e| e.album_artist = s("A")),
        edits(|e| e.album_artist = s("")),
    ] {
        assert_write(FLAC, &file, &e);
    }
}

#[test]
fn the_library_still_takes_the_first_album_artist() {
    // The album keeps its name: a list there would part it from its other songs.
    let file = two_album_artists();
    let source = lj_tags::ByteArraySource::new(&file);
    let scanned = lj_tags::read_tags(&source).unwrap().unwrap();
    assert_eq!(s("A"), scanned.album_artist);
    let shown = lj_tags::read_tags_to_show(&source).unwrap().unwrap();
    assert_eq!(s("A; B"), shown.album_artist);
}
