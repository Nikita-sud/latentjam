// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Kotlin/JVM string behaviours the text layer depends on, as a JDK 21 runs them.
//!
//! Kotlin strings are UTF-16. The hand-written matchers of this module's siblings walk `char`s
//! instead, which gives the same answers here: every pattern they replace consumes only BMP
//! characters, and the two places where `java.util.regex` looks at one UTF-16 unit are kept:
//! - a look-behind of one character class (`(?<![\p{L}\p{N}])`) reads the single unit before the
//!   position, so after a character above U+FFFF it sees a low surrogate (category Cs, no letter)
//!   and the look-behind passes ([`unit_before_is`]);
//! - a look-ahead or a class reads the whole code point at the position ([`char_at_is`]).
//!
//! `\s` and `\b` without `UNICODE_CHARACTER_CLASS` are ASCII on JDK 19 and later (JDK-8264160);
//! on JDK 17 `\b` used `Character.isLetterOrDigit`. The JVM the app's tests run on is JDK 21.

use crate::text::unicode::{is_letter, is_number};

/// Kotlin's `String.lowercase()` (`toLowerCase(Locale.ROOT)`, JDK 21 tables).
pub fn lowercase(s: &str) -> String {
    lj_library::kt::lowercase(s)
}

/// Kotlin's `String.trim()` (Kotlin's whitespace).
pub fn trim(s: &str) -> &str {
    lj_library::kt::trim(s)
}

/// Kotlin's `String.isBlank()`.
pub fn is_blank(s: &str) -> bool {
    lj_library::kt::is_blank(s)
}

/// Kotlin's `Char.isLetterOrDigit()` for one UTF-16 unit; a character above U+FFFF is two units,
/// neither a letter nor a digit.
pub fn is_letter_or_digit_unit(c: char) -> bool {
    lj_library::kt::is_letter_or_digit(c)
}

/// `String.equals(other, ignoreCase = true)`: same length, and unit by unit equal, equal
/// upper-cased or equal lower-cased after upper-casing (JDK 21 case tables; a character above
/// U+FFFF only equals itself, as its surrogate units have no case).
pub fn equals_ignore_case(a: &str, b: &str) -> bool {
    let mut x = a.chars();
    let mut y = b.chars();
    loop {
        match (x.next(), y.next()) {
            (None, None) => return true,
            (Some(c), Some(d)) if lj_library::kt::char_equals_ignore_case(c, d) => {}
            _ => return false,
        }
    }
}

/// `\s` of `java.util.regex` without `UNICODE_CHARACTER_CLASS`: `[ \t\n\x0B\f\r]`.
pub fn is_regex_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r')
}

/// The ASCII word character `\b` tests on JDK 19+: `[a-zA-Z0-9_]`.
pub fn is_ascii_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `\b` at `pos` of `chars` (ASCII word characters).
pub fn word_boundary(chars: &[char], pos: usize) -> bool {
    let before = pos > 0 && is_ascii_word(chars[pos - 1]);
    let after = pos < chars.len() && is_ascii_word(chars[pos]);
    before != after
}

/// Python's Unicode `\s` as the Kotlin sources spell it out (`WS` in ArtistSets.kt, `PY_SPACE` in
/// MetadataRerank.kt, `isPythonSpace`): `[\t\n\x0B\f\r\x1C-\x20\x85\xA0  -     　]`.
pub fn is_python_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{0B}'
            | '\u{0C}'
            | '\r'
            | '\u{1C}'..='\u{20}'
            | '\u{85}'
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

/// `[\p{L}\p{N}]` (with `underscore`, `[\p{L}\p{N}_]`) for the code point `c`.
pub fn is_letter_or_number(c: char, underscore: bool) -> bool {
    (underscore && c == '_') || is_letter(c as u32) || is_number(c as u32)
}

/// A one-character look-behind class as `java.util.regex` evaluates it at `pos`: on the single
/// UTF-16 unit before `pos`, so a character above U+FFFF counts as its low surrogate (Cs).
pub fn unit_before_is(chars: &[char], pos: usize, class: impl Fn(char) -> bool) -> bool {
    match pos.checked_sub(1).map(|p| chars[p]) {
        Some(c) if (c as u32) <= 0xFFFF => class(c),
        _ => false,
    }
}

/// A one-character look-ahead class at `pos` (the whole code point); false at the end.
pub fn char_at_is(chars: &[char], pos: usize, class: impl Fn(char) -> bool) -> bool {
    chars.get(pos).is_some_and(|&c| class(c))
}

/// Whether `chars[pos..]` starts with the ASCII `word`, case-insensitively when `ignore_case`
/// (`(?i)` without `UNICODE_CASE`: ASCII letters only).
pub fn starts_with_at(chars: &[char], pos: usize, word: &str, ignore_case: bool) -> bool {
    let n = word.len();
    if pos + n > chars.len() {
        return false;
    }
    word.chars().zip(&chars[pos..pos + n]).all(|(w, &c)| {
        if ignore_case {
            c.is_ascii() && c.eq_ignore_ascii_case(&w)
        } else {
            c == w
        }
    })
}

/// The length of the run of `class` characters starting at `pos`.
pub fn run_length(chars: &[char], pos: usize, class: impl Fn(char) -> bool) -> usize {
    chars[pos.min(chars.len())..]
        .iter()
        .take_while(|&&c| class(c))
        .count()
}

/// `Long.toULong().toString(36)`.
pub fn ulong_to_base36(value: i64) -> String {
    let mut v = value as u64;
    if v == 0 {
        return "0".to_string();
    }
    let mut digits = Vec::new();
    while v > 0 {
        let d = (v % 36) as u8;
        digits.push(if d < 10 { b'0' + d } else { b'a' + d - 10 });
        v /= 36;
    }
    digits.reverse();
    String::from_utf8(digits).unwrap_or_default()
}

/// `substringBeforeLast(delimiter)` with the default: the whole string when the delimiter is
/// absent.
pub fn substring_before_last(s: &str, delimiter: char) -> &str {
    match s.rfind(delimiter) {
        Some(at) => &s[..at],
        None => s,
    }
}

/// `String.split(Regex)` from Kotlin's JVM library over the non-overlapping matches `matches`
/// (char ranges, in order): every piece kept, empty ones included.
pub fn split_at_matches(chars: &[char], matches: &[(usize, usize)]) -> Vec<String> {
    if matches.is_empty() {
        return vec![chars.iter().collect()];
    }
    let mut out = Vec::with_capacity(matches.len() + 1);
    let mut last = 0;
    for &(start, end) in matches {
        out.push(chars[last..start].iter().collect());
        last = end;
    }
    out.push(chars[last..].iter().collect());
    out
}

/// Kotlin's `CharSequence.split(vararg delimiters: Char)`: every piece kept, empty ones included.
pub fn split_chars<'a>(s: &'a str, delimiters: &[char]) -> Vec<&'a str> {
    s.split(|c: char| delimiters.contains(&c)).collect()
}

/// `findAll` with a matcher that answers the match starting at `start` (its end), the way
/// `Matcher.find` walks: from the start, after a non-empty match at its end, after an empty one
/// one step further.
pub fn find_all(
    chars: &[char],
    mut matcher: impl FnMut(usize) -> Option<usize>,
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = 0;
    while from <= chars.len() {
        let mut found = None;
        for start in from..=chars.len() {
            if let Some(end) = matcher(start) {
                found = Some((start, end));
                break;
            }
        }
        let Some((start, end)) = found else { break };
        out.push((start, end));
        from = if end > start { end } else { end + 1 };
    }
    out
}

/// The string of a char range.
pub fn slice(chars: &[char], start: usize, end: usize) -> String {
    chars[start..end].iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base36_is_unsigned() {
        assert_eq!(ulong_to_base36(0), "0");
        assert_eq!(ulong_to_base36(35), "z");
        assert_eq!(ulong_to_base36(36), "10");
        assert_eq!(ulong_to_base36(-1), "3w5e11264sgsf");
    }

    #[test]
    fn substring_before_last_keeps_a_name_without_the_delimiter() {
        assert_eq!(substring_before_last("01.mp3", '.'), "01");
        assert_eq!(substring_before_last("a.b.flac", '.'), "a.b");
        assert_eq!(substring_before_last("name", '.'), "name");
    }

    #[test]
    fn the_look_behind_reads_one_unit() {
        let chars: Vec<char> = "\u{20000}ab".chars().collect();
        assert!(!unit_before_is(&chars, 1, |c| is_letter_or_number(
            c, false
        )));
        assert!(unit_before_is(&chars, 2, |c| is_letter_or_number(c, false)));
        assert!(!unit_before_is(&chars, 0, |_| true));
        assert!(char_at_is(&chars, 0, |c| is_letter_or_number(c, false)));
    }

    #[test]
    fn find_all_steps_past_empty_matches() {
        let chars: Vec<char> = "abc".chars().collect();
        assert_eq!(find_all(&chars, Some).len(), 4);
        assert_eq!(
            find_all(&chars, |s| (s < 3 && chars[s] == 'b').then_some(s + 1)),
            vec![(1, 2)]
        );
    }
}
