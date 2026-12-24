// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `SearchFold.kt` (core/smart, `smart.text`) and of the two `TextUnicode.kt` seams it calls,
//! `nfdNormalize` and `isNonSpacingMark` (Android: `java.text.Normalizer` and `Character.getType`;
//! iOS: Foundation / ICU).
//!
//! Script folding for lexical search, applied alike to candidate names and to the query so a
//! Latin-keyboard query reaches non-Latin metadata:
//! 1. NFD diacritic strip: accents decompose to base + combining mark and the marks that only
//!    decorate a letter are dropped (`Guță` → `guta`); ASCII punctuation goes too, spaces stay.
//! 2. Cyrillic → Latin transliteration: canonical decomposition maps no Cyrillic base letter, so a
//!    Latin query (`kino`) never reached `Кино` without a fixed romanization table.
//!
//! Other scripts pass through (their marks too, see [`is_accent`]): no kana romanizer here.
//! NFD splits `й` into `и` + combining breve, so the breve goes and `Цой` folds to `tsoi`.
//!
//! Rust's std has no NFD, so the Unicode data lives in the generated [`tables`] module (Unicode
//! 15.0, the version of Java 20/21's `Normalizer` and of Python 3.11/3.12's `unicodedata`). The
//! generator is the script between the markers below; the command that extracts and runs it is in
//! the header of `search_fold/tables.rs`.
//!
//! Kotlin walks the string by UTF-16 unit and Rust by `char`. That changes nothing: every table and
//! block the fold consults lies in the BMP, and a supplementary character is kept whole either way.
//! Kotlin's `lowercase()` is `toLowerCase(Locale.ROOT)`; Rust's `to_lowercase` applies the same
//! locale-free mappings (`İ` → `i` + U+0307, final sigma `ς`). They differ only in where a final
//! sigma is detected (Java bounds the look-around by word breaks, Rust by cased letters), which
//! the fold evens out: every sigma folds to `σ`.

// BEGIN gen_tables.py
// import sys, unicodedata as u
//
// def esc(cp):
//     return "'\\u{%x}'" % cp
//
// def full(cp):
//     d = u.decomposition(chr(cp))
//     if not d or d.startswith('<'):
//         return [cp]
//     out = []
//     for part in d.split():
//         out.extend(full(int(part, 16)))
//     return out
//
// def ranges(pred):
//     out, start = [], None
//     for cp in range(0x110000 + 1):
//         on = cp <= 0x10FFFF and pred(cp)
//         if on and start is None:
//             start = cp
//         elif not on and start is not None:
//             out.append((start, cp - 1))
//             start = None
//     return out
//
// decomp = []
// for cp in range(0x110000):
//     if 0xAC00 <= cp <= 0xD7A3:
//         continue
//     d = u.decomposition(chr(cp))
//     if d and not d.startswith('<'):
//         decomp.append((cp, full(cp)))
// pool = []
// index = []
// for cp, seq in decomp:
//     index.append((cp, len(pool), len(seq)))
//     pool.extend(seq)
//
// ccc = []
// cur = None
// for cp in range(0x110000 + 1):
//     c = u.combining(chr(cp)) if cp <= 0x10FFFF else 0
//     if cur and (c != cur[2] or cp != cur[1] + 1):
//         ccc.append(cur)
//         cur = None
//     if c:
//         cur = (cur[0], cp, c) if cur else (cp, cp, c)
// mn = ranges(lambda cp: u.category(chr(cp)) == 'Mn')
//
// w = sys.stdout.write
// w("// Copyright (c) 2026 LatentJam Project\n// SPDX-License-Identifier: Apache-2.0\n\n")
// w("//! Unicode %s data behind the `nfdNormalize` and `isNonSpacingMark` seams of `TextUnicode.kt`\n" % u.unidata_version)
// w("//! (core/smart), as the search fold uses them. GENERATED, do not edit: from `desktop/crates/lj-playback`,\n")
// w("//! `sed -n '/^\\/\\/ BEGIN gen_tables.py/,/^\\/\\/ END gen_tables.py/p' src/search_fold.rs | sed '1d;$d;s/^\\/\\/ \\{0,1\\}//' > /tmp/gen_tables.py`\n")
// w("//! then `python3 /tmp/gen_tables.py > src/search_fold/tables.rs` (Python's `unicodedata`).\n\n")
// w("/// Unicode version of the data below.\npub const UNICODE_VERSION: &str = \"%s\";\n\n" % u.unidata_version)
//
// def emit(name, typ, items, per):
//     w("#[rustfmt::skip]\npub static %s: &[%s] = &[\n" % (name, typ))
//     for i in range(0, len(items), per):
//         w("    " + " ".join(x + "," for x in items[i:i + per]) + "\n")
//     w("];\n")
//
// w("/// Full canonical decompositions (recursive, Hangul excluded: done by rule), sorted by code point:\n")
// w("/// (code point, start in [`DECOMPOSITION_POOL`], length).\n")
// emit("DECOMPOSITION_INDEX", "(char, u16, u8)", ["(%s, %d, %d)" % (esc(c), s, n) for c, s, n in index], 4)
// w("\n/// The characters the decompositions expand to.\n")
// emit("DECOMPOSITION_POOL", "char", [esc(c) for c in pool], 10)
// w("\n/// Ranges of consecutive code points with one non-zero canonical combining class: (first, last, class).\n")
// emit("COMBINING_CLASS", "(char, char, u8)", ["(%s, %s, %d)" % (esc(a), esc(b), c) for a, b, c in ccc], 4)
// w("\n/// Ranges of the general category `Mn` (non-spacing mark): (first, last).\n")
// emit("NON_SPACING_MARK", "(char, char)", ["(%s, %s)" % (esc(a), esc(b)) for a, b in mn], 6)
// END gen_tables.py

pub mod tables;

/// Fold `text` to a lowercase, diacritic-free, Cyrillic-transliterated form for substring
/// comparison. Idempotent for already-ASCII lowercase input.
pub fn fold(text: &str) -> String {
    let lowered = text.to_lowercase();
    let decomposed = nfd_normalize(&lowered);
    let mut stripped = String::with_capacity(decomposed.len());
    for ch in decomposed.chars() {
        if is_accent(ch as u32) {
            continue;
        }
        if is_ascii_punctuation(ch) {
            continue;
        }
        // Tatweel only stretches an Arabic word across a line; it is no letter of it.
        if ch == '\u{640}' {
            continue;
        }
        match plain_letter(ch) {
            Some(plain) => stripped.push_str(plain),
            None => stripped.push(ch),
        }
    }
    if !stripped.chars().any(is_cyrillic) {
        return collapse_ph(stripped);
    }
    let mut out = String::with_capacity(stripped.len());
    for ch in stripped.chars() {
        match cyrillic_translit(ch) {
            Some(mapped) => out.push_str(mapped),
            None => out.push(ch),
        }
    }
    collapse_ph(out)
}

/// "ph" and "f" are one sound, and the Cyrillic side already commits to it (ф → f): a Latin
/// "Phonk" must land where «фонк» lands, or the genre only fuzzy-matches, tied with Funk and Folk.
/// Applied to index and query alike, so it cannot create a one-sided mismatch.
fn collapse_ph(value: String) -> String {
    if value.contains("ph") {
        value.replace("ph", "f")
    } else {
        value
    }
}

/// The final sigma, and Latin letters that are a letter and its mark in one, with no
/// decomposition to strip the mark from: without this, Turkish `ı` stayed while its capital `I`
/// folded to `i`, and "MØ", "Łódź" and "Straße" were reached only by typing those letters.
fn plain_letter(ch: char) -> Option<&'static str> {
    Some(match ch {
        'ı' => "i",
        'ø' => "o",
        'ł' => "l",
        'đ' => "d",
        'ð' => "d",
        'þ' => "th",
        'ß' => "ss",
        'æ' => "ae",
        'œ' => "oe",
        // Lowering ends a word typed so far ("ΜΟΥΣ") with the final form, which its whole word
        // ("Μουσική") does not have there.
        'ς' => "σ",
        _ => return None,
    })
}

/// A combining mark that only decorates its letter: the accents of Latin, Greek and Cyrillic,
/// Hebrew points, Arabic vowel marks and variation selectors. Marks elsewhere are letters of their
/// script and stay: the kana voicing marks NFD splits off (ガ is カ + U+3099) and the vowel signs
/// and viramas of the Indic scripts and Thai, without which a word is its bare consonants.
pub fn is_accent(code_point: u32) -> bool {
    is_non_spacing_mark(code_point)
        && ACCENT_BLOCKS
            .iter()
            .any(|&(first, last)| (first..=last).contains(&code_point))
}

const ACCENT_BLOCKS: &[(u32, u32)] = &[
    (0x0300, 0x036F), // Combining Diacritical Marks
    (0x0483, 0x0489), // Cyrillic
    (0x0591, 0x05C7), // Hebrew
    (0x0610, 0x061A), // Arabic
    (0x064B, 0x065F),
    (0x0670, 0x0670),
    (0x06D6, 0x06ED),
    (0x1AB0, 0x1AFF), // Combining Diacritical Marks Extended
    (0x1DC0, 0x1DFF), // Combining Diacritical Marks Supplement
    (0x20D0, 0x20FF), // Combining Diacritical Marks for Symbols
    (0xFE00, 0xFE0F), // Variation Selectors
    (0xFE20, 0xFE2F), // Combining Half Marks
    // The nuktas of the Indic scripts: a dot that marks a borrowed sound and is left out as often
    // as written ("ज़िंदगी" and "जिंदगी"), so it folds away like an accent; the vowel signs stay.
    (0x093C, 0x093C),
    (0x09BC, 0x09BC),
    (0x0A3C, 0x0A3C),
    (0x0ABC, 0x0ABC),
    (0x0B3C, 0x0B3C),
    (0x0CBC, 0x0CBC),
];

/// ASCII punctuation, as the reference's `\p{Punct}` strip, plus the typographic apostrophes
/// (left alone they became spaces downstream and "Can’t" tokenized to "can" + an orphan "t") and
/// the typographic hyphens a tagger writes ("Wu‐Tang", "a‑ha").
fn is_ascii_punctuation(ch: char) -> bool {
    (ch.is_ascii() && !ch.is_ascii_alphanumeric() && !is_kotlin_ascii_whitespace(ch))
        || ch == '\u{2018}'
        || ch == '\u{2019}'
        || ch == '\u{2BC}'
        || ch == '\u{2010}'
        || ch == '\u{2011}'
}

/// Kotlin's `Char.isWhitespace()` below 128: tab to carriage return, the four information
/// separators U+001C..U+001F, and the space. (Rust's `is_ascii_whitespace` lacks U+000B and
/// U+001C..U+001F.)
fn is_kotlin_ascii_whitespace(ch: char) -> bool {
    matches!(ch, '\u{9}'..='\u{d}' | '\u{1c}'..='\u{20}')
}

fn is_cyrillic(ch: char) -> bool {
    ('Ѐ'..='ӿ').contains(&ch)
}

/// Lowercase Russian/Ukrainian romanization (BGN/PCGN-ish). Digraphs (`ц` → `ts`) are why it maps
/// to a string; hard and soft signs fold to nothing. Applied after lowercasing.
fn cyrillic_translit(ch: char) -> Option<&'static str> {
    Some(match ch {
        'а' => "a",
        'б' => "b",
        'в' => "v",
        'г' => "g",
        'ґ' => "g",
        'д' => "d",
        'е' => "e",
        'ё' => "e",
        'є' => "ye",
        'ж' => "zh",
        'з' => "z",
        'и' => "i",
        'і' => "i",
        'ї' => "yi",
        'й' => "y",
        'к' => "k",
        'л' => "l",
        'м' => "m",
        'н' => "n",
        'о' => "o",
        'п' => "p",
        'р' => "r",
        'с' => "s",
        'т' => "t",
        'у' => "u",
        'ф' => "f",
        'х' => "kh",
        'ц' => "ts",
        'ч' => "ch",
        'ш' => "sh",
        'щ' => "shch",
        'ъ' => "",
        'ы' => "y",
        'ь' => "",
        'э' => "e",
        'ю' => "yu",
        'я' => "ya",
        _ => return None,
    })
}

/// True for the Unicode general category `Mn` (non-spacing mark), Unicode 15.0.
pub fn is_non_spacing_mark(code_point: u32) -> bool {
    let table = tables::NON_SPACING_MARK;
    let index = table.partition_point(|&(_, last)| (last as u32) < code_point);
    index < table.len() && (table[index].0 as u32) <= code_point
}

/// The canonical combining class of `ch` (0 for starters), Unicode 15.0.
pub fn canonical_combining_class(ch: char) -> u8 {
    if (ch as u32) < 0x300 {
        return 0;
    }
    let table = tables::COMBINING_CLASS;
    let index = table.partition_point(|&(_, last, _)| last < ch);
    if index < table.len() && table[index].0 <= ch {
        table[index].2
    } else {
        0
    }
}

const HANGUL_S_BASE: u32 = 0xAC00;
const HANGUL_L_BASE: u32 = 0x1100;
const HANGUL_V_BASE: u32 = 0x1161;
const HANGUL_T_BASE: u32 = 0x11A7;
const HANGUL_T_COUNT: u32 = 28;
const HANGUL_N_COUNT: u32 = 21 * HANGUL_T_COUNT;
const HANGUL_S_COUNT: u32 = 19 * HANGUL_N_COUNT;

/// Canonical decomposition (NFD): every character replaced by its full canonical decomposition
/// (Hangul syllables by rule), then each run of combining marks put in canonical order (a stable
/// sort by combining class), as `java.text.Normalizer` with `Form.NFD` does.
pub fn nfd_normalize(text: &str) -> String {
    if text.is_ascii() {
        return text.to_string();
    }
    let mut chars: Vec<char> = Vec::with_capacity(text.len());
    for ch in text.chars() {
        decompose_into(ch, &mut chars);
    }
    let mut start = 0;
    while start < chars.len() {
        if canonical_combining_class(chars[start]) == 0 {
            start += 1;
            continue;
        }
        let mut end = start + 1;
        while end < chars.len() && canonical_combining_class(chars[end]) != 0 {
            end += 1;
        }
        chars[start..end].sort_by_key(|&ch| canonical_combining_class(ch));
        start = end;
    }
    chars.into_iter().collect()
}

fn decompose_into(ch: char, out: &mut Vec<char>) {
    let code = ch as u32;
    if code < 0xC0 {
        out.push(ch);
        return;
    }
    if (HANGUL_S_BASE..HANGUL_S_BASE + HANGUL_S_COUNT).contains(&code) {
        let index = code - HANGUL_S_BASE;
        let jamo = |value: u32| char::from_u32(value).expect("Hangul jamo are valid scalars");
        out.push(jamo(HANGUL_L_BASE + index / HANGUL_N_COUNT));
        out.push(jamo(
            HANGUL_V_BASE + (index % HANGUL_N_COUNT) / HANGUL_T_COUNT,
        ));
        let trailing = index % HANGUL_T_COUNT;
        if trailing != 0 {
            out.push(jamo(HANGUL_T_BASE + trailing));
        }
        return;
    }
    match tables::DECOMPOSITION_INDEX.binary_search_by_key(&ch, |&(key, _, _)| key) {
        Ok(found) => {
            let (_, start, len) = tables::DECOMPOSITION_INDEX[found];
            let start = start as usize;
            out.extend_from_slice(&tables::DECOMPOSITION_POOL[start..start + len as usize]);
        }
        Err(_) => out.push(ch),
    }
}

#[cfg(test)]
mod tests;
