// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TagValuesTest.kt

// The genre and date shapes real tags carry: the parenthesised index pre-2000 encoders wrote,
// and the ISO date modern ones write into TDRC.

use lj_tags::tag_values::{clean_genre, parse_year};

#[test]
fn plain_genre_text_passes_through() {
    assert_eq!(Some("Rock".to_string()), clean_genre("Rock"));
    assert_eq!(Some("Drum & Bass".to_string()), clean_genre("Drum & Bass"));
    // A slash is part of the name, not a separator to split on.
    assert_eq!(Some("Rock/Pop".to_string()), clean_genre("Rock/Pop"));
}

#[test]
fn surrounding_whitespace_is_trimmed() {
    assert_eq!(Some("Rock".to_string()), clean_genre("  Rock  "));
}

#[test]
fn a_parenthesised_index_yields_its_refinement() {
    assert_eq!(Some("Rock".to_string()), clean_genre("(17)Rock"));
    assert_eq!(Some("Blues".to_string()), clean_genre("(0)Blues"));
}

#[test]
fn multiple_indices_still_yield_the_refinement() {
    // ID3v2_3 allows stacking genre references before the free text.
    assert_eq!(Some("Punk".to_string()), clean_genre("(17)(18)Punk"));
}

#[test]
fn special_codes_are_named() {
    assert_eq!(Some("Remix".to_string()), clean_genre("(RX)"));
    assert_eq!(Some("Cover".to_string()), clean_genre("(CR)"));
}

#[test]
fn a_bare_index_is_dropped_rather_than_shown_as_a_number() {
    // The ID3v1 table is not carried, and "17" on a track row is worse than no genre at all.
    assert_eq!(None, clean_genre("17"));
    assert_eq!(None, clean_genre("(17)"));
}

#[test]
fn empty_and_blank_genres_are_absent_rather_than_empty_strings() {
    assert_eq!(None, clean_genre(""));
    assert_eq!(None, clean_genre("   "));
}

#[test]
fn year_parses_from_the_shapes_date_tags_take() {
    assert_eq!(Some(1994), parse_year("1994"));
    assert_eq!(Some(1994), parse_year("1994-05-01"));
    assert_eq!(Some(1994), parse_year("1994/05/01"));
    assert_eq!(Some(1994), parse_year("1994 (Remastered)"));
    assert_eq!(Some(1994), parse_year("  1994  "));
}

#[test]
fn implausible_or_partial_years_are_rejected() {
    assert_eq!(None, parse_year(""));
    assert_eq!(None, parse_year("94"));
    assert_eq!(None, parse_year("unknown"));
    // Five digits is not a year that lost a character; it is corrupt.
    assert_eq!(None, parse_year("20255"));
    assert_eq!(None, parse_year("-1994"));
}
