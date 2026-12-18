// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What the ported phone tests share: the Kotlin test helpers `track(...)`, `ranked(...)` and the
//! `hybridSearch(songs, query, semantic, aliasMatches, stats, nowMs, lyricMatches, lyrics)`
//! wrapper (SearchScreen.kt:796-813), which builds the index for each call.

#![allow(dead_code)]

use std::collections::{HashMap, HashSet};

use lj_search::{hybrid_search, Listens, ScoredTrack, Search, SearchIndex, SearchTrack};

pub fn track(id: &str, title: &str) -> SearchTrack {
    SearchTrack {
        id: id.to_owned(),
        title: Some(title.to_owned()),
        ..SearchTrack::default()
    }
}

pub trait With {
    fn artist(self, a: &str) -> Self;
    fn album(self, a: &str) -> Self;
    fn genre(self, g: &str) -> Self;
    fn year(self, y: i32) -> Self;
}

impl With for SearchTrack {
    fn artist(mut self, a: &str) -> Self {
        self.artist = Some(a.to_owned());
        self
    }
    fn album(mut self, a: &str) -> Self {
        self.album = Some(a.to_owned());
        self
    }
    fn genre(mut self, g: &str) -> Self {
        self.genre = Some(g.to_owned());
        self
    }
    fn year(mut self, y: i32) -> Self {
        self.year = Some(y);
        self
    }
}

pub fn scored(id: &str, score: f32) -> ScoredTrack {
    ScoredTrack {
        id: id.to_owned(),
        score,
    }
}

/// Pads a head of scored rows into a score-descending list of `total` with a low background band
/// (`ranked(head, background = 0.05f, total = 160)`); padding ids resolve to no track.
pub fn ranked_with(head: Vec<ScoredTrack>, background: f32, total: usize) -> Vec<ScoredTrack> {
    let mut list = head;
    let mut i = 0;
    while list.len() < total {
        list.push(scored(&format!("bg-{i}"), background));
        i += 1;
    }
    // `sortedByDescending` is stable.
    list.sort_by(|a, b| b.score.total_cmp(&a.score));
    list
}

pub fn ranked(head: Vec<ScoredTrack>) -> Vec<ScoredTrack> {
    ranked_with(head, 0.05, 160)
}

/// `TrackStats(plays, completions, skips, totalPlayedMs, lastPlayedAtMs)`: listens default to
/// the plays, the last listen to the last play.
pub fn stats(plays: i32, last_played_at_ms: i64) -> Listens {
    Listens {
        listens: plays,
        last_listened_at_ms: last_played_at_ms,
    }
}

/// The optional arguments of the Kotlin wrapper.
#[derive(Default)]
pub struct Options {
    pub alias: Option<Box<lj_search::rank::AliasMatches<'static>>>,
    pub stats: HashMap<String, Listens>,
    pub now_ms: i64,
    pub lyric_matches: HashSet<String>,
    pub lyrics: Option<Box<lj_search::rank::LyricHits<'static>>>,
}

pub fn hybrid(songs: &[SearchTrack], query: &str, semantic: &[ScoredTrack]) -> Vec<String> {
    hybrid_with(songs, query, semantic, Options::default())
}

pub fn hybrid_with(
    songs: &[SearchTrack],
    query: &str,
    semantic: &[ScoredTrack],
    options: Options,
) -> Vec<String> {
    let index = SearchIndex::build(songs.to_vec());
    let fixed = options.lyric_matches.clone();
    let fixed_hits = move |_: &str| fixed.clone();
    let lyrics: &lj_search::rank::LyricHits<'_> = match &options.lyrics {
        Some(l) => l.as_ref(),
        None => &fixed_hits,
    };
    let search = Search {
        semantic,
        alias_matches: options.alias.as_deref(),
        stats: Some(&options.stats),
        now_ms: options.now_ms,
        lyrics: Some(lyrics),
        cancelled: None,
    };
    hybrid_search(&index, query, &search)
        .expect("not cancelled")
        .into_iter()
        .map(|p| index.songs()[p].id.clone())
        .collect()
}

pub fn ids(list: &[&SearchTrack]) -> Vec<String> {
    list.iter().map(|t| t.id.clone()).collect()
}
