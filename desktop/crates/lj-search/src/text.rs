// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! How a name and a query are read for search (`normalizeSearchText`, `spacedSearchText`,
//! `searchTokens`, SearchScreen.kt:1234-1284).
//!
//! Kotlin walks the folded text one UTF-16 unit at a time: a character above U+FFFF is two
//! surrogate units, neither a letter, a digit nor a mark, so it separates words. Walking by `char`
//! gives the same text: the [`lj_library::kt`] classes and [`is_combining_mark`] answer false for
//! such a character, and two separators in a row collapse to one space either way.

use lj_library::kt;
use lj_playback::search_fold;
use lj_smart::text::unicode::{is_letter, is_letter_number_or_mark, is_number};

/// The characters read as spaces in the other reading of a name (`SEARCH_JOINERS`): hyphen,
/// slash, underscore and the two typographic hyphens.
pub const SEARCH_JOINERS: &[char] = &['-', '/', '_', '\u{2010}', '\u{2011}'];

/// A plus that stands between two words, said "and" (`SPACED_PLUS`).
pub const SPACED_PLUS: &str = " + ";

/// `Char.isCombiningMark()`: general category Mn, Mc or Me, for one UTF-16 unit.
pub fn is_combining_mark(c: char) -> bool {
    let cp = c as u32;
    cp <= 0xFFFF && is_letter_number_or_mark(cp) && !is_letter(cp) && !is_number(cp)
}

/// `isNonSpacingMark || isCombiningSpacingMark` for one UTF-16 unit (Mn or Mc, not Me), what the
/// lyric word rule keeps inside a word.
pub(crate) fn is_word_mark(c: char) -> bool {
    // Me (enclosing) marks are the only marks that are neither.
    is_combining_mark(c) && !is_enclosing_mark(c as u32)
}

/// General category Me in the BMP (Unicode 15.0): U+0488-0489, U+1ABE, U+20DD-20E0, U+20E2-20E4,
/// U+A670-A672.
fn is_enclosing_mark(cp: u32) -> bool {
    matches!(cp, 0x0488..=0x0489 | 0x1ABE | 0x20DD..=0x20E0 | 0x20E2..=0x20E4 | 0xA670..=0xA672)
}

/// `normalizeSearchText`: the search fold ([`search_fold::fold`]), then single-spaced runs of
/// letters and digits; a mark the fold kept stays with the letter before it.
pub fn normalize_search_text(value: &str) -> String {
    let folded = search_fold::fold(value);
    let mut out = String::with_capacity(folded.len());
    let mut previous_space = true;
    for c in folded.chars() {
        if kt::is_letter_or_digit(c) {
            out.push(c);
            previous_space = false;
        } else if is_combining_mark(c) {
            // A mark the fold kept is part of the letter before it; one with no letter before
            // it is dropped.
            if !previous_space {
                out.push(c);
            }
        } else if !previous_space {
            out.push(' ');
            previous_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// `searchTokens`: the words of a normalized text.
pub fn search_tokens(value: &str) -> Vec<&str> {
    value.split(' ').filter(|t| !kt::is_blank(t)).collect()
}

/// `spacedSearchText`: `value` normalized with its hyphens, slashes and underscores read as
/// spaces (and, when `spoken`, an `&` or a spaced `+` read as "and"), or `None` where that is the
/// reading `normalized` already gives, or either is missing.
pub fn spaced_search_text(
    value: Option<&str>,
    normalized: Option<&str>,
    spoken: bool,
) -> Option<String> {
    let (value, normalized) = (value?, normalized?);
    let said = spoken && (value.contains('&') || value.contains(SPACED_PLUS));
    if !said && !value.contains(SEARCH_JOINERS) {
        return None;
    }
    let text = if said {
        value.replace(SPACED_PLUS, " and ").replace('&', " and ")
    } else {
        value.to_owned()
    };
    let joined: String = text
        .chars()
        .map(|c| if SEARCH_JOINERS.contains(&c) { ' ' } else { c })
        .collect();
    let spaced = normalize_search_text(&joined);
    (!spaced.is_empty() && spaced != normalized).then_some(spaced)
}

/// What stands before each "ph" of a [written reading](written_readings), its own pairs made one, as
/// in the typed text the fold has been over: "filadel" of "philadelphia".
pub(crate) fn before_each_ph(text: &str) -> impl Iterator<Item = String> + '_ {
    text.match_indices("ph")
        .map(|(at, _)| text[..at].replace("ph", "f"))
}

/// `writtenReadings`: `name` in both readings of the index, its "ph" left as it is: folded letter
/// by letter, no pair is made one.
pub(crate) fn written_readings(name: &str) -> Vec<String> {
    let read = |joiners: &[char]| {
        let mut out = String::with_capacity(name.len());
        let add = |c: char, out: &mut String| {
            if kt::is_letter_or_digit(c) || is_combining_mark(c) {
                out.push(c);
            } else if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
        };
        let mut utf8 = [0u8; 4];
        for letter in name.chars() {
            if joiners.contains(&letter) {
                out.push(' ');
            }
            if letter.is_ascii() {
                // What the fold makes of it, without a text for each letter: punctuation goes.
                if letter.is_ascii_alphanumeric() || kt::is_whitespace(letter) {
                    add(letter.to_ascii_lowercase(), &mut out);
                }
            } else {
                for folded in search_fold::fold(letter.encode_utf8(&mut utf8)).chars() {
                    add(folded, &mut out);
                }
            }
        }
        out
    };
    if name.contains(SEARCH_JOINERS) {
        vec![read(&[]), read(SEARCH_JOINERS)]
    } else {
        vec![read(&[])]
    }
}

/// The length of a text in UTF-16 units (Kotlin's `String.length`).
pub fn len16(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        s.chars().map(char::len_utf16).sum()
    }
}
