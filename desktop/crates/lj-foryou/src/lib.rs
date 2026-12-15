// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The For You page's rules, ported from the app's Kotlin (composeApp `ForYouSections.kt`,
//! `ForYouRhythm.kt`, `ForYouFeedbackRanker.kt` and the pure parts of `ForYouPlayback.kt` and
//! `ForYouTab.kt`). Pure functions over the library, the listening history and the impression
//! journal; the desktop computes the page off the UI thread and shows it.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use lj_history::types::TrackStats;

pub mod feedback_ranker;
pub mod inputs;
pub mod rhythm;
pub mod sections;
pub mod tab;

pub use rhythm::ForYouDaypart;
pub use sections::{
    build, BuildOptions, ForYouCaption, ForYouCard, ForYouCollection, ForYouHero, ForYouKicker,
    ForYouPage, ForYouPlaylist, ForYouSection, ForYouSectionKind, ForYouShownHistory,
};

/// Per-track aggregates by track id (the Kotlin `Map<TrackId, TrackStats>`).
pub type Stats = HashMap<Arc<str>, TrackStats>;

/// `stats[id]?.plays ?: 0`.
pub(crate) fn plays_of(stats: &Stats, id: &str) -> i32 {
    stats.get(id).map_or(0, |s| s.plays)
}

/// Kotlin's `String.compareTo` (UTF-16 order), the order every id tie-break uses.
pub(crate) fn cmp_id(a: &str, b: &str) -> Ordering {
    lj_library::kt::compare_utf16(a, b)
}
