// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `ArtistSets.kt` (core/smart, `smart.text`): a track's credit as an ordered set of
//! artists, the port of `tools/research/listenbrainz_eval/artist_sets.py` (version "as1") on its
//! string rules. Keys are 64-bit FNV-1a hashes of the reference's key strings, so two credits name
//! the same artist exactly when their keys are equal. Also `KnownArtists` and the shipped
//! known-artist table (`KnownArtistTable`, `ml/artist_known.bin`).
//!
//! The four regular expressions of the Kotlin file are matched by hand-written code here; each
//! function quotes its pattern, and `tests/text_regex_oracle.rs` checks them against a JDK 21's
//! `java.util.regex` on generated inputs.

use std::collections::HashSet;

use super::html_entities;
use super::unicode::{
    is_letter_number_or_mark, is_nonspacing_mark, normalize_unicode, UnicodeForm,
};
use crate::kt::strings::{
    find_all, is_letter_or_number, is_python_space, lowercase, run_length, slice, split_at_matches,
    starts_with_at, trim, unit_before_is,
};

/// A credit as an ordered set of artists (`ArtistSet`, ArtistSets.kt).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ArtistSet {
    /// Primary first, then the other credited artists, then the featured ones; no duplicates.
    pub artists: Vec<i64>,
    /// The subset of `artists` that came after a feat. token (credit or title), in first-seen
    /// order (a `LinkedHashSet` in Kotlin).
    pub featured: Vec<i64>,
    /// Classical tracks only: the composer's primary artist, the run-cap key.
    pub composer: Option<i64>,
    /// The rules that fired, in first-fired order.
    pub rules: Vec<&'static str>,
}

impl ArtistSet {
    /// `ArtistSet.primary`: the first artist.
    pub fn primary(&self) -> Option<i64> {
        self.artists.first().copied()
    }

    /// `ArtistSet.capKey`: the composer for classical, else the primary.
    pub fn cap_key(&self) -> Option<i64> {
        self.composer.or_else(|| self.primary())
    }
}

/// The known-artist list (`KnownArtists`, ArtistSets.kt): a normalised name's key → its canonical
/// key, or `None` when the name is not known.
pub trait KnownArtists {
    /// `canonical(matchKey)`.
    fn canonical(&self, match_key: i64) -> Option<i64>;

    /// `canonicalOf(raw)`: one credit part as written → its canonical key; by default through its
    /// match key.
    fn canonical_of(&self, raw: &str) -> Option<i64> {
        self.canonical(key_hash(&normalize(Some(raw))))
    }
}

/// `KnownArtists.NONE`: nothing is known; every part stays whole (the parser still splits at
/// feat.).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoKnownArtists;

impl KnownArtists for NoKnownArtists {
    fn canonical(&self, _match_key: i64) -> Option<i64> {
        None
    }
}

/// A `KnownArtists { map[it] }` lambda: a canonical lookup by match key.
pub struct KnownByKey<F: Fn(i64) -> Option<i64>>(pub F);

impl<F: Fn(i64) -> Option<i64>> KnownArtists for KnownByKey<F> {
    fn canonical(&self, match_key: i64) -> Option<i64> {
        (self.0)(match_key)
    }
}

impl<T: KnownArtists + ?Sized> KnownArtists for &T {
    fn canonical(&self, match_key: i64) -> Option<i64> {
        (**self).canonical(match_key)
    }

    fn canonical_of(&self, raw: &str) -> Option<i64> {
        (**self).canonical_of(raw)
    }
}

/// Normalised placeholders: never artists, also when the list names them (`PLACEHOLDERS`).
pub const PLACEHOLDERS: [&str; 38] = [
    "various artists",
    "various artist",
    "various",
    "va",
    "v a",
    "varios artistas",
    "artistes divers",
    "artisti vari",
    "verschiedene interpreten",
    "разные исполнители",
    "различные исполнители",
    "群星",
    "オムニバス",
    "さまざまなアーティスト",
    "여러 아티스트",
    "unknown",
    "unknown artist",
    "unknown artists",
    "неизвестный исполнитель",
    "неизвестен",
    "佚名",
    "未知",
    "traditional",
    "trad",
    "traditionnel",
    "tradicional",
    "tradizionale",
    "народная",
    "народная песня",
    "anonymous",
    "anon",
    "anonym",
    "anonyme",
    "anonimo",
    "anónimo",
    "аноним",
    "no artist",
    "not specified",
];

/// The `as2` additions (`PLACEHOLDERS_AS2` minus `PLACEHOLDERS`): localised "unknown artist"
/// names. Off until the FIT rebuild ships models trained on it.
pub const PLACEHOLDERS_AS2_EXTRA: [&str; 8] = [
    "unbekannter kunstler",
    "unbekannter künstler",
    "artiste inconnu",
    "artista desconocido",
    "不明なアーティスト",
    "невідомий виконавець",
    "artist necunoscut",
    "artista sconosciuto",
];

/// as2 (audit 07 #4): words a conditional split must not turn into artists (`GENERIC_AS2`).
const GENERIC_AS2: [&str; 17] = [
    "amp",
    "friends",
    "i",
    "v",
    "nature",
    "orchestra",
    "band",
    "karaoke",
    "ost",
    "live",
    "remix",
    "intro",
    "the",
    "and",
    "feat",
    "ft",
    "featuring",
];

/// MusicBrainz special-purpose names that are words too: placeholders only in brackets
/// (`BRACKET_ONLY`).
pub const BRACKET_ONLY: [&str; 9] = [
    "data",
    "dialogue",
    "nature sounds",
    "church chimes",
    "language instruction",
    "christmas music",
    "theatre",
    "disney",
    "mystery artist",
];

/// `FOLD`: letters NFKD leaves whole, folded as the reference does.
fn fold(c: char) -> Option<&'static str> {
    Some(match c {
        'ß' => "ss",
        'æ' => "ae",
        'œ' => "oe",
        'ø' => "o",
        'ł' => "l",
        'đ' => "d",
        'ð' => "d",
        'þ' => "th",
        'ı' => "i",
        _ => return None,
    })
}

/// `BRACKETS`: what `strip` trims from a part.
const BRACKETS: &str = " \t()[]（）［］";

fn is_placeholder_key(key: &str, as2: bool) -> bool {
    PLACEHOLDERS.contains(&key) || (as2 && PLACEHOLDERS_AS2_EXTRA.contains(&key))
}

/// `artist_sets.normalize`, steps a–g (`ArtistSets.normalize`): NFKC, lower case, `ё` → `е`,
/// marks dropped from Latin/Greek letters (kept on Cyrillic and later scripts), NFC, the `FOLD`
/// letters, everything but letters, numbers and marks to spaces, a leading "the" dropped.
///
/// The same string comes back for the same value, so each thread keeps the last few thousand it
/// made (a snapshot asks for every artist credit several times over).
pub fn normalize(value: Option<&str>) -> String {
    let value = value.unwrap_or("");
    if value.len() > NORMALIZED_LONGEST {
        return normalize_uncached(value);
    }
    NORMALIZED.with(|memo| {
        let mut memo = memo.borrow_mut();
        if let Some(known) = memo.get(value) {
            return known.clone();
        }
        let made = normalize_uncached(value);
        if made.len() > NORMALIZED_LONGEST {
            return made; // NFKC may write one character as many
        }
        if memo.len() >= NORMALIZED_KEPT {
            memo.clear();
        }
        memo.insert(value.to_owned(), made.clone());
        made
    })
}

/// Drops the strings [`normalize`] keeps for this thread, and their memory: for a thread that
/// holds no SMART any more.
pub fn forget_normalized() {
    NORMALIZED.with(|memo| drop(memo.take()));
}

/// Strings [`normalize`] keeps per thread before it starts again, and the longest value and
/// result (in bytes) it keeps: a tag may hold any text, so both bound its memory.
const NORMALIZED_KEPT: usize = 16_384;
const NORMALIZED_LONGEST: usize = 256;

thread_local! {
    static NORMALIZED: std::cell::RefCell<std::collections::HashMap<String, String>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

fn normalize_uncached(value: &str) -> String {
    let s = lowercase(&normalize_unicode(value, UnicodeForm::Nfkc)).replace('ё', "е");
    let decomposed = normalize_unicode(&s, UnicodeForm::Nfd);
    let mut kept = String::with_capacity(decomposed.len());
    let mut base: u32 = 0;
    for c in decomposed.chars() {
        let cp = c as u32;
        if is_nonspacing_mark(cp) {
            if base >= 0x0400 {
                kept.push(c);
            }
        } else {
            base = cp;
            kept.push(c);
        }
    }
    let s = normalize_unicode(&kept, UnicodeForm::Nfc);
    let mut folded = String::with_capacity(s.len());
    for c in s.chars() {
        // Kotlin looks FOLD up for BMP characters only; every FOLD key is in the BMP.
        if let Some(f) = fold(c) {
            folded.push_str(f);
        } else if is_letter_number_or_mark(c as u32) {
            folded.push(c);
        } else {
            folded.push(' ');
        }
    }
    let tokens: Vec<&str> = folded.split(' ').filter(|t| !t.is_empty()).collect();
    let kept2 = if tokens.len() > 1 && tokens[0] == "the" {
        &tokens[1..]
    } else {
        &tokens[..]
    };
    kept2.join(" ")
}

/// FNV-1a 64 of the key's UTF-8 bytes; 0 for no key (`ArtistSets.keyHash`,
/// `artist_sets.key_hash`).
pub fn key_hash(key: &str) -> i64 {
    if key.is_empty() {
        return 0;
    }
    let mut h: i64 = -0x340d_631b_7bdd_dcdb;
    for &b in key.as_bytes() {
        h = (h ^ i64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// `ArtistSets.isPlaceholder`.
pub fn is_placeholder(raw: &str, as2: bool) -> bool {
    let k = normalize(Some(raw));
    is_placeholder_key(&k, as2)
        || (trim(raw).starts_with('[') && BRACKET_ONLY.contains(&k.as_str()))
}

/// as2 (audit 07 #4): a segment that is a generic word or shorter than two UTF-16 units is not an
/// artist (`generic`).
fn generic(raw: &str) -> bool {
    let n = normalize(Some(raw));
    GENERIC_AS2.contains(&n.as_str()) || n.encode_utf16().count() < 2
}

/// `artist_sets.parse` on the string rules (`ArtistSets.parse`); `as2` turns on artist_sets.py's
/// as2 rules (off until the FIT rebuild).
pub fn parse(
    artist: Option<&str>,
    title: Option<&str>,
    known: &dyn KnownArtists,
    composer: Option<&str>,
    genre_family: Option<&str>,
    as2: bool,
) -> ArtistSet {
    let mut rules: Vec<&'static str> = Vec::new();
    let mut main: Vec<String> = Vec::new();
    let mut featured: Vec<String> = Vec::new();
    // as2 (audit 07 #4): HTML entities are decoded before splitting ("Simon &amp; Garfunkel").
    let a = if as2 {
        html_entities::unescape(artist.unwrap_or(""))
    } else {
        artist.unwrap_or("").to_string()
    };
    let t = if as2 {
        html_entities::unescape(title.unwrap_or(""))
    } else {
        title.unwrap_or("").to_string()
    };
    string_rules(&a, known, &mut rules, &mut main, &mut featured, as2);
    let t_chars: Vec<char> = t.chars().collect();
    for (start, end) in find_all(&t_chars, |s| title_feat_at(&t_chars, s).map(|(e, _, _)| e)) {
        let Some((_, g0, g1)) = title_feat_at(&t_chars, start).filter(|&(e, _, _)| e == end) else {
            continue;
        };
        add_rule(&mut rules, "title_feat");
        let group = slice(&t_chars, g0, g1);
        featured.extend(part(&group, known, &mut rules, as2));
    }
    let mut keys: Vec<i64> = Vec::new();
    let mut feat: Vec<i64> = Vec::new();
    for (source, is_featured) in [(&main, false), (&featured, true)] {
        for p in source {
            let k = key(p, known);
            if k != 0 && !keys.contains(&k) {
                keys.push(k);
                if is_featured && !feat.contains(&k) {
                    feat.push(k);
                }
            }
        }
    }
    let composer_key = match composer {
        Some(c) if genre_family == Some("classical") => {
            parse(Some(c), None, known, None, None, as2).primary()
        }
        _ => None,
    };
    ArtistSet {
        artists: keys,
        featured: feat,
        composer: composer_key,
        rules,
    }
}

/// [`parse`] with Kotlin's defaults: no composer, no genre family, as1.
pub fn parse_credit(
    artist: Option<&str>,
    title: Option<&str>,
    known: &dyn KnownArtists,
) -> ArtistSet {
    parse(artist, title, known, None, None, false)
}

fn add_rule(rules: &mut Vec<&'static str>, rule: &'static str) {
    if !rules.contains(&rule) {
        rules.push(rule);
    }
}

fn is_known(raw: &str, known: &dyn KnownArtists) -> bool {
    known.canonical_of(raw).is_some()
}

fn key(raw: &str, known: &dyn KnownArtists) -> i64 {
    let k = key_hash(&normalize(Some(raw)));
    if k == 0 {
        0
    } else {
        known.canonical_of(raw).unwrap_or(k)
    }
}

fn strip(part: &str) -> &str {
    part.trim_matches(|c: char| BRACKETS.contains(c))
}

fn string_rules(
    artist: &str,
    known: &dyn KnownArtists,
    rules: &mut Vec<&'static str>,
    main: &mut Vec<String>,
    featured: &mut Vec<String>,
    as2: bool,
) {
    let a = artist.trim_matches(is_python_space);
    if a.is_empty() {
        add_rule(rules, "empty");
        return;
    }
    if is_placeholder(a, as2) {
        add_rule(rules, "placeholder");
        return;
    }
    if is_known(strip(a), known) {
        add_rule(rules, "whole_known");
        main.push(strip(a).to_string());
        return;
    }
    let chars: Vec<char> = a.chars().collect();
    let cuts = find_all(&chars, |s| feat_at(&chars, s));
    let pieces = split_at_matches(&chars, &cuts);
    if pieces.len() > 1 {
        add_rule(rules, "feat_split");
    }
    main.extend(part(&pieces[0], known, rules, as2));
    for t in &pieces[1..] {
        featured.extend(part(t, known, rules, as2));
    }
}

fn part(
    raw: &str,
    known: &dyn KnownArtists,
    rules: &mut Vec<&'static str>,
    as2: bool,
) -> Vec<String> {
    let part = strip(raw);
    if part.is_empty() || is_placeholder(part, as2) {
        return Vec::new();
    }
    if as2 && generic(part) {
        return Vec::new();
    }
    if is_known(part, known) {
        return vec![part.to_string()];
    }
    if let Some(split) = cond_split(part, known, as2) {
        add_rule(rules, "cond_split");
        return split;
    }
    add_rule(rules, "unresolved");
    vec![part.to_string()]
}

/// The most parts between COND cuts asked for as one name (the whole credit was asked for before):
/// far more than any artist's name has, and a tag of thousands of names is still split at once.
/// A credit of no more parts than this has every segment asked for.
const MAX_NAME_PARTS: usize = 32;

/// Fewest-segment segmentation at COND cuts into known artists, longest first segment on ties;
/// `None` = whole (`condSplit`).
fn cond_split(part: &str, known: &dyn KnownArtists, as2: bool) -> Option<Vec<String>> {
    let chars: Vec<char> = part.chars().collect();
    let cuts: Vec<(usize, usize)> = find_all(&chars, |s| cond_at(&chars, s, as2))
        .into_iter()
        .filter(|&(start, end)| start > 0 && end < chars.len())
        .collect();
    if cuts.is_empty() {
        return None;
    }
    let bounds: Vec<usize> = std::iter::once(0).chain(cuts.iter().map(|c| c.1)).collect();
    let ends: Vec<usize> = cuts
        .iter()
        .map(|c| c.0)
        .chain(std::iter::once(chars.len()))
        .collect();
    let n = bounds.len();
    // From each part to the end: how many segments, and the part after the first of them.
    let mut best: Vec<Option<(usize, usize)>> = vec![None; n + 1];
    best[n] = Some((0, n));
    for i in (0..n).rev() {
        for j in (i..n.min(i + MAX_NAME_PARTS)).rev() {
            let Some((rest, _)) = best[j + 1] else {
                continue;
            };
            if best[i].is_some_and(|(count, _)| count <= rest + 1) {
                continue;
            }
            let segment = slice(&chars, bounds[i], ends[j]);
            let seg = strip(&segment);
            if seg.is_empty() || !is_known(seg, known) || is_placeholder(seg, as2) {
                continue;
            }
            if as2 && generic(seg) {
                continue;
            }
            best[i] = Some((rest + 1, j + 1));
        }
    }
    let (count, _) = best[0].filter(|&(count, _)| count >= 2)?;
    let mut names = Vec::with_capacity(count);
    let mut i = 0;
    while i < n {
        let (_, next) = best[i]?;
        names.push(strip(&slice(&chars, bounds[i], ends[next - 1])).to_string());
        i = next;
    }
    Some(names)
}

/// The bracket characters `[\(\[（［]`.
fn is_open_bracket(c: char) -> bool {
    matches!(c, '(' | '[' | '（' | '［')
}

/// The closing brackets `[\)\]）］]`.
fn is_close_bracket(c: char) -> bool {
    matches!(c, ')' | ']' | '）' | '］')
}

/// The feat. keyword alternatives `(?:feat\.?|ft\.?|featuring)` in the order the engine tries
/// them (an optional dot greedy first): `(end of the keyword, whether it ended with a dot)`.
fn feat_keywords(chars: &[char], pos: usize) -> Vec<usize> {
    let mut out = Vec::new();
    for word in ["feat", "ft"] {
        if starts_with_at(chars, pos, word, true) {
            let end = pos + word.len();
            if chars.get(end) == Some(&'.') {
                out.push(end + 1);
            }
            out.push(end);
        }
    }
    if starts_with_at(chars, pos, "featuring", true) {
        out.push(pos + "featuring".len());
    }
    out
}

/// `FEAT` at `start`, the end of the match:
/// `(?i)WS*[\(\[（［]?WS*(?<![\p{L}\p{N}_])(?:feat\.?|ft\.?|featuring)(?:WS+|(?<=\.))`,
/// WS being [`is_python_space`].
fn feat_at(chars: &[char], start: usize) -> Option<usize> {
    let e1 = start + run_length(chars, start, is_python_space);
    // The optional bracket is tried first; without it the keyword would start at the bracket.
    let b = if chars.get(e1).is_some_and(|&c| is_open_bracket(c)) {
        e1 + 1
    } else {
        e1
    };
    let e2 = b + run_length(chars, b, is_python_space);
    if unit_before_is(chars, e2, |c| is_letter_or_number(c, true)) {
        return None;
    }
    for end in feat_keywords(chars, e2) {
        let ws = run_length(chars, end, is_python_space);
        if ws > 0 {
            return Some(end + ws);
        }
        if chars[end - 1] == '.' {
            return Some(end);
        }
    }
    None
}

/// The conditional separators `[,;，；、／＆&+×]` (as2 adds `/`).
fn is_cond_separator(c: char, as2: bool) -> bool {
    matches!(
        c,
        ',' | ';' | '，' | '；' | '、' | '／' | '＆' | '&' | '+' | '×'
    ) || (as2 && c == '/')
}

/// `COND` (or `COND_AS2`) at `start`, the end of the match:
/// `(?i)WS*(?:[,;，；、／＆&+×])WS*|WS+(?:with|vs\.?|x)WS+` (as2: `/` in the class).
fn cond_at(chars: &[char], start: usize, as2: bool) -> Option<usize> {
    let ws = run_length(chars, start, is_python_space);
    let e = start + ws;
    if chars.get(e).is_some_and(|&c| is_cond_separator(c, as2)) {
        return Some(e + 1 + run_length(chars, e + 1, is_python_space));
    }
    if ws == 0 {
        return None;
    }
    let mut words: Vec<usize> = Vec::new();
    if starts_with_at(chars, e, "with", true) {
        words.push(e + 4);
    }
    if starts_with_at(chars, e, "vs", true) {
        if chars.get(e + 2) == Some(&'.') {
            words.push(e + 3);
        }
        words.push(e + 2);
    }
    if starts_with_at(chars, e, "x", true) {
        words.push(e + 1);
    }
    for end in words {
        let after = run_length(chars, end, is_python_space);
        if after > 0 {
            return Some(end + after);
        }
    }
    None
}

/// `TITLE` at `start`: the end of the match and group 1's range:
/// `(?i)[\(\[（［]WS*(?:feat\.?|ft\.?|featuring)WS+([^\)\]）］]+)[\)\]）］]`.
fn title_feat_at(chars: &[char], start: usize) -> Option<(usize, usize, usize)> {
    if !chars.get(start).is_some_and(|&c| is_open_bracket(c)) {
        return None;
    }
    let e = start + 1 + run_length(chars, start + 1, is_python_space);
    for end in feat_keywords(chars, e) {
        let ws = run_length(chars, end, is_python_space);
        if ws == 0 {
            continue;
        }
        // Group greedy over non-closers, then a closer.
        let g0 = end + ws;
        let body = run_length(chars, g0, |c| !is_close_bracket(c));
        if body > 0 {
            if chars.get(g0 + body).is_some_and(|&c| is_close_bracket(c)) {
                return Some((g0 + body + 1, g0, g0 + body));
            }
            // No closer after the group: giving back spaces cannot help.
            continue;
        }
        // A closer right after the spaces: the group takes the last space when there are two.
        if ws >= 2 && chars.get(g0).is_some_and(|&c| is_close_bracket(c)) {
            return Some((g0 + 1, g0 - 1, g0));
        }
    }
    None
}

/// The shipped known-artist table (`KnownArtistTable`, `ml/artist_known.bin`), read in place:
/// `"LJARTK1\0" | u32 version | u32 canonical count | u32 alias count | canonical keys (sorted u64)
/// | aliases (sorted u64 key, then u32 index of its canonical key)`. A canonical key maps to
/// itself, an alias to its canonical key.
#[derive(Debug, Clone)]
pub struct KnownArtistTable {
    bytes: Vec<u8>,
    canonical_count: usize,
    alias_count: usize,
}

const TABLE_MAGIC: &[u8; 8] = b"LJARTK1\0";
const TABLE_HEADER: usize = 20;

impl KnownArtistTable {
    /// `None` for a missing, damaged or newer-format asset: the parser then knows no artist.
    pub fn parse(bytes: Vec<u8>) -> Option<KnownArtistTable> {
        if bytes.len() < TABLE_HEADER || bytes[..8] != TABLE_MAGIC[..] {
            return None;
        }
        let u32_at = |at: usize| {
            u64::from(u32::from_le_bytes([
                bytes[at],
                bytes[at + 1],
                bytes[at + 2],
                bytes[at + 3],
            ]))
        };
        if u32_at(8) != 1 {
            return None;
        }
        let canonical = u32_at(12);
        let aliases = u32_at(16);
        if TABLE_HEADER as u64 + canonical * 8 + aliases * 12 != bytes.len() as u64 {
            return None;
        }
        Some(KnownArtistTable {
            bytes,
            canonical_count: canonical as usize,
            alias_count: aliases as usize,
        })
    }

    fn le64(&self, at: usize) -> Option<u64> {
        let b = self.bytes.get(at..at + 8)?;
        Some(u64::from_le_bytes(b.try_into().ok()?))
    }

    fn le32(&self, at: usize) -> Option<u32> {
        let b = self.bytes.get(at..at + 4)?;
        Some(u32::from_le_bytes(b.try_into().ok()?))
    }

    /// Binary search over unsigned u64 keys at the start of `stride`-byte records, the Kotlin
    /// loop as written (inclusive bounds, `(low + high) ushr 1`).
    fn search(&self, at: usize, stride: usize, count: usize, key: u64) -> Option<usize> {
        let mut low: i64 = 0;
        let mut high: i64 = count as i64 - 1;
        while low <= high {
            let mid = (low + high) >> 1;
            let v = self.le64(at + mid as usize * stride)?;
            match v.cmp(&key) {
                std::cmp::Ordering::Less => low = mid + 1,
                std::cmp::Ordering::Greater => high = mid - 1,
                std::cmp::Ordering::Equal => return Some(mid as usize),
            }
        }
        None
    }
}

impl KnownArtists for KnownArtistTable {
    fn canonical(&self, match_key: i64) -> Option<i64> {
        if match_key == 0 {
            return None;
        }
        let key = match_key as u64;
        if self
            .search(TABLE_HEADER, 8, self.canonical_count, key)
            .is_some()
        {
            return Some(match_key);
        }
        let aliases_at = TABLE_HEADER + self.canonical_count * 8;
        let alias = self.search(aliases_at, 12, self.alias_count, key)?;
        // A damaged index (Kotlin: an out-of-bounds read) knows nothing here.
        let index = self.le32(aliases_at + alias * 12 + 8)? as i32;
        let index = usize::try_from(index).ok()?;
        self.le64(TABLE_HEADER + index * 8).map(|v| v as i64)
    }
}

/// The distinct keys of an artist list, in order (`toSet()`).
pub fn key_set(keys: &[i64]) -> HashSet<i64> {
    keys.iter().copied().collect()
}

#[cfg(test)]
mod normalize_memo_tests {
    use super::{normalize, normalize_uncached, NORMALIZED, NORMALIZED_KEPT, NORMALIZED_LONGEST};

    #[test]
    fn a_kept_string_is_the_one_made_afresh_before_and_after_the_memory_starts_again() {
        let samples = [
            "",
            "The Beatles",
            "  Björk ",
            "Ёлка",
            "Sigur Rós",
            "ＡＢＣ",
            "Mötley Crüe & the Band",
            "İstanbul",
            "東京事変",
            "e\u{301}",
        ];
        for round in 0..3 {
            for s in samples {
                assert_eq!(
                    normalize(Some(s)),
                    normalize_uncached(s),
                    "{s:?} round {round}"
                );
            }
            // Past the bound, so the memory is cleared at least once between rounds.
            for i in 0..NORMALIZED_KEPT + 7 {
                let s = format!("Artist {i} feat. Ölaf");
                assert_eq!(normalize(Some(&s)), normalize_uncached(&s));
            }
        }
        assert_eq!(normalize(None), normalize_uncached(""));
    }

    #[test]
    fn a_long_credit_is_made_each_time_and_not_kept() {
        let long = "Björk & ".repeat(NORMALIZED_LONGEST / 8);
        assert!(long.len() > NORMALIZED_LONGEST);
        for _ in 0..2 {
            assert_eq!(normalize(Some(&long)), normalize_uncached(&long));
        }
        assert!(NORMALIZED.with(|m| !m.borrow().contains_key(&long)));
    }
}

#[cfg(test)]
mod memo_tests {
    use super::*;

    fn kept() -> usize {
        NORMALIZED.with(|memo| memo.borrow().len())
    }

    #[test]
    fn kept_strings_are_bounded_and_can_be_dropped() {
        forget_normalized();
        assert_eq!(normalize(Some("The Émigrés")), "emigres");
        assert_eq!(kept(), 1);
        // One character of three bytes that NFKC writes as eighteen characters.
        let long = "\u{FDFA}".repeat(80);
        assert!(long.len() <= NORMALIZED_LONGEST);
        let made = normalize(Some(&long));
        assert!(made.len() > NORMALIZED_LONGEST);
        assert_eq!(made, normalize_uncached(&long));
        assert_eq!(kept(), 1);
        forget_normalized();
        assert_eq!(NORMALIZED.with(|memo| memo.borrow().capacity()), 0);
        assert_eq!(normalize(Some("The Émigrés")), "emigres");
    }
}

#[cfg(test)]
mod many_names_tests {
    use super::*;
    use std::cell::Cell;

    /// Knows some names, and counts how often it is asked.
    struct Counting {
        names: HashSet<i64>,
        asked: Cell<usize>,
    }

    impl Counting {
        fn of(names: &[String]) -> Counting {
            let key = |n: &String| key_hash(&normalize(Some(n)));
            Counting {
                names: names.iter().map(key).collect(),
                asked: Cell::new(0),
            }
        }
    }

    impl KnownArtists for Counting {
        fn canonical(&self, match_key: i64) -> Option<i64> {
            self.asked.set(self.asked.get() + 1);
            self.names.contains(&match_key).then_some(match_key)
        }
    }

    #[test]
    fn a_credit_of_very_many_names_is_split_with_a_bounded_number_of_questions() {
        let mut names: Vec<String> = (0..300).map(|i| format!("Name {i}")).collect();
        names[150] = "Earth, Wind & Fire".into();
        let known = Counting::of(&names);
        let set = parse_credit(Some(&names.join(", ")), None, &known);
        assert_eq!(set.rules, ["cond_split"]);
        let keys: Vec<i64> = names
            .iter()
            .map(|n| key_hash(&normalize(Some(n))))
            .collect();
        assert_eq!(set.artists, keys);
        assert!(known.asked.get() < 300 * 40, "{} times", known.asked.get());
    }

    #[test]
    fn the_fewest_and_then_the_longest_first_names_are_taken() {
        let known =
            |names: &[&str]| Counting::of(&names.iter().map(|n| n.to_string()).collect::<Vec<_>>());
        let k = known(&["A1", "B1", "C1", "A1, B1", "B1, C1"]);
        assert_eq!(
            cond_split("A1, B1, C1", &k, false),
            Some(vec!["A1, B1".into(), "C1".into()])
        );
        let k = known(&["A1", "B1", "C1", "D1", "B1, C1, D1", "A1, B1"]);
        assert_eq!(
            cond_split("A1, B1, C1, D1", &k, false),
            Some(vec!["A1".into(), "B1, C1, D1".into()])
        );
        assert_eq!(cond_split("A1, Nobody", &k, false), None);
    }
}
