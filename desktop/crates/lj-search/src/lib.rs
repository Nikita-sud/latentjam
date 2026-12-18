// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The phone's library search, without a window: a port of the search engine in `SearchScreen.kt`,
//! `SearchYears.kt`, `SearchHighlight.kt` and `LyricsSearch.kt` (composeApp), and of the semantic
//! half of `DefaultSimilarityEngine.semanticSearch` (core/smart).
//!
//! A search is "hybrid": names matched as typed (exact, prefix, word prefix, typo family,
//! substring; the title before the artist and the album, the genre last), a year or a decade read
//! out of the query as a filter ([`SearchYears`]), artists named by an alias, the tracks whose
//! lyrics hold the phrase ([`lyrics`]), and the tracks whose metadata vector is near the query's
//! text vector ([`meaning`]), shown only when the confidence gate ([`gate`]) passes. [`rank`]
//! puts the tiers together in the phone's order.
//!
//! Strings are compared as Kotlin compares them: lengths and offsets the phone counts in UTF-16
//! units are counted so here too ([`highlight`] answers in UTF-16 units, with a conversion to
//! byte ranges for a Rust renderer), and the character classes are the JDK's.
//!
//! Without the model (no text encoder, "Use SMART" off, the analysis not run) a search is the
//! names, years and lyrics alone, exactly as on the phone: the semantic list is empty and the gate
//! declines, so nothing about the plain search waits on or pays for the model.

#![forbid(unsafe_code)]

pub mod affinity;
pub mod gate;
pub mod highlight;
pub mod index;
pub mod lyrics;
pub mod lyrics_cache;
pub mod meaning;
pub mod rank;
pub mod text;
pub mod years;

mod base64;

pub use gate::ScoredTrack;
pub use highlight::search_highlight_ranges;
pub use index::SearchIndex;
pub use rank::{hybrid_search, lyric_search_phrase, run_search, Cancelled, Search, SearchOutcome};
pub use years::SearchYears;

/// One library track as search reads it (`TrackDescriptor`'s fields that search looks at).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchTrack {
    /// The track's id.
    pub id: String,
    /// Title as tagged (or the file's name).
    pub title: Option<String>,
    /// Artist credit as tagged.
    pub artist: Option<String>,
    /// Album as tagged.
    pub album: Option<String>,
    /// Genre as tagged.
    pub genre: Option<String>,
    /// The edition's year.
    pub year: Option<i32>,
    /// The original release year.
    pub original_year: Option<i32>,
}

/// What the order within a tier reads from a track's listening statistics (`TrackStats.listens`
/// and `lastListenedAtMs`): listens, not starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Listens {
    /// Times heard through.
    pub listens: i32,
    /// When last heard through, epoch milliseconds.
    pub last_listened_at_ms: i64,
}

impl From<&lj_history::types::TrackStats> for Listens {
    fn from(s: &lj_history::types::TrackStats) -> Listens {
        Listens {
            listens: s.listens,
            last_listened_at_ms: s.last_listened_at_ms,
        }
    }
}

/// At most this many results (`SEARCH_RESULT_LIMIT`); a list cut there shows no count.
pub const SEARCH_RESULT_LIMIT: usize = 80;

/// At most this many semantic rows join the results (`SEMANTIC_RESULT_LIMIT`).
pub const SEMANTIC_RESULT_LIMIT: usize = 24;

/// A search still running after this long shows its progress (`SEARCH_PROGRESS_DELAY_MS`): most
/// finish within a frame, and a spinner for them is only flicker.
pub const SEARCH_PROGRESS_DELAY_MS: u64 = 140;
