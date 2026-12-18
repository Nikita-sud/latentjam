// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Search screen's own run of a query (SearchScreen.kt:214-260): the lyric snippets shown
//! are those of the cleaned phrase, the levels each ask for their own phrase, and a newer query
//! stops the old one.

mod support;

use std::collections::HashMap;
use std::sync::Arc;

use lj_search::lyrics::LyricSearchDocument;
use lj_search::{run_search, Cancelled, Search, SearchIndex};
use support::*;

fn documents() -> HashMap<String, Arc<LyricSearchDocument>> {
    HashMap::from([
        (
            "eighties".to_owned(),
            Arc::new(LyricSearchDocument::build("a distant silver moon").unwrap()),
        ),
        (
            "modern".to_owned(),
            Arc::new(LyricSearchDocument::build("a distant silver moon").unwrap()),
        ),
    ])
}

fn index() -> SearchIndex {
    SearchIndex::build(vec![
        track("modern", "Modern").year(2015),
        track("eighties", "Eighties").year(1985),
    ])
}

#[test]
fn a_year_query_shows_the_lyric_lines_of_its_subject() {
    let index = index();
    let outcome = run_search(&index, &documents(), " silver 1985 ", &Search::default()).unwrap();
    let ids: Vec<&str> = outcome
        .tracks
        .iter()
        .map(|&p| index.songs()[p].id.as_str())
        .collect();
    assert_eq!(ids, ["eighties"]);
    assert_eq!(
        outcome.lyric_snippets.get("eighties").map(String::as_str),
        Some("a distant silver moon")
    );
}

#[test]
fn a_blank_query_finds_nothing() {
    let outcome = run_search(&index(), &documents(), "   ", &Search::default()).unwrap();
    assert!(outcome.tracks.is_empty() && outcome.lyric_snippets.is_empty());
}

#[test]
fn a_replaced_query_stops() {
    let search = Search {
        cancelled: Some(&|| true),
        ..Search::default()
    };
    assert_eq!(
        run_search(&index(), &documents(), "silver", &search),
        Err(Cancelled)
    );
}
