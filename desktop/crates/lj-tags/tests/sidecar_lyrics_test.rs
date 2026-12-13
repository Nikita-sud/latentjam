// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: SidecarLyricsTest.kt

use lj_tags::sidecar_lyrics::{self, MAX_BYTES};
use lj_tags::{LyricLine, Lyrics};

const LRC: &str = "[ar:Artist]\n[00:01.00]Ce seară\n[00:05.50]Пой со мной";

fn utf16(text: &str, big_endian: bool) -> Vec<u8> {
    let mut out = if big_endian {
        vec![0xFE, 0xFF]
    } else {
        vec![0xFF, 0xFE]
    };
    for unit in text.encode_utf16() {
        if big_endian {
            out.extend(unit.to_be_bytes());
        } else {
            out.extend(unit.to_le_bytes());
        }
    }
    out
}

fn assert_the_song(lyrics: Option<&Lyrics>) {
    let lyrics = lyrics.expect("lyrics");
    assert_eq!(
        vec![Some(1_000), Some(5_500)],
        lyrics.lines.iter().map(|l| l.time_ms).collect::<Vec<_>>()
    );
    assert_eq!("Ce seară\nПой со мной", lyrics.text());
}

#[test]
fn plain_utf8_is_read() {
    assert_the_song(sidecar_lyrics::decode(LRC.as_bytes()).as_ref());
}

#[test]
fn utf8_byte_order_mark_is_dropped() {
    let bytes = [&[0xEF, 0xBB, 0xBF][..], LRC.as_bytes()].concat();
    let lyrics = sidecar_lyrics::decode(&bytes);
    assert_the_song(lyrics.as_ref());
    // A BOM glued to the first stamp would have turned it into text.
    assert_eq!(Some(1_000), lyrics.unwrap().lines[0].time_ms);
}

#[test]
fn utf16_little_endian_is_read() {
    assert_the_song(sidecar_lyrics::decode(&utf16(LRC, false)).as_ref());
}

#[test]
fn utf16_big_endian_is_read() {
    assert_the_song(sidecar_lyrics::decode(&utf16(LRC, true)).as_ref());
}

#[test]
fn windows_and_classic_mac_line_endings_become_lines() {
    assert_the_song(sidecar_lyrics::decode(LRC.replace('\n', "\r\n").as_bytes()).as_ref());
    assert_the_song(sidecar_lyrics::decode(LRC.replace('\n', "\r").as_bytes()).as_ref());
}

#[test]
fn legacy_code_page_is_declined_rather_than_guessed() {
    // "Café" saved as Windows-1252: a lone 0xE9 is not UTF-8.
    let bytes = [&b"[00:01.00]Caf"[..], &[0xE9]].concat();
    assert_eq!(None, sidecar_lyrics::decode(&bytes));
}

#[test]
fn text_with_nul_characters_is_declined() {
    // UTF-16 saved without a BOM: ASCII halves are valid UTF-8, but every other byte is NUL.
    let with_bom = utf16("[00:01.00]Hello\n[00:05.50]World", false);
    let bomless = &with_bom[2..];
    assert_eq!(None, sidecar_lyrics::decode(bomless));
    assert_eq!(
        None,
        sidecar_lyrics::decode("[00:01.00]la\u{0}la".as_bytes())
    );
}

#[test]
fn empty_or_tag_only_files_have_no_lyrics() {
    assert_eq!(None, sidecar_lyrics::decode(&[]));
    assert_eq!(
        None,
        sidecar_lyrics::decode(b"[ar:Artist]\r\n[ti:Title]\r\n")
    );
}

#[test]
fn files_over_the_size_cap_are_declined() {
    let line = b"[00:01.00]la\n";
    let mut at_cap = vec![b' '; MAX_BYTES];
    at_cap[..line.len()].copy_from_slice(line);
    assert!(sidecar_lyrics::decode(&at_cap).is_some());
    let mut over_cap = at_cap;
    over_cap.push(b' ');
    assert_eq!(None, sidecar_lyrics::decode(&over_cap));
}

#[test]
fn candidate_names_swap_the_extension_for_lrc_in_both_cases() {
    assert_eq!(
        vec!["Song.lrc", "Song.LRC"],
        sidecar_lyrics::candidate_names("Song.mp3")
    );
    assert_eq!(
        vec!["A.B side.lrc", "A.B side.LRC"],
        sidecar_lyrics::candidate_names("A.B side.flac")
    );
    assert_eq!(
        vec!["Song.lrc", "Song.LRC"],
        sidecar_lyrics::candidate_names("Song")
    );
    assert!(sidecar_lyrics::candidate_names("").is_empty());
    assert!(sidecar_lyrics::candidate_names("Song.lrc").is_empty());
}

fn one(time_ms: Option<i64>, text: &str) -> Lyrics {
    Lyrics {
        lines: vec![LyricLine {
            time_ms,
            text: text.to_string(),
        }],
    }
}

fn plain_embedded() -> Lyrics {
    one(None, "embedded plain")
}

fn synced_embedded() -> Lyrics {
    one(Some(1_000), "embedded synced")
}

fn plain_sidecar() -> Lyrics {
    one(None, "sidecar plain")
}

fn synced_sidecar() -> Lyrics {
    one(Some(1_000), "sidecar synced")
}

// Kotlin checks identity (assertSame); every fixture here has distinct text, so equality is the same test.

#[test]
fn choose_returns_null_only_when_both_are_missing() {
    assert_eq!(None, sidecar_lyrics::choose(None, None));
    assert_eq!(
        Some(plain_embedded()),
        sidecar_lyrics::choose(Some(plain_embedded()), None)
    );
    assert_eq!(
        Some(synced_embedded()),
        sidecar_lyrics::choose(Some(synced_embedded()), None)
    );
    assert_eq!(
        Some(plain_sidecar()),
        sidecar_lyrics::choose(None, Some(plain_sidecar()))
    );
    assert_eq!(
        Some(synced_sidecar()),
        sidecar_lyrics::choose(None, Some(synced_sidecar()))
    );
}

#[test]
fn choose_takes_synced_over_plain() {
    assert_eq!(
        Some(synced_embedded()),
        sidecar_lyrics::choose(Some(synced_embedded()), Some(plain_sidecar()))
    );
    assert_eq!(
        Some(synced_sidecar()),
        sidecar_lyrics::choose(Some(plain_embedded()), Some(synced_sidecar()))
    );
}

#[test]
fn choose_takes_the_sidecar_on_a_tie() {
    assert_eq!(
        Some(plain_sidecar()),
        sidecar_lyrics::choose(Some(plain_embedded()), Some(plain_sidecar()))
    );
    assert_eq!(
        Some(synced_sidecar()),
        sidecar_lyrics::choose(Some(synced_embedded()), Some(synced_sidecar()))
    );
}
