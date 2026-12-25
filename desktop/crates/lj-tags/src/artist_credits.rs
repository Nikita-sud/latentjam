// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: ArtistCredits.kt (library package)
//
// The Kotlin regexes are matched by hand. On the JVM, `\s` is ASCII whitespace
// [ \t\n\x0B\f\r], and Kotlin's IGNORE_CASE also turns on Unicode case folding.

use crate::kt;

const NAME_WORDS: [&str; 4] = ["x", "×", "and", "и"];
const ARTICLES: [&str; 16] = [
    "the", "his", "her", "their", "los", "las", "les", "la", "le", "die", "der", "das", "el", "il",
    "i", "su",
];
const GROUP_WORDS: [&str; 29] = [
    "co",
    "company",
    "friends",
    "orchestra",
    "band",
    "sons",
    "brothers",
    "sisters",
    "family",
    "crew",
    "gang",
    "ensemble",
    "choir",
    "trio",
    "quartet",
    "quintet",
    "players",
    "singers",
    "boys",
    "girls",
    "orkestra",
    "orquesta",
    "его",
    "её",
    "ее",
    "компания",
    "оркестр",
    "друзья",
    "ко",
];

/// The word separators of the second group (`feat.`, `vs.`, `x`...) and the weak third group.
const STRONG_WORDS: [&str; 10] = [
    "feat.",
    "feat",
    "ft.",
    "ft",
    "featuring",
    "vs.",
    "vs",
    "versus",
    "x",
    "×",
];
const WEAK_WORDS: [&str; 6] = ["&", "and", "и", "+", "/", "with"];

/// The most pieces of a credit asked for as one name ("Earth, Wind & Fire" has three), the whole
/// credit aside: every span of a tag of thousands of names would take minutes.
const MAX_NAME_PIECES: usize = 32;

/// JVM regex `\s`.
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r')
}

/// Case-insensitive match of `word` at `at`, as JVM CASE_INSENSITIVE | UNICODE_CASE compares
/// one character at a time.
fn word_at(text: &[char], at: usize, word: &str) -> Option<usize> {
    let mut p = at;
    for w in word.chars() {
        let c = *text.get(p)?;
        if !chars_equal_ignore_case(c, w) {
            return None;
        }
        p += 1;
    }
    Some(p)
}

fn chars_equal_ignore_case(a: char, b: char) -> bool {
    a == b || kt::equals_ignore_case(&a.to_string(), &b.to_string())
}

/// One separator match: its range `[start, end)` and whether it is weak (the third group).
#[derive(Clone, Copy)]
struct Separator {
    start: usize,
    end: usize,
    weak: bool,
}

/// The leftmost separator match starting at `at`, trying the regex's alternatives in order.
fn separator_at(text: &[char], at: usize) -> Option<Separator> {
    // (\s*[,;]\s*)
    let mut p = at;
    while text.get(p).is_some_and(|&c| is_space(c)) {
        p += 1;
    }
    if matches!(text.get(p), Some(',') | Some(';')) {
        let mut end = p + 1;
        while text.get(end).is_some_and(|&c| is_space(c)) {
            end += 1;
        }
        return Some(Separator {
            start: at,
            end,
            weak: false,
        });
    }
    // \s+ then a word followed by whitespace (not taken).
    if p == at {
        return None;
    }
    // \s+ is greedy, and a word never starts with whitespace, so the word starts at p.
    for (words, weak) in [(&STRONG_WORDS[..], false), (&WEAK_WORDS[..], true)] {
        for w in words {
            if let Some(end) = word_at(text, p, w) {
                if text.get(end).is_some_and(|&c| is_space(c)) {
                    return Some(Separator {
                        start: at,
                        end,
                        weak,
                    });
                }
            }
        }
    }
    None
}

/// Every non-overlapping separator, scanning left to right as `Regex.findAll` does.
fn find_all(text: &[char]) -> Vec<Separator> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < text.len() {
        match separator_at(text, i) {
            Some(m) => {
                out.push(m);
                i = if m.end > i { m.end } else { i + 1 };
            }
            None => i += 1,
        }
    }
    out
}

fn substring(text: &[char], from: usize, to: usize) -> String {
    text.get(from..to).unwrap_or(&[]).iter().collect()
}

/// The artists a track is credited to: `artists` when read, else `artist` split.
pub fn of(
    artists: &[String],
    artist: Option<&str>,
    is_known_artist: Option<&dyn Fn(&str) -> bool>,
) -> Vec<String> {
    if !artists.is_empty() {
        return artists.to_vec();
    }
    let Some(artist) = artist else {
        return Vec::new();
    };
    if let Some(known) = is_known_artist {
        return split(artist, known);
    }
    let parts: Vec<String> = artist
        .split(';')
        .map(|p| kt::trim(p).to_string())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() > 1 {
        parts
    } else {
        vec![artist.to_string()]
    }
}

/// Splits a display credit where `is_known_artist` cannot confirm the joined text as one name.
pub fn split(credit: &str, is_known_artist: &dyn Fn(&str) -> bool) -> Vec<String> {
    let text: Vec<char> = credit.chars().collect();
    let mut pieces: Vec<(usize, usize)> = Vec::new(); // [first, last] inclusive
    let mut weak: Vec<bool> = Vec::new();
    let mut start = 0usize;
    let matches = find_all(&text);
    let (mut depth, mut counted) = (0, 0usize);
    for (position, m) in matches.iter().enumerate() {
        depth = depth_after(depth, text.get(counted..m.start).unwrap_or(&[]));
        counted = m.start;
        if depth != 0 {
            continue;
        }
        if let Some(next) = matches.get(position + 1) {
            if next.start == m.end
                && name_word(&substring(&text, m.start, m.end))
                    > name_word(&substring(&text, next.start, next.end))
            {
                continue;
            }
        }
        if m.start <= start || kt::is_blank(&substring(&text, start, m.start)) {
            continue;
        }
        pieces.push((start, m.start - 1));
        weak.push(m.weak);
        start = m.end;
        while text.get(start).is_some_and(|&c| kt::is_whitespace(c)) {
            start += 1;
        }
    }
    if !kt::is_blank(&substring(&text, start, text.len())) {
        pieces.push((start, text.len() - 1));
    } else if !weak.is_empty() {
        weak.pop(); // a trailing separator joins nothing
    }
    if pieces.len() < 2 {
        return vec![credit.to_string()];
    }

    // Longest known span first.
    let mut names: Vec<(usize, usize)> = Vec::new();
    let mut index = 0usize;
    while index < pieces.len() {
        let mut end = index;
        let last = pieces.len() - 1;
        let longest = last.min(index + MAX_NAME_PIECES - 1);
        let whole = (index == 0 && longest < last).then_some(last);
        for candidate in whole.into_iter().chain((index + 1..=longest).rev()) {
            if knows(
                &substring(&text, pieces[index].0, pieces[candidate].1 + 1),
                is_known_artist,
            ) {
                end = candidate;
                break;
            }
        }
        let range = (pieces[index].0, pieces[end].1);
        let joined_by_weak = index > 0 && weak.get(index - 1).copied().unwrap_or(false);
        let backing = joined_by_weak && is_backing_band(&substring(&text, range.0, range.1 + 1));
        match names.last_mut() {
            Some(last) if backing => last.1 = range.1,
            _ => names.push(range),
        }
        index = end + 1;
    }
    let result = kt::distinct_by_lowercase(
        names
            .iter()
            .map(|&(a, b)| kt::trim(&substring(&text, a, b + 1)).to_string())
            .filter(|n| !n.is_empty())
            .collect(),
    );
    if result.len() < 2 {
        vec![credit.to_string()]
    } else {
        result
    }
}

/// `\s+WORD\s+` occurrences replaced by `with`, left to right; `None` when there are none.
fn replace_spaced(text: &str, word: &str, ignore_case: bool, with: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut found = false;
    let mut i = 0usize;
    while i < chars.len() {
        let mut p = i;
        while chars.get(p).is_some_and(|&c| is_space(c)) {
            p += 1;
        }
        if p > i {
            let end = if ignore_case {
                word_at(&chars, p, word)
            } else {
                let w: Vec<char> = word.chars().collect();
                (chars.get(p..p + w.len()) == Some(&w[..])).then_some(p + w.len())
            };
            if let Some(end) = end {
                let mut q = end;
                while chars.get(q).is_some_and(|&c| is_space(c)) {
                    q += 1;
                }
                if q > end {
                    out.push_str(with);
                    found = true;
                    i = q;
                    continue;
                }
            }
        }
        if let Some(&c) = chars.get(i) {
            out.push(c);
        }
        i += 1;
    }
    found.then_some(out)
}

fn knows(text: &str, is_known_artist: &dyn Fn(&str) -> bool) -> bool {
    is_known_artist(text)
        || replace_spaced(text, "&", false, " and ").is_some_and(|t| is_known_artist(&t))
        || replace_spaced(text, "and", true, " & ").is_some_and(|t| is_known_artist(&t))
}

/// "the Suicidal Vampires", "His Orchestra", "Co": the band behind a named leader.
fn is_backing_band(text: &str) -> bool {
    let trimmed = kt::trim(text);
    let words: Vec<&str> = trimmed.split(is_space).collect();
    let words: Vec<&str> = collapse_split(&words);
    let first_word = words.first().copied().unwrap_or("");
    let first = kt::lowercase(first_word);
    let first = first.trim_end_matches('.');
    (words.len() > 1 && ARTICLES.contains(&first)) || GROUP_WORDS.contains(&first)
}

/// `split(Regex("\\s+"))` keeps empty pieces only at the edges; `str::split` on each space char
/// leaves empty pieces between runs, which this removes (edges kept).
fn collapse_split<'a>(parts: &[&'a str]) -> Vec<&'a str> {
    let n = parts.len();
    parts
        .iter()
        .enumerate()
        .filter(|&(i, p)| !p.is_empty() || i == 0 || i + 1 == n)
        .map(|(_, p)| *p)
        .collect()
}

/// How many brackets are open after `text`, `depth` of them before it.
fn depth_after(mut depth: i32, text: &[char]) -> i32 {
    for &c in text {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            _ => {}
        }
    }
    depth
}

/// How much a separator reads like a word of a name.
fn name_word(separator: &str) -> i32 {
    let word = kt::trim(separator);
    if word == "X" {
        4
    } else if NAME_WORDS.contains(&kt::lowercase(word).as_str()) {
        3
    } else if word == "Feat" || word == "FEAT" {
        2
    } else if !word.chars().any(char::is_alphabetic) {
        1
    } else {
        0
    }
}
