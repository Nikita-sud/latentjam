// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The semantic half: `InMemoryVectorIndexTest.kt`'s nearest-neighbour cases (core/smart) over
//! the desktop's vector table, the Search screen's length rule, and the shipped text encoder on
//! queries (read from `androidApp/src/main/assets/ml`, as the analysis tests read it).

use std::collections::HashSet;

use lj_analysis::index::VectorTable;
use lj_analysis::text::{TextEncoder, TEXT_DIM};
use lj_search::meaning::{encode_query, nearest, wants_semantic};
use lj_search::ScoredTrack;

fn ids(hits: &[ScoredTrack]) -> Vec<&str> {
    hits.iter().map(|h| h.id.as_str()).collect()
}

fn none() -> HashSet<String> {
    HashSet::new()
}

/// Against query (1,0,0): a ≈ 0.994, b ≈ 0.707, c = 0.
fn triangle() -> VectorTable {
    let mut t = VectorTable::new(3, false);
    t.upsert("a", &[0.9, 0.1, 0.0]).unwrap();
    t.upsert("b", &[0.5, 0.5, 0.0]).unwrap();
    t.upsert("c", &[0.0, 1.0, 0.0]).unwrap();
    t
}

#[test]
fn heap_matches_stable_full_sort_across_ties_exclusions_and_updates() {
    let mut table = VectorTable::new(7, false);
    for i in 0..257i32 {
        let v: Vec<f32> = (0..7)
            .map(|d| ((i % 29 + d * 13) % 11 - 5) as f32)
            .collect();
        table.upsert(&i.to_string(), &v).unwrap();
    }
    table.upsert("5", &[0.0; 7]).unwrap();
    table.remove("4");
    table.upsert("4", &[0.0; 7]).unwrap();
    let queries: [Vec<f32>; 2] = [vec![0.0; 7], (0..7).map(|i| (i - 3) as f32).collect()];
    for query in &queries {
        let norm = query.iter().fold(0f32, |s, v| s + v * v).sqrt();
        let normalized: Vec<f32> = query
            .iter()
            .map(|v| if norm == 0.0 { *v } else { v / norm })
            .collect();
        let all: HashSet<String> = table.ids().into_iter().collect();
        let excludes = [none(), HashSet::from(["0".to_owned(), "5".to_owned()]), all];
        for exclude in &excludes {
            let mut expected: Vec<ScoredTrack> = table
                .entries()
                .filter(|(id, _)| !exclude.contains(*id))
                .map(|(id, vector)| {
                    let mut score = 0f32;
                    for d in 0..vector.len() {
                        score += normalized[d] * vector[d];
                    }
                    ScoredTrack {
                        id: id.to_owned(),
                        score,
                    }
                })
                .collect();
            expected.sort_by(|a, b| b.score.total_cmp(&a.score));
            for k in [0, 1, 2, 7, 128, 257, usize::MAX] {
                let want: Vec<ScoredTrack> = expected.iter().take(k).cloned().collect();
                assert_eq!(nearest(&table, query, k, exclude), want, "k={k}");
            }
        }
    }
}

#[test]
fn ranks_by_cosine_similarity_best_first() {
    let hits = nearest(&triangle(), &[1.0, 0.0, 0.0], 3, &none());
    assert_eq!(ids(&hits), ["a", "b", "c"]);
    assert!(hits[0].score > 0.99);
    assert!((0.70..=0.72).contains(&hits[1].score));
    assert!((-0.01..=0.01).contains(&hits[2].score));
}

#[test]
fn normalizes_the_query_itself() {
    let unit = nearest(&triangle(), &[1.0, 0.0, 0.0], 1, &none());
    let scaled = nearest(&triangle(), &[1000.0, 0.0, 0.0], 1, &none());
    assert_eq!(unit[0].id, scaled[0].id);
    assert!((unit[0].score - scaled[0].score).abs() <= 1e-5);
}

#[test]
fn honors_k() {
    let table = triangle();
    assert_eq!(ids(&nearest(&table, &[1.0, 0.0, 0.0], 1, &none())), ["a"]);
    assert!(nearest(&table, &[1.0, 0.0, 0.0], 0, &none()).is_empty());
    assert_eq!(nearest(&table, &[1.0, 0.0, 0.0], 99, &none()).len(), 3);
}

#[test]
fn skips_excluded_ids() {
    let exclude = HashSet::from(["a".to_owned()]);
    let hits = nearest(&triangle(), &[1.0, 0.0, 0.0], 3, &exclude);
    assert_eq!(ids(&hits), ["b", "c"]);
}

#[test]
fn upsert_replaces_existing_vector() {
    let mut table = VectorTable::new(3, false);
    table.upsert("a", &[1.0, 0.0, 0.0]).unwrap();
    table.upsert("a", &[0.0, 1.0, 0.0]).unwrap();
    assert_eq!(table.len(), 1);
    let hit = nearest(&table, &[0.0, 1.0, 0.0], 1, &none());
    assert_eq!(hit[0].id, "a");
    assert!(hit[0].score > 0.99);
}

/// The phone's index throws on these; its engine checks the query first and answers nothing,
/// which is what this port does in both places.
#[test]
fn a_query_of_the_wrong_width_or_not_finite_finds_nothing() {
    let table = triangle();
    assert!(nearest(&table, &[1.0, 0.0], 1, &none()).is_empty());
    assert!(nearest(&table, &[f32::INFINITY, 0.0, 0.0], 1, &none()).is_empty());
}

#[test]
fn zero_vectors_score_zero_instead_of_crashing() {
    let mut table = VectorTable::new(3, false);
    table.upsert("a", &[0.0, 0.0, 0.0]).unwrap();
    table.upsert("b", &[1.0, 0.0, 0.0]).unwrap();
    let hits = nearest(&table, &[0.0, 0.0, 0.0], 2, &none());
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().all(|h| h.score == 0.0));
}

#[test]
fn clear_empties_the_index() {
    let mut table = triangle();
    table.clear();
    assert!(nearest(&table, &[1.0, 0.0, 0.0], 3, &none()).is_empty());
}

#[test]
fn the_model_is_asked_from_two_characters_on() {
    assert!(!wants_semantic(""));
    assert!(!wants_semantic(" a "));
    assert!(wants_semantic("ab"));
    assert!(wants_semantic(" 80 "));
    // Counted as Kotlin counts: one character above U+FFFF is two units.
    assert!(wants_semantic("🎵"));
}

fn shipped_encoder() -> TextEncoder {
    let dir = lj_analysis::assets::models_dir();
    let model = std::fs::read(dir.join(lj_analysis::assets::TEXT_MODEL)).expect("text model");
    let vocab = std::fs::read_to_string(dir.join(lj_analysis::assets::TEXT_VOCAB)).expect("vocab");
    TextEncoder::new(&model, &vocab).expect("encoder")
}

#[test]
fn a_query_is_encoded_trimmed_to_a_unit_vector_and_a_blank_one_not_at_all() {
    let encoder = shipped_encoder();
    let v = encode_query(&encoder, "  energetic guitars ").expect("a vector");
    assert_eq!(v.len(), TEXT_DIM);
    let norm: f64 = v
        .iter()
        .map(|c| f64::from(*c) * f64::from(*c))
        .sum::<f64>()
        .sqrt();
    assert!((norm - 1.0).abs() < 1e-4, "{norm}");
    assert_eq!(encode_query(&encoder, "energetic guitars"), Some(v));
    assert_eq!(encode_query(&encoder, "   "), None);
}

#[test]
fn the_query_vector_finds_the_metadata_it_describes() {
    // Metadata strings as the analysis embeds them ("genre; artist; year; language").
    let encoder = shipped_encoder();
    let mut table = VectorTable::new(TEXT_DIM, false);
    let rows = [
        ("rock", "Hard Rock; Guitar Heroes; 1985"),
        ("dance", "Dance; DJ Night; 2015"),
        ("classical", "Classical; String Quartet; 1790"),
    ];
    for (id, text) in rows {
        let v = encoder.session().encode(text).expect("a vector");
        table.upsert(id, &v).unwrap();
    }
    for (query, want) in [("hard rock", "rock"), ("classical", "classical")] {
        let q = encode_query(&encoder, query).expect("a vector");
        let hits = nearest(&table, &q, 3, &none());
        assert_eq!(hits[0].id, want, "{query}: {hits:?}");
    }
}
