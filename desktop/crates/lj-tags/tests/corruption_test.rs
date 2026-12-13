// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Not a Kotlin port: truncates and bit-flips synthetic files of every container and checks that
// every reader returns (no panic, no hang).

#[path = "facts_support/mod.rs"]
mod support;

use lj_tags::tag_io::Bytes;
use lj_tags::{
    embedded_lyrics, id3_tags, tag_codec, tag_facts, track_identity_tags, ByteArraySource,
    MAX_COVER_BYTES,
};
use support::{art_frame, build_id3, flac, latin1_body, mp3_payload, mp4, ogg, utf16_body};
use support::{utf8_body, vorbis_comments, TestFrame};

fn lyrics_frame(text: &str) -> TestFrame {
    let mut body = vec![0u8];
    body.extend_from_slice(b"eng");
    body.push(0);
    body.extend_from_slice(text.as_bytes());
    TestFrame::new("USLT", body)
}

fn user_text(description: &str, value: &str) -> TestFrame {
    let mut body = vec![3u8];
    body.extend_from_slice(description.as_bytes());
    body.push(0);
    body.extend_from_slice(value.as_bytes());
    TestFrame::new("TXXX", body)
}

fn id3_file(major: u8) -> Vec<u8> {
    let frames = vec![
        TestFrame::new("TIT2", utf16_body("Звезда по имени Солнце")),
        TestFrame::new("TPE1", latin1_body("Kino\u{0}Viktor Tsoi")),
        TestFrame::new("TALB", utf8_body("星の歌")),
        TestFrame::new("TCON", latin1_body("(17)(4)Post-punk")),
        TestFrame::new("TRCK", latin1_body("3/12")),
        TestFrame::new("TPOS", latin1_body("1/2")),
        TestFrame::new(
            if major == 4 { "TDRC" } else { "TYER" },
            latin1_body("1988"),
        ),
        TestFrame::new(
            if major == 4 { "TDOR" } else { "TORY" },
            latin1_body("1987"),
        ),
        user_text("ARTISTS", "Kino; Viktor Tsoi"),
        user_text(
            "MUSICBRAINZ_TRACKID",
            "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0",
        ),
        lyrics_frame("[00:01.00]First\n[00:02.50]Second"),
        art_frame(300),
    ];
    let mut out = build_id3(major, &frames);
    out.extend(mp3_payload());
    // An ID3v1 trailer too.
    let mut trailer = b"TAG".to_vec();
    trailer.resize(128, 0);
    trailer[3..8].copy_from_slice(b"Title");
    trailer[127] = 17;
    out.extend(trailer);
    out
}

fn picture_block() -> Vec<u8> {
    let mime = b"image/png";
    let data: Vec<u8> = (0..200).map(|i| i as u8).collect();
    let mut body = 3u32.to_be_bytes().to_vec();
    body.extend((mime.len() as u32).to_be_bytes());
    body.extend_from_slice(mime);
    body.extend(0u32.to_be_bytes());
    body.extend([0u8; 16]);
    body.extend((data.len() as u32).to_be_bytes());
    body.extend(data);
    body
}

fn pairs() -> Vec<(&'static str, &'static str)> {
    vec![
        ("TITLE", "Группа крови"),
        ("ARTIST", "Kino"),
        ("ARTISTS", "Kino;Viktor Tsoi"),
        ("ALBUM", "血液型"),
        ("GENRE", "Rock/Post-punk"),
        ("DATE", "1988-01-05"),
        ("ORIGINALDATE", "1987"),
        ("TRACKNUMBER", "3/12"),
        ("DISCNUMBER", "1"),
        ("LANGUAGE", "rus"),
        ("LYRICS", "[00:01.00]One\n[00:02.00]Two"),
        (
            "MUSICBRAINZ_TRACKID",
            "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0",
        ),
        ("ISRC", "RUA1D8800001"),
    ]
}

fn flac_file() -> Vec<u8> {
    flac::file(&[
        (4, vorbis_comments("vendor", &pairs())),
        (6, picture_block()),
        (1, vec![0u8; 64]),
    ])
}

/// An `ilst` item whose type is four raw bytes (MP4's "©" is the single byte 0xA9).
fn item(kind: &[u8; 4], code: u8, value: &[u8]) -> Vec<u8> {
    let data = mp4::data(code, value);
    let mut out = ((8 + data.len()) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend(data);
    out
}

fn mp4_file(moov_first: bool) -> Vec<u8> {
    let items = vec![
        item(b"\xA9nam", 1, b"Title"),
        item(b"\xA9ART", 1, b"Artist"),
        item(b"\xA9alb", 1, "Альбом".as_bytes()),
        item(b"\xA9day", 1, b"1988"),
        item(b"\xA9lyr", 1, b"[00:01.00]Words"),
        item(b"trkn", 0, &[0, 0, 0, 3, 0, 12, 0, 0]),
        item(b"gnre", 0, &[0, 18]),
        item(b"covr", 14, &[0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0]),
        mp4::freeform("ARTISTS", &["A", "B"]),
        mp4::freeform(
            "MUSICBRAINZ_TRACKID",
            &["0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0"],
        ),
    ];
    mp4::file(Some(&items), moov_first)
}

fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("id3v23", id3_file(3)),
        ("id3v24", id3_file(4)),
        ("flac", flac_file()),
        ("opus", ogg::opus(&pairs())),
        ("vorbis", ogg::vorbis(&pairs())),
        ("mp4-moov-first", mp4_file(true)),
        ("mp4-moov-last", mp4_file(false)),
    ]
}

/// Every reader, over the public and the internal entry points.
fn read_everything(bytes: &[u8]) {
    let source = ByteArraySource::new(bytes);
    let _ = lj_tags::read_facts(&source);
    let _ = lj_tags::read_tags(&source);
    let _ = lj_tags::read_cover(&source, MAX_COVER_BYTES);
    let _ = lj_tags::read_lyrics(&source);
    let _ = track_identity_tags::read_track_recording_ids(&source);
    let _ = track_identity_tags::read_track_identity_tags(&source);
    let _ = tag_codec::for_source(&source);
    let internal = Bytes(bytes);
    let _ = embedded_lyrics::read_inner(&internal);
    let _ = tag_facts::embedded(&internal);
    let _ = id3_tags::read_fields(bytes, bytes);
    let _ = id3_tags::read(bytes);
    let _ = id3_tags::lyrics(bytes);
    let _ = id3_tags::user_texts(bytes);
    let _ = id3_tags::read_cover(bytes);
}

/// A small deterministic generator (64-bit LCG), so failures replay.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }
}

#[test]
fn every_truncation_of_every_container_is_read_without_panicking() {
    for (_, seed) in seeds() {
        for length in 0..=seed.len() {
            read_everything(&seed[..length]);
        }
    }
}

#[test]
fn bit_flips_anywhere_are_read_without_panicking() {
    let mut random = Lcg(0x5EED_1A75);
    for (_, seed) in seeds() {
        // One flip at every byte position, then random multi-byte damage.
        for position in 0..seed.len() {
            let mut damaged = seed.clone();
            damaged[position] ^= 1 << (random.next() % 8);
            read_everything(&damaged);
        }
        for _ in 0..2_000 {
            let mut damaged = seed.clone();
            for _ in 0..1 + random.next() % 8 {
                let at = (random.next() as usize) % damaged.len();
                damaged[at] = match random.next() % 4 {
                    0 => 0x00,
                    1 => 0xFF,
                    2 => 0x7F,
                    _ => random.next() as u8,
                };
            }
            let cut = damaged.len() - (random.next() as usize % (damaged.len() / 4 + 1));
            read_everything(&damaged[..cut]);
        }
    }
}

#[test]
fn size_fields_set_to_extremes_are_read_without_panicking() {
    // Every 4-byte window set to 0xFFFFFFFF, 0x7FFFFFFF and 0x80000000 hits every size field.
    for (_, seed) in seeds() {
        for at in 0..seed.len().saturating_sub(4) {
            for value in [
                [0xFF; 4],
                [0x7F, 0xFF, 0xFF, 0xFF],
                [0x80, 0, 0, 0],
                [0, 0, 0, 1],
            ] {
                let mut damaged = seed.clone();
                damaged[at..at + 4].copy_from_slice(&value);
                read_everything(&damaged);
            }
        }
    }
}

#[test]
fn the_seeds_themselves_read_as_tagged_files() {
    for (name, seed) in seeds() {
        let facts = lj_tags::read_facts(&ByteArraySource::new(&seed)).expect(name);
        assert!(facts.album_known, "{name}");
        let snapshot = lj_tags::read_tags(&ByteArraySource::new(&seed))
            .expect(name)
            .expect(name);
        assert!(snapshot.refusal.is_none(), "{name}: {:?}", snapshot.refusal);
        assert!(snapshot.title.is_some(), "{name}");
    }
}
