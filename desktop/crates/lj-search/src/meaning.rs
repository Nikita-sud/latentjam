// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Search by meaning: the query's text vector against the library's metadata vectors
//! (`DefaultSimilarityEngine.semanticSearch`, DefaultSimilarityEngine.kt:1162-1174, and
//! `InMemoryVectorIndex.nearest`, InMemoryVectorIndex.kt:147-193), with the Search screen's
//! timing rules (SearchScreen.kt:309-327, 1389-1397).
//!
//! The phone asks for the candidates only once the query has [`MIN_SEMANTIC_QUERY_CHARS`]
//! characters, "Use SMART" is on, and the typing paused for [`SEMANTIC_DEBOUNCE_MS`]; it fetches
//! [`SEMANTIC_CANDIDATE_LIMIT`] rows so the gate's background band is full. Until they arrive the
//! names, years and lyrics are shown alone, and the candidates count only for the very query they
//! were asked for. The engine answers nothing (an empty list) when it is not ready, has no text
//! encoder or no text index, or the encoder fails.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashSet};

use lj_analysis::index::{index_normalize_in_place, VectorTable};
use lj_analysis::text::{TextEncoder, TEXT_DIM};
use lj_library::kt;

use crate::gate::ScoredTrack;
use crate::text::len16;

/// Shortest query (UTF-16 units, trimmed) the model is asked about.
pub const MIN_SEMANTIC_QUERY_CHARS: usize = 2;
/// The pause in typing before the model is asked.
pub const SEMANTIC_DEBOUNCE_MS: u64 = 180;
/// Candidates fetched: enough to fill the gate's background band (up to rank 150) with headroom.
pub const SEMANTIC_CANDIDATE_LIMIT: usize = 200;

/// Whether the Search screen asks the model about `query` at all (its length rule; the caller
/// adds "Use SMART").
pub fn wants_semantic(query: &str) -> bool {
    len16(kt::trim(query)) >= MIN_SEMANTIC_QUERY_CHARS
}

/// Kotlin's `isBlank()`: what the engine answers nothing for.
pub fn is_blank(query: &str) -> bool {
    kt::is_blank(query)
}

/// The query's text vector: the encoder's 384-d unit vector of the trimmed query, `None` for a
/// blank query, a failed run or a vector of the wrong width or with a non-finite value.
pub fn encode_query(encoder: &TextEncoder, query: &str) -> Option<Vec<f32>> {
    if kt::is_blank(query) {
        return None;
    }
    encoder
        .session()
        .encode(kt::trim(query))
        .filter(|v| v.len() == TEXT_DIM && v.iter().all(|c| c.is_finite()))
}

/// One kept candidate: the worse of two compares greater, so a max-heap's top is the worst.
struct Kept {
    score: f32,
    ordinal: usize,
    id: String,
}

impl Kept {
    /// Better first: higher score, then the earlier row (`compareByDescending { score }
    /// .thenBy { ordinal }`, with `Float.compareTo`'s total order).
    fn rank(&self, other: &Kept) -> Ordering {
        other
            .score
            .total_cmp(&self.score)
            .then(self.ordinal.cmp(&other.ordinal))
    }
}

impl PartialEq for Kept {
    fn eq(&self, other: &Self) -> bool {
        self.rank(other) == Ordering::Equal
    }
}
impl Eq for Kept {}
impl PartialOrd for Kept {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Kept {
    fn cmp(&self, other: &Self) -> Ordering {
        self.rank(other)
    }
}

/// `nearest(query, k, exclude)`: the `k` rows of `table` most similar to `query` (cosine; the
/// rows are unit vectors), best first, ties in the table's order; ids in `exclude` are skipped.
/// Empty for a query of the wrong width or with a non-finite value (the phone checks both
/// before asking).
pub fn nearest(
    table: &VectorTable,
    query: &[f32],
    k: usize,
    exclude: &HashSet<String>,
) -> Vec<ScoredTrack> {
    if query.len() != table.dim() || !query.iter().all(|c| c.is_finite()) {
        return Vec::new();
    }
    if k == 0 || table.is_empty() {
        return Vec::new();
    }
    let mut normalized = query.to_vec();
    index_normalize_in_place(&mut normalized);
    let limit = k.min(table.len());
    let mut heap: BinaryHeap<Kept> = BinaryHeap::with_capacity(limit + 1);
    for (ordinal, slot) in table.live_slots().into_iter().enumerate() {
        let Some((id, values)) = table.slot_row(slot) else {
            continue;
        };
        if exclude.contains(id) {
            continue;
        }
        let mut score = 0f32;
        for (a, b) in normalized.iter().zip(values.iter()) {
            score += a * b;
        }
        if heap.len() == limit {
            let worst = heap.peek().expect("full");
            if score.total_cmp(&worst.score) != Ordering::Greater {
                continue;
            }
            heap.pop();
        }
        heap.push(Kept {
            score,
            ordinal,
            id: id.to_owned(),
        });
    }
    heap.into_sorted_vec()
        .into_iter()
        .map(|k| ScoredTrack {
            id: k.id,
            score: k.score,
        })
        .collect()
}
