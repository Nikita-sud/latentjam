// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: OggTagCodecTest.kt

#[path = "xiph_support/mod.rs"]
mod support;

use lj_tags::checksums::ogg_crc;
use lj_tags::ogg_pages;
use lj_tags::ogg_tag_codec::{self as codec, Base64Codec};
use lj_tags::tag_io::Bytes;
use lj_tags::tag_model::{CoverInfo, TagFormat, TagRefusal};
use support::ogg::{lacing_of, layout, put_le32, serialize};
use support::ogg_fixtures::{self as fixtures, SERIAL};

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

// Read part only: the cover replacement that follows in Kotlin is write path.
#[test]
fn type_zero_picture_is_the_cover_when_no_front_cover_exists() {
    let (k1, v1) = fixtures::picture(4, &[1]);
    let (k2, v2) = fixtures::picture(0, &[2]);
    let file = fixtures::opus(&[(&k1, &v1), (&k2, &v2)], 3000);
    assert_eq!(
        Some(CoverInfo::of(&[2], "image/png")),
        codec::read(&Bytes(&file)).cover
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

// Read part only: the "writes nothing" plan that follows in Kotlin is write path.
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
}
