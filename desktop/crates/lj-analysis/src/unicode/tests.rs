// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use super::*;

// TextUnicodeCategoryTest.`recognizes full Unicode categories used by the reference tokenizer`
#[test]
fn recognizes_full_unicode_categories_used_by_the_reference_tokenizer() {
    assert!(is_space_separator(0x2007)); // FIGURE SPACE, Zs
    assert!(!is_space_separator(0x2028)); // LINE SEPARATOR, Zl

    assert!(is_control_category(0x0001)); // Cc
    assert!(is_control_category(0x061C)); // Cf
    assert!(is_control_category(0xD800)); // Cs
    assert!(is_control_category(0xE000)); // Co
    assert!(!is_control_category('A' as u32));

    assert!(is_punctuation_category(0x055A)); // ARMENIAN APOSTROPHE, Po
    assert!(is_punctuation_category(0x10100)); // AEGEAN WORD SEPARATOR LINE, Po
    assert!(!is_punctuation_category(0x00A9)); // COPYRIGHT SIGN, So

    assert!(is_non_spacing_mark(0x05BF)); // HEBREW POINT RAFE, Mn
    assert!(is_non_spacing_mark(0x1D167)); // MUSICAL SYMBOL COMBINING TREMOLO-1, Mn
    assert!(!is_non_spacing_mark(0x0903)); // DEVANAGARI SIGN VISARGA, Mc
    assert!(!is_non_spacing_mark(0x20DD)); // COMBINING ENCLOSING CIRCLE, Me
}

#[test]
fn nfd_decomposes_recursively_and_orders_marks() {
    // TextUnicodeCategoryTest: "é" -> "é"
    assert_eq!(nfd("\u{E9}"), "e\u{301}");
    // U+01D6 LATIN SMALL LETTER U WITH DIAERESIS AND MACRON: two levels deep.
    assert_eq!(nfd("\u{1D6}"), "u\u{308}\u{304}");
    // Below (220) sorts before above (230) within a run of marks; a starter ends the run.
    assert_eq!(nfd("a\u{301}\u{316}b\u{301}"), "a\u{316}\u{301}b\u{301}");
    // Hangul syllables decompose algorithmically: 한 = U+1112 U+1161 U+11AB, 가 has no trailing jamo.
    assert_eq!(nfd("한가"), "\u{1112}\u{1161}\u{11AB}\u{1100}\u{1161}");
    // Compatibility decompositions are not canonical: the ligature stays.
    assert_eq!(nfd("\u{FB01}"), "\u{FB01}");
    assert_eq!(nfd("plain ascii"), "plain ascii");
}

#[test]
fn kotlin_whitespace_is_not_rusts() {
    assert!(is_kotlin_whitespace(0x1C));
    assert!(!'\u{1C}'.is_whitespace());
    assert!(!is_kotlin_whitespace(0x85));
    assert!('\u{85}'.is_whitespace());
    assert!(is_kotlin_whitespace(0xA0));
    assert!(is_kotlin_whitespace(0x2028));
    assert_eq!(kotlin_trim("\u{1C} x \u{A0}"), "x");
    assert_eq!(kotlin_trim("\u{85}x"), "\u{85}x");
    assert!(kotlin_is_blank(" \t\u{3000}"));
    assert!(!kotlin_is_blank("\u{85}"));
}

/// The tables are Unicode 15.0, the version of the pack builders' Python and Android 14's ICU.
#[test]
fn tables_are_unicode_15() {
    assert_eq!(UNICODE_VERSION, "15.0.0");
    // U+1E4D0 NAG MUNDARI LETTER O (new in 15.0) is a letter; U+1E030 (15.0) a modifier letter.
    assert_eq!(category(0x1E4D0), Category::Lo);
    assert_eq!(category(0x1E030), Category::Lm);
    assert_eq!(category(0x10FFFF), Category::Cn);
}

/// The phone's MusicEntityIndex carries its own table of the supplementary code points that
/// `str.isalnum()` keeps, generated from the same Unicode 15.0. Read from the Kotlin source when the
/// repository is there and compared with this crate's category table, code point by code point.
#[test]
fn astral_alphanumerics_match_the_phones_table() {
    let path = crate::testutil::repo_root().join(
        "core/smart/src/commonMain/kotlin/io/github/nikitasud/latentjam/smart/text/MusicEntityIndex.kt",
    );
    let Ok(source) = std::fs::read_to_string(&path) else {
        eprintln!("note: {} not found; skipped", path.display());
        return;
    };
    let start = source
        .find("ASTRAL_ALPHANUMERIC: IntArray = intArrayOf(")
        .expect("table");
    let body = &source[start..];
    let body = &body[body.find('(').unwrap() + 1..body.find(")\n").unwrap()];
    let values: Vec<u32> = body
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).unwrap())
        .collect();
    assert!(values.len() > 400 && values.len().is_multiple_of(2));
    let mut kotlin = vec![false; 0x110000];
    for pair in values.chunks(2) {
        for cp in pair[0]..=pair[1] {
            kotlin[cp as usize] = true;
        }
    }
    for cp in 0x10000u32..0x110000 {
        assert_eq!(is_alphanumeric(cp), kotlin[cp as usize], "U+{cp:X}");
    }
}
