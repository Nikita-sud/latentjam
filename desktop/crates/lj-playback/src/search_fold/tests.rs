// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `SearchFoldTest.kt` (core/smart) and of the `nfdNormalize` / `isNonSpacingMark` rows of
//! `TextUnicodeCategoryTest.kt`, plus checks of the generated tables.

use super::*;

fn matches(query: &str, candidate: &str) -> bool {
    let fq = fold(query);
    !fq.is_empty() && fold(candidate).contains(&fq)
}

#[test]
fn latin_diacritics_fold() {
    // Romanian: NFD strips the accents so an ASCII query matches.
    assert_eq!("guta", fold("Guță"));
    assert!(matches("guta", "Guță"));
    assert!(matches("zdob si zdub", "Zdob și Zdub"));
}

#[test]
fn cyrillic_transliterates() {
    assert_eq!("kino", fold("Кино"));
    assert_eq!("gurtskaya", fold("Гурцкая"));
    assert!(matches("kino", "Кино"));
    assert!(matches("gurtskaya", "Диана Гурцкая"));
    // NFD decomposes й to и + combining breve, so the breve is stripped and й folds to i.
    assert_eq!("tsoi", fold("Цой"));
}

#[test]
fn plain_english_no_regression() {
    assert_eq!("hello world", fold("Hello, World!"));
    assert!(matches("eminem", "Eminem"));
    assert!(matches("michael", "Michael Jackson"));
    // Substring, not fuzzy: a typo still must not match.
    assert!(!matches("eminm", "Eminem"));
}

#[test]
fn japanese_passes_through_unromanized() {
    assert_eq!("初音ミク", fold("初音ミク"));
    assert!(!matches("hatsune", "初音ミク"));
}

#[test]
fn marks_that_are_letters_of_their_script_are_kept() {
    // A kana voicing mark and an Indic vowel sign are not accents: without them it is another word.
    assert_ne!(fold("カラス"), fold("ガラス"));
    assert_ne!(fold("はな"), fold("ばな"));
    assert_ne!(fold("कुल"), fold("कल"));
    // The composed and the decomposed spelling of one word still fold alike.
    assert_eq!(fold("ガラス"), fold("カ\u{3099}ラス"));
    // Accents on Latin, Cyrillic, Arabic and Hebrew letters go as before.
    assert_eq!("cafe", fold("Café"));
    assert_eq!(fold("محمد"), fold("مُحَمَّد"));
    assert_eq!(fold("שלום"), fold("שָׁלוֹם"));
}

#[test]
fn letters_with_no_decomposition_fold_to_their_plain_form() {
    assert_eq!(fold("Işık"), fold("ışık"));
    assert_eq!("isik", fold("IŞIK"));
    assert_eq!("mo", fold("MØ"));
    assert_eq!("lodz", fold("Łódź"));
    assert_eq!("strasse", fold("Straße"));
    assert_eq!("aerosmith", fold("Ærosmith"));
    assert_eq!("oeuvre", fold("Œuvre"));
    assert!(matches("bjork", "Björk"));
    assert!(matches("sigur ros", "Sigur Rós"));
}

#[test]
fn idempotent_on_folded_input() {
    let once = fold("Гурцкая");
    assert_eq!(once, fold(&once));
}

// The rows of TextUnicodeCategoryTest that concern the two seams ported here.
#[test]
fn nfd_and_non_spacing_mark_rows_of_the_category_test() {
    assert_eq!("e\u{301}", nfd_normalize("\u{e9}"));
    assert!(is_non_spacing_mark(0x05BF)); // HEBREW POINT RAFE, Mn
    assert!(is_non_spacing_mark(0x1D167)); // MUSICAL SYMBOL COMBINING TREMOLO-1, Mn
    assert!(!is_non_spacing_mark(0x0903)); // DEVANAGARI SIGN VISARGA, Mc
    assert!(!is_non_spacing_mark(0x20DD)); // COMBINING ENCLOSING CIRCLE, Me
}

#[test]
fn nfd_decomposes_recursively_orders_marks_and_splits_hangul() {
    // U+1E69 (s with dot below and dot above) decomposes to s + U+0323 + U+0307, recursively.
    assert_eq!("s\u{323}\u{307}", nfd_normalize("\u{1e69}"));
    // Marks are put in canonical order: dot below (220) before dot above (230).
    assert_eq!("s\u{323}\u{307}", nfd_normalize("s\u{307}\u{323}"));
    // Equal classes keep their order.
    assert_eq!("a\u{301}\u{300}", nfd_normalize("a\u{301}\u{300}"));
    // Hangul by rule: 한 = U+1112 U+1161 U+11AB, 가 = U+1100 U+1161.
    assert_eq!(
        "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1161}",
        nfd_normalize("한가")
    );
    // Singletons: the Ohm sign is Omega, the Angstrom sign A + ring.
    assert_eq!("\u{3a9}A\u{30a}", nfd_normalize("\u{2126}\u{212b}"));
    // Compatibility decompositions are not canonical: the ﬁ ligature stays.
    assert_eq!("\u{fb01}", nfd_normalize("\u{fb01}"));
    // A supplementary character with a decomposition (MUSICAL SYMBOL HALF NOTE).
    assert_eq!("\u{1d157}\u{1d165}", nfd_normalize("\u{1d15e}"));
}

#[test]
fn accents_are_marks_of_the_accent_blocks_only() {
    assert!(is_accent(0x0301));
    assert!(is_accent(0x093C)); // Devanagari nukta
    assert!(!is_accent(0x0941)); // Devanagari vowel sign U: Mn but a letter of its script
    assert!(!is_accent(0x3099)); // kana voicing mark
    assert!(!is_accent(0x0488)); // Cyrillic hundred thousands sign: Me, inside the block
    assert!(!is_accent(0x06DD)); // Arabic end of ayah: Cf, inside the block
}

#[test]
fn sigma_folds_alike_everywhere_and_a_dotted_capital_i_to_i() {
    // Root-locale lowering of İ is i + combining dot above, which the fold strips.
    assert_eq!("istanbul", fold("İstanbul"));
    // Lowering gives a sigma that ends a word its own form, but the beginning of a word typed so
    // far ends nowhere.
    assert_eq!("\u{3bf}\u{3b4}\u{3bf}\u{3c3}", fold("ΟΔΟΣ"));
    assert_eq!(fold("ΟΔΟΣ"), fold("οδός"));
    assert_eq!("\u{3c3}\u{3bf}", fold("ΣΟ"));
    assert!(matches("ΜΟΥΣ", "Μουσική"));
    assert!(matches("μους", "Μουσική"));
    assert!(matches("δρομοσ", "Ο Δρόμος"));
}

#[test]
fn tables_are_sorted_and_consistent() {
    assert_eq!("15.0.0", tables::UNICODE_VERSION);
    let index = tables::DECOMPOSITION_INDEX;
    assert!(index.windows(2).all(|pair| pair[0].0 < pair[1].0));
    for &(_, start, len) in index {
        assert!(len > 0 && start as usize + len as usize <= tables::DECOMPOSITION_POOL.len());
    }
    let classes = tables::COMBINING_CLASS;
    assert!(classes
        .iter()
        .all(|&(first, last, class)| first <= last && class > 0));
    assert!(classes.windows(2).all(|pair| pair[0].1 < pair[1].0));
    let marks = tables::NON_SPACING_MARK;
    assert!(marks.iter().all(|&(first, last)| first <= last));
    assert!(marks
        .windows(2)
        .all(|pair| (pair[0].1 as u32) + 1 < pair[1].0 as u32));
}
