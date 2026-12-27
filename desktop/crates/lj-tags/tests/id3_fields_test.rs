// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3FieldsTest.kt

#[path = "id3a_support/mod.rs"]
mod support;
#[path = "write_c_support/mod.rs"]
mod write_support;

use lj_tags::id3_tags::{self, Id3Fields};
use lj_tags::tag_model::{CoverEdit, CoverInfo, TagEdits};
use lj_tags::write_plan::SPARE_BYTES;
use support::*;
use write_support::{jpeg, png, replace, s, update, JPEG, PNG};

fn file(major: u8, frames: &[TestFrame]) -> Vec<u8> {
    cat(&[&build_padded(major, frames, 0), &mp3_payload(1024)])
}

fn edit(file: &[u8], edits: TagEdits) -> Vec<u8> {
    update(file, &edits).expect("the edit should apply")
}

fn fields(bytes: &[u8]) -> Id3Fields {
    id3_tags::read_fields(bytes, &[]).expect("fields should read")
}

fn uslt(language: &str, descriptor: &str, text: &str) -> TestFrame {
    TestFrame::new(
        "USLT",
        cat(&[
            &[0],
            &latin1(language),
            &latin1(descriptor),
            &[0],
            &latin1(text),
        ]),
    )
}

fn picture(kind: u8, data: &[u8], mime: &str) -> TestFrame {
    TestFrame::new("APIC", cat(&[&[0], mime.as_bytes(), &[0, kind, 0], data]))
}

fn txxx(description: &str, value: &str) -> TestFrame {
    TestFrame::new(
        "TXXX",
        cat(&[&[0], description.as_bytes(), &[0], value.as_bytes()]),
    )
}

fn track_of(bytes: Vec<u8>) -> Option<String> {
    fields(&bytes).track
}

fn apics(bytes: &[u8]) -> Vec<lj_tags::id3_model::Id3RawFrame> {
    frames_of(bytes)
        .into_iter()
        .filter(|f| f.id == "APIC")
        .collect()
}

#[test]
fn album_artist_numbers_and_lyrics_round_trip_in_both_versions() {
    for major in [3, 4] {
        let out = edit(
            &file(major, &[TestFrame::new("TIT2", latin1_body("t"))]),
            TagEdits {
                album_artist: s("Various Artists"),
                track_number: s("3"),
                track_total: s("12"),
                disc_number: s("1"),
                disc_total: s("2"),
                lyrics: s("Первая строка\nSecond line"),
                ..TagEdits::default()
            },
        );
        let read = fields(&out);
        assert_eq!(s("Various Artists"), read.album_artist);
        assert_eq!(s("3/12"), read.track);
        assert_eq!(s("1/2"), read.disc);
        assert_eq!(s("Первая строка\nSecond line"), read.lyrics);
        assert_eq!(s("t"), read.title);
    }
}

#[test]
fn number_and_total_edit_independently() {
    let base = file(3, &[TestFrame::new("TRCK", latin1_body("3/12"))]);
    let e = |n: Option<&str>, t: Option<&str>| TagEdits {
        track_number: n.map(str::to_string),
        track_total: t.map(str::to_string),
        ..TagEdits::default()
    };
    assert_eq!(s("4/12"), track_of(edit(&base, e(Some("4"), None))));
    assert_eq!(s("3/10"), track_of(edit(&base, e(None, Some("10")))));
    assert_eq!(s("3"), track_of(edit(&base, e(None, Some("")))));
    // Clearing the number keeps the total: zero is no number to any reader.
    assert_eq!(s("0/12"), track_of(edit(&base, e(Some(""), None))));
    assert_eq!(None, track_of(edit(&base, e(Some(""), Some("")))));
}

#[test]
fn lyrics_replace_the_readable_frame_and_keep_other_languages() {
    let empty = uslt("eng", "", "");
    let german = uslt("deu", "", "Deutsch");
    let empty_body = empty.body.clone();
    let out = edit(
        &file(3, &[empty, german]),
        TagEdits {
            lyrics: s("New"),
            ..TagEdits::default()
        },
    );
    let frames: Vec<_> = frames_of(&out)
        .into_iter()
        .filter(|f| f.id == "USLT")
        .collect();
    assert_eq!(2, frames.len());
    assert_eq!(empty_body, frames[0].body);
    assert_eq!(b"deu", &frames[1].body[1..4]);
    assert_eq!(s("New"), fields(&out).lyrics);
}

#[test]
fn removing_lyrics_removes_every_lyrics_frame() {
    // "No lyrics" means none: another language's frame must not take the removed one's place.
    let out = edit(
        &file(3, &[uslt("eng", "", "Words"), uslt("deu", "", "Wörter")]),
        TagEdits {
            lyrics: s(""),
            ..TagEdits::default()
        },
    );
    assert_eq!(0, frames_of(&out).iter().filter(|f| f.id == "USLT").count());
    assert_eq!(None, fields(&out).lyrics);
}

#[test]
fn a_total_alone_leaves_a_number_that_cannot_be_read() {
    for (position, number) in [("A1", "A1"), ("B2/12", "B2"), ("1200/1300", "1200")] {
        let base = file(
            3,
            &[
                TestFrame::new("TRCK", latin1_body(position)),
                TestFrame::new("TPOS", latin1_body(position)),
            ],
        );
        let total = TagEdits {
            track_total: s("12"),
            ..TagEdits::default()
        };
        let out = edit(&base, total);
        assert_eq!(Some(format!("{number}/12")), track_of(out), "{position}");
        let disc = TagEdits {
            disc_total: s(""),
            ..TagEdits::default()
        };
        let out = edit(&base, disc);
        assert_eq!(s(number), fields(&out).disc, "{position}");
        assert_eq!(s(position), track_of(out), "{position}");
        // Replacing the number itself is a deliberate choice, and allowed.
        let both = TagEdits {
            track_number: s("5"),
            track_total: s("12"),
            ..TagEdits::default()
        };
        assert_eq!(s("5/12"), track_of(edit(&base, both)));
    }
    // Zero is no number at all: a total may join it.
    assert_eq!(
        s("0/12"),
        track_of(edit(
            &file(3, &[TestFrame::new("TRCK", latin1_body("0"))]),
            TagEdits {
                track_total: s("12"),
                ..TagEdits::default()
            }
        ))
    );
}

#[test]
fn restating_a_zero_padded_number_writes_nothing() {
    let base = file(3, &[TestFrame::new("TRCK", latin1_body("03/09"))]);
    let number = |n: &str| TagEdits {
        track_number: s(n),
        ..TagEdits::default()
    };
    assert_eq!(base, edit(&base, number("3")));
    assert_eq!(
        base,
        edit(
            &base,
            TagEdits {
                track_number: s("3"),
                track_total: s("9"),
                ..TagEdits::default()
            }
        )
    );
    assert_eq!(s("4/9"), track_of(edit(&base, number("4"))));
}

#[test]
fn cover_replace_acts_on_the_front_cover_and_keeps_others() {
    let back = picture(4, &[1, 2, 3], PNG);
    let back_body = back.body.clone();
    let out = edit(
        &file(3, &[back, art_frame(100)]),
        TagEdits {
            cover: replace(jpeg(10, 10), JPEG),
            ..TagEdits::default()
        },
    );
    let read = fields(&out);
    assert_eq!(Some(CoverInfo::of(&jpeg(10, 10), JPEG)), read.cover);
    assert_eq!(1, read.other_pictures);
    let pictures = apics(&out);
    assert_eq!(2, pictures.len());
    assert_eq!(back_body, pictures[0].body);
}

#[test]
fn type_zero_picture_is_the_cover_when_no_front_cover_exists() {
    let back = picture(4, &[1], "image/png");
    let other = picture(0, &[2], "image/png");
    let back_body = back.body.clone();
    let before = file(3, &[back, other]);
    assert_eq!(
        Some(CoverInfo::of(&[2], "image/png")),
        fields(&before).cover
    );
    let out = edit(
        &before,
        TagEdits {
            cover: replace(png(4, 4), PNG),
            ..TagEdits::default()
        },
    );
    assert_eq!(back_body, apics(&out)[0].body);
    assert_eq!(Some(CoverInfo::of(&png(4, 4), PNG)), fields(&out).cover);
    assert_eq!(1, fields(&out).other_pictures);
}

#[test]
fn cover_remove_drops_only_the_target() {
    let back = picture(4, &[1], PNG);
    let back_body = back.body.clone();
    let out = edit(
        &file(3, &[art_frame(10), back]),
        TagEdits {
            cover: CoverEdit::Remove,
            ..TagEdits::default()
        },
    );
    let pictures = apics(&out);
    assert_eq!(1, pictures.len());
    assert_eq!(back_body, pictures[0].body);
    assert_eq!(None, fields(&out).cover);
}

#[test]
fn cover_is_added_when_the_file_has_none() {
    let image = jpeg(8, 8);
    let out = edit(
        &file(4, &[TestFrame::new("TIT2", latin1_body("t"))]),
        TagEdits {
            cover: replace(image.clone(), JPEG),
            ..TagEdits::default()
        },
    );
    assert_eq!(Some(CoverInfo::of(&image, JPEG)), fields(&out).cover);
    assert_eq!(0, fields(&out).other_pictures);
}

#[test]
fn credited_artists_are_rewritten_on_artist_edit() {
    let base = file(
        4,
        &[
            TestFrame::new("TPE1", latin1_body("A; B")),
            txxx("ARTISTS", "A\0B"),
        ],
    );
    let artist = |a: &str| TagEdits {
        artist: s(a),
        ..TagEdits::default()
    };
    assert_eq!(vec!["A", "B"], fields(&base).artists);
    assert_eq!(vec!["X", "Y"], fields(&edit(&base, artist("X; Y"))).artists);
    let solo = edit(&base, artist("Solo"));
    assert!(fields(&solo).artists.is_empty());
    assert!(frames_of(&solo).iter().all(|f| f.id != "TXXX"));
    let plain = file(3, &[TestFrame::new("TPE1", latin1_body("A"))]);
    assert!(fields(&edit(&plain, artist("X; Y"))).artists.is_empty());
}

/// The library reads the user text where there is no TPE2: a cleared album artist stays cleared.
#[test]
fn an_album_artist_edit_takes_the_user_text_along() {
    for name in ["ALBUM ARTIST", "AlbumArtist", "ALBUM_ARTIST"] {
        let base = file(
            4,
            &[
                TestFrame::new("TPE2", latin1_body("Band")),
                txxx(name, "Band"),
                txxx("MOOD", "Calm"),
            ],
        );
        for (typed, held) in [("", None), ("Other", Some("Other"))] {
            let edits = TagEdits {
                album_artist: s(typed),
                ..TagEdits::default()
            };
            let out = edit(&base, edits);
            let texts = frames_of(&out).iter().filter(|f| f.id == "TXXX").count();
            assert_eq!(texts, 1, "{name}: only the mood stays");
            assert_eq!(fields(&out).album_artist.as_deref().unwrap_or(""), typed);
            let facts = lj_tags::read_facts(&lj_tags::ByteArraySource::new(&out)).unwrap();
            assert_eq!(facts.album_artist.as_deref(), held, "{name}");
        }
        // Another field's edit leaves it where it is.
        let edits = TagEdits {
            title: s("New"),
            ..TagEdits::default()
        };
        let texts = frames_of(&edit(&base, edits));
        assert_eq!(texts.iter().filter(|f| f.id == "TXXX").count(), 2);
    }
}

#[test]
fn growing_a_tag_leaves_sixteen_kibibytes_of_padding() {
    let base = file(3, &[TestFrame::new("TIT2", latin1_body("a"))]);
    let out = edit(
        &base,
        TagEdits {
            title: s(&"a".repeat(100)),
            ..TagEdits::default()
        },
    );
    let frame_bytes = 10 + 1 + 100;
    assert_eq!(
        Some(10 + frame_bytes + SPARE_BYTES),
        id3_tags::tag_length(&out)
    );
}

#[test]
fn long_non_latin_lyrics_round_trip() {
    let lyrics = "Ночь, улица, фонарь, аптека. 夜の街を歩く。\n"
        .repeat(400)
        .trim()
        .to_string();
    for major in [3, 4] {
        let out = edit(
            &file(major, &[]),
            TagEdits {
                lyrics: Some(lyrics.clone()),
                ..TagEdits::default()
            },
        );
        assert_eq!(Some(lyrics.clone()), fields(&out).lyrics);
    }
}

#[test]
fn unmanaged_frames_survive_every_edit() {
    let base = file(
        3,
        &[
            TestFrame::new("TIT2", latin1_body("t")),
            comment_frame("keep me"),
            TestFrame::new("PRIV", vec![1, 2, 3]),
        ],
    );
    let out = edit(
        &base,
        TagEdits {
            title: s("x"),
            album_artist: s("y"),
            track_number: s("1"),
            lyrics: s("z"),
            cover: replace(png(2, 2), PNG),
            ..TagEdits::default()
        },
    );
    assert_eq!(fields(&base).unmanaged, fields(&out).unmanaged);
    assert_eq!(2, fields(&out).unmanaged.len());
}

#[test]
fn restating_a_utf16_title_keeps_the_frame() {
    let title = TestFrame::new("TIT2", utf16_body("Song"));
    let title_body = title.body.clone();
    let base = file(3, &[title]);
    assert!(!id3_tags::would_change(
        &base,
        &TagEdits {
            title: s("Song"),
            ..TagEdits::default()
        },
        &[]
    ));
    let out = edit(
        &base,
        TagEdits {
            album: s("Record"),
            ..TagEdits::default()
        },
    );
    assert_eq!(Some(title_body), frame_body(&out, "TIT2"));
}

#[test]
fn would_change_is_false_for_edits_that_restate_the_tag() {
    let base = file(
        3,
        &[
            TestFrame::new("TIT2", latin1_body("t")),
            TestFrame::new("TRCK", latin1_body("3/12")),
        ],
    );
    let restate = TagEdits {
        title: s("t"),
        track_number: s("3"),
        ..TagEdits::default()
    };
    let title = |t: &str| TagEdits {
        title: s(t),
        ..TagEdits::default()
    };
    assert!(!id3_tags::would_change(&base, &restate, &[]));
    assert!(id3_tags::would_change(&base, &title("u"), &[]));
    assert!(!id3_tags::would_change(&mp3_payload(1024), &title(""), &[]));
    assert!(id3_tags::would_change(
        &mp3_payload(1024),
        &title("new"),
        &[]
    ));
}

#[test]
fn restating_utf16_lyrics_keeps_the_frame() {
    let lyrics = TestFrame::new(
        "USLT",
        cat(&[
            &[1],
            &latin1("eng"),
            &utf16le(""),
            &[0, 0],
            &utf16le("Words"),
        ]),
    );
    let lyrics_body = lyrics.body.clone();
    let base = file(3, &[lyrics]);
    assert!(!id3_tags::would_change(
        &base,
        &TagEdits {
            lyrics: s("Words"),
            ..TagEdits::default()
        },
        &[]
    ));
    let out = edit(
        &base,
        TagEdits {
            album: s("Record"),
            ..TagEdits::default()
        },
    );
    assert_eq!(Some(lyrics_body), frame_body(&out, "USLT"));
}

#[test]
fn lyrics_with_an_embedded_nul_lose_it_and_still_parse() {
    let out = edit(
        &file(3, &[]),
        TagEdits {
            lyrics: s("Line one\0Line two"),
            ..TagEdits::default()
        },
    );
    assert_eq!(s("Line oneLine two"), fields(&out).lyrics);
}
