// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Mp4AlbumProbeTest.kt

use std::cell::Cell;

use lj_tags::embedded_lyrics;
use lj_tags::mp4_album_probe;
use lj_tags::mp4_tag_codec;
use lj_tags::tag_facts::{self, EmbeddedTagFacts};
use lj_tags::tag_io::{Bytes, Source};
use lj_tags::TagRefusal;

fn bx(kind: &[u8; 4], children: &[&[u8]]) -> Vec<u8> {
    let body = children.concat();
    let size = (8 + body.len()) as u32;
    [&size.to_be_bytes()[..], kind, &body].concat()
}

fn data_typed(text: &str, kind: u8) -> Vec<u8> {
    bx(b"data", &[&[0, 0, 0, kind, 0, 0, 0, 0], text.as_bytes()])
}

fn data(text: &str) -> Vec<u8> {
    data_typed(text, 1)
}

fn ftyp() -> Vec<u8> {
    bx(b"ftyp", &[b"M4A ", &[0; 4]])
}

fn hdlr() -> Vec<u8> {
    bx(b"hdlr", &[&[0; 8], b"mdirappl", &[0; 9]])
}

fn file_with(items: &[&[u8]], iso_meta: bool, before: &[u8]) -> Vec<u8> {
    let prefix: &[u8] = if iso_meta { &[0; 4] } else { &[] };
    let meta_body = [prefix, &hdlr(), &bx(b"ilst", items)].concat();
    let moov = bx(
        b"moov",
        &[
            &bx(b"mvhd", &[&[0; 100]]),
            &bx(b"udta", &[&bx(b"meta", &[&meta_body])]),
        ],
    );
    [ftyp(), before.to_vec(), moov].concat()
}

fn file(items: &[&[u8]]) -> Vec<u8> {
    file_with(items, true, &[])
}

/// Counts the bytes a probe pulls, so a skipped cover is seen to stay unread.
struct Counting<'a> {
    inner: Bytes<'a>,
    read: Cell<i64>,
}

impl Source for Counting<'_> {
    fn length(&self) -> i64 {
        self.inner.length()
    }

    fn read(&self, offset: i64, count: i64) -> Option<Vec<u8>> {
        let r = self.inner.read(offset, count);
        if r.is_some() {
            self.read.set(self.read.get() + count);
        }
        r
    }
}

fn be32(value: i64) -> Vec<u8> {
    (value as u32).to_be_bytes().to_vec()
}

fn timed(mvhd: &[u8]) -> Vec<u8> {
    [
        ftyp(),
        bx(b"moov", &[&bx(b"mvhd", &[mvhd]), &bx(b"udta", &[])]),
    ]
    .concat()
}

fn probe(bytes: &[u8]) -> Option<EmbeddedTagFacts> {
    mp4_album_probe::read(&Bytes(bytes))
}

#[test]
fn the_files_own_length_is_read_from_its_movie_header() {
    // Version 0: times, timescale and duration of four bytes each. 44,100 units a second, 9,481,500 units.
    let v0 = [
        vec![0; 4],
        vec![0; 8],
        be32(44_100),
        be32(9_481_500),
        vec![0; 80],
    ]
    .concat();
    assert_eq!(
        Some(215_000),
        probe(&timed(&v0)).and_then(|f| f.duration_ms)
    );
    // Version 1: times and duration of eight bytes; five hours at a fine timescale must not overflow.
    let v1 = [
        vec![1, 0, 0, 0],
        vec![0; 16],
        be32(96_000),
        be32(0),
        be32(5 * 3600 * 96_000),
        vec![0; 80],
    ]
    .concat();
    assert_eq!(
        Some(5 * 3600 * 1000),
        probe(&timed(&v1)).and_then(|f| f.duration_ms)
    );
}

#[test]
fn a_header_that_gives_no_length_leaves_it_unknown() {
    let zero_timescale = vec![0u8; 100];
    let unknown = [
        vec![0; 4],
        vec![0; 8],
        be32(1000),
        be32(0xFFFF_FFFF),
        vec![0; 80],
    ]
    .concat();
    let absurd = [
        vec![0; 4],
        vec![0; 8],
        be32(1),
        be32(40 * 24 * 3600),
        vec![0; 80],
    ]
    .concat();
    for mvhd in [zero_timescale, unknown, absurd] {
        let facts = probe(&timed(&mvhd));
        assert_eq!(None, facts.as_ref().and_then(|f| f.duration_ms));
        assert_eq!(
            Some(EmbeddedTagFacts::default()),
            facts,
            "the album answer is unaffected"
        );
    }
    // No movie header at all.
    let no_header = [ftyp(), bx(b"moov", &[&bx(b"udta", &[])])].concat();
    assert_eq!(None, probe(&no_header).and_then(|f| f.duration_ms));
}

#[test]
fn a_movie_header_that_cannot_be_followed_costs_only_the_length() {
    // A header cut short: the album the file names is still answered, as before lengths were read.
    let ilst = bx(b"ilst", &[&bx(b"\xA9alb", &[&data("Blue")])]);
    let meta = bx(b"meta", &[&[0; 4], &hdlr(), &ilst]);
    let cut = [
        ftyp(),
        bx(b"moov", &[&bx(b"mvhd", &[&[0; 6]]), &bx(b"udta", &[&meta])]),
    ]
    .concat();
    assert_eq!(
        Some(EmbeddedTagFacts::album_only(Some("Blue".to_string()))),
        probe(&cut)
    );
}

#[test]
fn an_album_the_file_names_is_read() {
    let f = file(&[
        &bx(b"\xA9nam", &[&data("Song")]),
        &bx(b"\xA9alb", &[&data(" Abbey Road ")]),
    ]);
    let facts = probe(&f).expect("facts");
    assert_eq!(Some("Abbey Road".to_string()), facts.album);
}

#[test]
fn a_well_formed_file_without_an_album_names_none() {
    let facts = probe(&file(&[&bx(b"\xA9nam", &[&data("Song")])])).expect("facts");
    assert_eq!(None, facts.album);
    let blank = probe(&file(&[&bx(b"\xA9alb", &[&data("  ")])])).expect("facts");
    assert_eq!(None, blank.album);
}

#[test]
fn a_cover_is_skipped_unread() {
    let f = file(&[
        &bx(b"covr", &[&bx(b"data", &[&vec![0; 1 << 20]])]),
        &bx(b"\xA9alb", &[&data("Help!")]),
    ]);
    let source = Counting {
        inner: Bytes(&f),
        read: Cell::new(0),
    };
    assert_eq!(
        Some("Help!".to_string()),
        mp4_album_probe::read(&source).and_then(|f| f.album)
    );
    assert!(source.read.get() < 1024, "read {} bytes", source.read.get());
}

#[test]
fn quick_time_meta_and_a_moov_after_the_media_are_followed() {
    let qt = file_with(&[&bx(b"\xA9alb", &[&data("Let It Be")])], false, &[]);
    assert_eq!(
        Some("Let It Be".to_string()),
        probe(&qt).and_then(|f| f.album)
    );
    let after_media = file_with(
        &[&bx(b"\xA9alb", &[&data("Revolver")])],
        true,
        &bx(b"mdat", &[&[0; 4096]]),
    );
    assert_eq!(
        Some("Revolver".to_string()),
        probe(&after_media).and_then(|f| f.album)
    );
}

#[test]
fn utf16_albums_are_read() {
    let utf16 = bx(b"data", &[&[0, 0, 0, 2, 0, 0, 0, 0], &[0, b'O', 0, b'K']]);
    assert_eq!(
        Some("OK".to_string()),
        probe(&file(&[&bx(b"\xA9alb", &[&utf16])])).and_then(|f| f.album)
    );
}

#[test]
fn what_cannot_be_followed_is_unknown_not_albumless() {
    let whole = file(&[&bx(b"\xA9alb", &[&data("Abbey Road")])]);
    // Truncated inside moov: its declared size runs past the file.
    assert_eq!(None, probe(&whole[..whole.len() - 10]));
    // Not MP4 at all.
    assert_eq!(None, probe(b"ID3\x04\0\0\0\0\0\0"));
    // No moov: nothing to say about the file.
    assert_eq!(None, probe(&[ftyp(), bx(b"mdat", &[&[0; 16]])].concat()));
}

fn large_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let size = 16 + body.len() as i64;
    [&[0u8, 0, 0, 1][..], kind, &size.to_be_bytes(), body].concat()
}

#[test]
fn large_sizes_zero_sizes_and_the_udta_terminator_are_followed() {
    let ilst = bx(b"ilst", &[&bx(b"\xA9alb", &[&data("Abbey Road")])]);
    let meta = bx(b"meta", &[&[0; 4], &hdlr(), &ilst]);
    // A 64-bit size, a terminator after meta, and a last box sized 0 ("to its parent's end").
    let udta = bx(b"udta", &[&meta, &[0; 4]]);
    let zero_sized: &[u8] = &[0, 0, 0, 0, b'f', b'r', b'e', b'e'];
    let moov = bx(
        b"moov",
        &[&large_box(b"mvhd", &[0; 100]), &udta, zero_sized],
    );
    assert_eq!(
        Some("Abbey Road".to_string()),
        probe(&[ftyp(), moov].concat()).and_then(|f| f.album)
    );
}

#[test]
fn a_file_the_editor_refuses_still_gives_its_lyrics_and_ids() {
    // QuickTime ends `udta` with four zero bytes, and writes sizes of 64 bits and of 0. Such a tree
    // does not write back byte for byte, so it is not edited, but readers still get lyrics and ids.
    let freeform = bx(
        b"----",
        &[
            &bx(b"mean", &[&[0; 4], b"com.apple.iTunes"]),
            &bx(b"name", &[&[0; 4], b"MusicBrainz Track Id"]),
            &data("402be970-8836-49cf-8ae6-94855c9cc646"),
        ],
    );
    let ilst = bx(
        b"ilst",
        &[
            &bx(b"\xA9lyr", &[&data("First line\nSecond line")]),
            &freeform,
        ],
    );
    let meta = bx(b"meta", &[&[0; 4], &hdlr(), &ilst]);
    let mvhd = bx(b"mvhd", &[&[0; 100]]);
    let zero_sized: &[u8] = &[0, 0, 0, 0, b'f', b'r', b'e', b'e'];
    let shapes = [
        (
            "the udta terminator",
            bx(b"moov", &[&mvhd, &bx(b"udta", &[&meta, &[0; 4]])]),
        ),
        (
            "a 64-bit size",
            bx(
                b"moov",
                &[&large_box(b"mvhd", &[0; 100]), &bx(b"udta", &[&meta])],
            ),
        ),
        (
            "a last box sized 0",
            bx(b"moov", &[&mvhd, &bx(b"udta", &[&meta]), zero_sized]),
        ),
    ];
    for (shape, moov) in shapes {
        let f = [ftyp(), moov].concat();
        assert_eq!(
            Some("First line\nSecond line".to_string()),
            embedded_lyrics::read_inner(&Bytes(&f)).map(|l| l.text()),
            "{shape}"
        );
        assert_eq!(
            Some(vec![(
                "MusicBrainz Track Id".to_string(),
                "402be970-8836-49cf-8ae6-94855c9cc646".to_string()
            )]),
            mp4_tag_codec::identity_comments(&Bytes(&f)),
            "{shape}"
        );
        // The editor still stays away from it.
        assert_eq!(
            Some(TagRefusal::Mp4MalformedAtoms),
            mp4_tag_codec::read(&Bytes(&f)).refusal,
            "{shape}"
        );
    }
    // Bytes after the last box that are not that terminator are a broken file, for readers too.
    let broken = [
        ftyp(),
        bx(b"moov", &[&mvhd, &bx(b"udta", &[&meta, &[0, 0, 1, 0]])]),
    ]
    .concat();
    assert_eq!(None, embedded_lyrics::read_inner(&Bytes(&broken)));
}

#[test]
fn the_first_non_blank_data_and_every_meta_are_consulted() {
    let two_data = file(&[&bx(b"\xA9alb", &[&data("First"), &data("Second")])]);
    assert_eq!(
        Some("First".to_string()),
        probe(&two_data).and_then(|f| f.album)
    );
    let blank_first = file(&[&bx(b"\xA9alb", &[&data(" "), &data("Second")])]);
    assert_eq!(
        Some("Second".to_string()),
        probe(&blank_first).and_then(|f| f.album)
    );
    // udta/meta's ilst names no album, moov/meta's does: the album is found.
    let udta_meta = bx(
        b"udta",
        &[&bx(
            b"meta",
            &[
                &[0; 4],
                &hdlr(),
                &bx(b"ilst", &[&bx(b"\xA9nam", &[&data("Song")])]),
            ],
        )],
    );
    let moov_meta = bx(
        b"meta",
        &[
            &[0; 4],
            &hdlr(),
            &bx(b"ilst", &[&bx(b"\xA9alb", &[&data("Help!")])]),
        ],
    );
    let f = [ftyp(), bx(b"moov", &[&udta_meta, &moov_meta])].concat();
    assert_eq!(Some("Help!".to_string()), probe(&f).and_then(|f| f.album));
}

#[test]
fn a3gpp_album_box_names_the_album() {
    let albm = bx(b"albm", &[&[0; 4], &[0x15, 0xC7], b"Revolver", &[0]]);
    let f = [ftyp(), bx(b"moov", &[&bx(b"udta", &[&albm])])].concat();
    assert_eq!(
        Some("Revolver".to_string()),
        probe(&f).and_then(|f| f.album)
    );
}

#[test]
fn the_facts_reader_answers_for_mp4() {
    let f = file(&[&bx(b"\xA9alb", &[&data("Abbey Road")])]);
    assert_eq!(
        Some("Abbey Road".to_string()),
        tag_facts::embedded(&Bytes(&f)).album
    );
}
