// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `BarnesHutTsneTest.kt` (`core/smart/src/commonTest/.../cluster`), test for test.

use std::collections::HashMap;

use super::super::test_support::KotlinRandom;
use super::*;

fn squared(rows: &[f32], a: usize, b: usize, dim: usize) -> f32 {
    let mut sum = 0.0f32;
    for d in 0..dim {
        let delta = rows[a * dim + d] - rows[b * dim + d];
        sum += delta * delta;
    }
    sum
}

fn clustered(groups: usize, per_group: usize, dim: usize, seed: i32) -> (Vec<f32>, usize, usize) {
    let mut random = KotlinRandom::new(seed);
    let n = groups * per_group;
    let mut rows = vec![0.0f32; n * dim];
    for i in 0..n {
        let mut norm = 0.0f32;
        for d in 0..dim {
            let value = (if d % groups == i / per_group {
                3.0
            } else {
                0.0
            }) + random.next_float()
                - 0.5;
            rows[i * dim + d] = value;
            norm += value * value;
        }
        norm = norm.sqrt();
        for d in 0..dim {
            rows[i * dim + d] /= norm;
        }
    }
    (rows, n, dim)
}

#[test]
fn neighbour_search_matches_brute_force_including_ties() {
    let mut random = KotlinRandom::new(3);
    let n = 90;
    let dim = 4;
    let rows: Vec<f32> = (0..n * dim)
        .map(|_| (random.next_int_until(5) - 2) as f32)
        .collect();
    let k = 12;
    let actual = nearest_neighbours(&rows, n, dim, k, &mut || true).unwrap();
    for i in 0..n {
        let mut expected: Vec<usize> = (0..n).filter(|&j| j != i).collect();
        expected.sort_by(|&a, &b| {
            squared(&rows, i, a, dim)
                .total_cmp(&squared(&rows, i, b, dim))
                .then(a.cmp(&b))
        });
        expected.truncate(k);
        let got: Vec<usize> = actual.index[i * k..(i + 1) * k]
            .iter()
            .map(|&j| j as usize)
            .collect();
        assert_eq!(expected, got, "row {i}");
        for s in 0..k {
            assert_eq!(
                squared(&rows, i, expected[s], dim),
                actual.distance[i * k + s]
            );
        }
    }
}

#[test]
fn joint_probabilities_are_symmetric_and_sum_to_one() {
    let (rows, n, dim) = clustered(4, 30, 6, 5);
    let k = 20;
    let neighbours = nearest_neighbours(&rows, n, dim, k, &mut || true).unwrap();
    let p = joint_probabilities(&neighbours, n, k, &mut || true).unwrap();
    let mut pairs: HashMap<(usize, usize), f32> = HashMap::new();
    let mut total = 0.0f64;
    for i in 0..n {
        let mut previous = -1i32;
        for edge in p.start[i]..p.start[i + 1] {
            let j = p.column[edge];
            assert!(
                j > previous && j as usize != i,
                "row {i} is sorted without duplicates or self"
            );
            previous = j;
            pairs.insert((i, j as usize), p.value[edge]);
            total += f64::from(p.value[edge]);
        }
    }
    for (&(i, j), value) in &pairs {
        assert_eq!(Some(value), pairs.get(&(j, i)), "p[{i},{j}] is mirrored");
    }
    assert!((total - 1.0).abs() < 1e-4, "total probability was {total}");
}

#[test]
fn embedding_keeps_planted_groups_apart_and_is_deterministic() {
    let (rows, n, dim) = clustered(6, 25, 16, 9);
    let first = embed(&rows, n, dim, 0x1A_7E27, None, &mut || true);
    let second = embed(&rows, n, dim, 0x1A_7E27, None, &mut || true);
    assert_eq!(first, second);
    assert!(first.iter().all(|v| v.is_finite()));
    let mut same = 0;
    for i in 0..n {
        let mut nearest: Vec<usize> = (0..n).filter(|&j| j != i).collect();
        // Kotlin's sortedBy is stable.
        nearest.sort_by(|&a, &b| squared(&first, i, a, 2).total_cmp(&squared(&first, i, b, 2)));
        same += nearest
            .iter()
            .take(10)
            .filter(|&&j| j / 25 == i / 25)
            .count();
    }
    let precision = same as f64 / (n * 10) as f64;
    assert!(precision > 0.95, "group precision was {precision}");
}

#[test]
fn cancellation_is_polled_in_every_phase() {
    let (rows, n, dim) = clustered(3, 30, 5, 1);
    for stop_after in [1, n + 1, 2 * n + 5] {
        let mut polls = 0;
        let result = embed(&rows, n, dim, 7, None, &mut || {
            polls += 1;
            polls <= stop_after
        });
        assert_eq!(
            stop_after + 1,
            polls,
            "stops at the first false poll after {stop_after}"
        );
        assert_eq!(n * 2, result.len());
    }
    let mut polls = 0;
    embed(&rows, n, dim, 7, None, &mut || {
        polls += 1;
        true
    });
    assert_eq!(2 * n + tsne::ITERATIONS, polls);
    assert!(nearest_neighbours(&rows, n, dim, 5, &mut || false).is_none());
}

#[test]
fn coincident_points_stay_finite() {
    let n = 80;
    let mut rows: Vec<f32> = (0..n * 3)
        .map(|i| if i % 3 == 0 { 1.0 } else { 0.0 })
        .collect();
    for i in 40..n {
        rows[i * 3 + 1] = 1.0;
    }
    let result = embed(&rows, n, 3, 11, None, &mut || true);
    assert!(result.iter().all(|v| v.is_finite()));
}

#[test]
fn working_memory_is_linear() {
    let small = working_bytes(1000);
    let large = working_bytes(10_000);
    assert!(large < 11 * small);
    assert!(large < 40 * 1024 * 1024);
}
