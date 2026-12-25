// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: the string rules LocalBackup.kt leans on (String.length, toLongOrNull, digitToIntOrNull,
// trim, isBlank, PayloadHex).

//! Kotlin's string rules as the backup codec needs them. Lengths are UTF-16 units, numbers are
//! parsed as `toLongOrNull` parses them (an optional sign, any Unicode decimal digit).

use lj_history::kotlin;
use lj_library::text_unicode::{normalize_unicode, UnicodeForm};

/// `String.length`: UTF-16 units. ASCII text (every file this codec writes) is its byte length.
pub fn len16(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        kotlin::utf16_len(s)
    }
}

/// Whether `s` is longer than `max` UTF-16 units, without counting when its bytes already fit.
pub fn longer16(s: &str, max: usize) -> bool {
    s.len() > max && len16(s) > max
}

/// `String.isBlank()` (the JVM's whitespace).
pub fn is_blank(s: &str) -> bool {
    kotlin::is_blank(s)
}

/// `String.trim()`.
pub fn trim(s: &str) -> &str {
    kotlin::trim(s)
}

/// `String.trimEnd()`.
pub fn trim_end(s: &str) -> &str {
    s.trim_end_matches(kotlin::is_whitespace)
}

/// `Char.isWhitespace()` on the JVM.
pub fn is_whitespace(c: char) -> bool {
    kotlin::is_whitespace(c)
}

/// `Char.isISOControl()`: U+0000..U+001F and U+007F..U+009F.
pub fn is_iso_control(c: char) -> bool {
    matches!(c, '\u{0000}'..='\u{001F}' | '\u{007F}'..='\u{009F}')
}

/// `String.toLongOrNull()`.
pub fn to_long(s: &str) -> Option<i64> {
    kotlin::to_long(s)
}

/// `String.toIntOrNull()`.
pub fn to_int(s: &str) -> Option<i32> {
    kotlin::to_int(s)
}

/// `String.toLongOrNull(16)`: an optional sign, then at least one hex digit (`Character.digit`).
pub fn to_long_hex(s: &str) -> Option<i64> {
    let units: Vec<u16> = s.encode_utf16().collect();
    let (&first, _) = units.split_first()?;
    let (negative, digits) = if first < u16::from(b'0') {
        if units.len() == 1 {
            return None;
        }
        match first {
            0x2D => (true, &units[1..]),
            0x2B => (false, &units[1..]),
            _ => return None,
        }
    } else {
        (false, &units[..])
    };
    let mut magnitude: i128 = 0;
    for &unit in digits {
        let digit = kotlin::digit_of(unit, 16)?;
        magnitude = magnitude * 16 + i128::from(digit);
        if magnitude > i128::from(i64::MAX) + 1 {
            return None;
        }
    }
    let value = if negative { -magnitude } else { magnitude };
    i64::try_from(value).ok()
}

/// `toBooleanStrictOrNull()`.
pub fn to_boolean_strict(s: &str) -> Option<bool> {
    match s {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

/// Lower-case hex of the UTF-8 bytes (`PayloadHex.encode`, the codec's field body).
pub fn hex(s: &str) -> String {
    let mut out = String::new();
    hex_into(s, &mut out);
    out
}

/// [`hex`], added to `out`.
pub fn hex_into(s: &str, out: &mut String) {
    out.reserve(s.len() * 2);
    for byte in s.bytes() {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
}

/// `PayloadHex.decode`: even-length ASCII hex (either case) of well-formed UTF-8, else `None`.
pub fn payload_hex_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let nibble = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks(2) {
        out.push(nibble(pair[0])? << 4 | nibble(pair[1])?);
    }
    String::from_utf8(out).ok()
}

/// `digitToIntOrNull(16)` over every UTF-16 unit of `s`, two a byte: `None` for an odd count or a
/// unit that is no hex digit (Unicode decimal digits and full-width letters count, as on the JVM).
pub fn field_hex_bytes(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    if s.is_ascii() {
        if !bytes.len().is_multiple_of(2) {
            return None;
        }
        let mut out = Vec::with_capacity(bytes.len() / 2);
        for pair in bytes.chunks(2) {
            let high = kotlin::digit_of(u16::from(pair[0]), 16)?;
            let low = kotlin::digit_of(u16::from(pair[1]), 16)?;
            out.push((high << 4 | low) as u8);
        }
        return Some(out);
    }
    let units: Vec<u16> = s.encode_utf16().collect();
    if !units.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(units.len() / 2);
    for pair in units.chunks(2) {
        let high = kotlin::digit_of(pair[0], 16)?;
        let low = kotlin::digit_of(pair[1], 16)?;
        out.push((high << 4 | low) as u8);
    }
    Some(out)
}

/// A track's tag as the resolver compares it (`normalizedBackupIdentity`): trimmed, lower-cased
/// as `String.lowercase()` does, every run of the JVM's `\s` (ASCII whitespace) made one space;
/// `None` when nothing is left. An untagged song is titled by its file name, which a Mac or an
/// iPhone gives back with its marks written apart ("й" as two characters), so the marks are
/// composed as well.
pub fn normalized_identity(value: Option<&str>) -> Option<String> {
    let lowered = lj_library::kt::lowercase(trim(value?));
    let collapsed = kotlin::collapse_ascii_whitespace(&lowered);
    if collapsed.is_ascii() {
        return (!collapsed.is_empty()).then_some(collapsed);
    }
    Some(normalize_unicode(&collapsed, UnicodeForm::Nfc))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identities_fold_case_and_ascii_runs_only() {
        assert_eq!(
            normalized_identity(Some("  Song \t B ")),
            Some("song b".into())
        );
        assert_eq!(
            normalized_identity(Some("a\u{00A0}\u{00A0}b")),
            Some("a\u{00A0}\u{00A0}b".into())
        );
        assert_eq!(normalized_identity(Some(" \u{3000} ")), None);
        assert_eq!(normalized_identity(None), None);
    }

    #[test]
    fn an_identity_is_one_in_either_spelling_of_its_letters() {
        assert_eq!(
            normalized_identity(Some("\u{41C}\u{43E}\u{418}\u{306}  Cafe\u{301}")),
            Some("\u{43C}\u{43E}\u{439} caf\u{e9}".into())
        );
        assert_ne!(
            normalized_identity(Some("Cafe")),
            normalized_identity(Some("Caf\u{e9}"))
        );
    }

    #[test]
    fn hex_longs_read_as_kotlin_reads_them() {
        assert_eq!(to_long_hex("ffd8343f"), Some(0xFFD8343F));
        assert_eq!(to_long_hex("+FF"), Some(255));
        assert_eq!(to_long_hex("-"), None);
        assert_eq!(to_long_hex("ffffffffffffffff"), None);
        assert_eq!(to_long_hex("\u{FF26}"), Some(15));
    }
}
