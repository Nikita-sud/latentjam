// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of CreditSegmentsTest.kt (core/smart commonTest, `smart.text`): X v5's eleven
//! pre-registered unit cases, with branch tests of the hand-written `SEP`, `CLAUSE` and
//! `BY_CLAUSE` matchers.

use lj_smart::kt::strings::lowercase;
use lj_smart::text::credit_segments;

const WHOLE: [&str; 2] = ["simon & garfunkel", "earth, wind & fire"];

fn matches(credit: &str, title: &str, name: &str) -> bool {
    credit_segments::matches(name, credit, title, &|s| {
        WHOLE.contains(&lowercase(s).as_str())
    })
}

#[test]
fn a_credit_the_pack_knows_as_one_artist_is_not_split() {
    assert!(!matches("Simon & Garfunkel", "Song", "Simon"));
    assert!(!matches("Earth, Wind & Fire", "Song", "Earth"));
}

#[test]
fn a_name_is_matched_whole_and_never_as_a_word_inside_it() {
    assert!(!matches("Mr. X", "Song", "Mr"));
    assert!(!matches("David Mumford", "Song", "David"));
}

#[test]
fn the_first_title_segment_counts_only_with_an_empty_credit() {
    assert!(!matches("Some Band", "Love - Song", "Love"));
    assert!(matches("", "SK - Beats - Ready for action", "SK"));
}

#[test]
fn whole_segments_of_a_duo_or_a_feat_credit_match() {
    assert!(matches("Justin and Tanya", "Song", "Justin"));
    assert!(matches("Denitsa Mineva & Kosta T", "Song", "Kosta T"));
    assert!(matches("Monplaisir feat Southman", "Song", "Southman"));
}

#[test]
fn a_name_of_several_artists_needs_all_of_them() {
    assert!(matches(
        "",
        "HH - Kosta T & Ghofra Z",
        "Kosta T feat. Ghofra Z"
    ));
    assert!(!matches("Kosta T", "Song", "Kosta T feat. Ghofra Z"));
}

#[test]
fn empty_never_matches() {
    assert!(!matches("", "Preludes, Book 2 - ", ""));
    assert!(!matches("", "", "Someone"));
}

#[test]
fn diacritics_fold() {
    assert!(matches("Beyoncé & Jay-Z", "Song", "Beyonce"));
    assert!(matches("Artist", "Song feat. Björk", "Bjork"));
}

#[test]
fn a_band_named_like_a_version_word_does_not_hide_versions() {
    assert!(!matches("Pink Floyd", "Comfortably Numb - Live", "Live"));
    assert!(!matches("The Beatles", "Help! - Mono", "Mono"));
    assert!(matches("Live", "Lightning Crashes", "Live"));
    assert!(matches("Live & Friends", "Song", "Live"));
}

#[test]
fn words_of_a_song_title_are_not_a_credit() {
    assert!(!matches("Motörhead", "Killed by Death", "Death"));
    assert!(!matches(
        "Johann Sebastian Bach",
        "Orchestral Suite No. 3 in D Major, BWV 1068 - Air",
        "Air"
    ));
    assert!(matches("Various", "Song (by Kosta T)", "Kosta T"));
    assert!(
        matches(
            "Simon & Garfunkel",
            "Song - simon & garfunkel",
            "Simon & Garfunkel"
        ),
        "a part the pack knows"
    );
}

#[test]
fn a_prod_by_clause_names_the_producer() {
    assert!(matches(
        "Future",
        "Mask Off (prod. by Metro Boomin)",
        "Metro Boomin"
    ));
    assert!(matches(
        "Future",
        "Mask Off [Prod by Metro Boomin]",
        "Metro Boomin"
    ));
    assert!(matches(
        "Future",
        "Mask Off (prod. Metro Boomin)",
        "Metro Boomin"
    ));
}

#[test]
fn a_movement_named_like_a_known_band_is_not_a_credit() {
    let known = |s: &str| ["air", "adagio"].contains(&lowercase(s).as_str());
    assert!(!credit_segments::matches(
        "Air",
        "Johann Sebastian Bach",
        "Orchestral Suite No. 3 in D Major, BWV 1068 - Air",
        &known
    ));
    assert!(!credit_segments::matches(
        "Adagio",
        "Gustav Mahler",
        "Symphony No. 5 - Adagio",
        &known
    ));
}

// Branches of the hand-written matchers (not in the Kotlin test).

#[test]
fn separators_split_at_symbols_keywords_and_spaced_words() {
    assert!(matches("A/B", "Song", "B"));
    assert!(matches("A,B", "Song", "B"));
    assert!(matches("A ft.B", "Song", "B"));
    assert!(matches("A featuring B", "Song", "B"));
    assert!(matches("A vs. B", "Song", "B"));
    assert!(matches("A vs B", "Song", "B"));
    assert!(matches("A x B", "Song", "B"));
    assert!(matches("A with B", "Song", "B"));
    // Spaced words need spaces on both sides; keywords need ASCII word boundaries.
    assert!(!matches("AxB", "Song", "B"));
    assert!(!matches("A withB", "Song", "B"));
    assert!(!matches("Afeat B", "Song", "B"));
    // "É" folds to an ASCII "e" first; "Ж" is no ASCII word character, so `\b` holds.
    assert!(!matches("Éfeat B", "Song", "B"));
    assert!(matches("Жfeat B", "Song", "B"));
    assert!(!matches("A featuringB", "Song", "B"));
}

#[test]
fn clauses_stop_at_a_spaced_dash_or_a_bracket() {
    assert!(matches("A", "Song feat. B - Remix", "B"));
    assert!(matches("A", "Song (ft B) extra", "B"));
    assert!(matches("A", "Song produced  by B", "B"));
    assert!(!matches("A", "Song prod.by B", "B"));
    assert!(matches("A", "Song prod. B", "B"));
    assert!(!matches("A", "Songfeat. B", "B"));
    assert!(matches("A", "\u{20000}feat. B", "B"));
    assert!(matches("A", "Song feat B-C", "B-C"));
}

#[test]
fn by_clauses_need_a_bracket_and_spaces() {
    assert!(matches("A", "Song [by  B  ]", "B"));
    assert!(!matches("A", "Song (byB)", "B"));
    assert!(!matches("A", "Song (by (B))", "B"));
    assert!(matches("A", "Song ( by B)", "B"));
}

#[test]
fn fold_drops_marks_after_lower_casing() {
    assert_eq!(credit_segments::fold("BJÖRK"), "bjork");
    assert_eq!(credit_segments::fold("Ёлка"), "елка");
    assert_eq!(credit_segments::fold("ﬁ"), "ﬁ");
}
