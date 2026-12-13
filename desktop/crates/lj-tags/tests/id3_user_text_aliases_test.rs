// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3UserTextAliasesTest.kt
// Most tests here verify a write. Only the read path is ported.

#[path = "id3a_support/mod.rs"]
mod support;

use lj_tags::id3_tag_codec;
use lj_tags::tag_facts::{self, EmbeddedTagFacts};
use lj_tags::tag_io::Bytes;
use support::*;

fn file(major: u8, frames: Vec<TestFrame>) -> Vec<u8> {
    let mut all = vec![
        TestFrame::new("TIT2", latin1_body("Title")),
        TestFrame::new("TPE1", latin1_body("Old")),
        TestFrame::new("TCON", latin1_body("Rock")),
    ];
    all.extend(frames);
    cat(&[&build_padded(major, &all, 512), &mp3_payload(1024)])
}

fn facts(file: &[u8]) -> Option<EmbeddedTagFacts> {
    tag_facts::embedded_stream(&mut StreamOver { file, position: 0 })
}

#[test]
fn an_artist_edit_on_a_file_with_only_txxx_artist_verifies() {
    // Read half only: the TXXX artist copy is read as the credited names.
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
    }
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
