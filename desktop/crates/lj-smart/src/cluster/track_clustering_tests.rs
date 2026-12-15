// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `TrackClusteringTest.kt` (`core/smart/src/commonTest/.../smart/cluster`).

use std::collections::HashMap;
use std::panic::catch_unwind;

use lj_playback::random::KotlinRandom;

use super::*;

const DIM: usize = 16;

/// Kotlin `Random.nextDouble(from, until)`.
pub(crate) fn next_double_in(random: &mut KotlinRandom, from: f64, until: f64) -> f64 {
    let r = from + random.next_double() * (until - from);
    if r >= until {
        f64::from_bits(until.to_bits() - 1)
    } else {
        r
    }
}

fn point(angle: f64, spread: f64, random: &mut KotlinRandom) -> Vec<f32> {
    let raw: Vec<f64> = (0..DIM)
        .map(|d| {
            let base = match d {
                0 => angle.cos(),
                1 => angle.sin(),
                _ => 0.0,
            };
            base + next_double_in(random, -spread, spread)
        })
        .collect();
    let length = raw.iter().map(|v| v * v).sum::<f64>().sqrt();
    raw.iter().map(|v| (v / length) as f32).collect()
}

fn two_clouds(count: usize, spread: f64) -> (Vec<String>, HashMap<String, Vec<f32>>) {
    let mut random = KotlinRandom::new(11);
    let mut ids = Vec::new();
    let mut vectors = HashMap::new();
    for i in 0..count {
        let (left, right) = (format!("L{i}"), format!("R{i}"));
        ids.push(left.clone());
        ids.push(right.clone());
        vectors.insert(left, point(0.4, spread, &mut random));
        vectors.insert(right, point(3.6, spread, &mut random));
    }
    (ids, vectors)
}

fn run(
    ids: &[String],
    vectors: &HashMap<String, Vec<f32>>,
    k: usize,
    min_size: usize,
) -> Vec<TrackCluster> {
    cluster(ids, vectors, DIM, k, min_size, DEFAULT_ITERATIONS)
}

#[test]
fn the_same_library_clusters_the_same_way_every_time() {
    let (ids, vectors) = two_clouds(20, 0.05);
    let first = run(&ids, &vectors, DEFAULT_K, MIN_CLUSTER_SIZE);
    for _ in 0..5 {
        assert_eq!(first, run(&ids, &vectors, DEFAULT_K, MIN_CLUSTER_SIZE));
    }
}

#[test]
fn final_centroid_confidence_is_finite_aligned_and_deterministic() {
    let (ids, vectors) = two_clouds(20, 0.12);
    let first = run(&ids, &vectors, 2, MIN_CLUSTER_SIZE);
    assert_eq!(first, run(&ids, &vectors, 2, MIN_CLUSTER_SIZE));
    assert!(!first.is_empty());
    for cluster in &first {
        let ids: Vec<&String> = cluster.memberships.iter().map(|m| &m.track_id).collect();
        assert_eq!(cluster.members.iter().collect::<Vec<_>>(), ids);
        for m in &cluster.memberships {
            assert!(m.centroid_similarity.is_finite() && m.assignment_margin.is_finite());
            assert!((-1.000001..=1.000001).contains(&m.centroid_similarity));
            assert!((-2.000001..=2.000001).contains(&m.assignment_margin));
        }
    }
}

#[test]
fn two_obvious_clouds_come_back_as_two_clusters() {
    let (ids, vectors) = two_clouds(20, 0.05);
    let clusters = run(&ids, &vectors, 2, MIN_CLUSTER_SIZE);
    assert_eq!(2, clusters.len());
    for cluster in &clusters {
        let first = cluster.members[0].chars().next();
        assert!(cluster.members.iter().all(|m| m.chars().next() == first));
    }
    assert_eq!(40, clusters.iter().map(TrackCluster::size).sum::<usize>());
}

#[test]
fn a_handful_of_tracks_that_sit_together_is_noise_rather_than_a_cluster() {
    let mut random = KotlinRandom::new(3);
    let mut ids = Vec::new();
    let mut vectors = HashMap::new();
    for (prefix, angle, count) in [("big", 0.0, 20), ("mid", 2.1, 12), ("stray", 4.2, 3)] {
        for i in 0..count {
            let id = format!("{prefix}{i}");
            ids.push(id.clone());
            vectors.insert(id, point(angle, 0.05, &mut random));
        }
    }
    let kept = run(&ids, &vectors, 4, 4);
    let everything = run(&ids, &vectors, 4, 1);
    assert!(everything.iter().any(|c| c.size() < 4));
    let big: Vec<TrackCluster> = everything.into_iter().filter(|c| c.size() >= 4).collect();
    assert_eq!(big, kept);
    assert!(kept
        .iter()
        .all(|c| c.members.iter().all(|m| !m.starts_with("stray"))));
}

#[test]
fn the_most_central_member_comes_first() {
    let mut random = KotlinRandom::new(7);
    let mut ids = Vec::new();
    let mut vectors = HashMap::new();
    for i in 0..24 {
        let id = format!("t{i}");
        ids.push(id.clone());
        vectors.insert(id, point(1.0, 0.02 + i as f64 * 0.01, &mut random));
    }
    let clusters = run(&ids, &vectors, 1, 4);
    assert_eq!(1, clusters.len());
    let members = &clusters[0].members;
    let mut flat: Vec<f32> = members.iter().flat_map(|m| vectors[m].clone()).collect();
    center(&mut flat, members.len(), DIM, &|| true).unwrap();
    let mut centre = [0.0f32; DIM];
    for i in 0..members.len() {
        for d in 0..DIM {
            centre[d] += flat[i * DIM + d];
        }
    }
    let similarities: Vec<f32> = (0..members.len())
        .map(|i| {
            let mut dot = 0.0f32;
            for d in 0..DIM {
                dot += flat[i * DIM + d] * centre[d];
            }
            dot
        })
        .collect();
    let mut sorted = similarities.clone();
    sorted.sort_by(|a, b| b.total_cmp(a));
    assert_eq!(sorted, similarities);
}

#[test]
fn a_track_with_no_vector_is_left_out_rather_than_parked_at_the_origin() {
    let (mut ids, mut vectors) = two_clouds(20, 0.05);
    for i in 1..=10 {
        ids.push(format!("missing{i}"));
    }
    for i in 1..=10 {
        ids.push(format!("zero{i}"));
        vectors.insert(format!("zero{i}"), vec![0.0; DIM]);
    }
    ids.push("short".into());
    vectors.insert("short".into(), vec![1.0; DIM - 1]);
    let clusters = run(&ids, &vectors, 2, MIN_CLUSTER_SIZE);
    let clustered: Vec<&String> = clusters.iter().flat_map(|c| &c.members).collect();
    assert!(clustered
        .iter()
        .all(|m| !m.starts_with("missing") && !m.starts_with("zero") && *m != "short"));
    assert_eq!(40, clustered.len());
}

#[test]
fn non_finite_vectors_are_excluded_before_they_can_poison_centroids() {
    let (mut ids, mut vectors) = two_clouds(20, 0.05);
    for (id, at, value) in [
        ("nan", 2, f32::NAN),
        ("positive-infinity", 3, f32::INFINITY),
        ("negative-infinity", 4, f32::NEG_INFINITY),
    ] {
        let mut v = vec![0.0; DIM];
        v[at] = value;
        ids.push(id.into());
        vectors.insert(id.into(), v);
    }
    let clusters = run(&ids, &vectors, 2, MIN_CLUSTER_SIZE);
    let clustered: Vec<&String> = clusters.iter().flat_map(|c| &c.members).collect();
    assert!(clustered
        .iter()
        .all(|m| !m.contains("nan") && !m.contains("infinity")));
    assert_eq!(40, clustered.len());
}

#[test]
fn a_non_positive_iteration_count_is_rejected_instead_of_returning_invalid_assignments() {
    let (ids, vectors) = two_clouds(4, 0.05);
    assert!(catch_unwind(|| cluster(&ids, &vectors, DIM, DEFAULT_K, MIN_CLUSTER_SIZE, 0)).is_err());
}

#[test]
fn a_library_too_small_to_have_regions_has_none() {
    let mut random = KotlinRandom::new(5);
    let ids: Vec<String> = (1..=3).map(|i| format!("t{i}")).collect();
    let vectors: HashMap<String, Vec<f32>> = ids
        .iter()
        .map(|id| (id.clone(), point(0.5, 0.05, &mut random)))
        .collect();
    assert!(run(&ids, &vectors, DEFAULT_K, MIN_CLUSTER_SIZE).is_empty());
    assert!(run(&[], &vectors, DEFAULT_K, MIN_CLUSTER_SIZE).is_empty());
}

#[test]
fn clusters_are_disjoint_and_complete() {
    let (ids, vectors) = two_clouds(30, 0.35);
    let clusters = run(&ids, &vectors, 4, 1);
    let mut all: Vec<&String> = clusters.iter().flat_map(|c| &c.members).collect();
    assert_eq!(60, all.len());
    all.sort();
    all.dedup();
    assert_eq!(60, all.len(), "a track appeared in two clusters");
    let sizes: Vec<usize> = clusters.iter().map(TrackCluster::size).collect();
    let mut sorted = sizes.clone();
    sorted.sort_by(|a, b| b.cmp(a));
    assert_eq!(sorted, sizes);
}

#[test]
fn revive_empty_centroids_splits_the_largest_populated_cluster_at_its_furthest_outlier() {
    let rows = [
        1.0f32, 0.0, 0.98, 0.199, 0.8, 0.6, 0.0, 1.0, -1.0, 0.0, -0.98, 0.199,
    ];
    let assignment = [0usize, 0, 0, 0, 1, 1];
    let mut counts = [4usize, 2, 0];
    let mut centroids = [1.0f32, 0.0, -1.0, 0.0, 0.5, -0.5];
    revive_empty_centroids(&rows, 6, 2, 3, &assignment, &mut counts, &mut centroids);
    assert!((centroids[4] - 0.0).abs() < 1e-6);
    assert!((centroids[5] - 1.0).abs() < 1e-6);
    assert_eq!(3, counts[0]);
}
