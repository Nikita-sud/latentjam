// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3LyricsTest.kt

#[path = "id3a_support/mod.rs"]
mod support;

use lj_tags::id3_tags;
use support::*;

fn s(text: &str) -> Option<String> {
    Some(text.to_string())
}

#[test]
fn reads_latin1_lyrics_after_the_descriptor() {
    let body = cat(&[
        &[0],
        &latin1("eng"),
        &latin1("desc"),
        &[0],
        &latin1("First line\nSecond line"),
    ]);
    let tag = build(3, &[TestFrame::new("USLT", body)]);
    assert_eq!(s("First line\nSecond line"), id3_tags::lyrics(&tag));
}

#[test]
fn reads_utf16_lyrics_behind_the_double_byte_terminator() {
    let body = cat(&[
        &[1],
        &latin1("rus"),
        &utf16le("описание"),
        &[0, 0],
        &utf16le("Так хочется жить"),
    ]);
    let tag = build(4, &[TestFrame::new("USLT", body)]);
    assert_eq!(s("Так хочется жить"), id3_tags::lyrics(&tag));
}

#[test]
fn an_empty_descriptor_is_the_common_case_and_still_works() {
    let body = cat(&[&[3], &latin1("eng"), &[0], "текст".as_bytes()]);
    let tag = build(4, &[TestFrame::new("USLT", body)]);
    assert_eq!(s("текст"), id3_tags::lyrics(&tag));
}

#[test]
fn files_without_lyrics_or_with_empty_ones_read_as_null() {
    let no_uslt = build(3, &[TestFrame::new("TIT2", latin1_body("Title"))]);
    assert_eq!(None, id3_tags::lyrics(&no_uslt));

    let empty_text = cat(&[&[0], &latin1("eng"), &latin1("d"), &[0]]);
    let empty_tag = build(3, &[TestFrame::new("USLT", empty_text)]);
    assert_eq!(None, id3_tags::lyrics(&empty_tag));

    assert_eq!(None, id3_tags::lyrics(&[0u8; 3]));
}

#[test]
fn utf16_lyrics_with_no_mark_of_their_own_take_the_descriptors_byte_order() {
    // Some writers put the byte order mark once, before the descriptor, and none before the text.
    let unmarked = utf16le("Так хочется жить")[2..].to_vec();
    let body = cat(&[
        &[1],
        &latin1("rus"),
        &utf16le("описание"),
        &[0, 0],
        &unmarked,
    ]);
    let tag = build(3, &[TestFrame::new("USLT", body)]);
    assert_eq!(s("Так хочется жить"), id3_tags::lyrics(&tag));
    // The same in a user text frame.
    let plain_text = utf16le("A; B")[2..].to_vec();
    let user = cat(&[&[1], &utf16le("ARTISTS"), &[0, 0], &plain_text]);
    let user_tag = build(3, &[TestFrame::new("TXXX", user)]);
    assert_eq!(
        vec![("ARTISTS".to_string(), "A; B".to_string())],
        id3_tags::user_texts(&user_tag)
    );
    // A descriptor with no mark either is big-endian, as before.
    let be = cat(&[&[1], &[0, b'D'], &[0, 0], &[0, b'X', 0, b'Y']]);
    assert_eq!(
        vec![("D".to_string(), "XY".to_string())],
        id3_tags::user_texts(&build(3, &[TestFrame::new("TXXX", be)]))
    );
}
