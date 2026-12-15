// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `AverageLinkageClusteringTest.kt` (`core/smart/src/commonTest/.../smart/cluster`).

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::panic::{catch_unwind, AssertUnwindSafe};

use lj_map::kt::library_vector_fusion::{self, LibraryVectorSource};
use lj_playback::random::KotlinRandom;

use super::*;

const STABLE_KEY_OF_TRACK_42: i64 = 7300103868188868364;

fn always() -> bool {
    true
}

fn space(ids: &[String], rows: Vec<f32>, dim: usize) -> LibraryVectorSpace {
    LibraryVectorSpace::new(ids.to_vec(), rows, dim, LibraryVectorSource::Audio, 0)
}

fn sets(clusters: &[TrackCluster]) -> BTreeSet<BTreeSet<String>> {
    clusters
        .iter()
        .map(|c| c.members.iter().cloned().collect())
        .collect()
}

#[test]
fn nearest_neighbor_chain_agrees_with_direct_global_average_linkage() {
    for seed in 0..=19 {
        let mut random = KotlinRandom::new(seed);
        let (n, dim) = (19, 7);
        let rows: Vec<f32> = (0..n * dim)
            .map(|_| random.next_float() * 2.0 - 1.0)
            .collect();
        for cut in [0.0, 0.2, 0.5, 0.75, 1.0, 1.4, 2.0] {
            let actual = assign(&rows, n, dim, cut, &always).unwrap();
            let expected = reference(&rows, n, dim, cut);
            for i in 0..n {
                for j in 0..n {
                    assert_eq!(
                        expected[i] == expected[j],
                        actual[i] == actual[j],
                        "seed={seed} cut={cut} pair={i},{j}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_distant_early_merge_does_not_hide_a_later_tight_island() {
    let rows = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.01, 1.0];
    let labels = assign(&rows, 4, 3, 0.1, &always).unwrap();
    assert_eq!(labels[2], labels[3]);
    assert_ne!(labels[0], labels[1]);
    assert_ne!(labels[0], labels[2]);
}

#[test]
fn exact_ties_are_deterministic_and_do_not_cycle() {
    let rows: Vec<f32> = (0..16)
        .map(|i| if i / 4 == i % 4 { 1.0 } else { 0.0 })
        .collect();
    assert_eq!(vec![0, 1, 2, 3], assign(&rows, 4, 4, 0.9, &always).unwrap());
    assert_eq!(vec![0, 0, 0, 0], assign(&rows, 4, 4, 1.0, &always).unwrap());
    assert_eq!(
        vec![0; 20],
        assign(&[1.0; 40], 20, 2, DISTANCE_CUT, &always).unwrap()
    );
}

#[test]
fn small_islands_remain_outside_regions_and_collected_regions_have_no_kmeans_margins() {
    let ids: Vec<String> = (0..=5).map(|i| i.to_string()).collect();
    let rows = vec![1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 1.0];
    let mut space = space(&ids, rows, 2);
    let clusters = cluster(&mut space, 4, &always, MAX_TRACKS).unwrap();
    assert_eq!(1, clusters.len());
    let members: BTreeSet<&String> = clusters[0].members.iter().collect();
    assert_eq!(ids[..4].iter().collect::<BTreeSet<_>>(), members);
    assert!(clusters[0].memberships.is_empty());
    assert!(catch_unwind(AssertUnwindSafe(|| space.peek_rows().len())).is_err());
}

#[test]
fn identical_directions_do_not_invent_regions_from_a_zero_centered_matrix() {
    let ids: Vec<String> = (0..=7).map(|i| i.to_string()).collect();
    let mut space = space(&ids, vec![1.0; 16], 2);
    assert!(cluster(&mut space, 4, &always, MAX_TRACKS)
        .unwrap()
        .is_empty());
}

#[test]
fn discovery_can_cancel_and_rejects_an_unbounded_distance_allocation() {
    assert_eq!(
        Err(Cancelled),
        assign(&[1.0; 20], 10, 2, DISTANCE_CUT, &|| false)
    );
    let n = MAX_TRACKS + 1;
    let rows = vec![1.0f32; n];
    assert!(catch_unwind(|| assign(&rows, n, 1, DISTANCE_CUT, &always)).is_err());
}

#[test]
fn tiny_centered_directions_are_ignored_instead_of_aborting_discovery() {
    let ids: Vec<String> = (0..8).map(|i| format!("tiny-{i}")).collect();
    let vectors: HashMap<String, Vec<f32>> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| (id.clone(), vec![1.0, if i < 4 { 1e-14 } else { -1e-14 }]))
        .collect();
    let mut space = library_vector_fusion::build(&ids, &vectors, None, 2, 2).unwrap();
    assert!(cluster(&mut space, 4, &always, MAX_TRACKS)
        .unwrap()
        .is_empty());
}

#[test]
fn sampled_hierarchy_recovers_separated_regions_and_keeps_strays_outside() {
    let mut random = KotlinRandom::new(4);
    let (groups, per_group, strays) = (6usize, 20usize, 8usize);
    let n = groups * per_group + strays;
    let dim = 24 + strays;
    let mut rows = vec![0.0f32; n * dim];
    for i in 0..n {
        let stray = i as isize - (groups * per_group) as isize;
        for d in 0..dim {
            let planted = if stray >= 0 {
                d == 24 + stray as usize
            } else {
                d < 24 && d % groups == i / per_group
            };
            let length = if stray >= 0 { 12.0f32 } else { 4.0 };
            rows[i * dim + d] = (if planted { length } else { 0.0 }) + random.next_float() - 0.5;
        }
    }
    let ids: Vec<String> = (0..n).map(|i| format!("sampled-{i}")).collect();
    let fresh = || space(&ids, rows.clone(), dim);
    let exact = cluster(&mut fresh(), 4, &always, MAX_TRACKS).unwrap();
    let sampled = cluster(&mut fresh(), 4, &always, 50).unwrap();
    assert_eq!(sets(&exact), sets(&sampled));
    for c in &sampled {
        let origins: BTreeSet<usize> = c
            .members
            .iter()
            .map(|m| m.trim_start_matches("sampled-").parse::<usize>().unwrap() / per_group)
            .collect();
        assert_eq!(1, origins.len());
        assert!(*origins.iter().next().unwrap() < groups);
    }
    assert_eq!(sampled, cluster(&mut fresh(), 4, &always, 50).unwrap());
}

#[test]
fn sampled_hierarchy_cancels_after_work_has_started() {
    let n = 80;
    let ids: Vec<String> = (0..n).map(|i| format!("cancel-sampled-{i}")).collect();
    let rows: Vec<f32> = (0..n * 6)
        .map(|i| {
            if i % 6 == (i / 6) % 6 {
                1.0
            } else {
                0.05 * (i % 5) as f32
            }
        })
        .collect();
    let polls = Cell::new(0usize);
    let is_active = || {
        polls.set(polls.get() + 1);
        polls.get() < 4 * n + 30
    };
    assert_eq!(
        Err(Cancelled),
        cluster(&mut space(&ids, rows, 6), 4, &is_active, 20)
    );
    assert_eq!(4 * n + 30, polls.get());
}

#[test]
fn library_population_limit_and_stable_sample_keys_are_pinned() {
    assert_eq!(3_000, MAX_TRACKS);
    assert_eq!(10_000, MAX_LIBRARY_TRACKS);
    let n = MAX_LIBRARY_TRACKS + 1;
    let ids: Vec<String> = (0..n).map(|i| format!("over-{i}")).collect();
    assert!(
        catch_unwind(|| cluster(&mut space(&ids, vec![0.0; n], 1), 4, &always, MAX_TRACKS))
            .is_err()
    );
    assert_eq!(STABLE_KEY_OF_TRACK_42, stable_key("track-42"));
}

fn reference(rows: &[f32], n: usize, dim: usize, cut: f64) -> Vec<usize> {
    let norms: Vec<f64> = (0..n)
        .map(|i| {
            (0..dim)
                .map(|d| f64::from(rows[i * dim + d]).powi(2))
                .sum::<f64>()
                .sqrt()
        })
        .collect();
    let distances: Vec<Vec<f64>> = (0..n)
        .map(|i| {
            (0..n)
                .map(|j| {
                    let dot: f64 = (0..dim)
                        .map(|d| f64::from(rows[i * dim + d]) * f64::from(rows[j * dim + d]))
                        .sum();
                    (1.0 - dot / (norms[i] * norms[j])).clamp(0.0, 2.0)
                })
                .collect()
        })
        .collect();
    let mut groups: Vec<Vec<usize>> = (0..n).map(|i| vec![i]).collect();
    while groups.len() > 1 {
        let mut best = f64::INFINITY;
        let (mut a, mut b) = (0, 0);
        for i in 0..groups.len() {
            for j in 0..i {
                let total: f64 = groups[i]
                    .iter()
                    .map(|&x| groups[j].iter().map(|&y| distances[x][y]).sum::<f64>())
                    .sum();
                let average = total / (groups[i].len() * groups[j].len()) as f64;
                if average < best {
                    best = average;
                    a = i;
                    b = j;
                }
            }
        }
        if best > cut {
            break;
        }
        let moved = groups.remove(a);
        groups[b].extend(moved);
    }
    let mut result = vec![0; n];
    for (label, group) in groups.iter().enumerate() {
        for &i in group {
            result[i] = label;
        }
    }
    result
}
