// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `SearchHighlightTest.kt` (composeApp commonTest), and the conversion to byte ranges.

use lj_search::highlight::utf16_range_to_bytes;
use lj_search::search_highlight_ranges;

/// The highlighted pieces, cut out of the text by the UTF-16 ranges as Kotlin's `substring` does.
fn highlighted(text: &str, query: &str) -> Vec<String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    search_highlight_ranges(text, query)
        .into_iter()
        .map(|r| String::from_utf16(&units[*r.start()..=*r.end()]).expect("whole characters"))
        .collect()
}

#[test]
fn a_ph_pair_is_highlighted_through_its_shared_f() {
    assert_eq!(highlighted("The Phonk Song", "fonk"), ["Phonk"]);
    assert_eq!(highlighted("phonk fonk", "fonk"), ["phonk", "fonk"]);
    assert_eq!(highlighted("PhOnK", "phônk"), ["PhOnK"]);
}

#[test]
fn ph_split_by_folded_away_characters_is_still_one_match() {
    assert_eq!(highlighted("p-honk", "fonk"), ["p-honk"]);
    assert_eq!(highlighted("ṕhonk", "fonk"), ["ṕhonk"]);
    assert_eq!(highlighted("p\u{0301}honk", "fonk"), ["p\u{0301}honk"]);
    assert_eq!(highlighted("p-honk", "f"), ["p-h"]);
    assert_eq!(highlighted("Phonk", "f"), ["Ph"]);
}

#[test]
fn a_match_is_mapped_back_across_transliteration_lengths() {
    assert_eq!(highlighted("Фонк", "fonk"), ["Фонк"]);
    assert_eq!(highlighted("Фонк", "phonk"), ["Фонк"]);
    assert_eq!(highlighted("Юля", "yulya"), ["Юля"]);
    assert_eq!(highlighted("Юля", "ulya"), ["Юля"]);
}

#[test]
fn a_greek_word_is_highlighted_whichever_sigma_it_is_written_with() {
    assert_eq!(highlighted("Η Μουσική μου", "ΜΟΥΣ"), ["Μουσ"]);
    assert_eq!(highlighted("Η Μουσική μου", "μους"), ["Μουσ"]);
    assert_eq!(highlighted("Ο Δρόμος μας", "δρομοσ"), ["Δρόμος"]);
    assert_eq!(highlighted("ΔΡΟΜΟΣ", "δρόμος"), ["ΔΡΟΜΟΣ"]);
}

#[test]
fn text_that_does_not_match_stays_plain() {
    assert!(highlighted("Phonk", "folk").is_empty());
    assert!(highlighted("Phonk", "").is_empty());
    assert!(highlighted("Phonk", "   ").is_empty());
    assert!(highlighted("", "fonk").is_empty());
}

#[test]
fn a_range_turns_into_the_bytes_of_the_same_characters() {
    let text = "Юля 🎵 Фонк";
    for range in search_highlight_ranges(text, "fonk") {
        let bytes = utf16_range_to_bytes(text, &range).expect("on boundaries");
        assert_eq!(&text[bytes], "Фонк");
    }
    assert_eq!(search_highlight_ranges(text, "fonk"), vec![7..=10]);
    assert_eq!(utf16_range_to_bytes(text, &(0..=2)), Some(0..6));
    // Half of the note's pair is no character boundary.
    assert_eq!(utf16_range_to_bytes(text, &(4..=4)), None);
}

#[test]
fn a_query_typed_up_to_the_p_of_a_ph_is_marked() {
    assert_eq!(highlighted("Alphaville", "alp"), ["Alp"]);
    assert_eq!(highlighted("Phonk p-honk", "p"), ["P", "p"]);
    assert!(highlighted("Gwen Stefani", "step").is_empty());
}
