// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Mp4TagCodecTest.kt
//
// Only the read path is ported. Tests that plan or write are left out; tests that read before
// they write keep their read assertions only.

#[path = "mp4_support/mod.rs"]
mod support;

use lj_tags::checksums::Crc32;
use lj_tags::mp4_tag_codec as codec;
use lj_tags::pictures::ImageProbe;
use lj_tags::tag_codec::HEAD_BYTES;
use lj_tags::tag_io::Bytes;
use lj_tags::{CoverInfo, TagFormat, TagRefusal};
use support::test_images::{jpeg, png};
use support::{
    be32, container, covers, data, file, find, freeform, leaf, pair, put_be32, samples, text, Opts,
};

fn items() -> Vec<Vec<u8>> {
    vec![
        text(b"\xA9nam", "Song"),
        text(b"\xA9ART", "A; B"),
        pair(b"trkn", 3, 12, 8),
        pair(b"disk", 1, 2, 6),
        freeform("ARTISTS", &["A", "B"]),
        freeform("MusicBrainz Track Id", &["abc"]),
        covers(&[(13, jpeg(4, 4)), (14, png(2, 2))]),
    ]
}

fn default_file() -> Vec<u8> {
    file(Some(&items()), &Opts::default())
}

#[test]
fn recognizes_ftyp() {
    assert!(codec::recognizes(&default_file()[..HEAD_BYTES as usize]));
    assert!(!codec::recognizes(
        &[b"fLaC".to_vec(), vec![0; 60]].concat()
    ));
}

#[test]
fn reads_text_numbers_cover_and_credited_artists() {
    let snapshot = codec::read(&Bytes(&default_file()));
    assert_eq!(TagFormat::Mp4, snapshot.format);
    assert_eq!(Some("Song".to_string()), snapshot.title);
    assert_eq!(Some(3), snapshot.track_number);
    assert_eq!(Some(12), snapshot.track_total);
    assert_eq!(Some(1), snapshot.disc_number);
    assert_eq!(Some(2), snapshot.disc_total);
    assert_eq!(vec!["A".to_string(), "B".to_string()], snapshot.artists);
    assert_eq!(
        Some(CoverInfo::of(&jpeg(4, 4), ImageProbe::JPEG)),
        snapshot.cover
    );
    assert_eq!(
        Some(CoverInfo::of(&png(2, 2), ImageProbe::PNG)),
        snapshot.next_cover
    );
    assert_eq!(1, snapshot.other_pictures);
}

#[test]
fn a_multi_artist_edit_saves_over_an_artists_item_that_credits_nobody() {
    // Read half only: the edit and its check are write path.
    for nobody in ["", " ; "] {
        let o = Opts {
            free_after_ilst: 2000,
            ..Opts::default()
        };
        let f = file(
            Some(&[text(b"\xA9ART", "X"), freeform("ARTISTS", &[nobody])]),
            &o,
        );
        assert_eq!(Vec::<String>::new(), codec::read(&Bytes(&f)).artists);
    }
}

#[test]
fn a_text_genre_replaces_the_numeric_one() {
    // Read half only: the genre edit is write path.
    let o = Opts {
        free_after_ilst: 500,
        ..Opts::default()
    };
    let f = file(Some(&[container(b"gnre", &[data(0, &[0, 18])])]), &o);
    assert_eq!(Some("Rock".to_string()), codec::read(&Bytes(&f)).genre);
}

#[test]
fn fragmented_files_are_refused() {
    let f = [default_file(), leaf(b"moof", &[0; 16])].concat();
    assert_eq!(
        Some(TagRefusal::Mp4Fragmented),
        codec::read(&Bytes(&f)).refusal
    );
}

#[test]
fn protected_files_are_refused() {
    let o = Opts {
        sample_entry: *b"drms",
        ..Opts::default()
    };
    let f = file(Some(&items()), &o);
    assert_eq!(
        Some(TagRefusal::Mp4DrmProtected),
        codec::read(&Bytes(&f)).refusal
    );
}

#[test]
fn unknown_offset_boxes_are_refused() {
    let o = Opts {
        extra_stbl: leaf(b"saio", &[0; 12]),
        ..Opts::default()
    };
    let f = file(Some(&items()), &o);
    assert_eq!(
        Some(TagRefusal::Mp4UnknownOffsetBox),
        codec::read(&Bytes(&f)).refusal
    );
}

#[test]
fn a_sample_entry_with_a_huge_size_is_refused_without_crashing() {
    let mut f = default_file();
    let entry = find(&f, b"mp4a").expect("mp4a");
    put_be32(&mut f, entry - 8, 2); // two sample entries...
    put_be32(&mut f, entry - 4, 0x8000_0000); // ...the first claiming 2 GiB
    assert_eq!(
        Some(TagRefusal::Mp4MalformedAtoms),
        codec::read(&Bytes(&f)).refusal
    );
}

#[test]
fn sample_entries_that_do_not_tile_their_box_are_refused() {
    // A second, unreadable entry could be the "enca" that marks the file protected.
    let mut f = default_file();
    let entry = find(&f, b"mp4a").expect("mp4a");
    put_be32(&mut f, entry - 8, 2); // two entries claimed, one present
    assert_eq!(
        Some(TagRefusal::Mp4MalformedAtoms),
        codec::read(&Bytes(&f)).refusal
    );
    put_be32(&mut f, entry - 8, 65); // more entries than are ever looked at
    assert_eq!(
        Some(TagRefusal::Mp4MalformedAtoms),
        codec::read(&Bytes(&f)).refusal
    );
}

#[test]
fn a_compressed_moov_is_refused() {
    // cmov hides every chunk offset inside zlib data: none of them could be moved.
    let cmov = container(b"cmov", &[leaf(b"dcom", b"zlib"), leaf(b"cmvd", &[0; 12])]);
    let f = [
        support::ftyp(),
        container(b"moov", &[cmov]),
        leaf(b"mdat", &samples()),
    ]
    .concat();
    assert_eq!(
        Some(TagRefusal::Mp4UnknownOffsetBox),
        codec::read(&Bytes(&f)).refusal
    );
}

#[test]
fn a_top_level_meta_is_refused() {
    let meta = leaf(b"meta", &[vec![0; 4], leaf(b"iloc", &[0; 16])].concat());
    let o = Opts {
        free_after_ilst: 2000,
        ..Opts::default()
    };
    let f = [file(Some(&items()), &o), meta].concat();
    assert_eq!(
        Some(TagRefusal::Mp4UnknownOffsetBox),
        codec::read(&Bytes(&f)).refusal
    );
}

#[test]
fn images_in_a_second_covr_item_are_counted_and_promoted() {
    // Read half only: the cover remove and replace edits are write path.
    let j = jpeg(4, 4);
    let p = png(2, 2);
    let o = Opts {
        free_after_ilst: 2000,
        ..Opts::default()
    };
    let f = file(
        Some(&[
            text(b"\xA9nam", "Song"),
            covers(&[(13, j.clone())]),
            covers(&[(14, p.clone())]),
        ]),
        &o,
    );
    let snapshot = codec::read(&Bytes(&f));
    assert_eq!(
        Some(CoverInfo::of(&p, ImageProbe::PNG)),
        snapshot.next_cover
    );
    assert_eq!(1, snapshot.other_pictures);
    let mut expected = vec![Crc32::of(&j), Crc32::of(&p)];
    expected.sort_unstable();
    assert_eq!(expected, snapshot.pictures);
}

#[test]
fn restating_lyrics_stored_with_surrounding_whitespace_writes_nothing() {
    // Read half only: the no-change plan is write path.
    let o = Opts {
        free_after_ilst: 500,
        ..Opts::default()
    };
    let f = file(Some(&[text(b"\xA9lyr", "\n  la la  \n")]), &o);
    assert_eq!(Some("la la".to_string()), codec::read(&Bytes(&f)).lyrics);
}

#[test]
fn a_quick_time_keys_meta_is_not_mistaken_for_the_tags() {
    // Read half only: the title edit and the check of the written tree are write path.
    let keys_meta = leaf(
        b"meta",
        &[
            leaf(b"hdlr", &[&[0u8; 8][..], b"mdta", &[0; 13]].concat()),
            leaf(
                b"keys",
                &[
                    vec![0; 4],
                    be32(1),
                    leaf(b"mdta", b"com.apple.quicktime.title"),
                ]
                .concat(),
            ),
            container(b"ilst", &[container(&[0, 0, 0, 1], &[data(1, b"Keyed")])]),
        ]
        .concat(),
    );
    let ftyp = support::ftyp();
    let moov = |mdat: i64| {
        container(
            b"moov",
            &[
                leaf(b"mvhd", &[0; 100]),
                support::trak(&[mdat + 8, mdat + 1008], &Opts::default()),
                keys_meta.clone(),
            ],
        )
    };
    let at = (ftyp.len() + moov(0).len()) as i64;
    let f = [ftyp, moov(at), leaf(b"mdat", &samples())].concat();
    assert_eq!(None, codec::read(&Bytes(&f)).title);
}
