// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3UserTextAliasesTest.kt

#[path = "id3a_support/mod.rs"]
mod support;
#[path = "write_c_support/mod.rs"]
mod write_support;

use lj_tags::id3_model::Id3RawFrame;
use lj_tags::id3_tag_codec;
use lj_tags::tag_codec::Codec;
use lj_tags::tag_facts::{self, EmbeddedTagFacts};
use lj_tags::tag_io::Bytes;
use lj_tags::tag_model::TagEdits;
use lj_tags::tag_verification::{self, Check, GENRE_ENTRY};
use lj_tags::write_plan::WritePlan;
use support::*;
use write_support::{apply, assert_write_matches_expectation, plan, s};

fn file(major: u8, frames: Vec<TestFrame>) -> Vec<u8> {
    file_with(major, frames, latin1_body)
}

fn file_with(major: u8, frames: Vec<TestFrame>, body: fn(&str) -> Vec<u8>) -> Vec<u8> {
    let mut all = vec![
        TestFrame::new("TIT2", body("Title")),
        TestFrame::new("TPE1", body("Old")),
        TestFrame::new("TCON", body("Rock")),
    ];
    all.extend(frames);
    cat(&[&build_padded(major, &all, 512), &mp3_payload(1024)])
}

fn facts(file: &[u8]) -> Option<EmbeddedTagFacts> {
    tag_facts::embedded_stream(&mut StreamOver { file, position: 0 })
}

#[test]
fn the_one_pass_reader_tells_an_album_from_none() {
    // MediaStore reports a folder's name as the album of a file without TALB (issue #12).
    assert_eq!(
        Some("Abbey Road".to_string()),
        facts(&file(
            4,
            vec![TestFrame::new("TALB", latin1_body("Abbey Road"))]
        ))
        .and_then(|f| f.album)
    );
    assert_eq!(None, facts(&file(4, vec![])).expect("facts").album);
    assert_eq!(
        None,
        facts(&file(3, vec![TestFrame::new("TALB", latin1_body(" "))]))
            .expect("facts")
            .album
    );
}

fn user_texts(file: &[u8]) -> Vec<Id3RawFrame> {
    frames_of(file)
        .into_iter()
        .filter(|f| f.id == "TXXX")
        .collect()
}

fn failures(before: &[u8], after: &[u8], edits: &TagEdits) -> Vec<Check> {
    tag_verification::verify(Codec::Id3, &Bytes(before), &Bytes(after), edits)
        .into_iter()
        .map(|f| f.check)
        .collect()
}

#[test]
fn artist_and_genre_edits_cannot_leave_stale_user_text_aliases() {
    let original = cat(&[
        &build(
            3,
            &[
                TestFrame::new("TPE1", latin1_body("Original")),
                TestFrame::new("TCON", latin1_body("Rock")),
                TestFrame::new("TXXX", latin1_body("ARTIST\0Original")),
                TestFrame::new("TXXX", latin1_body("GENRE\0Rock")),
            ],
        ),
        &mp3_payload(1024),
    ]);
    let edited = assert_write_matches_expectation(
        Codec::Id3,
        &original,
        &TagEdits {
            artist: s("New; Second"),
            genre: s(""),
            ..TagEdits::default()
        },
    );
    let facts = facts(&edited).expect("facts");
    assert!(facts.genres.is_empty());
    assert_eq!(vec!["New", "Second"], facts.artists);
}

#[test]
fn a_genre_copy_that_changes_under_an_unrelated_edit_fails_verification() {
    let before = file(3, vec![TestFrame::new("TXXX", latin1_body("GENRE\0Rock"))]);
    let edits = TagEdits {
        title: s("New"),
        ..TagEdits::default()
    };
    let jazz = file(3, vec![TestFrame::new("TXXX", latin1_body("GENRE\0Jazz"))]);
    let tampered = apply(&jazz, &plan(Codec::Id3, &jazz, &edits)).expect("applies");
    assert_eq!(vec![Check::Inventory], failures(&before, &tampered, &edits));
}

#[test]
fn a_genre_edit_removes_every_genre_copy_and_verifies() {
    for genre in ["Jazz", "Rock", ""] {
        let before = file(
            3,
            vec![
                TestFrame::new("TXXX", latin1_body("GENRE\0Rock")),
                TestFrame::new("TXXX", latin1_body("genre\0Pop")),
            ],
        );
        let edited = assert_write_matches_expectation(
            Codec::Id3,
            &before,
            &TagEdits {
                genre: s(genre),
                ..TagEdits::default()
            },
        );
        assert!(user_texts(&edited).is_empty());
    }
}

#[test]
fn an_artist_edit_on_a_file_with_only_txxx_artist_verifies() {
    for major in [3u8, 4] {
        let before = file(
            major,
            vec![TestFrame::new(
                "TXXX",
                latin1_body("ARTIST\0Old One; Old Two"),
            )],
        );
        assert_eq!(
            vec!["Old One".to_string(), "Old Two".to_string()],
            id3_tag_codec::read(&Bytes(&before)).artists
        );
        let credited = assert_write_matches_expectation(
            Codec::Id3,
            &before,
            &TagEdits {
                artist: s("New; Second"),
                ..TagEdits::default()
            },
        );
        assert_eq!(
            vec!["New", "Second"],
            id3_tag_codec::read(&Bytes(&credited)).artists
        );
        let solo = assert_write_matches_expectation(
            Codec::Id3,
            &before,
            &TagEdits {
                artist: s("Solo"),
                ..TagEdits::default()
            },
        );
        assert!(user_texts(&solo).is_empty());
    }
}

#[test]
fn an_artist_copy_with_no_names_is_left_as_it_is_by_an_artist_edit() {
    let empty = TestFrame::new("TXXX", latin1_body("ARTIST\0"));
    let empty_body = empty.body.clone();
    let before = file(3, vec![empty]);
    let edited = assert_write_matches_expectation(
        Codec::Id3,
        &before,
        &TagEdits {
            artist: s("New; Second"),
            ..TagEdits::default()
        },
    );
    let texts = user_texts(&edited);
    assert_eq!(1, texts.len());
    assert_eq!(empty_body, texts[0].body);
}

#[test]
fn an_unrelated_edit_keeps_the_artist_and_genre_copies_byte_for_byte() {
    for major in [3u8, 4] {
        let body: fn(&str) -> Vec<u8> = if major == 4 { utf8_body } else { latin1_body };
        let before = file_with(
            major,
            vec![
                TestFrame::new("TXXX", body("ARTIST\0Old; Other")),
                TestFrame::new("TXXX", body("GENRE\0Rock")),
            ],
            body,
        );
        let edits = TagEdits {
            title: s("New"),
            album: s("Album"),
            ..TagEdits::default()
        };
        assert!(matches!(
            plan(Codec::Id3, &before, &edits),
            WritePlan::InPlacePatch(_)
        ));
        let edited = assert_write_matches_expectation(Codec::Id3, &before, &edits);
        let bodies =
            |f: &[u8]| -> Vec<Vec<u8>> { user_texts(f).into_iter().map(|t| t.body).collect() };
        assert_eq!(bodies(&before), bodies(&edited));
        assert!(
            Codec::Id3
                .inventory(&Bytes(&edited))
                .iter()
                .any(|e| e.starts_with(&format!("{GENRE_ENTRY}TXXX:"))),
            "the genre copy is in the inventory"
        );
    }
}
