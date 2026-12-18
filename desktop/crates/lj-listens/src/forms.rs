// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/ListenBrainzImport.kt (ListenBrainzMatcher's companion: strictForm, looseForm,
// versionMarks and the credit separators).

//! The text forms the matcher compares, and the separators it splits credits at. The phone writes
//! them as `java.util.regex` patterns; here each pattern is matched by hand with the same
//! semantics: `\s` is `[ \t\n\x0B\f\r]`, `\b` looks at ASCII word characters (JDK 19+), `.` stops
//! at a line terminator, `$` also matches before a final one, `IGNORE_CASE` adds `UNICODE_CASE`
//! and an inline `(?i)` folds ASCII letters only. Every scan is linear in the text.

use lj_library::kt::{char_equals_ignore_case, lowercase, trim};
use lj_smart::kt::strings::{is_python_space, is_regex_space, word_boundary};
use lj_smart::text::unicode::{
    is_letter, is_nonspacing_mark, is_number, normalize_unicode, UnicodeForm,
};

/// A line terminator of `java.util.regex` (without `UNIX_LINES`).
fn is_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// `$` without `MULTILINE` at `p`: the end, or before a final line terminator.
fn at_end(chars: &[char], p: usize) -> bool {
    let n = chars.len();
    p == n
        || (p + 1 == n && is_terminator(chars[p]))
        || (p + 2 == n && chars[p] == '\r' && chars[p + 1] == '\n')
}

/// Where `.*$` ends from any start in one text, answered in constant time: `.` takes no line
/// terminator, so it reaches the end only from after the last terminator that is not the final one.
struct Tail {
    /// The end `$` matches at for a start before it: before a final terminator, else the end.
    end: usize,
    /// The last line terminator before [`Tail::end`].
    last_inner: Option<usize>,
}

impl Tail {
    fn of(chars: &[char]) -> Tail {
        let n = chars.len();
        let final_len = if n >= 2 && chars[n - 2] == '\r' && chars[n - 1] == '\n' {
            2
        } else if n >= 1 && is_terminator(chars[n - 1]) {
            1
        } else {
            0
        };
        let end = n - final_len;
        Tail {
            end,
            last_inner: chars[..end].iter().rposition(|&c| is_terminator(c)),
        }
    }

    /// Where `.*$` from `p` ends, or `None` when it cannot.
    fn from(&self, p: usize) -> Option<usize> {
        if p > self.end {
            return Some(p);
        }
        if self.last_inner.is_some_and(|t| t >= p) {
            return None;
        }
        Some(self.end)
    }
}

fn run(chars: &[char], p: usize, class: impl Fn(char) -> bool) -> usize {
    p + chars[p.min(chars.len())..]
        .iter()
        .take_while(|&&c| class(c))
        .count()
}

/// Whether `word` (ASCII, lower case) stands at `p`, compared as `IGNORE_CASE | UNICODE_CASE`.
fn word_at_unicode(chars: &[char], p: usize, word: &str) -> bool {
    let n = word.chars().count();
    p + n <= chars.len()
        && word
            .chars()
            .zip(&chars[p..p + n])
            .all(|(w, &c)| char_equals_ignore_case(c, w))
}

/// Whether `word` stands at `p`, compared as an inline `(?i)`: ASCII letters fold, nothing else.
fn word_at_ascii(chars: &[char], p: usize, word: &str) -> bool {
    let n = word.chars().count();
    p + n <= chars.len()
        && word.chars().zip(&chars[p..p + n]).all(|(w, &c)| {
            if c.is_ascii() && w.is_ascii() {
                c.eq_ignore_ascii_case(&w)
            } else {
                c == w
            }
        })
}

/// `\s+` (ASCII) runs collapsed to one space.
fn collapse_regex_space(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_run = false;
    for c in text.chars() {
        if is_regex_space(c) {
            if !in_run {
                out.push(' ');
            }
            in_run = true;
        } else {
            out.push(c);
            in_run = false;
        }
    }
    out
}

/// NFKC, lowercase, plain quotes, single spaces; `None` when nothing is left (`strictForm`).
pub fn strict_form(value: Option<&str>) -> Option<String> {
    let value = value?;
    let lowered = lowercase(&normalize_unicode(value, UnicodeForm::Nfkc));
    let quoted: String = lowered
        .chars()
        .map(|c| match c {
            '\u{2019}' | '\u{2018}' | '`' | '\u{B4}' => '\'',
            '\u{201C}' | '\u{201D}' => '"',
            c => c,
        })
        .collect();
    let normalized = collapse_regex_space(trim(&quoted));
    (!normalized.is_empty()).then_some(normalized)
}

/// The strip loop of [`loose_form`] runs at most this often. A real title carries a few version
/// suffixes; a hostile one of hundreds of thousands of bracket groups would cost quadratic time
/// (as `java.util.regex` does on the phone). Past this the title keeps its remaining suffixes,
/// which no real title has.
const MAX_STRIP_ROUNDS: usize = 256;

/// [`strict_form`] without diacritics, credits, version suffixes or punctuation (`looseForm`).
pub fn loose_form(value: Option<&str>, is_title: bool) -> Option<String> {
    let strict = strict_form(value)?;
    // Kotlin drops Mn per UTF-16 unit: a mark above U+FFFF is two surrogates, neither Mn, and stays.
    let mut chars: Vec<char> = normalize_unicode(&strict, UnicodeForm::Nfkd)
        .chars()
        .filter(|&c| (c as u32) > 0xFFFF || !is_nonspacing_mark(c as u32))
        .collect();
    if let Some((start, end)) = featuring(&chars) {
        chars.drain(start..end);
    }
    if is_title {
        for _ in 0..MAX_STRIP_ROUNDS {
            let mut stripped = chars.clone();
            if let Some((start, end)) = bracketed_suffix(&stripped) {
                stripped.drain(start..end);
            }
            if let Some((start, end)) = dash_suffix(&stripped) {
                stripped.drain(start..end);
            }
            if stripped == chars || stripped.iter().all(|&c| lj_library::kt::is_whitespace(c)) {
                break;
            }
            chars = stripped;
        }
    }
    let mut text = String::with_capacity(chars.len());
    for c in chars {
        if c == '&' {
            text.push_str(" and ");
        } else {
            text.push(c);
        }
    }
    // `[^\p{L}\p{N} ]+` → one space.
    let mut spaced = String::with_capacity(text.len());
    let mut in_run = false;
    for c in text.chars() {
        let kept = c == ' ' || is_letter(c as u32) || is_number(c as u32);
        if kept {
            spaced.push(c);
            in_run = false;
        } else if !in_run {
            spaced.push(' ');
            in_run = true;
        }
    }
    let text = collapse_regex_space(trim(&spaced));
    (!text.is_empty()).then_some(text)
}

/// `\s*[(\[]?\s*\b(feat\.?|ft\.?|featuring)\s.*$`, case-insensitive: the span of its first match.
fn featuring(chars: &[char]) -> Option<(usize, usize)> {
    let tail = Tail::of(chars);
    for j in 0..chars.len() {
        if !word_boundary(chars, j) {
            continue;
        }
        let words: [&str; 5] = ["feat.", "feat", "ft.", "ft", "featuring"];
        let end = words.iter().find_map(|word| {
            if !word_at_unicode(chars, j, word) {
                return None;
            }
            let after = j + word.len();
            if !chars.get(after).is_some_and(|&c| is_regex_space(c)) {
                return None;
            }
            tail.from(after + 1)
        });
        let Some(end) = end else { continue };
        // The earliest start: `\s*`, an optional bracket, `\s*` before the word.
        let mut i = j;
        while i > 0 && is_regex_space(chars[i - 1]) {
            i -= 1;
        }
        if i > 0 && matches!(chars[i - 1], '(' | '[') {
            i -= 1;
            while i > 0 && is_regex_space(chars[i - 1]) {
                i -= 1;
            }
        }
        return Some((i, end));
    }
    None
}

/// `\s*[(\[][^()\[\]]*[)\]]\s*$`: the span of its first match, found from the end. The closing
/// bracket can only be the last character before the trailing spaces (and a final line terminator
/// that is no `\s`), the opening one the last bracket before it, and the earliest start is the run
/// of spaces before that: the match the forward scan finds first, at a cost of what it removes.
fn bracketed_suffix(chars: &[char]) -> Option<(usize, usize)> {
    let n = chars.len();
    let end = if n > 0 && is_terminator(chars[n - 1]) && !is_regex_space(chars[n - 1]) {
        n - 1
    } else {
        n
    };
    let mut c = end;
    while c > 0 && is_regex_space(chars[c - 1]) {
        c -= 1;
    }
    let c = c.checked_sub(1)?;
    if !matches!(chars[c], ')' | ']') {
        return None;
    }
    let r = chars[..c]
        .iter()
        .rposition(|&ch| matches!(ch, '(' | ')' | '[' | ']'))?;
    if !matches!(chars[r], '(' | '[') {
        return None;
    }
    let mut i = r;
    while i > 0 && is_regex_space(chars[i - 1]) {
        i -= 1;
    }
    debug_assert!(at_end(chars, end));
    Some((i, end))
}

fn is_dash(c: char) -> bool {
    matches!(c, '-' | '\u{2013}' | '\u{2014}')
}

const DASH_WORDS: [&str; 15] = [
    "remastered",
    "remaster",
    "live",
    "version",
    "edit",
    "mix",
    "remix",
    "mono",
    "stereo",
    "deluxe",
    "bonus",
    "single",
    "acoustic",
    "demo",
    "instrumental",
];

const SCREEN_WORDS: [&str; 6] = [
    "motion picture",
    "film",
    "movie",
    "series",
    "musical",
    "soundtrack",
];

/// `\s+[-–—]\s+(from\s[^"]*".*|from\s+(the\s+)?(original\s+)?(motion\s+picture|film|movie|series|
/// musical|soundtrack)\b.*|[^-–—]*\b(remaster(ed)?|live|version|edit|mix|remix|mono|stereo|deluxe|
/// bonus|single|acoustic|demo|instrumental)\b[^-–—]*)$`, case-insensitive: the span of its first
/// match.
fn dash_suffix(chars: &[char]) -> Option<(usize, usize)> {
    let n = chars.len();
    // The last dash: the third form takes none after its own.
    let last_dash = chars.iter().rposition(|&c| is_dash(c));
    let tail = Tail::of(chars);
    let quotes: Vec<usize> = (0..n).filter(|&p| chars[p] == '"').collect();
    let mut i = 0;
    while i < n {
        if !is_regex_space(chars[i]) {
            i += 1;
            continue;
        }
        let r = run(chars, i, is_regex_space);
        let found = (|| {
            if !chars.get(r).is_some_and(|&c| is_dash(c)) {
                return None;
            }
            let s = run(chars, r + 1, is_regex_space);
            if s == r + 1 {
                return None;
            }
            from_quoted(chars, s, &tail, &quotes)
                .or_else(|| from_screen(chars, s, &tail))
                .or_else(|| version_words(chars, s, last_dash))
        })();
        if let Some(end) = found {
            return Some((i, end));
        }
        i = r;
    }
    None
}

/// `from\s[^"]*".*$` at `s`.
fn from_quoted(chars: &[char], s: usize, tail: &Tail, quotes: &[usize]) -> Option<usize> {
    if !word_at_unicode(chars, s, "from") || !chars.get(s + 4).is_some_and(|&c| is_regex_space(c)) {
        return None;
    }
    // `[^"]*` stops at the first quote after "from ".
    let quote = *quotes.get(quotes.partition_point(|&q| q < s + 5))?;
    tail.from(quote + 1)
}

/// `from\s+(the\s+)?(original\s+)?(motion\s+picture|film|…|soundtrack)\b.*$` at `s`.
fn from_screen(chars: &[char], s: usize, tail: &Tail) -> Option<usize> {
    if !word_at_unicode(chars, s, "from") {
        return None;
    }
    let p = run(chars, s + 4, is_regex_space);
    if p == s + 4 {
        return None;
    }
    // An optional word and its spaces: with it first, then without.
    let optional = |p: usize, word: &str| -> Vec<usize> {
        let mut at = Vec::with_capacity(2);
        if word_at_unicode(chars, p, word) {
            let after = run(chars, p + word.len(), is_regex_space);
            if after > p + word.len() {
                at.push(after);
            }
        }
        at.push(p);
        at
    };
    for p1 in optional(p, "the") {
        for p2 in optional(p1, "original") {
            for word in SCREEN_WORDS {
                let after = if let Some(rest) = word.strip_prefix("motion ") {
                    if !word_at_unicode(chars, p2, "motion") {
                        continue;
                    }
                    let q = run(chars, p2 + 6, is_regex_space);
                    if q == p2 + 6 || !word_at_unicode(chars, q, rest) {
                        continue;
                    }
                    q + rest.len()
                } else {
                    if !word_at_unicode(chars, p2, word) {
                        continue;
                    }
                    p2 + word.len()
                };
                if word_boundary(chars, after) {
                    if let Some(end) = tail.from(after) {
                        return Some(end);
                    }
                }
            }
        }
    }
    None
}

/// `[^-–—]*\b(remaster(ed)?|live|…|instrumental)\b[^-–—]*$` at `s`.
fn version_words(chars: &[char], s: usize, last_dash: Option<usize>) -> Option<usize> {
    if last_dash.is_some_and(|d| d >= s) {
        return None;
    }
    (s..chars.len())
        .any(|q| {
            word_boundary(chars, q)
                && DASH_WORDS.iter().any(|word| {
                    word_at_unicode(chars, q, word) && word_boundary(chars, q + word.len())
                })
        })
        .then_some(chars.len())
}

/// Version markers (canonical word → its spellings). A remaster, a mono mix or a single edit is no
/// other version.
const VERSION_WORDS: [(&str, &[&str]); 19] = [
    ("live", &["live"]),
    ("instrumental", &["instrumental", "inst"]),
    ("remix", &["remix", "remixed", "rmx"]),
    ("acoustic", &["acoustic"]),
    ("demo", &["demo"]),
    ("karaoke", &["karaoke"]),
    ("cover", &["cover"]),
    ("unplugged", &["unplugged"]),
    ("sped up", &["sped up", "spedup", "speed up"]),
    ("slowed", &["slowed"]),
    ("reverb", &["reverb"]),
    ("nightcore", &["nightcore"]),
    ("8d", &["8d"]),
    ("extended", &["extended"]),
    ("rework", &["rework"]),
    ("bootleg", &["bootleg"]),
    ("mashup", &["mashup", "mash up"]),
    ("orchestral", &["orchestral"]),
    ("piano", &["piano version"]),
];

/// Markers that are versions wherever they stand ("Me Gustas Tu Sped Up").
const ANYWHERE: [&str; 4] = ["sped up", "slowed", "nightcore", "8d"];

/// `(?<![\p{L}\p{N}])spelling(?![\p{L}\p{N}])` found in `text`.
fn has_marker(text: &[char], spelling: &str) -> bool {
    let word: Vec<char> = spelling.chars().collect();
    let letter_or_number = |c: char| is_letter(c as u32) || is_number(c as u32);
    if word.len() > text.len() {
        return false;
    }
    (0..=text.len() - word.len()).any(|q| {
        text[q..q + word.len()] == word[..]
            && !lj_smart::kt::strings::unit_before_is(text, q, letter_or_number)
            && !lj_smart::kt::strings::char_at_is(text, q + word.len(), letter_or_number)
    })
}

/// A title's version parts: `[(\[]([^()\[\]]*)[)\]]|\s[-–—]\s(.*)$`, each match's group.
fn version_parts(text: &[char]) -> Vec<Vec<char>> {
    let tail = Tail::of(text);
    let mut parts = Vec::new();
    let mut from = 0;
    while from < text.len() {
        let mut found = None;
        for i in from..text.len() {
            if matches!(text[i], '(' | '[') {
                let c = run(text, i + 1, |c| !matches!(c, '(' | ')' | '[' | ']'));
                if matches!(text.get(c), Some(')' | ']')) {
                    found = Some((text[i + 1..c].to_vec(), c + 1));
                    break;
                }
            }
            if is_regex_space(text[i])
                && text.get(i + 1).is_some_and(|&c| is_dash(c))
                && text.get(i + 2).is_some_and(|&c| is_regex_space(c))
            {
                if let Some(end) = tail.from(i + 3) {
                    found = Some((text[i + 3..end].to_vec(), end));
                    break;
                }
            }
        }
        let Some((part, end)) = found else { break };
        parts.push(part);
        from = end;
    }
    parts
}

/// A title's version markers, sorted and joined: "" for an unmarked (studio, or remastered) title
/// (`versionMarks`).
pub fn version_marks(title: Option<&str>) -> String {
    let Some(text) = strict_form(title) else {
        return String::new();
    };
    let text: Vec<char> = text.chars().collect();
    let parts = version_parts(&text);
    let mut found: Vec<&str> = Vec::new();
    for (word, spellings) in VERSION_WORDS {
        for spelling in spellings {
            let marked = parts.iter().any(|part| has_marker(part, spelling))
                || (ANYWHERE.contains(&word) && has_marker(&text, spelling));
            if marked && !found.contains(&word) {
                found.push(word);
            }
        }
    }
    found.sort_unstable();
    found.join(",")
}

// ------------------------------------------------------------------------- credit separators

/// The words of `WORD_SEPARATOR` and of `CREDIT_SEPARATOR`'s second form, in their order.
const WORD_SEPARATORS: [&str; 11] = [
    "x",
    "\u{D7}",
    "with",
    "vs.",
    "vs",
    "and",
    "feat.",
    "feat",
    "ft.",
    "ft",
    "featuring",
];
const CREDIT_WORDS: [&str; 10] = [
    "x",
    "with",
    "vs.",
    "vs",
    "and",
    "feat.",
    "feat",
    "ft.",
    "ft",
    "featuring",
];
const LEAD_WORDS: [&str; 4] = ["with", "vs.", "vs", "x"];
const FEAT_WORDS: [&str; 5] = ["feat.", "feat", "ft.", "ft", "featuring"];
const LEAD_MARKS: &str = ",;，；、／＆&+×";
const CREDIT_MARKS: &str = ",;，；、／/＆&+×";

/// `WS+(words)WS+` at the start of a run of spaces `i`: where the match ends.
fn spaced_word(chars: &[char], i: usize, words: &[&str]) -> Option<usize> {
    let r = run(chars, i, is_python_space);
    if r == i {
        return None;
    }
    words.iter().find_map(|word| {
        if !word_at_ascii(chars, r, word) {
            return None;
        }
        let after = r + word.chars().count();
        let end = run(chars, after, is_python_space);
        (end > after).then_some(end)
    })
}

/// `WS*[marks]WS*` at `i`: where the match ends.
fn spaced_mark(chars: &[char], i: usize, marks: &str) -> Option<usize> {
    let r = run(chars, i, is_python_space);
    chars
        .get(r)
        .filter(|c| marks.contains(**c))
        .map(|_| run(chars, r + 1, is_python_space))
}

/// `WS+[(\[（［]?WS*(?:feat\.?|ft\.?|featuring)WS+` at `i`.
fn spaced_feat(chars: &[char], i: usize) -> Option<usize> {
    let r = run(chars, i, is_python_space);
    if r == i {
        return None;
    }
    let mut starts = Vec::with_capacity(2);
    if matches!(chars.get(r), Some('(' | '[' | '（' | '［')) {
        starts.push(run(chars, r + 1, is_python_space));
    }
    starts.push(r);
    starts.into_iter().find_map(|p| {
        FEAT_WORDS.iter().find_map(|word| {
            if !word_at_ascii(chars, p, word) {
                return None;
            }
            let after = p + word.len();
            let end = run(chars, after, is_python_space);
            (end > after).then_some(end)
        })
    })
}

/// The leftmost-first matches of a pattern whose matches are never empty; `at` answers a match
/// starting at a position. Starts inside one run of spaces share the outcome of the run's start.
fn find_all(chars: &[char], at: impl Fn(usize) -> Option<usize>) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if let Some(end) = at(i) {
            found.push((i, end));
            i = end;
        } else if is_python_space(chars[i]) {
            i = run(chars, i, is_python_space);
        } else {
            i += 1;
        }
    }
    found
}

/// Kotlin's `split(regex)`: every piece, empty ones too.
fn split(text: &str, at: impl Fn(&[char], usize) -> Option<usize>) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let matches = find_all(&chars, |i| at(&chars, i));
    let mut pieces = Vec::with_capacity(matches.len() + 1);
    let mut last = 0;
    for (start, end) in matches {
        pieces.push(chars[last..start].iter().collect());
        last = end;
    }
    pieces.push(chars[last..].iter().collect());
    pieces
}

/// `credit.replace(WORD_SEPARATOR, " ")`: "A x B", "A with B", "A feat. B" read "A B".
pub fn without_word_separators(credit: &str) -> String {
    let chars: Vec<char> = credit.chars().collect();
    let matches = find_all(&chars, |i| spaced_word(&chars, i, &WORD_SEPARATORS));
    let mut out = String::with_capacity(credit.len());
    let mut last = 0;
    for (start, end) in matches {
        out.extend(&chars[last..start]);
        out.push(' ');
        last = end;
    }
    out.extend(&chars[last..]);
    out
}

/// `credit.split(LEAD_SEPARATOR)`: ArtistSets' conditional separators and a spaced feat.
pub fn split_lead(credit: &str) -> Vec<String> {
    split(credit, |chars, i| {
        spaced_mark(chars, i, LEAD_MARKS)
            .or_else(|| spaced_word(chars, i, &LEAD_WORDS))
            .or_else(|| spaced_feat(chars, i))
    })
}

/// `credit.split(CREDIT_SEPARATOR)`: every separator between a credit's artists.
pub fn split_credit(credit: &str) -> Vec<String> {
    split(credit, |chars, i| {
        spaced_mark(chars, i, CREDIT_MARKS).or_else(|| spaced_word(chars, i, &CREDIT_WORDS))
    })
}
