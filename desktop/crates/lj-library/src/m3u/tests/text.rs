// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: ImportedTextTest.kt (the decoding half; the matching half is in tests/import.rs).

use crate::m3u::text::*;

const TEXT: &str = "#EXTM3U\n/storage/emulated/0/Music/Beyoncé/Déjà Vu – Live.mp3\n";

pub(super) fn windows1252(value: &str) -> Vec<u8> {
    value
        .chars()
        .map(|c| match c {
            '–' => 0x96,
            _ => u8::try_from(u32::from(c)).expect("in this test's subset of Windows-1252"),
        })
        .collect()
}

pub(super) fn utf16(value: &str, little_endian: bool) -> Vec<u8> {
    let mut out = if little_endian {
        vec![0xFF, 0xFE]
    } else {
        vec![0xFE, 0xFF]
    };
    for unit in value.encode_utf16() {
        if little_endian {
            out.extend(unit.to_le_bytes());
        } else {
            out.extend(unit.to_be_bytes());
        }
    }
    out
}

/// `value` as a Windows tool with the Cyrillic code page writes it: one byte a character.
pub(super) fn windows1251(value: &str) -> Vec<u8> {
    value
        .chars()
        .map(|c| match c {
            _ if (c as u32) < 0x80 => c as u8,
            'А'..='я' => (c as u32 - 0x410 + 0xC0) as u8,
            'ё' => 0xB8,
            'Ё' => 0xA8,
            _ => panic!("not in this test's subset of Windows-1251: {c}"),
        })
        .collect()
}

/// The same for the Central European code page (Romanian, Polish, Czech).
pub(super) fn windows1250(value: &str) -> Vec<u8> {
    value
        .chars()
        .map(|c| match c {
            'ă' => 0xE3,
            'â' => 0xE2,
            'î' => 0xEE,
            'ł' => 0xB3,
            'ó' => 0xF3,
            'ż' => 0xBF,
            'ś' => 0x9C,
            _ if (c as u32) < 0x80 => c as u8,
            _ => panic!("not in this test's subset of Windows-1250: {c}"),
        })
        .collect()
}

#[test]
fn utf8_is_read_as_utf8() {
    let read = decode_playlist_bytes(TEXT.as_bytes());
    assert_eq!(read.text, TEXT);
    assert_eq!(read.encoding, TextEncoding::Utf8);
}

#[test]
fn a_utf8_mark_is_dropped_and_reported() {
    // Deliberate difference: the phone keeps the mark for its parser, which drops it there.
    let mut marked = vec![0xEF, 0xBB, 0xBF];
    marked.extend(TEXT.as_bytes());
    let read = decode_playlist_bytes(&marked);
    assert_eq!(read.text, TEXT);
    assert_eq!(read.encoding, TextEncoding::Utf8Bom);
}

#[test]
fn the_ansi_code_page_is_not_replaced_by_question_marks() {
    let read = decode_playlist_bytes(&windows1252(TEXT));
    assert_eq!(read.text, TEXT);
    assert_eq!(read.encoding, TextEncoding::Windows1252);
    assert!(read.encoding.is_ansi());
}

#[test]
fn utf16_with_a_mark_is_decoded_in_both_byte_orders() {
    let le = decode_playlist_bytes(&utf16(TEXT, true));
    assert_eq!(
        (le.text.as_str(), le.encoding),
        (TEXT, TextEncoding::Utf16Le)
    );
    let be = decode_playlist_bytes(&utf16(TEXT, false));
    assert_eq!(
        (be.text.as_str(), be.encoding),
        (TEXT, TextEncoding::Utf16Be)
    );
    // Characters above U+FFFF are surrogate pairs in UTF-16.
    let emoji = "2000s rock💥.m3u";
    assert_eq!(decode_playlist_bytes(&utf16(emoji, true)).text, emoji);
}

#[test]
fn broken_utf16_reads_as_replacement_characters_and_drops_an_odd_byte() {
    // A lone high surrogate, then 'a', then one stray byte.
    let bytes = [0xFF, 0xFE, 0x00, 0xD8, 0x61, 0x00, 0x62];
    assert_eq!(decode_playlist_bytes(&bytes).text, "\u{FFFD}a");
    assert_eq!(decode_playlist_bytes(&[0xFF, 0xFE]).text, "");
    assert_eq!(decode_playlist_bytes(&[]).text, "");
}

#[test]
fn a_utf8_mark_in_front_of_ansi_bytes_reads_the_whole_file_as_the_code_page() {
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend(windows1252("Café"));
    let read = decode_playlist_bytes(&bytes);
    assert_eq!(read.encoding, TextEncoding::Windows1252);
    assert_eq!(read.text, "ï»¿Café");
}

#[test]
fn only_an_ansi_reading_has_other_readings_and_they_keep_every_byte() {
    assert!(decode_playlist_bytes(&windows1251("Кино"))
        .encoding
        .is_ansi());
    assert!(!decode_playlist_bytes("Кино é".as_bytes())
        .encoding
        .is_ansi());
    assert!(!decode_playlist_bytes(&utf16("Кино", true))
        .encoding
        .is_ansi());
    assert!(!decode_playlist_bytes(b"plain").encoding.is_ansi());

    let every_byte: Vec<u8> = (0..=255).collect();
    let read = decode_playlist_bytes(&every_byte);
    assert_eq!(read.encoding, TextEncoding::Windows1252);
    let [(cyrillic_encoding, cyrillic), (central_encoding, central)] =
        other_code_page_readings(&every_byte);
    assert_eq!(cyrillic_encoding, TextEncoding::Windows1251);
    assert_eq!(central_encoding, TextEncoding::Windows1250);
    let cyrillic: Vec<char> = cyrillic.chars().collect();
    let central: Vec<char> = central.chars().collect();
    let western: Vec<char> = read.text.chars().collect();
    assert_eq!(cyrillic.len(), 256);
    assert_eq!(central.len(), 256);
    assert_eq!(western.len(), 256);
    assert_eq!(cyrillic[..128], western[..128]);
    assert_eq!(String::from_iter(&cyrillic[0xC0..0xC3]), "АБВ");
    assert_eq!(
        String::from_iter([cyrillic[0xFF], cyrillic[0xB8], cyrillic[0xB9]]),
        "яё№"
    );
    assert_eq!(
        String::from_iter([
            central[0xA3],
            central[0xB9],
            central[0xBA],
            central[0xAF],
            central[0xE3],
            central[0xFE]
        ]),
        "ŁąşŻăţ"
    );
    assert_eq!(cyrillic[0x98], '\u{FFFD}');
    // The five bytes Windows-1252 leaves unassigned keep their C1 code points.
    assert_eq!(western[0x81], '\u{81}');
    assert_eq!(western[0x80], '€');
    let [(_, kino), _] = other_code_page_readings(&windows1251("Группа крови"));
    assert_eq!(kino, "Группа крови");
}

#[test]
fn percent_escaped_bytes_are_utf8_when_they_can_be() {
    assert_eq!(decode_utf8_or_windows1252("é".as_bytes()), "é");
    assert_eq!(decode_utf8_or_windows1252(&[0xE9]), "é");
}

#[test]
fn the_central_european_reading_spells_its_letters() {
    let bytes = windows1250("Dă-mi mâna în zori, żółte kalendarze, śnieg");
    assert_eq!(
        decode_playlist_bytes(&bytes).encoding,
        TextEncoding::Windows1252
    );
    let [_, (_, central)] = other_code_page_readings(&bytes);
    assert_eq!(central, "Dă-mi mâna în zori, żółte kalendarze, śnieg");
}
