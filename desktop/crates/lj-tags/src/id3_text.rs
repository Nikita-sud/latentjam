// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3Text.kt
//
// Kotlin builds UTF-16 text unit by unit and may keep a lone surrogate; a Rust string cannot, so
// a lone surrogate becomes U+FFFD here. Both are one unit long and neither is a letter or digit.

use crate::id3_model::Id3Version;
use crate::kt;
use crate::text_repair::TextRepair;

/// ISO-8859-1. The only single-byte encoding ID3v2 defines.
pub const ISO_8859_1: u8 = 0;
/// UTF-16 with a mandatory byte order mark.
pub const UTF_16_WITH_BOM: u8 = 1;
/// UTF-16BE, no BOM. ID3v2.4 only.
pub const UTF_16BE: u8 = 2;
/// UTF-8. ID3v2.4 only.
pub const UTF_8: u8 = 3;

const NEXT_STRING_MARK: &str = "\u{0}\u{FEFF}";

/// Decodes `bytes[from, to)` with an ID3 `encoding` byte; `None` for an encoding outside 0..3.
pub fn decode(encoding: u8, bytes: &[u8], from: usize, to: usize) -> Option<String> {
    if from >= to {
        return Some(String::new());
    }
    let part = bytes.get(from..to.min(bytes.len()))?;
    match encoding {
        ISO_8859_1 => Some(decode_iso8859_1(part)),
        UTF_16_WITH_BOM => Some(decode_utf16_with_bom(part, true)),
        UTF_16BE => Some(decode_utf16(part, true)),
        UTF_8 => Some(kt::decode_utf8(part)),
        _ => None,
    }
}

/// [`decode`] for a string that follows another one in the same frame, the one beginning at
/// `first`: without a byte order mark of its own it takes the first string's order.
pub fn decode_after(
    encoding: u8,
    bytes: &[u8],
    first: usize,
    from: usize,
    to: usize,
) -> Option<String> {
    if encoding != UTF_16_WITH_BOM || from >= to || from < first + 2 {
        return decode(encoding, bytes, from, to);
    }
    let (Some(&a), Some(&b)) = (bytes.get(first), bytes.get(first + 1)) else {
        return decode(encoding, bytes, from, to);
    };
    let first_is_big_endian = match (a, b) {
        (0xFF, 0xFE) => false,
        (0xFE, 0xFF) => true,
        _ => return decode(encoding, bytes, from, to),
    };
    let part = bytes.get(from..to.min(bytes.len()))?;
    Some(decode_utf16_with_bom(part, first_is_big_endian))
}

/// Builds a text frame body: the encoding byte followed by the encoded text, no terminator.
pub fn encode_text_frame_body(text: &str, version: Id3Version) -> Vec<u8> {
    // An embedded NUL is the ID3v2.4 value separator.
    let clean = text.replace('\0', "");
    if is_unambiguous_latin1(&clean) {
        let mut out = Vec::with_capacity(1 + clean.len());
        out.push(ISO_8859_1);
        out.extend(clean.chars().map(|c| c as u32 as u8));
        return out;
    }
    match version {
        Id3Version::V2_4 => {
            let mut out = Vec::with_capacity(1 + clean.len());
            out.push(UTF_8);
            out.extend_from_slice(clean.as_bytes());
            out
        }
        Id3Version::V2_3 => {
            let mut out = vec![UTF_16_WITH_BOM, 0xFF, 0xFE];
            for unit in clean.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            out
        }
    }
}

/// True when every character has a single-byte ISO-8859-1 representation.
pub fn is_latin1(text: &str) -> bool {
    text.chars().all(|c| (c as u32) <= 0xFF)
}

/// True when `text` can go out as encoding 0 and read back as itself.
pub fn is_unambiguous_latin1(text: &str) -> bool {
    if !is_latin1(text) {
        return false;
    }
    if !text.chars().any(|c| (c as u32) >= 0x80) {
        return true;
    }
    let bytes: Vec<u8> = text.chars().map(|c| c as u32 as u8).collect();
    TextRepair::decode_utf8_strict(&bytes).is_none()
}

/// Reverses ID3 unsynchronisation: every `$FF $00` pair becomes a lone `$FF`.
pub fn deunsynchronise(bytes: &[u8], from: usize, to: usize) -> Vec<u8> {
    let part = bytes.get(from..to.min(bytes.len())).unwrap_or(&[]);
    let mut out = Vec::with_capacity(part.len());
    let mut i = 0;
    while let Some(&b) = part.get(i) {
        out.push(b);
        i += 1;
        if b == 0xFF && part.get(i) == Some(&0) {
            i += 1;
        }
    }
    out
}

/// Encoding 0: Latin-1, unless a high byte is there and the whole is strict UTF-8.
fn decode_iso8859_1(part: &[u8]) -> String {
    if part.iter().any(|&b| b >= 0x80) {
        if let Some(s) = TextRepair::decode_utf8_strict(part) {
            return s;
        }
    }
    decode_latin1(part)
}

pub fn decode_latin1(part: &[u8]) -> String {
    part.iter().map(|&b| char::from(b)).collect()
}

fn decode_utf16_with_bom(part: &[u8], unmarked_big_endian: bool) -> String {
    if part.len() < 2 {
        return String::new();
    }
    let text = match (part.first(), part.get(1)) {
        (Some(0xFF), Some(0xFE)) => decode_utf16(part.get(2..).unwrap_or(&[]), false),
        (Some(0xFE), Some(0xFF)) => decode_utf16(part.get(2..).unwrap_or(&[]), true),
        // The mark is mandatory but plenty of tags omit it.
        _ => decode_utf16(part, unmarked_big_endian),
    };
    // A frame of several strings may carry the mark before each of them.
    if text.contains(NEXT_STRING_MARK) {
        text.replace(NEXT_STRING_MARK, "\0")
    } else {
        text
    }
}

/// UTF-16 code units, an odd last byte dropped.
pub fn utf16_units(part: &[u8], big_endian: bool) -> Vec<u16> {
    part.chunks_exact(2)
        .map(|pair| {
            if big_endian {
                u16::from_be_bytes([pair[0], pair[1]])
            } else {
                u16::from_le_bytes([pair[0], pair[1]])
            }
        })
        .collect()
}

fn decode_utf16(part: &[u8], big_endian: bool) -> String {
    String::from_utf16_lossy(&utf16_units(part, big_endian))
}
