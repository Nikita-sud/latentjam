// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: PlaylistM3uTest.kt (the parsing tests) and PlaylistM3uImportNameTest.kt (the embedded
// name), plus malformed input the phone has no test for.

use crate::m3u::parse::*;
use crate::track::TrackId;

#[test]
fn extinf_and_paths_are_read_and_blank_lines_ignored() {
    let parsed = parse_m3u(
        "#EXTM3U\n\n#EXTINF:306,Bomfunk MC's - Freestyler\n/music/Freestyler.mp3\n\
         #EXTINF:-1,No Artist Dash Title\nrelative/dir/other song.flac\n/bare/path/NoExtinf.mp3",
    );
    let e = &parsed.entries;
    assert_eq!(e.len(), 3);
    assert_eq!(e[0].locator, "/music/Freestyler.mp3");
    assert_eq!(e[0].line, 4);
    assert_eq!(e[0].artist.as_deref(), Some("Bomfunk MC's"));
    assert_eq!(e[0].title.as_deref(), Some("Freestyler"));
    assert_eq!(e[0].duration_seconds, Some(306));
    assert_eq!(e[1].artist, None);
    assert_eq!(e[1].title.as_deref(), Some("No Artist Dash Title"));
    assert_eq!(e[1].duration_seconds, None);
    assert_eq!(e[2].title, None);
    assert_eq!(e[2].line, 7);
    assert_eq!(parsed.name, None);
    assert!(!parsed.too_many_entries);
}

#[test]
fn the_label_splits_at_its_first_separator_only() {
    let e = parse_m3u("#EXTINF:10,A - B - C\nx.mp3\n#EXTINF:10, - Title\ny.mp3").entries;
    assert_eq!(
        (e[0].artist.as_deref(), e[0].title.as_deref()),
        (Some("A"), Some("B - C"))
    );
    // The label is trimmed first, so " - Title" has no artist before its separator.
    assert_eq!(
        (e[1].artist.as_deref(), e[1].title.as_deref()),
        (None, Some("- Title"))
    );
}

#[test]
fn extinf_durations_read_whole_seconds_and_attributes_are_skipped() {
    let e = parse_m3u(
        "#EXTINF:0,a\n1.mp3\n#EXTINF:abc,b\n2.mp3\n#EXTINF:306.9,c\n3.mp3\n\
         #EXTINF:-1 tvg-name=\"x, y\" tvg-id=\"z\",Artist - Song\n4.mp3\n#EXTINF:+12\n5.mp3\n\
         #extinf:7,lower\n6.mp3",
    )
    .entries;
    let seconds: Vec<Option<i64>> = e.iter().map(|e| e.duration_seconds).collect();
    assert_eq!(seconds, [None, None, Some(306), None, Some(12), Some(7)]);
    assert_eq!(e[3].artist.as_deref(), Some("Artist"));
    assert_eq!(e[3].title.as_deref(), Some("Song"));
    assert_eq!(e[4].title, None, "an EXTINF without a comma has no label");
    assert_eq!(e[5].title.as_deref(), Some("lower"));
}

#[test]
fn an_extinf_applies_to_the_next_row_only() {
    let e = parse_m3u("#EXTINF:5,A - B\n#EXTALB:Album\n#EXTART:Album Artist\nx.mp3\ny.mp3").entries;
    assert_eq!(e[0].album_hint.as_deref(), Some("Album"));
    assert_eq!(e[0].artist_hint.as_deref(), Some("Album Artist"));
    assert_eq!(e[1].title, None);
    assert_eq!(e[1].album_hint, None);
    assert_eq!(e[1].duration_seconds, None);
}

#[test]
fn the_embedded_name_is_the_first_playlist_line_trimmed() {
    assert_eq!(
        parse_m3u("\u{FEFF}#EXTM3U\n#PLAYLIST:  Road trip  \n#PLAYLIST:Other\n")
            .name
            .as_deref(),
        Some("Road trip")
    );
    assert_eq!(
        parse_m3u("#EXTM3U\n#PLAYLIST:   \n#PLAYLIST:Later").name,
        None
    );
    assert_eq!(parse_m3u("#EXTM3U\n/just/a/path.mp3").name, None);
    assert_eq!(parse_m3u("#playlist:lower").name.as_deref(), Some("lower"));
}

#[test]
fn windows_line_endings_a_lone_cr_and_a_byte_order_mark_change_nothing() {
    let unix = parse_m3u("#EXTM3U\n#EXTINF:1,A - B\n/a.mp3\n/b.mp3\n");
    let windows = parse_m3u("\u{FEFF}#EXTM3U\r\n#EXTINF:1,A - B\r\n/a.mp3\r\n/b.mp3\r\n");
    let mac = parse_m3u("#EXTM3U\r#EXTINF:1,A - B\r/a.mp3\r/b.mp3");
    assert_eq!(unix, windows);
    assert_eq!(unix, mac);
}

#[test]
fn a_last_row_without_a_newline_is_read() {
    let e = parse_m3u("#EXTM3U\n/a.mp3\n/b.mp3").entries;
    assert_eq!(e.len(), 2);
    assert_eq!(e[1].locator, "/b.mp3");
}

#[test]
fn private_id_hints_are_decoded_and_a_malformed_one_clears_the_last() {
    let e = parse_m3u(
        "#LATENTJAM-TRACK-ID:6162\na.mp3\n#LATENTJAM-TRACK-ID:6162\n#LATENTJAM-TRACK-ID:zz\nb.mp3",
    )
    .entries;
    assert_eq!(e[0].private_id, Some(TrackId::from("ab")));
    assert_eq!(e[1].private_id, None);
}

#[test]
fn more_rows_than_the_limit_fail_the_whole_file() {
    let mut text = String::from("#EXTM3U\n#PLAYLIST:Big\n");
    for index in 0..MAX_M3U_ENTRIES {
        text.push_str(&format!("track-{index}.mp3\n"));
    }
    let at_limit = parse_m3u(&text);
    assert_eq!(at_limit.entries.len(), MAX_M3U_ENTRIES);
    assert!(!at_limit.too_many_entries);

    text.push_str("one-more.mp3\n");
    let over = parse_m3u(&text);
    assert!(over.entries.is_empty());
    assert!(over.too_many_entries);
    assert_eq!(over.name.as_deref(), Some("Big"));
}

#[test]
fn binary_garbage_never_panics_and_control_characters_flag_the_row() {
    // Every byte value, read as the code page, in a few shuffles.
    let mut bytes: Vec<u8> = (0..=255).collect();
    for round in 0..64u32 {
        bytes.rotate_left((round as usize * 37) % 256);
        bytes
            .iter_mut()
            .for_each(|b| *b = b.wrapping_mul(167).wrapping_add(round as u8));
        let text = crate::m3u::text::decode_playlist_bytes(&bytes).text;
        for entry in parse_m3u(&text).entries {
            assert!(entry.locator.chars().count() <= 32 * 1024);
        }
    }
    let e = parse_m3u("a\u{0}b.mp3\n\u{7f}\nfine\tname.mp3").entries;
    assert_eq!(e[0].flaw, Some(LineFlaw::ControlCharacters));
    assert_eq!(e[0].locator, "a\u{FFFD}b.mp3");
    // A lone DEL is not trimmed away (Kotlin's trim keeps it) and flags its row.
    assert_eq!(e[1].flaw, Some(LineFlaw::ControlCharacters));
    assert_eq!(e[2].flaw, None, "a tab is a legal file name character");
}

#[test]
fn a_huge_line_is_cut_and_flagged_not_copied() {
    let huge = "x".repeat(MAX_LOCATOR_BYTES + 1);
    let label = "y".repeat(1 << 20);
    let text = format!("#EXTINF:1,{label}\n{huge}\n/ok.mp3");
    let e = parse_m3u(&text).entries;
    assert_eq!(e.len(), 2);
    assert_eq!(e[0].flaw, Some(LineFlaw::TooLong));
    assert_eq!(e[0].locator.len(), 200);
    assert_eq!(e[0].title.as_ref().map(String::len), Some(4 * 1024));
    assert_eq!(e[1].flaw, None);
    assert_eq!(e[1].line, 3);
    let exactly = "z".repeat(MAX_LOCATOR_BYTES);
    assert_eq!(parse_m3u(&exactly).entries[0].flaw, None);
}

#[test]
fn a_multibyte_label_is_cut_on_a_character_boundary() {
    let label = "é".repeat(5000);
    let e = parse_m3u(&format!("#EXTINF:1,{label}\na.mp3")).entries;
    let title = e[0].title.as_ref().unwrap();
    assert!(title.len() <= 4 * 1024);
    assert!(title.chars().all(|c| c == 'é'));
}

#[test]
fn unknown_directives_are_comments() {
    let e = parse_m3u("#EXTM3U\n#EXTGRP:Rock\n#EXT-X-VERSION:3\n# just a note\na.mp3").entries;
    assert_eq!(e.len(), 1);
    assert_eq!(e[0].line, 5);
}
