// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Unicode facts the text pipeline needs, from generated tables (see `tools/gen_unicode.py`):
//! general categories, canonical decomposition (NFD) and the Kotlin whitespace test.
//!
//! The phone reads these from the platform (`java.lang.Character`, `java.text.Normalizer`: ICU on
//! Android). Rust's std has neither a category table nor NFD, and its own tables follow a newer
//! Unicode than Android's, so the desktop carries fixed Unicode 15.0 tables of its own.

mod tables;

pub use tables::UNICODE_VERSION;

/// Unicode general categories, in the order the generator numbers them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Category {
    Lu,
    Ll,
    Lt,
    Lm,
    Lo,
    Mn,
    Mc,
    Me,
    Nd,
    Nl,
    No,
    Pc,
    Pd,
    Ps,
    Pe,
    Pi,
    Pf,
    Po,
    Sm,
    Sc,
    Sk,
    So,
    Zs,
    Zl,
    Zp,
    Cc,
    Cf,
    Cs,
    Co,
    Cn,
}

const ALL: [Category; 30] = [
    Category::Lu,
    Category::Ll,
    Category::Lt,
    Category::Lm,
    Category::Lo,
    Category::Mn,
    Category::Mc,
    Category::Me,
    Category::Nd,
    Category::Nl,
    Category::No,
    Category::Pc,
    Category::Pd,
    Category::Ps,
    Category::Pe,
    Category::Pi,
    Category::Pf,
    Category::Po,
    Category::Sm,
    Category::Sc,
    Category::Sk,
    Category::So,
    Category::Zs,
    Category::Zl,
    Category::Zp,
    Category::Cc,
    Category::Cf,
    Category::Cs,
    Category::Co,
    Category::Cn,
];

/// The general category of a code point (surrogates included: `0xD800..=0xDFFF` are Cs).
pub fn category(cp: u32) -> Category {
    let t = &tables::GENERAL_CATEGORY;
    let i = t.partition_point(|&(_, last, _)| last < cp);
    match t.get(i) {
        Some(&(first, _, c)) if first <= cp => ALL[c as usize],
        _ => Category::Cn,
    }
}

/// `Zs`.
pub fn is_space_separator(cp: u32) -> bool {
    category(cp) == Category::Zs
}

/// `Cc`, `Cf`, `Cs`, `Co` and `Cn`: what the tokenizer drops as control characters.
pub fn is_control_category(cp: u32) -> bool {
    matches!(
        category(cp),
        Category::Cc | Category::Cf | Category::Cs | Category::Co | Category::Cn
    )
}

/// Any `P*` category.
pub fn is_punctuation_category(cp: u32) -> bool {
    matches!(
        category(cp),
        Category::Pc
            | Category::Pd
            | Category::Ps
            | Category::Pe
            | Category::Pi
            | Category::Pf
            | Category::Po
    )
}

/// `Mn`.
pub fn is_non_spacing_mark(cp: u32) -> bool {
    category(cp) == Category::Mn
}

/// Letters and the numbers Nd, Nl and No: Python's `str.isalnum()`, which the entity pack builder
/// reduces names with.
pub fn is_alphanumeric(cp: u32) -> bool {
    matches!(
        category(cp),
        Category::Lu
            | Category::Ll
            | Category::Lt
            | Category::Lm
            | Category::Lo
            | Category::Nd
            | Category::Nl
            | Category::No
    )
}

/// Kotlin's `Char.isWhitespace()` on the JVM: `Character.isWhitespace || Character.isSpaceChar`,
/// which is Zs, Zl, Zp, U+0009..U+000D and U+001C..U+001F. What Kotlin's `trim()` and
/// `isBlank()` test, and not the same set as Rust's `char::is_whitespace` (U+0085 differs, and
/// U+001C..U+001F).
pub fn is_kotlin_whitespace(unit: u16) -> bool {
    let cp = u32::from(unit);
    (0x09..=0x0D).contains(&cp)
        || (0x1C..=0x1F).contains(&cp)
        || matches!(category(cp), Category::Zs | Category::Zl | Category::Zp)
}

/// Kotlin's `String.isBlank()`.
pub fn kotlin_is_blank(s: &str) -> bool {
    s.encode_utf16().all(is_kotlin_whitespace)
}

/// Kotlin's `String.trim()` (by UTF-16 units, Kotlin's whitespace).
pub fn kotlin_trim(s: &str) -> &str {
    // Kotlin's whitespace is all in the BMP, so trimming whole chars by their single unit is the same.
    s.trim_matches(|c: char| {
        let cp = c as u32;
        cp <= 0xFFFF && is_kotlin_whitespace(cp as u16)
    })
}

fn combining_class(cp: u32) -> u8 {
    let t = &tables::COMBINING_CLASS;
    let i = t.partition_point(|&(_, last, _)| last < cp);
    match t.get(i) {
        Some(&(first, _, c)) if first <= cp => c,
        _ => 0,
    }
}

const S_BASE: u32 = 0xAC00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11A7;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = 21 * T_COUNT;
const S_COUNT: u32 = 19 * N_COUNT;

fn decompose_into(cp: u32, out: &mut Vec<u32>) {
    if (S_BASE..S_BASE + S_COUNT).contains(&cp) {
        let s = cp - S_BASE;
        out.push(L_BASE + s / N_COUNT);
        out.push(V_BASE + (s % N_COUNT) / T_COUNT);
        if !s.is_multiple_of(T_COUNT) {
            out.push(T_BASE + s % T_COUNT);
        }
        return;
    }
    let t = &tables::DECOMPOSITION;
    match t.binary_search_by_key(&cp, |&(c, _, _)| c) {
        Ok(i) => {
            let (_, start, len) = t[i];
            let start = start as usize;
            out.extend_from_slice(&tables::DECOMPOSED[start..start + len as usize]);
        }
        Err(_) => out.push(cp),
    }
}

/// Canonical decomposition (NFD): every code point fully decomposed, then each run of non-starters
/// stably sorted by combining class.
pub fn nfd(s: &str) -> String {
    let mut cps: Vec<u32> = Vec::with_capacity(s.len());
    for c in s.chars() {
        decompose_into(c as u32, &mut cps);
    }
    let classes: Vec<u8> = cps.iter().map(|&c| combining_class(c)).collect();
    let mut order: Vec<(u8, u32)> = cps
        .iter()
        .copied()
        .zip(classes)
        .map(|(c, k)| (k, c))
        .collect();
    let mut i = 0;
    while i < order.len() {
        if order[i].0 == 0 {
            i += 1;
            continue;
        }
        let start = i;
        while i < order.len() && order[i].0 != 0 {
            i += 1;
        }
        order[start..i].sort_by_key(|&(k, _)| k);
    }
    order
        .into_iter()
        .map(|(_, c)| char::from_u32(c).unwrap_or('\u{FFFD}'))
        .collect()
}

#[cfg(test)]
mod tests;
