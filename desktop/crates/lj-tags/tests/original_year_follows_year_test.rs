// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: OriginalYearFollowsYearTest.kt
//
// A Year edit moves the file's original-release year along when both said the same year; a
// remaster keeps its original, and no original-date field is ever added.

#[path = "misc_support/mod.rs"]
mod support;
#[path = "write_d_support/mod.rs"]
mod write_support;
#[path = "xiph_support/mod.rs"]
mod xiph;

use lj_tags::id3_codec;
use lj_tags::id3_model::{Id3Parse, Id3RawFrame};
use lj_tags::tag_codec::Codec;
use lj_tags::tag_io::Bytes;
use lj_tags::tag_model::TagEdits;
use lj_tags::write_plan::WritePlan;
use lj_tags::OriginalDate;
use lj_tags::{genre_tags, id3_tag_codec, id3_text, mp4_boxes, mp4_tag_codec, tag_facts};
use support::{id3, mp4};
use write_support::{assert_write_matches_expectation as write, s, StreamBytes};
use xiph::flac;
use xiph::ogg_fixtures as ogg;

fn id3_file(major: u8, frames: &[(&str, &str)]) -> Vec<u8> {
    let frames: Vec<(&str, Vec<u8>)> = frames
        .iter()
        .map(|&(id, text)| (id, id3::latin1_body(text)))
        .collect();
    [id3::build(major, &frames), id3::mp3_payload()].concat()
}

fn frames_of(file: &[u8]) -> Vec<Id3RawFrame> {
    match id3_codec::parse(file) {
        Id3Parse::Parsed(tag) => tag.frames,
        other => panic!("not parsed: {other:?}"),
    }
}

/// Every text value of the frames with `id`, in file order.
fn id3_texts(file: &[u8], id: &str) -> Vec<String> {
    frames_of(file)
        .into_iter()
        .filter(|f| f.id == id)
        .map(|f| {
            id3_text::decode(f.body[0], &f.body, 1, f.body.len())
                .unwrap()
                .trim_end_matches('\0')
                .to_string()
        })
        .collect()
}

/// (description, value) of every TXXX frame, in file order.
fn user_texts(file: &[u8]) -> Vec<(String, String)> {
    frames_of(file)
        .into_iter()
        .filter(|f| f.id == "TXXX")
        .map(|f| {
            assert_eq!(0, f.body[0], "Latin-1");
            let text = id3_text::decode(0, &f.body, 1, f.body.len()).unwrap();
            let (description, value) = text.split_once('\0').unwrap_or((&text, &text));
            (
                description.to_string(),
                value.trim_end_matches('\0').to_string(),
            )
        })
        .collect()
}

fn all_comments(file: &[u8]) -> Vec<(String, String)> {
    genre_tags::embedded_comments_stream(&mut StreamBytes::new(file)).unwrap()
}

/// Every Vorbis comment value with `key`.
fn comments(file: &[u8], key: &str) -> Vec<String> {
    all_comments(file)
        .into_iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v)
        .collect()
}

fn original_year(file: &[u8]) -> Option<i32> {
    tag_facts::embedded_stream(&mut StreamBytes::new(file)).and_then(|f| f.original_year)
}

fn year(value: &str) -> TagEdits {
    TagEdits {
        year: s(value),
        ..TagEdits::default()
    }
}

fn keep_originals(value: &str) -> TagEdits {
    TagEdits {
        year: s(value),
        original_follows_year: false,
        ..TagEdits::default()
    }
}

fn title(value: &str) -> TagEdits {
    TagEdits {
        title: s(value),
        ..TagEdits::default()
    }
}

fn flac_file(pairs: &[(&str, &str)]) -> Vec<u8> {
    flac::file(&[(flac::VORBIS_COMMENT, flac::comments(pairs))])
}

fn opus(pairs: &[(&str, &str)]) -> Vec<u8> {
    ogg::opus(pairs, 500)
}

fn vorbis(pairs: &[(&str, &str)]) -> Vec<u8> {
    ogg::vorbis(pairs, 200)
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

fn pairs(values: &[(&str, &str)]) -> Vec<(String, String)> {
    values
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

fn date(value: &str, year_only: bool) -> OriginalDate {
    OriginalDate {
        value: value.to_string(),
        year_only,
    }
}

fn ilst_types(file: &[u8]) -> Vec<String> {
    let atoms = mp4_boxes::top_level(&Bytes(file)).unwrap();
    let atom = atoms.iter().find(|a| &a.kind == b"moov").unwrap();
    let tree = mp4_boxes::parse(&file[atom.offset as usize..atom.end() as usize], false).unwrap();
    tree.child(b"udta")
        .unwrap()
        .child(b"meta")
        .unwrap()
        .child(b"ilst")
        .unwrap()
        .children()
        .iter()
        .map(|b| b.kind.iter().map(|&c| c as char).collect())
        .collect()
}

// ---- ID3

#[test]
fn id3v24_original_that_matched_the_year_follows_it() {
    let out = write(
        Codec::Id3,
        &id3_file(4, &[("TDRC", "1999"), ("TDOR", "1999")]),
        &year("2004"),
    );
    assert_eq!(strings(&["2004"]), id3_texts(&out, "TDRC"));
    assert_eq!(strings(&["2004"]), id3_texts(&out, "TDOR"));
    assert_eq!(Some(2004), original_year(&out));
}

#[test]
fn id3v24_remaster_keeps_its_original() {
    let out = write(
        Codec::Id3,
        &id3_file(4, &[("TDRC", "2011"), ("TDOR", "1973")]),
        &year("2012"),
    );
    assert_eq!(strings(&["2012"]), id3_texts(&out, "TDRC"));
    assert_eq!(strings(&["1973"]), id3_texts(&out, "TDOR"));
    assert_eq!(Some(1973), original_year(&out));
}

#[test]
fn id3v24_full_dates_compare_by_year_and_the_original_gets_the_value_as_typed() {
    let out = write(
        Codec::Id3,
        &id3_file(4, &[("TDRC", "1999-05-01"), ("TDOR", "1999-05-01")]),
        &year("2004"),
    );
    assert_eq!(strings(&["2004"]), id3_texts(&out, "TDRC"));
    assert_eq!(strings(&["2004"]), id3_texts(&out, "TDOR"));
}

#[test]
fn id3v23_original_year_follows_the_year() {
    let out = write(
        Codec::Id3,
        &id3_file(3, &[("TYER", "1999"), ("TORY", "1999")]),
        &year("2004"),
    );
    assert_eq!(strings(&["2004"]), id3_texts(&out, "TYER"));
    assert_eq!(strings(&["2004"]), id3_texts(&out, "TORY"));
    assert_eq!(Some(2004), original_year(&out));
}

#[test]
fn id3v23_moves_a_tdor_it_carries_as_well() {
    let out = write(
        Codec::Id3,
        &id3_file(3, &[("TYER", "1999"), ("TORY", "1999"), ("TDOR", "1999")]),
        &year("2004"),
    );
    assert_eq!(strings(&["2004"]), id3_texts(&out, "TORY"));
    assert_eq!(strings(&["2004"]), id3_texts(&out, "TDOR"));
}

#[test]
fn id3v23_original_is_narrowed_to_the_year_like_tyer() {
    let out = write(
        Codec::Id3,
        &id3_file(3, &[("TYER", "1999"), ("TORY", "1999")]),
        &year("2004-03-01"),
    );
    assert_eq!(strings(&["2004"]), id3_texts(&out, "TYER"));
    assert_eq!(strings(&["2004"]), id3_texts(&out, "TORY"));
}

#[test]
fn id3_without_an_original_gets_none_added() {
    let out = write(Codec::Id3, &id3_file(4, &[("TDRC", "1999")]), &year("2004"));
    assert_eq!(strings(&["2004"]), id3_texts(&out, "TDRC"));
    assert_eq!(Vec::<String>::new(), id3_texts(&out, "TDOR"));
    assert_eq!(Vec::<String>::new(), id3_texts(&out, "TORY"));
}

#[test]
fn clearing_the_year_keeps_the_original() {
    let out = write(
        Codec::Id3,
        &id3_file(4, &[("TDRC", "1999"), ("TDOR", "1999")]),
        &year(""),
    );
    assert_eq!(Vec::<String>::new(), id3_texts(&out, "TDRC"));
    assert_eq!(strings(&["1999"]), id3_texts(&out, "TDOR"));
}

#[test]
fn restating_the_same_year_leaves_a_full_original_date_alone() {
    let file = id3_file(4, &[("TDRC", "1999"), ("TDOR", "1999-05-01")]);
    assert!(matches!(
        id3_tag_codec::plan(&Bytes(&file), &year("1999")),
        WritePlan::NoChange
    ));
    let out = write(Codec::Id3, &file, &year("1999-06-01"));
    assert_eq!(strings(&["1999-05-01"]), id3_texts(&out, "TDOR"));
}

#[test]
fn a_year_that_is_not_a_year_is_not_copied_into_the_original() {
    let out = write(
        Codec::Id3,
        &id3_file(4, &[("TDRC", "1999"), ("TDOR", "1999")]),
        &year("soon"),
    );
    assert_eq!(strings(&["soon"]), id3_texts(&out, "TDRC"));
    assert_eq!(strings(&["1999"]), id3_texts(&out, "TDOR"));
}

#[test]
fn id3_edit_not_touching_the_year_leaves_the_original() {
    let out = write(
        Codec::Id3,
        &id3_file(4, &[("TDRC", "1999"), ("TDOR", "1999")]),
        &title("New"),
    );
    assert_eq!(strings(&["1999"]), id3_texts(&out, "TDOR"));
}

#[test]
fn repeating_the_year_edit_after_the_move_is_a_no_op() {
    let out = write(
        Codec::Id3,
        &id3_file(4, &[("TDRC", "1999"), ("TDOR", "1999")]),
        &year("2004"),
    );
    assert!(matches!(
        id3_tag_codec::plan(&Bytes(&out), &year("2004")),
        WritePlan::NoChange
    ));
}

// ---- Vorbis comments

#[test]
fn flac_moves_every_original_key_that_matched() {
    let file = flac_file(&[
        ("DATE", "1999"),
        ("ORIGINALDATE", "1999"),
        ("ORIGINALYEAR", "1999"),
    ]);
    let out = write(Codec::Flac, &file, &year("2004"));
    assert_eq!(strings(&["2004"]), comments(&out, "DATE"));
    assert_eq!(strings(&["2004"]), comments(&out, "ORIGINALDATE"));
    assert_eq!(strings(&["2004"]), comments(&out, "ORIGINALYEAR"));
    assert_eq!(Some(2004), original_year(&out));
}

#[test]
fn flac_remaster_keeps_its_original() {
    let file = flac_file(&[("DATE", "2011"), ("ORIGINALDATE", "1973")]);
    let out = write(Codec::Flac, &file, &year("2012"));
    assert_eq!(strings(&["2012"]), comments(&out, "DATE"));
    assert_eq!(strings(&["1973"]), comments(&out, "ORIGINALDATE"));
    assert_eq!(Some(1973), original_year(&out));
}

#[test]
fn flac_without_an_original_gets_none_added() {
    let out = write(Codec::Flac, &flac_file(&[("DATE", "1999")]), &year("2004"));
    assert_eq!(Vec::<String>::new(), comments(&out, "ORIGINALDATE"));
    assert_eq!(Vec::<String>::new(), comments(&out, "ORIGINALYEAR"));
}

#[test]
fn flac_clearing_the_year_keeps_the_original() {
    let file = flac_file(&[("DATE", "1999"), ("ORIGINALDATE", "1999")]);
    let out = write(Codec::Flac, &file, &year(""));
    assert_eq!(Vec::<String>::new(), comments(&out, "DATE"));
    assert_eq!(strings(&["1999"]), comments(&out, "ORIGINALDATE"));
}

#[test]
fn flac_only_the_original_key_that_matched_moves() {
    let file = flac_file(&[
        ("DATE", "1999"),
        ("ORIGINALDATE", "1999-05-01"),
        ("ORIGINALYEAR", "1973"),
    ]);
    let out = write(Codec::Flac, &file, &year("2004"));
    assert_eq!(strings(&["2004"]), comments(&out, "ORIGINALDATE"));
    assert_eq!(strings(&["1973"]), comments(&out, "ORIGINALYEAR"));
}

#[test]
fn flac_keeps_the_original_keys_own_spelling() {
    let file = flac_file(&[("DATE", "1999"), ("originalDate", "1999")]);
    let out = write(Codec::Flac, &file, &year("2004"));
    let originals: Vec<(String, String)> = all_comments(&out)
        .into_iter()
        .filter(|(k, _)| k.starts_with("orig"))
        .collect();
    assert_eq!(pairs(&[("originalDate", "2004")]), originals);
}

#[test]
fn flac_edit_not_touching_the_year_leaves_the_original() {
    let file = flac_file(&[("DATE", "1999"), ("ORIGINALDATE", "1999")]);
    let out = write(Codec::Flac, &file, &title("New"));
    assert_eq!(strings(&["1999"]), comments(&out, "ORIGINALDATE"));
}

#[test]
fn opus_original_follows_the_year() {
    let out = write(
        Codec::Ogg,
        &opus(&[("DATE", "1999"), ("ORIGINALDATE", "1999")]),
        &year("2004"),
    );
    assert_eq!(strings(&["2004"]), comments(&out, "DATE"));
    assert_eq!(strings(&["2004"]), comments(&out, "ORIGINALDATE"));
}

#[test]
fn ogg_vorbis_original_follows_the_year() {
    let out = write(
        Codec::Ogg,
        &vorbis(&[("DATE", "1999"), ("ORIGINALDATE", "1999")]),
        &year("2004"),
    );
    assert_eq!(strings(&["2004"]), comments(&out, "DATE"));
    assert_eq!(strings(&["2004"]), comments(&out, "ORIGINALDATE"));
}

// ---- an edit that keeps every original

#[test]
fn id3_edit_that_keeps_originals_leaves_every_one_alone() {
    let file = id3_file(
        4,
        &[
            ("TDRC", "1999"),
            ("TDOR", "1999"),
            ("TORY", "1999"),
            ("TXXX", "ORIGINALYEAR\u{0}1999"),
        ],
    );
    let out = write(Codec::Id3, &file, &keep_originals("2004"));
    assert_eq!(strings(&["2004"]), id3_texts(&out, "TDRC"));
    assert_eq!(strings(&["1999"]), id3_texts(&out, "TDOR"));
    assert_eq!(strings(&["1999"]), id3_texts(&out, "TORY"));
    assert_eq!(pairs(&[("ORIGINALYEAR", "1999")]), user_texts(&out));
    assert_eq!(Some(1999), original_year(&out));
}

#[test]
fn flac_edit_that_keeps_originals_leaves_every_one_alone() {
    let file = flac_file(&[
        ("DATE", "1999"),
        ("ORIGINALDATE", "1999"),
        ("ORIGINALYEAR", "1999"),
    ]);
    let out = write(Codec::Flac, &file, &keep_originals("2004"));
    assert_eq!(strings(&["2004"]), comments(&out, "DATE"));
    assert_eq!(strings(&["1999"]), comments(&out, "ORIGINALDATE"));
    assert_eq!(strings(&["1999"]), comments(&out, "ORIGINALYEAR"));
}

#[test]
fn opus_edit_that_keeps_originals_leaves_them_alone() {
    let file = opus(&[("DATE", "1999"), ("ORIGINALDATE", "1999")]);
    let out = write(Codec::Ogg, &file, &keep_originals("2004"));
    assert_eq!(strings(&["1999"]), comments(&out, "ORIGINALDATE"));
}

#[test]
fn mp4_edit_that_keeps_originals_leaves_them_alone() {
    let file = mp4::file(
        Some(&[
            mp4::text("©day", "1999"),
            mp4::freeform("ORIGINALYEAR", &["1999"]),
        ]),
        true,
    );
    let out = write(Codec::Mp4, &file, &keep_originals("2004"));
    assert_eq!(
        vec![date("1999", true)],
        mp4_tag_codec::read(&Bytes(&out)).original_dates
    );
}

#[test]
fn the_expectation_of_an_edit_that_keeps_originals_keeps_them() {
    let file = id3_file(4, &[("TDRC", "1999"), ("TDOR", "1999")]);
    let snapshot = id3_tag_codec::read(&Bytes(&file));
    let keep = TagEdits {
        year: Some("2004".to_string()),
        original_follows_year: false,
        ..TagEdits::default()
    };
    assert_eq!(
        snapshot.original_dates,
        snapshot.expected_after(&keep).original_dates
    );
    let follow = TagEdits {
        year: Some("2004".to_string()),
        ..TagEdits::default()
    };
    assert_eq!(
        vec![OriginalDate {
            value: "2004".to_string(),
            year_only: false,
        }],
        snapshot.expected_after(&follow).original_dates
    );
}

#[test]
fn keeping_originals_alone_is_no_edit_on_its_own() {
    assert!(TagEdits {
        original_follows_year: false,
        ..TagEdits::default()
    }
    .is_empty());
}

// ---- Picard's TXXX original fields

#[test]
fn id3v23_picard_original_year_follows_the_year_and_keeps_its_spelling() {
    let out = write(
        Codec::Id3,
        &id3_file(
            3,
            &[
                ("TYER", "1999"),
                ("TORY", "1999"),
                ("TXXX", "originalyear\u{0}1999"),
            ],
        ),
        &year("2004"),
    );
    assert_eq!(strings(&["2004"]), id3_texts(&out, "TORY"));
    assert_eq!(pairs(&[("originalyear", "2004")]), user_texts(&out));
}

#[test]
fn id3v24_picard_original_date_gets_the_date_and_original_year_only_the_year() {
    let file = id3_file(
        4,
        &[
            ("TDRC", "1999"),
            ("TDOR", "1999"),
            ("TXXX", "ORIGINALDATE\u{0}1999-05-01"),
            ("TXXX", "ORIGINALYEAR\u{0}1999"),
        ],
    );
    let out = write(Codec::Id3, &file, &year("2004-03-01"));
    assert_eq!(strings(&["2004-03-01"]), id3_texts(&out, "TDOR"));
    assert_eq!(
        pairs(&[("ORIGINALDATE", "2004-03-01"), ("ORIGINALYEAR", "2004")]),
        user_texts(&out)
    );
}

#[test]
fn id3_picard_original_that_differed_stays() {
    let file = id3_file(
        4,
        &[
            ("TDRC", "2011"),
            ("TDOR", "1973"),
            ("TXXX", "ORIGINALYEAR\u{0}1973"),
            ("TXXX", "MOOD\u{0}2011"),
        ],
    );
    let out = write(Codec::Id3, &file, &year("2012"));
    assert_eq!(
        pairs(&[("ORIGINALYEAR", "1973"), ("MOOD", "2011")]),
        user_texts(&out)
    );
}

#[test]
fn id3_other_user_texts_are_never_moved() {
    let out = write(
        Codec::Id3,
        &id3_file(4, &[("TDRC", "1999"), ("TXXX", "RELEASEYEAR\u{0}1999")]),
        &year("2004"),
    );
    assert_eq!(pairs(&[("RELEASEYEAR", "1999")]), user_texts(&out));
}

// ---- year-only fields get only the year

#[test]
fn id3v24_tory_gets_only_the_year_of_a_full_date() {
    let out = write(
        Codec::Id3,
        &id3_file(4, &[("TDRC", "1999"), ("TORY", "1999"), ("TDOR", "1999")]),
        &year("2004-03-01"),
    );
    assert_eq!(strings(&["2004-03-01"]), id3_texts(&out, "TDRC"));
    assert_eq!(strings(&["2004"]), id3_texts(&out, "TORY"));
    assert_eq!(strings(&["2004-03-01"]), id3_texts(&out, "TDOR"));
}

#[test]
fn flac_original_year_gets_only_the_year_of_a_full_date() {
    let file = flac_file(&[
        ("DATE", "1999"),
        ("ORIGINALDATE", "1999"),
        ("ORIGINALYEAR", "1999"),
    ]);
    let out = write(Codec::Flac, &file, &year("2004-03-01"));
    assert_eq!(strings(&["2004-03-01"]), comments(&out, "DATE"));
    assert_eq!(strings(&["2004-03-01"]), comments(&out, "ORIGINALDATE"));
    assert_eq!(strings(&["2004"]), comments(&out, "ORIGINALYEAR"));
}

#[test]
fn a_malformed_date_gives_the_original_date_only_its_year() {
    for typed in ["2004-", "2004-13-45", "2004--", "2004-03-01 live"] {
        let out = write(
            Codec::Id3,
            &id3_file(4, &[("TDRC", "1999"), ("TDOR", "1999")]),
            &year(typed),
        );
        assert_eq!(strings(&[typed]), id3_texts(&out, "TDRC"));
        assert_eq!(strings(&["2004"]), id3_texts(&out, "TDOR"), "{typed}");
    }
    let file = flac_file(&[("DATE", "1999"), ("ORIGINALDATE", "1999")]);
    assert_eq!(
        strings(&["2004"]),
        comments(&write(Codec::Flac, &file, &year("2004-13")), "ORIGINALDATE")
    );
}

#[test]
fn a_well_formed_date_and_time_is_written_as_typed() {
    let out = write(
        Codec::Id3,
        &id3_file(4, &[("TDRC", "1999"), ("TDOR", "1999")]),
        &year("2004-03-01T12:30"),
    );
    assert_eq!(strings(&["2004-03-01T12:30"]), id3_texts(&out, "TDOR"));
}

// ---- MP4

#[test]
fn mp4_only_changes_its_day() {
    let file = mp4::file(Some(&[mp4::text("©day", "1999")]), true);
    let out = write(Codec::Mp4, &file, &year("2004"));
    assert_eq!(s("2004"), mp4_tag_codec::read(&Bytes(&out)).year);
    assert_eq!(strings(&["©day"]), ilst_types(&out));
}

#[test]
fn mp4_picard_originals_follow_the_year_and_only_the_year_goes_into_original_year() {
    let file = mp4::file(
        Some(&[
            mp4::text("©day", "1999"),
            mp4::freeform("ORIGINALYEAR", &["1999"]),
            mp4::freeform("originaldate", &["1999-05-01"]),
        ]),
        true,
    );
    let out = write(Codec::Mp4, &file, &year("2004-03-01"));
    assert_eq!(
        vec![date("2004", true), date("2004-03-01", false)],
        mp4_tag_codec::read(&Bytes(&out)).original_dates
    );
    assert_eq!(strings(&["©day", "----", "----"]), ilst_types(&out));
}

#[test]
fn mp4_remaster_keeps_its_original() {
    let file = mp4::file(
        Some(&[
            mp4::text("©day", "2011"),
            mp4::freeform("ORIGINALDATE", &["1973"]),
        ]),
        true,
    );
    let out = write(Codec::Mp4, &file, &year("2012"));
    assert_eq!(
        vec![date("1973", false)],
        mp4_tag_codec::read(&Bytes(&out)).original_dates
    );
}

#[test]
fn mp4_freeform_items_of_another_namespace_are_not_originals() {
    let other = mp4::container(
        "----",
        &[
            mp4::leaf("mean", &[&[0u8; 4][..], b"org.example"].concat()),
            mp4::leaf("name", &[&[0u8; 4][..], b"ORIGINALYEAR"].concat()),
            mp4::data(1, b"1999"),
        ],
    );
    let file = mp4::file(Some(&[mp4::text("©day", "1999"), other]), true);
    assert!(mp4_tag_codec::read(&Bytes(&file)).original_dates.is_empty());
    let out = write(Codec::Mp4, &file, &year("2004"));
    assert!(out.windows(4).any(|w| w == b"1999"));
}
