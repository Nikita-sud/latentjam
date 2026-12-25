// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `SearchYearsTest.kt` (composeApp commonTest).

mod support;

use std::collections::HashMap;

use lj_search::lyrics::{search_lyrics, LyricSearchDocument};
use lj_search::{lyric_search_phrase, SearchYears};
use support::*;

fn years(first: i32, last: i32, subject: &str) -> Option<SearchYears> {
    Some(SearchYears {
        first,
        last,
        subject: subject.to_owned(),
    })
}

#[test]
fn a_year_reads_the_same_in_any_of_the_ways_people_type_it() {
    assert_eq!(SearchYears::parse("1985"), years(1985, 1985, ""));
    assert_eq!(SearchYears::parse("songs from 1985"), years(1985, 1985, ""));
    assert_eq!(SearchYears::parse("песни 1985 года"), years(1985, 1985, ""));
    assert_eq!(SearchYears::parse("1985г."), years(1985, 1985, ""));
    assert_eq!(SearchYears::parse("'85"), years(1985, 1985, ""));
    assert_eq!(SearchYears::parse("’05"), years(2005, 2005, ""));
    assert_eq!(
        SearchYears::parse("Taylor Swift 1989"),
        years(1989, 1989, "Taylor Swift")
    );
}

#[test]
fn a_decade_reads_in_english_russian_and_the_other_app_languages() {
    for q in [
        "80s",
        "80's",
        "1980s",
        "80’s hits",
        "music of the 80s",
        "песни 80-х",
        "80-е годы",
        "80х",
        "80-ые",
        "80er Jahre",
        "anni '80",
        "música de los años 80",
        "années 80",
        "lata 80.",
        "80'ler",
        "80-talet",
        "80年代",
        "\u{3000}80年代\u{3000}",
        "80년대",
    ] {
        assert_eq!(SearchYears::parse(q), years(1980, 1989, ""), "{q}");
    }
    assert_eq!(SearchYears::parse("00s"), years(2000, 2009, ""));
    assert_eq!(SearchYears::parse("20s"), years(2020, 2029, ""));
    assert_eq!(SearchYears::parse("50s"), years(1950, 1959, ""));
}

#[test]
fn the_rest_of_the_query_is_what_to_look_for_in_those_years() {
    assert_eq!(SearchYears::parse("1990s rock"), years(1990, 1999, "rock"));
    assert_eq!(SearchYears::parse("кино 80-х"), years(1980, 1989, "кино"));
    assert_eq!(
        SearchYears::parse("Modern Talking 80s"),
        years(1980, 1989, "Modern Talking")
    );
    assert_eq!(
        SearchYears::parse("The Weeknd 80s"),
        years(1980, 1989, "Weeknd")
    );
}

#[test]
fn numbers_that_are_names_are_not_years() {
    for q in [
        "50 Cent",
        "Adele 21",
        "blink-182",
        "10cc",
        "20th Century Fox",
        "99 Luftballons",
        "1985s",
        "3000",
        "80",
    ] {
        assert_eq!(SearchYears::parse(q), None, "{q}");
    }
}

#[test]
fn lyrics_answer_the_cleaned_phrase_rather_than_the_year() {
    assert_eq!(lyric_search_phrase("silver 1985"), "silver");
    assert_eq!(lyric_search_phrase("silver 80s"), "silver");
    assert_eq!(lyric_search_phrase("кино 80-х"), "кино");
    assert_eq!(lyric_search_phrase("Modern Talking 80s"), "Modern Talking");
    assert_eq!(lyric_search_phrase("1985"), "1985");
    assert_eq!(lyric_search_phrase("песни 80-х"), "песни 80-х");
    assert_eq!(lyric_search_phrase("silver moon"), "silver moon");
}

type Hits = dyn Fn(&str) -> std::collections::HashSet<String>;

fn lyric_hits(documents: HashMap<String, LyricSearchDocument>) -> Box<Hits> {
    Box::new(move |phrase| {
        search_lyrics(&documents, phrase, &|| false)
            .expect("not cancelled")
            .into_keys()
            .collect()
    })
}

#[test]
fn a_year_query_finds_lyric_hits_by_the_subject_and_keeps_them_in_that_year() {
    let eighties = track("eighties", "Eighties").year(1985);
    let modern = track("modern", "Modern").year(2015);
    let documents = HashMap::from([
        (
            "eighties".to_owned(),
            LyricSearchDocument::build("a distant silver moon").unwrap(),
        ),
        (
            "modern".to_owned(),
            LyricSearchDocument::build("a distant silver moon").unwrap(),
        ),
    ]);
    for query in ["silver 1985", "silver 80s", "silver 80-х"] {
        let result = hybrid_with(
            &[modern.clone(), eighties.clone()],
            query,
            &[],
            Options {
                lyrics: Some(lyric_hits(documents.clone())),
                ..Options::default()
            },
        );
        assert_eq!(result, vec!["eighties".to_owned()], "{query}");
    }
}

#[test]
fn a_lyric_hit_from_another_year_does_not_answer_a_year_query() {
    let modern = track("modern", "Modern").year(2015);
    let documents = HashMap::from([(
        "modern".to_owned(),
        LyricSearchDocument::build("a distant silver moon").unwrap(),
    )]);
    let result = hybrid_with(
        &[modern],
        "silver 1985",
        &[],
        Options {
            lyrics: Some(lyric_hits(documents)),
            ..Options::default()
        },
    );
    assert!(result.is_empty());
}

/// The wide space of Japanese typing and the space that does not break part words too.
#[test]
fn a_year_is_read_beside_any_space() {
    assert_eq!(
        SearchYears::parse("80年代\u{3000}ロック"),
        years(1980, 1989, "ロック")
    );
    assert_eq!(
        SearchYears::parse("rock\u{A0}80s"),
        years(1980, 1989, "rock")
    );
}
