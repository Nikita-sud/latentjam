// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TagModelTest.kt

use std::collections::HashSet;

use lj_tags::checksums::Crc32;
use lj_tags::id3_model::Id3Refusal;
use lj_tags::tag_model::{CoverEdit, TagEdits};
use lj_tags::{CoverInfo, TagFormat, TagRefusal, TagSnapshot};

fn s(value: &str) -> Option<String> {
    Some(value.to_string())
}

fn cover(mime: &str, size: i32, crc32: i64) -> CoverInfo {
    CoverInfo {
        mime: mime.to_string(),
        size,
        crc32,
    }
}

fn base() -> TagSnapshot {
    TagSnapshot {
        title: s("Old"),
        artist: s("Band"),
        album: s("Record"),
        album_artist: s("Band"),
        genre: s("Rock"),
        year: s("2001-05-03"),
        track_number: Some(3),
        track_total: Some(12),
        disc_number: Some(1),
        disc_total: Some(2),
        lyrics: s("la la"),
        cover: Some(cover("image/jpeg", 10, 99)),
        other_pictures: 1,
        pictures: vec![55, 99],
        artists: vec!["A".to_string(), "B".to_string()],
        ..TagSnapshot::new(TagFormat::Flac, "FLAC")
    }
}

fn year(value: &str) -> TagEdits {
    TagEdits {
        year: s(value),
        ..TagEdits::default()
    }
}

#[test]
fn empty_edits_are_empty() {
    assert!(TagEdits::default().is_empty());
}

#[test]
fn any_field_makes_edits_non_empty() {
    assert!(!TagEdits {
        album_artist: s("x"),
        ..TagEdits::default()
    }
    .is_empty());
    assert!(!TagEdits {
        disc_total: s(""),
        ..TagEdits::default()
    }
    .is_empty());
    assert!(!TagEdits {
        lyrics: s(""),
        ..TagEdits::default()
    }
    .is_empty());
    assert!(!TagEdits {
        cover: CoverEdit::Remove,
        ..TagEdits::default()
    }
    .is_empty());
}

#[test]
fn numbers_must_be_plain_positive_digits() {
    assert!(TagEdits {
        track_number: s("3"),
        track_total: s(""),
        disc_number: s("999"),
        ..TagEdits::default()
    }
    .numbers_are_valid());
    // Readers take nothing past 999 as a number, so writing it could never verify.
    assert!(!TagEdits {
        track_number: s("1000"),
        ..TagEdits::default()
    }
    .numbers_are_valid());
    assert!(!TagEdits {
        disc_total: s("9999"),
        ..TagEdits::default()
    }
    .numbers_are_valid());
    assert!(!TagEdits {
        track_number: s("0"),
        ..TagEdits::default()
    }
    .numbers_are_valid());
    assert!(!TagEdits {
        track_number: s("3/12"),
        ..TagEdits::default()
    }
    .numbers_are_valid());
    assert!(!TagEdits {
        disc_total: s("12345"),
        ..TagEdits::default()
    }
    .numbers_are_valid());
    assert!(!TagEdits {
        disc_number: s("a"),
        ..TagEdits::default()
    }
    .numbers_are_valid());
    assert!(!TagEdits {
        track_total: s(" 3"),
        ..TagEdits::default()
    }
    .numbers_are_valid());
}

#[test]
fn expected_after_applies_set_remove_and_keep() {
    let base = base();
    let after = base.expected_after(&TagEdits {
        title: s("New"),
        album: s(""),
        track_number: s("4"),
        lyrics: s(""),
        ..TagEdits::default()
    });
    assert_eq!(s("New"), after.title);
    assert_eq!(None, after.album);
    assert_eq!(Some(4), after.track_number);
    assert_eq!(Some(12), after.track_total);
    assert_eq!(None, after.lyrics);
    assert_eq!(s("Band"), after.artist);
    assert_eq!(s("2001-05-03"), after.year);
    assert_eq!(base.cover, after.cover);
    assert_eq!(1, after.other_pictures);
}

#[test]
fn expected_after_trims_lyrics_and_treats_blank_as_removal() {
    let lyrics = |v: &str| TagEdits {
        lyrics: s(v),
        ..TagEdits::default()
    };
    assert_eq!(
        s("la la la"),
        base().expected_after(&lyrics("\nla la la  \n")).lyrics
    );
    assert_eq!(None, base().expected_after(&lyrics("  \n")).lyrics);
}

#[test]
fn expected_after_keeps_lone_totals_outside_id3() {
    let after = base().expected_after(&TagEdits {
        track_number: s(""),
        ..TagEdits::default()
    });
    assert_eq!(None, after.track_number);
    assert_eq!(Some(12), after.track_total);
}

#[test]
fn expected_after_keeps_lone_totals_on_id3_too() {
    // ID3 holds the pair in one frame, and a total without a number stays in it as "0/12".
    let base = base();
    let id3 = TagSnapshot {
        format: TagFormat::Mp3,
        version: "ID3v2.4".to_string(),
        ..base.clone()
    };
    let after = id3.expected_after(&TagEdits {
        track_number: s(""),
        disc_number: s(""),
        ..TagEdits::default()
    });
    assert_eq!(None, after.track_number);
    assert_eq!(base.track_total, after.track_total);
    assert_eq!(None, after.disc_number);
    assert_eq!(base.disc_total, after.disc_total);
    let bare = TagSnapshot::new(TagFormat::Mp3, "ID3v2.3").expected_after(&TagEdits {
        track_total: s("12"),
        ..TagEdits::default()
    });
    assert_eq!(None, bare.track_number);
    assert_eq!(Some(12), bare.track_total);
}

#[test]
fn expected_after_narrows_year_on_id3v23_only() {
    let mp3 = |version: &str| TagSnapshot {
        format: TagFormat::Mp3,
        version: version.to_string(),
        ..base()
    };
    assert_eq!(
        s("2004"),
        mp3("ID3v2.3").expected_after(&year("2004-01-02")).year
    );
    assert_eq!(
        s("2004-01-02"),
        mp3("ID3v2.4").expected_after(&year("2004-01-02")).year
    );
    assert_eq!(
        s("2004-01-02"),
        base().expected_after(&year("2004-01-02")).year
    );
}

#[test]
fn an_untagged_mp3_narrows_a_full_date_like_id3v23() {
    // The first tag an untagged MP3 gets is ID3v2.3, whose TYER holds four characters.
    let none = TagSnapshot::new(TagFormat::Mp3, "none");
    assert_eq!(s("2004"), none.expected_after(&year("2004-01-02")).year);
}

#[test]
fn normalized_strips_nul_from_every_text_field_and_trims_lyrics() {
    let edits = TagEdits {
        title: s("Ti\0tle"),
        artist: s("A\0"),
        album: s("\0Al"),
        genre: s("Ro\0ck"),
        year: s("20\u{0}01"),
        album_artist: s("V\0A"),
        lyrics: s("  la\0 la \n"),
        track_number: s("3"),
        ..TagEdits::default()
    };
    assert_eq!(
        TagEdits {
            title: s("Title"),
            artist: s("A"),
            album: s("Al"),
            genre: s("Rock"),
            year: s("2001"),
            album_artist: s("VA"),
            lyrics: s("la la"),
            track_number: s("3"),
            ..TagEdits::default()
        },
        edits.normalized()
    );
    // A value that was nothing but NUL becomes a removal, exactly as a writer treats it.
    assert_eq!(
        s(""),
        TagEdits {
            title: s("\0"),
            ..TagEdits::default()
        }
        .normalized()
        .title
    );
}

#[test]
fn expected_after_normalizes_the_edits_itself() {
    let after = base().expected_after(&TagEdits {
        title: s("Ne\0w"),
        artist: s("X;\0 Y"),
        ..TagEdits::default()
    });
    assert_eq!(s("New"), after.title);
    assert_eq!(s("X; Y"), after.artist);
    assert_eq!(vec!["X", "Y"], after.artists);
    assert_eq!(
        None,
        base()
            .expected_after(&TagEdits {
                album: s("\0"),
                ..TagEdits::default()
            })
            .album
    );
}

#[test]
fn expected_after_rewrites_credited_artists_only_when_the_file_has_them() {
    let artist = |v: &str| TagEdits {
        artist: s(v),
        ..TagEdits::default()
    };
    assert_eq!(
        vec!["X", "Y"],
        base().expected_after(&artist("X; Y")).artists
    );
    assert!(base().expected_after(&artist("Solo")).artists.is_empty());
    assert!(base().expected_after(&artist("")).artists.is_empty());
    let none = TagSnapshot {
        artists: Vec::new(),
        ..base()
    };
    assert!(none.expected_after(&artist("X; Y")).artists.is_empty());
    assert_eq!(
        vec!["A", "B"],
        base()
            .expected_after(&TagEdits {
                title: s("t"),
                ..TagEdits::default()
            })
            .artists
    );
}

#[test]
fn expected_after_replaces_and_removes_the_cover() {
    let bytes = vec![1u8, 2, 3];
    let replace = TagEdits {
        cover: CoverEdit::Replace {
            bytes: bytes.clone(),
            mime: "image/png".to_string(),
        },
        ..TagEdits::default()
    };
    let mut sorted = vec![55, Crc32::of(&bytes)];
    sorted.sort_unstable();
    let replaced = base().expected_after(&replace);
    assert_eq!(Some(CoverInfo::of(&bytes, "image/png")), replaced.cover);
    assert_eq!(1, replaced.other_pictures);
    assert_eq!(sorted, replaced.pictures);
    let removed = base().expected_after(&TagEdits {
        cover: CoverEdit::Remove,
        ..TagEdits::default()
    });
    assert_eq!(None, removed.cover);
    assert_eq!(vec![55], removed.pictures);
    let added = TagSnapshot {
        cover: None,
        pictures: vec![55],
        ..base()
    }
    .expected_after(&replace);
    assert_eq!(sorted, added.pictures);
}

#[test]
fn removing_the_cover_promotes_the_next_picture() {
    let next = cover("image/png", 5, 7);
    let remove = TagEdits {
        cover: CoverEdit::Remove,
        ..TagEdits::default()
    };
    let with_next = TagSnapshot {
        next_cover: Some(next.clone()),
        ..base()
    };
    let after = with_next.expected_after(&remove);
    assert_eq!(Some(next), after.cover);
    assert_eq!(0, after.other_pictures);
    assert_eq!(None, after.next_cover);
    let no_cover = TagSnapshot {
        cover: None,
        ..base()
    };
    assert_eq!(1, no_cover.expected_after(&remove).other_pictures);
}

#[test]
fn id3_refusals_map_one_to_one() {
    assert_eq!(
        TagRefusal::Id3Unsynchronised,
        TagRefusal::of(Id3Refusal::Unsynchronised)
    );
    assert_eq!(TagRefusal::Truncated, TagRefusal::of(Id3Refusal::Truncated));
    // Rust enums have no `entries`: every variant listed by hand.
    let entries = [
        Id3Refusal::Truncated,
        Id3Refusal::UnsupportedVersion,
        Id3Refusal::Unsynchronised,
        Id3Refusal::BadExtendedHeader,
        Id3Refusal::BadFooter,
        Id3Refusal::UnknownHeaderFlags,
        Id3Refusal::MalformedFrames,
        Id3Refusal::NotTaggable,
        Id3Refusal::TagTooLarge,
    ];
    let mapped: HashSet<TagRefusal> = entries.iter().map(|&r| TagRefusal::of(r)).collect();
    assert_eq!(entries.len(), mapped.len());
}

#[test]
fn crc32_matches_the_standard_check_value() {
    assert_eq!(0xCBF4_3926_i64, Crc32::of(b"123456789"));
}

#[test]
fn a_year_is_four_digits_alone_or_leading_a_date() {
    for value in ["1999", "2001-05", "2001-05-03", "1000", "2999", ""] {
        assert!(year(value).year_is_valid(), "{value}");
    }
    // Left as it is, the year is nobody's business.
    assert!(TagEdits {
        title: s("x"),
        ..TagEdits::default()
    }
    .year_is_valid());
    // What was saved as typed and read back as another year, or as none.
    for value in [
        "20231",
        "99",
        "199",
        "-5",
        "2001-13",
        "2001-00",
        "2001-05-32",
        "2001-5-3",
        "2001-",
        "0000",
        "0033",
        "0999",
        "3024",
        "19 99",
        "２００１",
    ] {
        assert!(!year(value).year_is_valid(), "{value}");
    }
}
