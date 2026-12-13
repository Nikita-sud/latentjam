// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: VorbisCommentsTest.kt

#[path = "xiph_support/mod.rs"]
mod support;

use lj_tags::vorbis_comments::{read_fields, VorbisComments, VorbisEntry};
use support::{encode_comments, entries};

#[test]
fn block_round_trips_byte_exactly_even_with_invalid_utf8() {
    let mut odd_raw = b"COMMENT=".to_vec();
    odd_raw.extend_from_slice(&[0xFF, 0xFE, 0x41]);
    let mut list = entries(&[("TITLE", "Заголовок")]);
    list.push(VorbisEntry::new(odd_raw));
    let encoded = encode_comments("vendor ✓".as_bytes(), &list);
    let mut input = vec![9u8, 9];
    input.extend_from_slice(&encoded);
    let (decoded, end) = VorbisComments::decode(&input, 2).expect("a block");
    assert_eq!(encoded.len() + 2, end);
    assert_eq!(encoded, encode_comments(&decoded.vendor, &decoded.entries));
    assert_eq!("Заголовок", decoded.entries[0].value());
}

#[test]
fn decode_rejects_truncated_and_malformed_blocks() {
    let encoded = encode_comments(b"v", &entries(&[("TITLE", "x")]));
    assert_eq!(
        None,
        VorbisComments::decode(&encoded[..encoded.len() - 1], 0)
    );
    let no_equals = encode_comments(b"v", &[VorbisEntry::new(b"TITLE".to_vec())]);
    assert_eq!(None, VorbisComments::decode(&no_equals, 0));
}

#[test]
fn read_maps_fields_aliases_and_embedded_totals() {
    let values = read_fields(&entries(&[
        ("title", "Song"),
        ("ARTIST", "A"),
        ("ARTIST", "B"),
        ("ALBUM ARTIST", "Various"),
        ("GENRE", "Rock"),
        ("GENRE", "Pop"),
        ("YEAR", "1999"),
        ("TRACKNUMBER", "3/12"),
        ("DISCNUMBER", "1"),
        ("TOTALDISCS", "2"),
        ("UNSYNCEDLYRICS", "  words \n"),
        ("ARTISTS", "A"),
        ("ARTISTS", "B"),
    ]));
    assert_eq!(Some("Song".to_string()), values.title);
    assert_eq!(Some("A; B".to_string()), values.artist);
    assert_eq!(Some("Various".to_string()), values.album_artist);
    assert_eq!(Some("Rock; Pop".to_string()), values.genre);
    assert_eq!(Some("1999".to_string()), values.year);
    assert_eq!(Some(3), values.track_number);
    assert_eq!(Some(12), values.track_total);
    assert_eq!(Some(1), values.disc_number);
    assert_eq!(Some(2), values.disc_total);
    assert_eq!(Some("words".to_string()), values.lyrics);
    assert_eq!(vec!["A".to_string(), "B".to_string()], values.artists);
}

// Read part only: the apply step that follows in Kotlin is write path.
#[test]
fn an_artists_field_that_credits_nobody_is_left_as_it_is() {
    // The snapshot reads such a list as empty.
    for nobody in ["", ";", " ; "] {
        let before = entries(&[("ARTIST", "X"), ("ARTISTS", nobody)]);
        assert_eq!(Vec::<String>::new(), read_fields(&before).artists);
    }
}

// Read part only: the apply steps that follow in Kotlin are write path.
#[test]
fn lyrics_under_the_spaced_name_are_the_lyrics_the_editor_owns() {
    // foobar2000 names the field "UNSYNCED LYRICS"; the player reads it, so the editor must too.
    let before = entries(&[
        ("TITLE", "t"),
        ("UNSYNCED LYRICS", "old words"),
        ("ALBUM", "a"),
    ]);
    assert_eq!(Some("old words".to_string()), read_fields(&before).lyrics);
}
