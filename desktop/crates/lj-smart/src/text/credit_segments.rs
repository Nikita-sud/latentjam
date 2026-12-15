// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `CreditSegments.kt` (core/smart, `smart.text`): "Don't recommend artist" by whole
//! segments of a credit. An excluded name hides a track when it equals a whole segment of
//! - the credit, split at `& , / x vs with feat ft featuring` (never when the pack knows the whole
//!   credit as one artist);
//! - a feat. / prod. clause of the title, or a bracketed "(by X)";
//! - a " - " segment of the title when the credit is empty, or a later one the pack knows as an
//!   artist (never a movement or version name).
//!
//! A name of several artists needs all of its segments. The Kotlin's regular expressions (`SEP`,
//! `CLAUSE`, `BY_CLAUSE`) are matched by hand-written code that quotes them.

use super::unicode::{is_nonspacing_mark, normalize_unicode, UnicodeForm};
use crate::kt::strings::{
    find_all, is_blank, is_letter_or_number, is_regex_space, lowercase, run_length, slice,
    split_at_matches, starts_with_at, trim, unit_before_is, word_boundary,
};

/// Words a title's " - " part or clause uses for a version of the song (`VERSION_WORDS`).
const VERSION_WORDS: [&str; 27] = [
    "live",
    "mono",
    "stereo",
    "remaster",
    "remastered",
    "edit",
    "radio edit",
    "mix",
    "remix",
    "demo",
    "acoustic",
    "instrumental",
    "original",
    "original mix",
    "extended",
    "extended mix",
    "single version",
    "album version",
    "version",
    "bonus track",
    "explicit",
    "clean",
    "intro",
    "outro",
    "interlude",
    "unplugged",
    "reprise",
];

/// Names of a work's parts (`MOVEMENTS`).
const MOVEMENTS: [&str; 30] = [
    "air",
    "aria",
    "adagio",
    "andante",
    "allegro",
    "allegretto",
    "largo",
    "lento",
    "presto",
    "vivace",
    "moderato",
    "scherzo",
    "rondo",
    "minuet",
    "menuet",
    "gavotte",
    "gigue",
    "sarabande",
    "courante",
    "prelude",
    "fugue",
    "overture",
    "finale",
    "intermezzo",
    "nocturne",
    "berceuse",
    "toccata",
    "chaconne",
    "passacaglia",
    "requiem",
];

/// `SEP` at `start`, the end of the match:
/// `\s*(?:&|,|/|\bfeat\b\.?|\bft\b\.?|\bfeaturing\b)\s*|\s+(?:and|x|vs\.?|with)\s+` (`\s`, `\b`
/// ASCII).
fn sep_at(chars: &[char], start: usize) -> Option<usize> {
    let ws = run_length(chars, start, is_regex_space);
    let e = start + ws;
    let keyword_end = match chars.get(e) {
        Some('&' | ',' | '/') => Some(e + 1),
        _ => ["feat", "ft", "featuring"].iter().find_map(|w| {
            let end = e + w.len();
            (starts_with_at(chars, e, w, false)
                && word_boundary(chars, e)
                && word_boundary(chars, end))
            .then(|| {
                if *w != "featuring" && chars.get(end) == Some(&'.') {
                    end + 1
                } else {
                    end
                }
            })
        }),
    };
    if let Some(end) = keyword_end {
        return Some(end + run_length(chars, end, is_regex_space));
    }
    if ws == 0 {
        return None;
    }
    let mut ends: Vec<usize> = Vec::new();
    for w in ["and", "x"] {
        if starts_with_at(chars, e, w, false) {
            ends.push(e + w.len());
        }
    }
    if starts_with_at(chars, e, "vs", false) {
        if chars.get(e + 2) == Some(&'.') {
            ends.push(e + 3);
        }
        ends.push(e + 2);
    }
    if starts_with_at(chars, e, "with", false) {
        ends.push(e + 4);
    }
    ends.into_iter().find_map(|end| {
        let after = run_length(chars, end, is_regex_space);
        (after > 0).then_some(end + after)
    })
}

/// The `CLAUSE` keywords in the order the engine tries them, each with its end: `feat\.?`,
/// `ft\.?`, `featuring`, `produced\s+by`, `prod\.?\s+by`, `prod\.?`.
fn clause_keywords(chars: &[char], p: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let dotted = |out: &mut Vec<usize>, w: &str| {
        if starts_with_at(chars, p, w, false) {
            let end = p + w.len();
            if chars.get(end) == Some(&'.') {
                out.push(end + 1);
            }
            out.push(end);
        }
    };
    dotted(&mut out, "feat");
    dotted(&mut out, "ft");
    if starts_with_at(chars, p, "featuring", false) {
        out.push(p + 9);
    }
    let then_by = |q: usize| {
        let ws = run_length(chars, q, is_regex_space);
        (ws > 0 && starts_with_at(chars, q + ws, "by", false)).then_some(q + ws + 2)
    };
    if starts_with_at(chars, p, "produced", false) {
        if let Some(end) = then_by(p + 8) {
            out.push(end);
        }
    }
    if starts_with_at(chars, p, "prod", false) {
        let end = p + 4;
        if chars.get(end) == Some(&'.') {
            if let Some(e) = then_by(end + 1) {
                out.push(e);
            }
        }
        if let Some(e) = then_by(end) {
            out.push(e);
        }
        if chars.get(end) == Some(&'.') {
            out.push(end + 1);
        }
        out.push(end);
    }
    out
}

fn is_bracket(c: char) -> bool {
    matches!(c, '(' | ')' | '[' | ']')
}

/// The look-ahead `(?=\s+-\s+|[()\[\]]|$)` at `g`.
fn clause_stop(chars: &[char], g: usize) -> bool {
    if g == chars.len() || is_bracket(chars[g]) {
        return true;
    }
    let ws = run_length(chars, g, is_regex_space);
    ws > 0
        && chars.get(g + ws) == Some(&'-')
        && chars.get(g + ws + 1).is_some_and(|&c| is_regex_space(c))
}

/// `CLAUSE` at `start`: the end of the match and group 1's range:
/// `(?<![\p{L}\p{N}])(?:feat\.?|ft\.?|featuring|produced\s+by|prod\.?\s+by|prod\.?)\s+([^()\[\]]*?)(?=\s+-\s+|[()\[\]]|$)`.
fn clause_at(chars: &[char], start: usize) -> Option<(usize, usize, usize)> {
    if unit_before_is(chars, start, |c| is_letter_or_number(c, false)) {
        return None;
    }
    for end in clause_keywords(chars, start) {
        let ws = run_length(chars, end, is_regex_space);
        if ws == 0 {
            continue;
        }
        let g0 = end + ws;
        // The lazy group stops at the first look-ahead hit; a bracket or the end always is one.
        let mut g = g0;
        while !clause_stop(chars, g) {
            g += 1;
        }
        return Some((g, g0, g));
    }
    None
}

/// `BY_CLAUSE` at `start`: the end of the match and group 1's range:
/// `[(\[]\s*by\s+([^()\[\]]+?)\s*[)\]]`.
fn by_clause_at(chars: &[char], start: usize) -> Option<(usize, usize, usize)> {
    if !matches!(chars.get(start), Some('(' | '[')) {
        return None;
    }
    let e = start + 1 + run_length(chars, start + 1, is_regex_space);
    if !starts_with_at(chars, e, "by", false) {
        return None;
    }
    let ws = run_length(chars, e + 2, is_regex_space);
    if ws == 0 {
        return None;
    }
    let q = e + 2 + ws;
    // Lazy group of at least one non-bracket, then spaces and a closer.
    let mut g = q + 1;
    while g <= chars.len() && !is_bracket(chars[g - 1]) {
        let h = g + run_length(chars, g, is_regex_space);
        if matches!(chars.get(h), Some(')' | ']')) {
            return Some((h + 1, q, g));
        }
        g += 1;
    }
    // A closer right after the spaces: the group takes the last space when there are two.
    if ws >= 2 && matches!(chars.get(q), Some(')' | ']')) {
        return Some((q + 1, q - 1, q));
    }
    None
}

/// A hand matcher: at a start, the end of the match and group 1's range.
type GroupMatcher = fn(&[char], usize) -> Option<(usize, usize, usize)>;

fn groups(chars: &[char], at: GroupMatcher) -> Vec<String> {
    find_all(chars, |s| at(chars, s).map(|m| m.0))
        .into_iter()
        .filter_map(|(s, _)| at(chars, s).map(|(_, g0, g1)| slice(chars, g0, g1)))
        .collect()
}

/// `CreditSegments.fold`: lower case without diacritics (NFD, non-spacing marks dropped).
pub fn fold(s: &str) -> String {
    normalize_unicode(&lowercase(s), UnicodeForm::Nfd)
        .chars()
        .filter(|&c| !is_nonspacing_mark(c as u32))
        .collect()
}

fn segments(s: &str, known_whole: &dyn Fn(&str) -> bool) -> Vec<String> {
    if known_whole(trim(s)) {
        return vec![trim(&fold(s)).to_string()];
    }
    let folded = fold(s);
    let chars: Vec<char> = folded.chars().collect();
    let cuts = find_all(&chars, |st| sep_at(&chars, st));
    split_at_matches(&chars, &cuts)
        .into_iter()
        .map(|p| {
            p.trim_matches(|c: char| matches!(c, ' ' | '(' | ')' | '[' | ']' | '.' | '-'))
                .to_string()
        })
        .filter(|p| !p.is_empty())
        .collect()
}

fn segment_match(s: &str, name: &str, known_whole: &dyn Fn(&str) -> bool) -> bool {
    let n = trim(&fold(name)).to_string();
    let whole = trim(&fold(s)).to_string();
    if n.is_empty() || whole.is_empty() {
        return false;
    }
    if whole == n {
        return true;
    }
    let parts = segments(s, known_whole);
    let want = segments(name, known_whole);
    if want.len() > 1 {
        want.iter().all(|w| parts.contains(w))
    } else {
        parts.contains(&n)
    }
}

/// `CreditSegments.matches`: whether `name` is a whole segment of `credit` or `title`;
/// `known_whole` says the pack knows a string as one artist.
pub fn matches(name: &str, credit: &str, title: &str, known_whole: &dyn Fn(&str) -> bool) -> bool {
    if segment_match(credit, name, known_whole) {
        return true;
    }
    // "Comfortably Numb - Live" names a version, not the band Live: such names match the credit
    // only.
    if VERSION_WORDS.contains(&trim(&fold(name))) {
        return false;
    }
    let t = fold(title);
    let t_chars: Vec<char> = t.chars().collect();
    if groups(&t_chars, clause_at)
        .iter()
        .any(|g| segment_match(g, name, known_whole))
    {
        return true;
    }
    if groups(&t_chars, by_clause_at)
        .iter()
        .any(|g| segment_match(g, name, known_whole))
    {
        return true;
    }
    let parts: Vec<&str> = t.split(" - ").collect();
    if parts.len() < 2 {
        return false;
    }
    let blank_credit = is_blank(credit);
    let later: Vec<&str> = parts[1..]
        .iter()
        .copied()
        .filter(|p| blank_credit || (!MOVEMENTS.contains(&trim(p)) && known_whole(trim(p))))
        .collect();
    if later.iter().any(|p| segment_match(p, name, known_whole)) {
        return true;
    }
    blank_credit && segment_match(parts[0], name, known_whole)
}
