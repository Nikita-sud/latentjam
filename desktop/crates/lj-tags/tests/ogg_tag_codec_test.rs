// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: OggTagCodecTest.kt

#[path = "xiph_support/mod.rs"]
mod support;
#[path = "write_b_support/mod.rs"]
mod write_support;

use lj_tags::checksums::ogg_crc;
use lj_tags::ogg_pages;
use lj_tags::ogg_tag_codec::{self as codec, Base64Codec};
use lj_tags::tag_io::Bytes;
use lj_tags::tag_model::{CoverInfo, TagFormat, TagRefusal};
use support::ogg::{lacing_of, layout, put_le32, serialize};
use support::ogg_fixtures::{self as fixtures, SERIAL};

use lj_tags::pictures::ImageProbe;
use lj_tags::tag_codec::Codec;
use lj_tags::tag_model::{CoverEdit, TagEdits};
use lj_tags::write_plan::{self, OutputSegment, StreamError, WritePlan};
use write_support::{assert_pages_are_sound, assert_write_matches_expectation};

const CODEC: Codec = Codec::Ogg;

fn plan(file: &[u8], edits: &TagEdits) -> WritePlan {
    codec::plan(&Bytes(file), edits)
}

/// Page offsets of `file`, in order.
fn page_offsets(file: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    while offset < file.len() {
        out.push(offset);
        let page = ogg_pages::read_at(&Bytes(file), offset as i64).expect("a page");
        offset += page.size() as usize;
    }
    out
}

/// Sets the sequence number of the page at `at` and gives it a correct checksum again.
fn renumber(file: &mut [u8], at: usize, sequence: i32) {
    let size = ogg_pages::read_at(&Bytes(file), at as i64)
        .expect("a page")
        .size() as usize;
    put_le32(file, at + 18, sequence as u32);
    put_le32(file, at + 22, 0);
    let crc = ogg_crc(&file[at..at + size]);
    put_le32(file, at + 22, crc);
}

#[test]
fn base64_matches_the_standard_alphabet() {
    assert_eq!("TWFu", Base64Codec::encode(b"Man"));
    assert_eq!("TWE=", Base64Codec::encode(b"Ma"));
    assert_eq!("TQ==", Base64Codec::encode(b"M"));
    assert_eq!(Some(b"Ma".to_vec()), Base64Codec::decode("TWE"));
    assert_eq!(None, Base64Codec::decode("TW*u"));
    let bytes: Vec<u8> = (0..1000u32).map(|i| (i * 13) as u8).collect();
    assert_eq!(
        Some(bytes.clone()),
        Base64Codec::decode(&Base64Codec::encode(&bytes))
    );
}

#[test]
fn reads_opus_and_vorbis() {
    let opus = codec::read(&Bytes(&fixtures::opus(
        &[("TITLE", "Song"), ("TRACKNUMBER", "2")],
        500,
    )));
    assert_eq!(TagFormat::Opus, opus.format);
    assert_eq!("Opus", opus.version);
    assert_eq!(Some("Song".to_string()), opus.title);
    assert_eq!(Some(2), opus.track_number);
    let vorbis = codec::read(&Bytes(&fixtures::vorbis(&[("ARTIST", "Band")], 200)));
    assert_eq!(TagFormat::Vorbis, vorbis.format);
    assert_eq!(Some("Band".to_string()), vorbis.artist);
}

#[test]
fn type_zero_picture_is_the_cover_when_no_front_cover_exists() {
    let (k1, v1) = fixtures::picture(4, &[1]);
    let (k2, v2) = fixtures::picture(0, &[2]);
    let file = fixtures::opus(&[(&k1, &v1), (&k2, &v2)], 3000);
    assert_eq!(
        Some(CoverInfo::of(&[2], "image/png")),
        codec::read(&Bytes(&file)).cover
    );
    assert_write_matches_expectation(
        CODEC,
        &file,
        &TagEdits {
            cover: CoverEdit::Replace {
                bytes: support::png(6, 6),
                mime: ImageProbe::PNG.to_string(),
            },
            ..TagEdits::default()
        },
    );
}

#[test]
fn a_second_stream_in_the_header_is_refused() {
    let mut file = serialize(0x02, 0, 1, 0, &lacing_of(19), &fixtures::opus_head());
    file.extend(serialize(
        0x02,
        0,
        2,
        0,
        &lacing_of(19),
        &fixtures::opus_head(),
    ));
    assert_eq!(
        Some(TagRefusal::OggMultipleStreams),
        codec::read(&Bytes(&file)).refusal
    );
}

#[test]
fn a_corrupt_header_page_is_refused() {
    let mut file = fixtures::opus(&[("TITLE", "t")], 500);
    let first_page_size = ogg_pages::read_at(&Bytes(&file), 0).expect("a page").size() as usize;
    file[first_page_size + 40] ^= 1;
    assert_eq!(
        Some(TagRefusal::OggBadPageCrc),
        codec::read(&Bytes(&file)).refusal
    );
}

#[test]
fn an_unknown_codec_is_refused() {
    let mut first = vec![0x7F];
    first.extend_from_slice(b"FLAC");
    first.extend_from_slice(&[0u8; 20]);
    let file = fixtures::stream(&first, &[vec![0u8; 10]], 5, SERIAL);
    assert_eq!(
        Some(TagRefusal::OggUnknownCodec),
        codec::read(&Bytes(&file)).refusal
    );
}

#[test]
fn header_pages_with_a_sequence_gap_are_refused() {
    // Two header pages; a rewrite would renumber them from the first and move the gap.
    let mut file = fixtures::opus(&[("TITLE", "t")], 70_000);
    let offsets = page_offsets(&file);
    assert_eq!(None, codec::read(&Bytes(&file)).refusal);
    renumber(&mut file, offsets[2], 5);
    assert_eq!(
        Some(TagRefusal::OggMalformedPages),
        codec::read(&Bytes(&file)).refusal
    );
}

#[test]
fn a_comment_packet_across_two_hundred_pages_reads_like_one_page() {
    // The comment is only complete on the last page, so every page read before it asks for the
    // packets so far; the accumulation must carry them over instead of rebuilding them.
    let head = fixtures::opus_head();
    let packet = fixtures::opus_tags(
        &[("TITLE", "Spread"), ("ARTIST", "Band")],
        &vec![0u8; 200 * 255],
    );
    let laid = layout(&[packet], 200).expect("the packet must fill 200 pages");
    let mut file = serialize(0x02, 0, SERIAL, 0, &lacing_of(head.len()), &head);
    let mut sequence = 1;
    for page in laid {
        file.extend(serialize(
            u8::from(page.continues),
            if page.completes_packet { 0 } else { -1 },
            SERIAL,
            sequence,
            &page.lacing,
            &page.payload,
        ));
        sequence += 1;
    }
    assert_eq!(
        201, sequence,
        "200 laced pages after the identification page"
    );
    assert_eq!(
        codec::read(&Bytes(&fixtures::opus(
            &[("TITLE", "Spread"), ("ARTIST", "Band")],
            500
        ))),
        codec::read(&Bytes(&file)),
    );
}

#[test]
fn an_empty_header_page_is_skipped_while_the_comment_is_sought() {
    let head = fixtures::opus_head();
    let comment = fixtures::opus_tags(&[("TITLE", "Spread")], &[]);
    let mut file = serialize(0x02, 0, SERIAL, 0, &lacing_of(head.len()), &head);
    file.extend(serialize(0, -1, SERIAL, 1, &[], &[]));
    file.extend(serialize(
        0,
        0,
        SERIAL,
        2,
        &lacing_of(comment.len()),
        &comment,
    ));
    assert_eq!(
        codec::read(&Bytes(&fixtures::opus(&[("TITLE", "Spread")], 500))),
        codec::read(&Bytes(&file)),
    );
}

#[test]
fn a_header_page_that_continues_nothing_is_refused() {
    let head = fixtures::opus_head();
    let comment = fixtures::opus_tags(&[("TITLE", "Spread")], &[]);
    let mut file = serialize(0x02, 0, SERIAL, 0, &lacing_of(head.len()), &head);
    file.extend(serialize(
        1,
        0,
        SERIAL,
        1,
        &lacing_of(comment.len()),
        &comment,
    ));
    assert_eq!(
        Some(TagRefusal::OggMalformedPages),
        codec::read(&Bytes(&file)).refusal
    );
}

#[test]
fn restating_a_joined_artist_writes_nothing() {
    let file = fixtures::opus(
        &[
            ("ARTIST", "A"),
            ("ARTIST", "B"),
            ("ARTISTS", "A"),
            ("ARTISTS", "B"),
            ("GENRE", "Rock"),
            ("GENRE", "Pop"),
        ],
        500,
    );
    let snapshot = codec::read(&Bytes(&file));
    assert_eq!(Some("A; B".to_string()), snapshot.artist);
    assert!(matches!(
        plan(
            &file,
            &TagEdits {
                artist: Some("A; B".into()),
                genre: Some("Rock; Pop".into()),
                ..TagEdits::default()
            }
        ),
        WritePlan::NoChange
    ));
}

fn title(t: &str) -> TagEdits {
    TagEdits {
        title: Some(t.to_string()),
        ..TagEdits::default()
    }
}

#[test]
fn opus_edit_within_padding_is_in_place_and_touches_only_the_header() {
    let file = fixtures::opus(&[("TITLE", "Song")], 500);
    let edits = title("A longer song title");
    let WritePlan::InPlacePatch(patch) = plan(&file, &edits) else {
        panic!("expected an in-place patch");
    };
    let first_page_size = ogg_pages::read_at(&Bytes(&file), 0).expect("a page").size();
    // Five 200-byte audio packets, one per page: 27 header bytes + 1 lacing byte + 200 each.
    assert!(patch.writes().iter().all(|w| w.offset >= first_page_size
        && w.offset + w.bytes.len() as i64 <= file.len() as i64 - 5 * 228));
    let out = assert_write_matches_expectation(CODEC, &file, &edits);
    assert_pages_are_sound(&out);
}

#[test]
fn vorbis_edit_within_padding_keeps_the_setup_packet() {
    let file = fixtures::vorbis(&[("TITLE", "Song")], 200);
    let edits = TagEdits {
        album: Some("Record".into()),
        ..TagEdits::default()
    };
    assert!(matches!(plan(&file, &edits), WritePlan::InPlacePatch(_)));
    assert_pages_are_sound(&assert_write_matches_expectation(CODEC, &file, &edits));
}

#[test]
fn growth_past_padding_rewrites_and_renumbers_every_later_page() {
    let file = fixtures::opus(&[("TITLE", "Song")], 500);
    let edits = TagEdits {
        lyrics: Some("слово ".repeat(15_000).trim().to_string()),
        ..TagEdits::default()
    };
    let WritePlan::StreamingRewrite(segments) = plan(&file, &edits) else {
        panic!("expected a rewrite");
    };
    assert!(segments
        .iter()
        .any(|s| matches!(s, OutputSegment::Transformed { .. })));
    let out = assert_write_matches_expectation(CODEC, &file, &edits);
    assert_pages_are_sound(&out);
    assert!(matches!(
        plan(&out, &title("Again")),
        WritePlan::InPlacePatch(_)
    ));
}

#[test]
fn header_one_byte_past_its_padding_is_rewritten() {
    let file = fixtures::opus(&[("TITLE", "Song")], 10);
    assert!(matches!(
        plan(&file, &title("Song0123456789")),
        WritePlan::InPlacePatch(_)
    ));
    let too_big = title("Song01234567890");
    assert!(matches!(
        plan(&file, &too_big),
        WritePlan::StreamingRewrite(_)
    ));
    assert_pages_are_sound(&assert_write_matches_expectation(CODEC, &file, &too_big));
}

#[test]
fn opus_binary_tail_is_preserved_never_used_as_padding() {
    let file = fixtures::stream(
        &fixtures::opus_head(),
        &[fixtures::opus_tags(&[("TITLE", "Abc")], &[1, 7, 7])],
        5,
        SERIAL,
    );
    assert!(matches!(
        plan(&file, &title("Xyz")),
        WritePlan::InPlacePatch(_)
    ));
    let grown = title("Abcd");
    assert!(matches!(
        plan(&file, &grown),
        WritePlan::StreamingRewrite(_)
    ));
    assert_write_matches_expectation(CODEC, &file, &grown);
}

#[test]
fn non_zero_vorbis_tail_is_preserved() {
    let file = fixtures::stream(
        &fixtures::vorbis_identification(),
        &[
            fixtures::vorbis_comment(&[("TITLE", "Abc")], &[0, 5]),
            fixtures::vorbis_setup(),
        ],
        5,
        SERIAL,
    );
    assert_write_matches_expectation(CODEC, &file, &title("Longer title"));
}

#[test]
fn setting_the_same_values_writes_nothing() {
    let file = fixtures::opus(&[("TITLE", "Song")], 500);
    assert!(matches!(plan(&file, &title("Song")), WritePlan::NoChange));
}

#[test]
fn cover_is_added_and_removed() {
    let file = fixtures::opus(&[("TITLE", "t")], 3000);
    let added = assert_write_matches_expectation(
        CODEC,
        &file,
        &TagEdits {
            cover: CoverEdit::Replace {
                bytes: support::jpeg(9, 9),
                mime: ImageProbe::JPEG.to_string(),
            },
            ..TagEdits::default()
        },
    );
    assert_write_matches_expectation(
        CODEC,
        &added,
        &TagEdits {
            cover: CoverEdit::Remove,
            ..TagEdits::default()
        },
    );
}

#[test]
fn every_field_at_once_matches_the_expectation() {
    let file = fixtures::vorbis(
        &[
            ("TITLE", "t"),
            ("ARTIST", "A; B"),
            ("ARTISTS", "A"),
            ("ARTISTS", "B"),
        ],
        200,
    );
    let some = |s: &str| Some(s.to_string());
    assert_write_matches_expectation(
        CODEC,
        &file,
        &TagEdits {
            title: some("Заголовок"),
            artist: some("X; Y"),
            album: some("Альбом"),
            album_artist: some("Various"),
            genre: some("Rock"),
            year: some("2004"),
            track_number: some("1"),
            track_total: some("9"),
            disc_number: some(""),
            disc_total: some(""),
            lyrics: some("строка"),
            ..TagEdits::default()
        },
    );
}

#[test]
fn long_non_latin_lyrics_round_trip() {
    let lyrics = "Ночь, улица, фонарь, аптека. 夜の街を歩く。\n"
        .repeat(400)
        .trim()
        .to_string();
    assert_pages_are_sound(&assert_write_matches_expectation(
        CODEC,
        &fixtures::opus(&[("TITLE", "t")], 500),
        &TagEdits {
            lyrics: Some(lyrics),
            ..TagEdits::default()
        },
    ));
}

#[test]
fn the_audio_digest_sees_a_broken_checksum_and_a_sequence_gap() {
    let file = fixtures::opus(&[("TITLE", "t")], 500);
    let digest = codec::audio_digest(&Bytes(&file));
    let last_page = *page_offsets(&file).last().expect("pages");

    let mut bad_crc = file.clone();
    bad_crc[last_page + 22] ^= 1;
    assert_ne!(digest, codec::audio_digest(&Bytes(&bad_crc)), "checksum");

    let mut gap = file.clone();
    renumber(&mut gap, last_page, 40);
    assert_ne!(digest, codec::audio_digest(&Bytes(&gap)), "sequence");
}

#[test]
fn bytes_after_the_last_page_are_digested_not_ignored() {
    let mut trailer = b"TAG".to_vec();
    trailer.extend_from_slice(&[b'x'; 125]);
    let mut file = fixtures::opus(&[("TITLE", "t")], 500);
    file.extend_from_slice(&trailer);
    let digest = codec::audio_digest(&Bytes(&file)).expect("a digest");
    let mut changed = file.clone();
    let last = changed.len() - 1;
    changed[last] = b'y';
    assert_ne!(Some(digest), codec::audio_digest(&Bytes(&changed)));
    assert_write_matches_expectation(CODEC, &file, &title("Named"));
}

#[test]
fn a_chained_stream_is_refused_during_a_rewrite_before_anything_is_replaced() {
    let mut chained = fixtures::opus(&[("TITLE", "a")], 500);
    chained.extend(fixtures::stream(
        &fixtures::opus_head(),
        &[fixtures::opus_tags(&[("TITLE", "b")], &[0u8; 500])],
        5,
        77,
    ));
    let rewrite = plan(
        &chained,
        &TagEdits {
            lyrics: Some("x".repeat(70_000)),
            ..TagEdits::default()
        },
    );
    assert!(matches!(rewrite, WritePlan::StreamingRewrite(_)));
    match write_plan::apply_in_memory(&chained, &rewrite) {
        Err(StreamError::Refused(reason)) => assert_eq!(TagRefusal::OggMultipleStreams, reason),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn several_album_artists_are_shown_and_the_library_takes_the_first() {
    let file = fixtures::opus(&[("ALBUMARTIST", "A"), ("ALBUMARTIST", "B")], 500);
    let source = lj_tags::ByteArraySource::new(&file);
    let shown = lj_tags::read_tags_to_show(&source).unwrap().unwrap();
    assert_eq!(Some("A; B"), shown.album_artist.as_deref());
    let scanned = lj_tags::read_tags(&source).unwrap().unwrap();
    assert_eq!(Some("A"), scanned.album_artist.as_deref());
}
