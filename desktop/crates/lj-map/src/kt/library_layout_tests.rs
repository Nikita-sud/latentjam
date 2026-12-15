// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `LibraryLayoutTest.kt` and `LayoutQualityTest.kt` (`core/smart/src/commonTest/.../cluster`),
//! test for test.

use std::collections::HashMap;

use super::super::library_vector_fusion::{self as fusion, LibraryVectorSource};
use super::super::test_support::{with_active, with_control};
use super::*;

type Previous = HashMap<String, [f32; 2]>;

fn space(n: usize, dim: usize) -> LibraryVectorSpace {
    let ids: Vec<String> = (0..n).map(|i| format!("t{i}")).collect();
    let mut audio: HashMap<String, Vec<f32>> = HashMap::new();
    let mut metadata: HashMap<String, Vec<f32>> = HashMap::new();
    for i in 0..n {
        let cluster = i % 4;
        audio.insert(
            ids[i].clone(),
            (0..dim)
                .map(|d| {
                    (if d == cluster { 5.0 } else { 0.0 }) + ((i * 7 + d * 3) % 5) as f32 * 0.1
                })
                .collect(),
        );
        metadata.insert(
            ids[i].clone(),
            (0..dim)
                .map(|d| (if d == cluster { 4.0 } else { 0.0 }) + ((i * 11 + d) % 3) as f32 * 0.1)
                .collect(),
        );
    }
    fusion::build(&ids, &audio, Some(&metadata), dim, dim).unwrap()
}

fn compute_plain(mut space: LibraryVectorSpace, previous: &Previous) -> Vec<LayoutPoint> {
    with_control(|c| compute_space(&mut space, previous, c, i64::MAX)).unwrap()
}

fn as_previous(points: &[LayoutPoint]) -> Previous {
    points
        .iter()
        .map(|p| (p.track_id.clone(), [p.x, p.y]))
        .collect()
}

fn strings(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

#[test]
fn compute_returns_one_normalized_point_per_track() {
    let points = compute_plain(space(60, 24), &Previous::new());
    assert_eq!(60, points.len());
    let unique: std::collections::HashSet<_> = points.iter().map(|p| &p.track_id).collect();
    assert_eq!(60, unique.len());
    for point in &points {
        assert!((0.0..=1.0).contains(&point.x) && (0.0..=1.0).contains(&point.y));
    }
}

#[test]
fn compute_is_deterministic() {
    assert_eq!(
        compute_plain(space(50, 16), &Previous::new()),
        compute_plain(space(50, 16), &Previous::new())
    );
}

#[test]
fn covers_is_true_only_for_exactly_the_stored_id_set() {
    let stored: Previous = [("a".to_string(), [0.0, 0.0]), ("b".to_string(), [1.0, 1.0])].into();
    assert!(covers_positions(&stored, &strings(&["b", "a"])));
    assert!(!covers_positions(&stored, &strings(&["a", "b", "c"])));
    assert!(!covers_positions(&stored, &strings(&["a"])));
}

#[test]
fn covers_rejects_malformed_or_non_finite_stored_positions() {
    // A one-float position cannot be represented here (positions are pairs); the non-finite half
    // of the Kotlin test stands.
    let ids = strings(&["a", "b"]);
    let stored: Previous = [
        ("a".to_string(), [f32::NAN, 0.0]),
        ("b".to_string(), [1.0, 1.0]),
    ]
    .into();
    assert!(!covers_positions(&stored, &ids));
}

#[test]
fn compute_tolerates_a_previous_layout_that_covers_only_some_tracks() {
    let previous = as_previous(&compute_plain(space(40, 16), &Previous::new())[..20]);
    assert_eq!(40, compute_plain(space(40, 16), &previous).len());
}

#[test]
fn apply_transform_reproduces_a_mirrored_alignment_instead_of_guessing() {
    let candidate = [0.0f32, 0.0, 1.0, 0.0, 0.0, 1.0, 2.0, 3.0];
    let reference = [0.0f32, 0.0, -1.0, 0.0, 0.0, 1.0, -2.0, 3.0];
    let transformed = apply_transform(&candidate, &candidate, &reference, 4, 4);
    let aligned = layout_anchor::align(&candidate, &reference, 4);
    for i in 0..transformed.len() {
        assert!((aligned[i] - transformed[i]).abs() <= 1e-3, "index {i}");
    }
}

fn row_norms(values: &[f32], n: usize, dim: usize) -> Vec<f32> {
    (0..n)
        .map(|i| {
            let mut sum = 0.0f32;
            for d in 0..dim {
                sum += values[i * dim + d] * values[i * dim + d];
            }
            sum.sqrt()
        })
        .collect()
}

#[test]
fn reduce_for_embedding_hands_tsne_unit_normalized_rows() {
    let mut vector_space = space(20, 12);
    let (n, dim) = (vector_space.size(), vector_space.dim());
    let mut rows = vector_space.take_rows();
    let reduced = reduce_for_embedding(&mut rows, n, dim);
    for norm in row_norms(&reduced, n, reduced.len() / n) {
        assert!((norm - 1.0).abs() <= 1e-4);
    }
}

#[test]
fn align_to_previous_leaves_the_embedding_untouched_at_overlap_two() {
    let ids = strings(&["a", "b", "c"]);
    let embedded = [0.0f32, 0.0, 1.0, 0.0, 5.0, 5.0];
    let previous: Previous = [
        ("a".to_string(), [10.0, 10.0]),
        ("b".to_string(), [10.0, 20.0]),
    ]
    .into();
    assert_eq!(
        embedded.to_vec(),
        align_to_previous(&ids, &embedded, &previous, 3)
    );
}

#[test]
fn align_to_previous_aligns_once_overlap_reaches_three() {
    let ids = strings(&["a", "b", "c"]);
    let embedded = [0.0f32, 0.0, 1.0, 0.0, 0.0, 1.0];
    let reference = [0.0f32, 0.0, 0.0, 1.0, -1.0, 0.0];
    let previous: Previous = [
        ("a".to_string(), [reference[0], reference[1]]),
        ("b".to_string(), [reference[2], reference[3]]),
        ("c".to_string(), [reference[4], reference[5]]),
    ]
    .into();
    let result = align_to_previous(&ids, &embedded, &previous, 3);
    let expected = layout_anchor::align(&embedded, &reference, 3);
    for i in 0..expected.len() {
        assert!((expected[i] - result[i]).abs() <= 1e-3, "index {i}");
    }
    assert_ne!(embedded.to_vec(), result);
}

#[test]
fn compute_at_n_0_returns_an_empty_list() {
    let empty = LibraryVectorSpace::new(Vec::new(), Vec::new(), 1, LibraryVectorSource::Audio, 0);
    assert!(compute_plain(empty, &Previous::new()).is_empty());
}

#[test]
fn compute_at_n_1_pins_the_single_point_at_the_center() {
    let points = compute_plain(space(1, 8), &Previous::new());
    assert_eq!(1, points.len());
    assert_eq!((0.5, 0.5), (points[0].x, points[0].y));
}

#[test]
fn compute_at_n_2_pins_both_points_at_the_center() {
    let points = compute_plain(space(2, 8), &Previous::new());
    assert_eq!(2, points.len());
    for point in points {
        assert_eq!((0.5, 0.5), (point.x, point.y));
    }
}

#[test]
fn prepare_for_pca_hands_pca_unit_normalized_directions() {
    let mut vector_space = space(20, 12);
    let (n, dim) = (vector_space.size(), vector_space.dim());
    let mut rows = vector_space.take_rows();
    prepare_for_pca(&mut rows, n, dim);
    for norm in row_norms(&rows, n, dim) {
        assert!((norm - 1.0).abs() <= 1e-4);
    }
}

#[test]
fn normalize_preserves_aspect_ratio_instead_of_stretching_to_fill_the_box() {
    let ids = strings(&["a", "b", "c", "d"]);
    let embedded = [0.0f32, 0.0, 100.0, 0.0, 0.0, 10.0, 100.0, 10.0];
    let points = normalize(&ids, &embedded, 4);
    for point in &points {
        assert!((0.0..=1.0).contains(&point.x) && (0.0..=1.0).contains(&point.y));
    }
    let span = |f: fn(&LayoutPoint) -> f32| {
        let values: Vec<f32> = points.iter().map(f).collect();
        values.iter().cloned().fold(f32::MIN, f32::max)
            - values.iter().cloned().fold(f32::MAX, f32::min)
    };
    let (span_x, span_y) = (span(|p| p.x), span(|p| p.y));
    assert!((span_x / span_y - 10.0).abs() <= 0.05);
    assert!((span_x - 1.0).abs() <= 1e-4);
}

fn average_displacement(original: &Previous, recomputed: &[LayoutPoint]) -> f32 {
    let mut total = 0.0f32;
    let mut count = 0;
    for point in recomputed {
        let Some(stored) = original.get(&point.track_id) else {
            continue;
        };
        let dx = point.x - stored[0];
        let dy = point.y - stored[1];
        total += (dx * dx + dy * dy).sqrt();
        count += 1;
    }
    assert!(
        count > 0,
        "no overlap between original and recomputed layouts"
    );
    total / count as f32
}

#[test]
fn compute_pulls_a_warm_started_recompute_closer_to_the_original_than_a_cold_one() {
    let original = as_previous(&compute_plain(space(30, 16), &Previous::new()));
    let warm = compute_plain(space(34, 16), &original);
    let cold = compute_plain(space(34, 16), &Previous::new());
    let (w, c) = (
        average_displacement(&original, &warm),
        average_displacement(&original, &cold),
    );
    assert!(w < c * 0.75, "warm {w} cold {c}");
}

#[test]
fn compute_pulls_a_warm_started_recompute_closer_to_the_original_even_when_alignment_cannot_run() {
    let mut ratios = Vec::new();
    for n1 in [25usize, 30, 45, 61, 90] {
        for dim in [8usize, 16, 32] {
            let original = as_previous(&compute_plain(space(n1, dim), &Previous::new()));
            let mut previous = Previous::new();
            for id in [format!("t{}", n1 - 2), format!("t{}", n1 - 1)] {
                previous.insert(id.clone(), original[&id]);
            }
            let warm = compute_plain(space(n1 + 4, dim), &previous);
            let cold = compute_plain(space(n1 + 4, dim), &Previous::new());
            ratios.push(
                average_displacement(&original, &warm) / average_displacement(&original, &cold),
            );
        }
    }
    let mut sorted = ratios.clone();
    sorted.sort_by(f32::total_cmp);
    let median = sorted[sorted.len() / 2];
    assert!(median < 1.0, "median={median} ratios={ratios:?}");
}

#[test]
fn compute_refuses_a_library_above_max_tracks() {
    let mut big = space(MAX_TRACKS + 1, 8);
    let error =
        with_control(|c| compute_space(&mut big, &Previous::new(), c, i64::MAX)).unwrap_err();
    assert_eq!(
        LayoutError::TooLarge {
            tracks: MAX_TRACKS + 1
        },
        error
    );
    assert!(error.to_string().contains(&MAX_TRACKS.to_string()));
}

#[test]
fn compute_rejects_cancelled_and_over_budget_work_before_consuming_the_matrix() {
    let mut input = space(30, 16);
    let cancelled = with_active(&mut || false, |c| {
        compute_space(&mut input, &Previous::new(), c, i64::MAX)
    });
    assert_eq!(
        Err(LayoutError::Cancelled("Map cancelled before PCA")),
        cancelled
    );
    let over = with_control(|c| compute_space(&mut input, &Previous::new(), c, 0));
    assert!(matches!(over, Err(LayoutError::Unavailable(ref u)) if u.memory_limited));
    assert_eq!(30, compute_plain(input, &Previous::new()).len());
}

// ------------------------------------------------------------------ LayoutQualityTest.kt

const GROUPS: usize = 10;
const PER_GROUP: usize = 18;
const DIM: usize = 48;
const NEIGHBOURS: usize = 15;
const NOISE_SCALE: f32 = 0.6;
const QUALITY_NOISE_SCALE: f32 = 4.0;
const DROP_EVERY: usize = 20;
const QUALITY_SEEDS: i64 = 8;
const DRIFT_SEEDS: i64 = 10;
const FLOOR: f32 = 0.5;
const DRIFT_CEILING: f32 = 0.35;

fn planted_space(ids: &[String], seed: i64, noise_scale: f32) -> LibraryVectorSpace {
    let mut audio: HashMap<String, Vec<f32>> = HashMap::new();
    let mut metadata: HashMap<String, Vec<f32>> = HashMap::new();
    for id in ids {
        let index: i64 = id.strip_prefix('t').unwrap().parse().unwrap();
        let group = index as usize / PER_GROUP;
        let mut state: i64 = seed
            .wrapping_mul(2654435761)
            .wrapping_add(index.wrapping_mul(6364136223846793005))
            .wrapping_add(1);
        let mut noise = || {
            state ^= state << 13;
            state ^= ((state as u64) >> 7) as i64;
            state ^= state << 17;
            (((state as u64) >> 11) as f64 / (1u64 << 53) as f64) as f32 * 2.0 - 1.0
        };
        let a: Vec<f32> = (0..DIM)
            .map(|d| (if d == group { 8.0 } else { 0.0 }) + noise() * noise_scale)
            .collect();
        let m: Vec<f32> = (0..DIM)
            .map(|d| (if d == group { 8.0 } else { 0.0 }) + noise() * noise_scale)
            .collect();
        audio.insert(id.clone(), a);
        metadata.insert(id.clone(), m);
    }
    fusion::build(ids, &audio, Some(&metadata), DIM, DIM).unwrap()
}

fn squared_distance(a: &LayoutPoint, b: &LayoutPoint) -> f32 {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    dx * dx + dy * dy
}

fn group_precision(seed: i64) -> f32 {
    let ids: Vec<String> = (0..GROUPS * PER_GROUP).map(|i| format!("t{i}")).collect();
    let points = compute_plain(
        planted_space(&ids, seed, QUALITY_NOISE_SCALE),
        &Previous::new(),
    );
    let by_id: HashMap<&str, &LayoutPoint> =
        points.iter().map(|p| (p.track_id.as_str(), p)).collect();
    let ordered: Vec<&LayoutPoint> = ids.iter().map(|id| by_id[id.as_str()]).collect();
    let mut total = 0.0f32;
    for (index, point) in ordered.iter().enumerate() {
        let group = index / PER_GROUP;
        let mut others: Vec<usize> = (0..ordered.len()).filter(|&j| j != index).collect();
        // Kotlin's sortedBy is stable.
        others.sort_by(|&a, &b| {
            squared_distance(point, ordered[a]).total_cmp(&squared_distance(point, ordered[b]))
        });
        let same = others
            .iter()
            .take(NEIGHBOURS)
            .filter(|&&j| j / PER_GROUP == group)
            .count();
        total += same as f32 / NEIGHBOURS as f32;
    }
    total / ordered.len() as f32
}

fn mean_drift(seed: i64) -> f32 {
    let ids: Vec<String> = (0..GROUPS * PER_GROUP).map(|i| format!("t{i}")).collect();
    let previous = as_previous(&compute_plain(
        planted_space(&ids, seed, NOISE_SCALE),
        &Previous::new(),
    ));
    let kept: Vec<String> = ids
        .iter()
        .enumerate()
        .filter(|(i, _)| i % DROP_EVERY != 0)
        .map(|(_, id)| id.clone())
        .collect();
    let moved = compute_plain(planted_space(&kept, seed, NOISE_SCALE), &previous);
    let moved_by_id: HashMap<&str, &LayoutPoint> =
        moved.iter().map(|p| (p.track_id.as_str(), p)).collect();
    let mut drift = 0.0f32;
    for id in &kept {
        let before = previous[id];
        let after = moved_by_id[id.as_str()];
        let dx = before[0] - after.x;
        let dy = before[1] - after.y;
        drift += (dx * dx + dy * dy).sqrt();
    }
    drift / kept.len() as f32
}

#[test]
fn layout_keeps_planted_groups_together_on_screen() {
    let mean = (1..=QUALITY_SEEDS).map(group_precision).sum::<f32>() / QUALITY_SEEDS as f32;
    assert!(mean >= FLOOR, "mean group precision {mean}");
}

#[test]
fn layout_stays_put_when_the_library_changes_by_five_percent() {
    let mean = (1..=DRIFT_SEEDS).map(mean_drift).sum::<f32>() / DRIFT_SEEDS as f32;
    assert!(mean < DRIFT_CEILING, "mean drift {mean}");
}

// ------------------------------------------------------------------ MapStreamedRowsTest.kt

#[test]
fn a_budget_measured_before_the_rows_exist_already_covers_their_chunk() {
    // The Kotlin reads the rows from a hybrid engine (CHUNK_ROWS + 44 tracks, audio and
    // metadata); the same fused rows come here from `LibraryVectorFusion.build`.
    use super::super::library_vector_rows::{LibraryVectorRows, CHUNK_ROWS};
    let count = CHUNK_ROWS + 44;
    let ids: Vec<String> = (0..count).map(|i| format!("t{i}")).collect();
    let (audio_dim, text_dim) = (32, 16);
    let mut audio: HashMap<String, Vec<f32>> = HashMap::new();
    let mut text: HashMap<String, Vec<f32>> = HashMap::new();
    for (i, id) in ids.iter().enumerate() {
        if i != 3 {
            audio.insert(
                id.clone(),
                (0..audio_dim)
                    .map(|d| ((i * 7 + d * 5) % 13) as f32 - 6.0)
                    .collect(),
            );
        }
        if i != 5 {
            text.insert(
                id.clone(),
                (0..text_dim)
                    .map(|d| ((i * 3 + d) % 7) as f32 - 3.0)
                    .collect(),
            );
        }
    }
    let rows = || {
        LibraryVectorRows::of(
            fusion::build(&ids, &audio, Some(&text), audio_dim, text_dim).unwrap(),
        )
    };
    let first = rows();
    let required = map_memory_budget::projection_streamed_bytes(
        first.size(),
        first.dim(),
        EXPERIMENTAL_BACKEND,
    );
    assert!(
        with_control(|c| compute(&mut rows(), &Previous::new(), c, required))
            .unwrap()
            .is_some()
    );
    let refused = with_control(|c| compute(&mut rows(), &Previous::new(), c, required - 1));
    assert!(matches!(refused, Err(LayoutError::Unavailable(ref u)) if u.memory_limited));
}
