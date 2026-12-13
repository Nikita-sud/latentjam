// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: the standard-library string rules the tag code relies on (kotlin.text).
//
// Kotlin strings are UTF-16 and its character tests differ from Rust's in small ways. Every rule
// here copies what Kotlin does, so the ported code gives the same answers.

/// Kotlin's `Char.isWhitespace()`: differs from Rust's `char::is_whitespace` (Kotlin counts
/// U+001C..U+001F, Rust counts U+0085).
pub fn is_whitespace(c: char) -> bool {
    let ch = c as u32;
    (0x0009..=0x000d).contains(&ch)
        || (0x001c..=0x0020).contains(&ch)
        || ch == 0x00a0
        || (ch > 0x1000
            && (ch == 0x1680
                || (0x2000..=0x200a).contains(&ch)
                || ch == 0x2028
                || ch == 0x2029
                || ch == 0x202f
                || ch == 0x205f
                || ch == 0x3000))
}

/// Kotlin's `String.trim()`.
pub fn trim(s: &str) -> &str {
    s.trim_matches(is_whitespace)
}

/// Kotlin's `String.trimEnd()`.
pub fn trim_end(s: &str) -> &str {
    s.trim_end_matches(is_whitespace)
}

/// Kotlin's `isBlank()`.
pub fn is_blank(s: &str) -> bool {
    s.chars().all(is_whitespace)
}

/// The first code point of each run of ten decimal digits (category Nd) in the Basic
/// Multilingual Plane. Kotlin tests one UTF-16 unit at a time, so digits outside the BMP are
/// never digits there.
const DIGIT_ZEROS: [u32; 37] = [
    0x0030, 0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6,
    0x0D66, 0x0DE6, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80,
    0x1A90, 0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0,
    0xFF10,
];

/// The decimal value of a Unicode digit, as Kotlin's `digitToIntOrNull()` gives it.
pub fn digit_value(c: char) -> Option<u32> {
    let ch = c as u32;
    DIGIT_ZEROS
        .iter()
        .find(|&&zero| ch >= zero && ch < zero + 10)
        .map(|&zero| ch - zero)
}

/// Kotlin's `Char.isDigit()`: any decimal digit, not only ASCII.
pub fn is_digit(c: char) -> bool {
    digit_value(c).is_some()
}

/// Kotlin's `String.toLongOrNull()` in base 10, with an optional leading sign and Unicode digits.
pub fn to_long_or_null(s: &str) -> Option<i64> {
    let mut chars = s.chars().peekable();
    let first = *chars.peek()?;
    let negative = if first < '0' {
        if s.chars().count() == 1 {
            return None;
        }
        chars.next();
        match first {
            '-' => true,
            '+' => false,
            _ => return None,
        }
    } else {
        false
    };
    let mut value: i128 = 0;
    for c in chars {
        let digit = digit_value(c)?;
        value = value * 10 + i128::from(digit);
        if value > i128::from(i64::MAX) + 1 {
            return None;
        }
    }
    let value = if negative { -value } else { value };
    i64::try_from(value).ok()
}

/// Kotlin's `String.toIntOrNull()`.
pub fn to_int_or_null(s: &str) -> Option<i32> {
    to_long_or_null(s).and_then(|v| i32::try_from(v).ok())
}

/// Kotlin's `uppercase()` (locale-independent, full mapping).
pub fn uppercase(s: &str) -> String {
    s.to_uppercase()
}

/// Kotlin's `lowercase()` (locale-independent, full mapping).
pub fn lowercase(s: &str) -> String {
    s.to_lowercase()
}

/// Kotlin's `Char.uppercaseChar()`: the one-character mapping, the character itself when the
/// full mapping is longer. Characters outside the BMP are two UTF-16 units in Kotlin, neither of
/// which has a case.
fn uppercase_char(c: char) -> char {
    if (c as u32) > 0xFFFF {
        return c;
    }
    let mut up = c.to_uppercase();
    match (up.next(), up.next()) {
        (Some(u), None) => u,
        _ => c,
    }
}

fn lowercase_char(c: char) -> char {
    if (c as u32) > 0xFFFF {
        return c;
    }
    let mut low = c.to_lowercase();
    match (low.next(), low.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

/// Kotlin's `String.equals(other, ignoreCase = true)`.
pub fn equals_ignore_case(a: &str, b: &str) -> bool {
    let mut x = a.chars();
    let mut y = b.chars();
    loop {
        match (x.next(), y.next()) {
            (None, None) => return true,
            (Some(c), Some(d)) => {
                if c == d {
                    continue;
                }
                let (uc, ud) = (uppercase_char(c), uppercase_char(d));
                if uc == ud || lowercase_char(uc) == lowercase_char(ud) {
                    continue;
                }
                return false;
            }
            _ => return false,
        }
    }
}

/// Length in UTF-16 units, Kotlin's `String.length`.
pub fn len16(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Kotlin's `take(n)` counted in UTF-16 units; a pair cut in half leaves U+FFFD, as the lone
/// surrogate Kotlin keeps there is no digit or letter either.
pub fn take16(s: &str, n: usize) -> String {
    let units: Vec<u16> = s.encode_utf16().take(n).collect();
    String::from_utf16_lossy(&units)
}

/// Kotlin's `ByteArray.decodeToString()`: malformed UTF-8 becomes U+FFFD.
pub fn decode_utf8(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Kotlin's `substringAfter(delimiter, missing)`.
pub fn substring_after(s: &str, delimiter: char, missing: &str) -> String {
    match s.find(delimiter) {
        Some(i) => s[i + delimiter.len_utf8()..].to_string(),
        None => missing.to_string(),
    }
}

/// Kotlin's `substringBefore(delimiter)`.
pub fn substring_before(s: &str, delimiter: char) -> &str {
    match s.find(delimiter) {
        Some(i) => &s[..i],
        None => s,
    }
}

/// Kotlin's `lineSequence()`: lines split at CRLF, LF or CR.
pub fn lines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes.get(i) {
            Some(b'\n') => {
                out.push(&s[start..i]);
                i += 1;
                start = i;
            }
            Some(b'\r') => {
                out.push(&s[start..i]);
                i += 1;
                if bytes.get(i) == Some(&b'\n') {
                    i += 1;
                }
                start = i;
            }
            _ => i += 1,
        }
    }
    out.push(&s[start..]);
    out
}

/// Keeps the first of every group of strings equal after `lowercase()` (`distinctBy { it.lowercase() }`).
pub fn distinct_by_lowercase(values: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    values
        .into_iter()
        .filter(|v| seen.insert(lowercase(v)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digit_runs_are_numeric() {
        for zero in DIGIT_ZEROS {
            for d in 0..10 {
                let c = char::from_u32(zero + d).expect("digit");
                assert!(c.is_numeric(), "{:X}", zero + d);
            }
        }
    }

    #[test]
    fn to_int_follows_kotlin() {
        assert_eq!(to_int_or_null("17"), Some(17));
        assert_eq!(to_int_or_null("+17"), Some(17));
        assert_eq!(to_int_or_null("-1"), Some(-1));
        assert_eq!(to_int_or_null("+"), None);
        assert_eq!(to_int_or_null(""), None);
        assert_eq!(to_int_or_null("2147483648"), None);
        assert_eq!(to_int_or_null("-2147483648"), Some(i32::MIN));
        assert_eq!(to_int_or_null("\u{0661}\u{0669}"), Some(19));
        assert_eq!(to_long_or_null("9223372036854775808"), None);
        assert_eq!(to_long_or_null("-9223372036854775808"), Some(i64::MIN));
    }

    #[test]
    fn whitespace_follows_kotlin() {
        assert_eq!(trim("\u{1F} a \u{A0}"), "a");
        assert_eq!(trim("\u{85}a"), "\u{85}a");
    }

    #[test]
    fn ignore_case_follows_kotlin() {
        assert!(equals_ignore_case("genre", "GENRE"));
        assert!(equals_ignore_case("ARTıSTS", "artists"));
        assert!(!equals_ignore_case("genre", "genres"));
    }

    #[test]
    fn lines_split_like_kotlin() {
        assert_eq!(lines("a\r\nb\rc\nd"), vec!["a", "b", "c", "d"]);
        assert_eq!(lines("a\n"), vec!["a", ""]);
        assert_eq!(lines(""), vec![""]);
    }
}
