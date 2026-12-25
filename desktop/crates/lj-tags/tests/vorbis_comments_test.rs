// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: VorbisCommentsTest.kt

#[path = "xiph_support/mod.rs"]
mod support;

use lj_tags::embedded_lyrics;
use lj_tags::tag_model::TagEdits;
use lj_tags::vorbis_comments::{
    apply_fields, read_fields, read_first_values, VorbisComments, VorbisEntry, MANAGED,
};
use support::entries;

fn keys(list: &[VorbisEntry]) -> Vec<String> {
    list.iter()
        .map(|e| String::from_utf8_lossy(&e.raw).into_owned())
        .collect()
}

fn strs(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn s(text: &str) -> Option<String> {
    Some(text.to_string())
}

fn edits(f: impl FnOnce(&mut TagEdits)) -> TagEdits {
    let mut e = TagEdits::default();
    f(&mut e);
    e
}

fn comments_lyrics(list: &[VorbisEntry]) -> Option<String> {
    let pairs: Vec<(String, String)> = list.iter().map(|e| (e.key(), e.value())).collect();
    embedded_lyrics::from_comments(Some(&pairs)).map(|l| l.text())
}

#[test]
fn block_round_trips_byte_exactly_even_with_invalid_utf8() {
    let mut odd_raw = b"COMMENT=".to_vec();
    odd_raw.extend_from_slice(&[0xFF, 0xFE, 0x41]);
    let mut list = entries(&[("TITLE", "Заголовок")]);
    list.push(VorbisEntry::new(odd_raw));
    let block = VorbisComments {
        vendor: "vendor ✓".as_bytes().to_vec(),
        entries: list,
    };
    let encoded = block.encode();
    let mut input = vec![9u8, 9];
    input.extend_from_slice(&encoded);
    let (decoded, end) = VorbisComments::decode(&input, 2).expect("a block");
    assert_eq!(encoded.len() + 2, end);
    assert_eq!(encoded, decoded.encode());
    assert_eq!("Заголовок", decoded.entries[0].value());
}

#[test]
fn decode_rejects_truncated_and_malformed_blocks() {
    let encoded = VorbisComments {
        vendor: b"v".to_vec(),
        entries: entries(&[("TITLE", "x")]),
    }
    .encode();
    assert_eq!(
        None,
        VorbisComments::decode(&encoded[..encoded.len() - 1], 0)
    );
    let no_equals = VorbisComments {
        vendor: b"v".to_vec(),
        entries: vec![VorbisEntry::new(b"TITLE".to_vec())],
    }
    .encode();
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
    assert_eq!(s("Song"), values.title);
    assert_eq!(s("A; B"), values.artist);
    assert_eq!(s("Various"), values.album_artist);
    assert_eq!(s("Rock; Pop"), values.genre);
    assert_eq!(s("1999"), values.year);
    assert_eq!(Some(3), values.track_number);
    assert_eq!(Some(12), values.track_total);
    assert_eq!(Some(1), values.disc_number);
    assert_eq!(Some(2), values.disc_total);
    assert_eq!(s("words"), values.lyrics);
    assert_eq!(strs(&["A", "B"]), values.artists);
}

#[test]
fn apply_sets_removes_and_keeps_position_and_unmanaged_entries() {
    let before = entries(&[
        ("TITLE", "Old"),
        ("REPLAYGAIN_TRACK_GAIN", "-6.2 dB"),
        ("ALBUM", "Rec"),
    ]);
    let after = apply_fields(
        &before,
        &edits(|e| {
            e.title = s("New");
            e.album = s("");
            e.genre = s("Jazz");
        }),
    );
    assert_eq!(
        strs(&["TITLE=New", "REPLAYGAIN_TRACK_GAIN=-6.2 dB", "GENRE=Jazz"]),
        keys(&after)
    );
    assert_eq!(before[1].raw, after[1].raw);
}

#[test]
fn apply_collapses_aliases_into_the_canonical_field() {
    let before = entries(&[
        ("ALBUM ARTIST", "x"),
        ("ALBUMARTIST", "y"),
        ("TOTALTRACKS", "9"),
    ]);
    let after = apply_fields(
        &before,
        &edits(|e| {
            e.album_artist = s("Various");
            e.track_total = s("10");
        }),
    );
    assert_eq!(
        strs(&["ALBUMARTIST=Various", "TRACKTOTAL=10"]),
        keys(&after)
    );
}

#[test]
fn a_genre_with_several_entries_keeps_one_entry_per_value_when_edited() {
    let before = entries(&[
        ("ARTIST", "A"),
        ("ARTIST", "B"),
        ("GENRE", "Rock"),
        ("GENRE", "Pop"),
        ("TITLE", "t"),
    ]);
    let after = apply_fields(
        &before,
        &edits(|e| {
            e.artist = s("A; C");
            e.genre = s("Rock; Pop; Indie");
        }),
    );
    // The artist is one text again: Android's library would show only one of several entries.
    assert_eq!(
        strs(&[
            "ARTIST=A; C",
            "GENRE=Rock",
            "GENRE=Pop",
            "GENRE=Indie",
            "TITLE=t"
        ]),
        keys(&after)
    );
    assert_eq!(s("A; C"), read_fields(&after).artist);
    assert_eq!(s("Rock; Pop; Indie"), read_fields(&after).genre);
    // One genre replaces them all, and a genre that held one entry is written as typed.
    assert_eq!(
        strs(&["ARTIST=A", "ARTIST=B", "GENRE=Jazz", "TITLE=t"]),
        keys(&apply_fields(&before, &edits(|e| e.genre = s("Jazz"))))
    );
    let single = apply_fields(
        &entries(&[("GENRE", "Rock")]),
        &edits(|e| e.genre = s("Rock; Pop")),
    );
    assert_eq!(strs(&["GENRE=Rock; Pop"]), keys(&single));
}

#[test]
fn genre_and_artist_are_written_exactly_as_typed() {
    let after = apply_fields(
        &entries(&[("GENRE", "a"), ("GENRE", "b")]),
        &edits(|e| e.genre = s("Rock;Pop")),
    );
    assert_eq!(strs(&["GENRE=Rock;Pop"]), keys(&after));
    assert_eq!(s("Rock;Pop"), read_fields(&after).genre);
}

#[test]
fn credited_artists_are_rewritten_only_when_the_file_has_them() {
    let with = entries(&[("ARTIST", "A; B"), ("ARTISTS", "A"), ("ARTISTS", "B")]);
    assert_eq!(
        strs(&["ARTIST=X; Y", "ARTISTS=X", "ARTISTS=Y"]),
        keys(&apply_fields(&with, &edits(|e| e.artist = s("X; Y"))))
    );
    assert_eq!(
        strs(&["ARTIST=Solo"]),
        keys(&apply_fields(&with, &edits(|e| e.artist = s("Solo"))))
    );
    let without = entries(&[("ARTIST", "A")]);
    assert_eq!(
        strs(&["ARTIST=X; Y"]),
        keys(&apply_fields(&without, &edits(|e| e.artist = s("X; Y"))))
    );
}

#[test]
fn an_artists_field_that_credits_nobody_is_left_as_it_is() {
    // The snapshot reads such a list as empty, and the verifier expects it to stay empty.
    for nobody in ["", ";", " ; "] {
        let before = entries(&[("ARTIST", "X"), ("ARTISTS", nobody)]);
        assert_eq!(Vec::<String>::new(), read_fields(&before).artists);
        let after = apply_fields(&before, &edits(|e| e.artist = s("A; B")));
        assert_eq!(
            vec!["ARTIST=A; B".to_string(), format!("ARTISTS={nobody}")],
            keys(&after)
        );
        assert_eq!(Vec::<String>::new(), read_fields(&after).artists);
    }
}

#[test]
fn lyrics_under_the_spaced_name_are_the_lyrics_the_editor_owns() {
    // foobar2000 names the field "UNSYNCED LYRICS"; the player reads it, so the editor must too.
    let before = entries(&[
        ("TITLE", "t"),
        ("UNSYNCED LYRICS", "old words"),
        ("ALBUM", "a"),
    ]);
    assert_eq!(s("old words"), read_fields(&before).lyrics);
    let after = apply_fields(&before, &edits(|e| e.lyrics = s("new words")));
    assert_eq!(
        strs(&["TITLE=t", "LYRICS=new words", "ALBUM=a"]),
        keys(&after)
    );
    assert_eq!(s("new words"), comments_lyrics(&after));
    let removed = apply_fields(&before, &edits(|e| e.lyrics = s("")));
    assert_eq!(strs(&["TITLE=t", "ALBUM=a"]), keys(&removed));
    assert_eq!(None, comments_lyrics(&removed));
}

#[test]
fn number_edit_keeps_a_total_that_was_embedded_in_the_pair() {
    let after = apply_fields(
        &entries(&[("TRACKNUMBER", "3/12")]),
        &edits(|e| e.track_number = s("4")),
    );
    assert_eq!(strs(&["TRACKNUMBER=4", "TRACKTOTAL=12"]), keys(&after));
}

#[test]
fn total_edit_splits_an_embedded_pair() {
    let after = apply_fields(
        &entries(&[("TRACKNUMBER", "3/12")]),
        &edits(|e| e.track_total = s("10")),
    );
    assert_eq!(strs(&["TRACKNUMBER=3", "TRACKTOTAL=10"]), keys(&after));
    let read = read_fields(&after);
    assert_eq!(Some(3), read.track_number);
    assert_eq!(Some(10), read.track_total);
}

/// The number of a side of a record is no number to a reader, but it is the listener's: a change
/// of the total beside it leaves it.
#[test]
fn a_total_edit_keeps_the_text_that_stands_for_the_number() {
    let track = |raw: &str, f: fn(&mut TagEdits)| {
        keys(&apply_fields(&entries(&[("TRACKNUMBER", raw)]), &edits(f)))
    };
    let cleared: fn(&mut TagEdits) = |e| e.track_total = s("");
    let changed: fn(&mut TagEdits) = |e| e.track_total = s("14");
    assert_eq!(strs(&["TRACKNUMBER=A1"]), track("A1/12", cleared));
    assert_eq!(
        strs(&["TRACKNUMBER=A1", "TRACKTOTAL=14"]),
        track("A1/12", changed)
    );
    assert_eq!(strs(&["TRACKTOTAL=14"]), track(" /12", changed));
    assert_eq!(
        strs(&["TRACKNUMBER=5", "TRACKTOTAL=12"]),
        track("A1/12", |e| e.track_number = s("5"))
    );
}

/// An empty or a zero total is none: the one inside the number is what is read, and stays.
#[test]
fn a_number_edit_keeps_the_embedded_total_beside_an_empty_total_field() {
    for (name, none) in [("TRACKTOTAL", ""), ("TRACKTOTAL", "0"), ("TOTALTRACKS", "")] {
        let before = entries(&[("TRACKNUMBER", "3/12"), (name, none)]);
        assert_eq!(Some(12), read_fields(&before).track_total);
        let after = apply_fields(&before, &edits(|e| e.track_number = s("4")));
        let read = read_fields(&after);
        assert_eq!((Some(4), Some(12)), (read.track_number, read.track_total));
        let same = apply_fields(&before, &edits(|e| e.track_total = s("12")));
        assert_eq!(keys(&before), keys(&same));
    }
}

#[test]
fn restating_a_value_keeps_the_original_entry() {
    let before = entries(&[("title", "Song"), ("ALBUM", "Rec")]);
    let after = apply_fields(&before, &edits(|e| e.title = s("Song")));
    assert_eq!(before[0].raw, after[0].raw);
    assert_eq!(keys(&before), keys(&after));
}

#[test]
fn restating_what_a_field_reads_as_keeps_every_entry() {
    let before = entries(&[
        ("ARTIST", "A"),
        ("TITLE", "t"),
        ("ARTIST", "B"),
        ("ARTISTS", "A"),
        ("ARTISTS", "B"),
        ("GENRE", "Rock"),
        ("GENRE", "Pop"),
        ("LYRICS", "  la la \n"),
        ("TRACKNUMBER", "03"),
        ("TRACKTOTAL", "09"),
        ("DISCNUMBER", "1/02"),
    ]);
    let after = apply_fields(
        &before,
        &edits(|e| {
            e.artist = s("A; B");
            e.genre = s("Rock; Pop");
            e.lyrics = s("la la");
            e.track_number = s("3");
            e.track_total = s("9");
            e.disc_total = s("2");
        }),
    );
    assert_eq!(keys(&before), keys(&after));
    // A real change still collapses the values into one.
    let changed: Vec<String> = keys(&apply_fields(&before, &edits(|e| e.artist = s("C"))))
        .into_iter()
        .filter(|k| k.starts_with("ARTIST=") || k.starts_with("TITLE"))
        .collect();
    assert_eq!(strs(&["ARTIST=C", "TITLE=t"]), changed);
}

#[test]
fn long_non_latin_lyrics_round_trip() {
    let lyrics = "Ночь, улица, фонарь, аптека. 夜の街を歩く。\n"
        .repeat(400)
        .trim()
        .to_string();
    let after = apply_fields(&[], &edits(|e| e.lyrics = Some(lyrics.clone())));
    let block = VorbisComments {
        vendor: b"v".to_vec(),
        entries: after,
    }
    .encode();
    let (decoded, _) = VorbisComments::decode(&block, 0).expect("a block");
    assert_eq!(Some(lyrics), read_fields(&decoded.entries).lyrics);
}

#[test]
fn managed_keys_cover_every_written_field() {
    let written = apply_fields(
        &[],
        &edits(|e| {
            e.title = s("t");
            e.artist = s("a");
            e.album = s("b");
            e.album_artist = s("c");
            e.genre = s("g");
            e.year = s("1");
            e.track_number = s("1");
            e.track_total = s("2");
            e.disc_number = s("1");
            e.disc_total = s("2");
            e.lyrics = s("l");
        }),
    );
    let unmanaged: Vec<String> = written
        .iter()
        .map(VorbisEntry::key)
        .filter(|k| !MANAGED.contains(&k.as_str()))
        .collect();
    assert_eq!(Vec::<String>::new(), unmanaged);
}

#[test]
fn several_album_artists_are_all_read_and_none_is_lost_by_an_edit() {
    let before = entries(&[("ALBUMARTIST", "A"), ("TITLE", "t"), ("ALBUMARTIST", "B")]);
    assert_eq!(s("A; B"), read_fields(&before).album_artist);
    let same = apply_fields(&before, &edits(|e| e.album_artist = s("A; B")));
    assert_eq!(keys(&before), keys(&same));
    let after = apply_fields(&before, &edits(|e| e.album_artist = s("A; C")));
    assert_eq!(strs(&["ALBUMARTIST=A; C", "TITLE=t"]), keys(&after));
    assert_eq!(s("A; C"), read_fields(&after).album_artist);
    let removed = apply_fields(&before, &edits(|e| e.album_artist = s("")));
    assert_eq!(strs(&["TITLE=t"]), keys(&removed));
}

#[test]
fn an_album_artist_under_two_names_is_read_once() {
    let same = entries(&[("ALBUM ARTIST", "X"), ("ALBUMARTIST", "X")]);
    assert_eq!(s("X"), read_fields(&same).album_artist);
    let kept = apply_fields(&same, &edits(|e| e.album_artist = s("X")));
    assert_eq!(keys(&same), keys(&kept));
    // Where the names disagree the one that is shown is written, and the other goes.
    let apart = entries(&[
        ("ALBUM ARTIST", "Y"),
        ("ALBUMARTIST", "X"),
        ("ALBUMARTIST", "Z"),
    ]);
    assert_eq!(s("X; Z"), read_fields(&apart).album_artist);
    let written = apply_fields(&apart, &edits(|e| e.album_artist = s("X; Z")));
    assert_eq!(strs(&["ALBUMARTIST=X; Z"]), keys(&written));
    // An empty entry says nothing, so the next name is read.
    let empty = entries(&[
        ("ALBUMARTIST", ""),
        ("ALBUM ARTIST", "V"),
        ("ALBUM ARTIST", "W"),
    ]);
    assert_eq!(s("V; W"), read_fields(&empty).album_artist);
}

#[test]
fn the_library_takes_the_first_album_artist() {
    for (list, first) in [
        (&[("ALBUMARTIST", "A"), ("ALBUMARTIST", "B")][..], s("A")),
        (&[("ALBUM ARTIST", "Y"), ("ALBUMARTIST", "X")][..], s("X")),
        (&[("ALBUMARTIST", ""), ("ALBUM ARTIST", "V")][..], s("V")),
        (&[("TITLE", "t")][..], None),
    ] {
        assert_eq!(first, read_first_values(&entries(list)).album_artist);
    }
    // The other fields are the editor's.
    let list = entries(&[("ARTIST", "A"), ("ARTIST", "B"), ("GENRE", "Rock")]);
    assert_eq!(read_fields(&list), read_first_values(&list));
}
