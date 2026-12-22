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

/// The Kotlin's `link` as first ported: the matrix keeps every merged-away cluster.
fn whole_matrix_link(
    distances: &mut Distances,
    sizes: &mut [usize],
    n: usize,
    distance_cut: f64,
) -> Vec<usize> {
    let mut parent: Vec<usize> = (0..n).collect();
    fn root(parent: &mut [usize], index: usize) -> usize {
        let mut r = index;
        while parent[r] != r {
            parent[r] = parent[parent[r]];
            r = parent[r];
        }
        r
    }
    let mut chain = vec![0usize; n];
    let mut length = 0usize;
    for _ in 0..n.saturating_sub(1) {
        if length == 0 {
            // `indexOfFirst { it > 0 }` (-1 when none, which the chain never reaches).
            chain[length] = sizes.iter().position(|&s| s > 0).unwrap_or(usize::MAX);
            length += 1;
        }
        let (a, b, separation) = loop {
            let a = chain[length - 1];
            let mut b: Option<usize> = (length > 1).then(|| chain[length - 2]);
            let mut separation = match b {
                Some(b) => distances.get(a, b),
                None => f64::INFINITY,
            };
            let a_off = distances.offsets[a];
            for j in 0..a {
                if sizes[j] == 0 {
                    continue;
                }
                let d = distances.values[a_off + j];
                if d < separation {
                    separation = d;
                    b = Some(j);
                }
            }
            for j in a + 1..n {
                if sizes[j] == 0 {
                    continue;
                }
                let d = distances.values[distances.offsets[j] + a];
                if d < separation {
                    separation = d;
                    b = Some(j);
                }
            }
            let b = b.expect("a chain always has a nearest neighbour");
            if length > 1 && b == chain[length - 2] {
                break (a, b, separation);
            }
            assert!(length < n, "Nearest-neighbor chain cycle");
            chain[length] = b;
            length += 1;
        };
        length -= 2;
        let keep = a.min(b);
        let drop = a.max(b);
        let keep_size = sizes[keep];
        let drop_size = sizes[drop];
        if separation <= distance_cut {
            let left = root(&mut parent, keep);
            let right = root(&mut parent, drop);
            parent[left.max(right)] = left.min(right);
        }
        let total_size = keep_size + drop_size;
        let (ks, ds, ts) = (keep_size as f64, drop_size as f64, total_size as f64);
        let keep_off = distances.offsets[keep];
        let drop_off = distances.offsets[drop];
        let values = &mut distances.values;
        for j in 0..keep {
            if sizes[j] == 0 {
                continue;
            }
            values[keep_off + j] = (ks * values[keep_off + j] + ds * values[drop_off + j]) / ts;
        }
        for j in keep + 1..drop {
            if sizes[j] == 0 {
                continue;
            }
            let j_off = distances.offsets[j];
            values[j_off + keep] = (ks * values[j_off + keep] + ds * values[drop_off + j]) / ts;
        }
        for j in drop + 1..n {
            if sizes[j] == 0 {
                continue;
            }
            let j_off = distances.offsets[j];
            values[j_off + keep] = (ks * values[j_off + keep] + ds * values[j_off + drop]) / ts;
        }
        sizes[keep] = total_size;
        sizes[drop] = 0;
    }
    // LinkedHashMap<root, label>: labels by first appearance.
    let mut compact = vec![usize::MAX; n];
    let mut next = 0;
    let mut labels = Vec::with_capacity(n);
    for i in 0..n {
        let r = root(&mut parent, i);
        if compact[r] == usize::MAX {
            compact[r] = next;
            next += 1;
        }
        labels.push(compact[r]);
    }
    labels
}

#[test]
fn squeezing_the_matrix_changes_no_label_even_among_ties_and_hairs() {
    // Few different values, some a rounding apart: ties everywhere, and averages that round below
    // what they average.
    let hair = |v: f64, by: u64| f64::from_bits(v.to_bits() + by);
    let below = |random: &mut KotlinRandom, n: usize| random.next_int() as u32 as usize % n;
    let mut merged = 0;
    for seed in 0..1500 {
        let mut random = KotlinRandom::new(seed);
        let n = 1 + below(&mut random, 60);
        let kinds = 1 + below(&mut random, 12);
        let base = [0.3, 0.7, 1.0 / 3.0][seed as usize % 3];
        let matrix = |random: &mut KotlinRandom| Distances {
            offsets: (0..n).map(|a| a * a.saturating_sub(1) / 2).collect(),
            values: (0..n * (n - 1) / 2)
                .map(|_| {
                    let kind = below(random, kinds);
                    match seed % 4 {
                        0 => f64::from(random.next_float()),
                        1 => kind as f64 / 8.0,
                        _ => hair(base, kind as u64),
                    }
                })
                .collect(),
        };
        let first = matrix(&mut random);
        let again = || Distances {
            offsets: first.offsets.clone(),
            values: first.values.clone(),
        };
        let sizes: Vec<usize> = (0..n).map(|_| 1 + below(&mut random, 4)).collect();
        for cut in [0.2, base, hair(base, 3), 0.9, 2.0] {
            let expected = catch_unwind(AssertUnwindSafe(|| {
                whole_matrix_link(&mut again(), &mut sizes.clone(), n, cut)
            }));
            let actual = catch_unwind(AssertUnwindSafe(|| {
                link(
                    &mut again(),
                    &mut sizes.clone(),
                    n,
                    cut,
                    Work::from(&always),
                )
                .unwrap()
            }));
            merged += usize::from(
                expected
                    .as_ref()
                    .is_ok_and(|l| l.iter().max() < Some(&(n - 1))),
            );
            assert_eq!(
                expected.ok(),
                actual.ok(),
                "seed {seed}, {n} clusters, cut {cut}"
            );
        }
    }
    assert!(merged > 1000, "{merged} cases merged anything");
}

#[test]
fn a_merged_away_cluster_still_in_the_chain_is_read_as_before() {
    // Averages that round down lead the chain back to a cluster it already holds, which is then
    // merged away while the chain still names it, just when the matrix is due to be squeezed.
    // Squeezed all the same, the labels differ.
    let base = 0.8424184848602438f64;
    let ulps = [
        151756622980265i64,
        151756622980265,
        -4,
        151756622980265,
        1,
        -2968359545493973,
        151756622980265,
        -2,
        -989453181831324,
        -1808938945924752,
        75878311490132,
        0,
        0,
        0,
        0,
        151756622980265,
        227634934470397,
        227634934470397,
        227634934470397,
        227634934470397,
        227634934470397,
    ];
    let distances = || Distances {
        offsets: (0..7).map(|a: usize| a * a.saturating_sub(1) / 2).collect(),
        values: ulps
            .iter()
            .map(|&by| f64::from_bits((base.to_bits() as i64 + by) as u64))
            .collect(),
    };
    let sizes = [13, 13, 1, 13, 1, 19, 10];
    let cut = 0.8424184848602437;
    assert_eq!(
        whole_matrix_link(&mut distances(), &mut sizes.clone(), 7, cut),
        link(
            &mut distances(),
            &mut sizes.clone(),
            7,
            cut,
            Work::from(&always)
        )
        .unwrap()
    );
}

#[test]
fn any_number_of_threads_finds_the_same_clusters() {
    let mut random = KotlinRandom::new(12);
    let (n, dim) = (700, 21);
    let centres: Vec<f32> = (0..9 * dim).map(|_| random.next_float() - 0.5).collect();
    let rows: Vec<f32> = (0..n * dim)
        .map(|at| centres[at / dim % 9 * dim + at % dim] + (random.next_float() - 0.5) * 0.6)
        .collect();
    let ids: Vec<String> = (0..n).map(|i| format!("t{i}")).collect();
    let find = |most: usize, exact_limit: usize| {
        // The number allowed changes while the work runs, as when music starts.
        let asked = Cell::new(0);
        let now = || {
            asked.set(asked.get() + 1);
            if asked.get() % 5 == 0 {
                1
            } else {
                most
            }
        };
        let work = Work::from(&always).with_workers(lj_map::kt::workers::Workers {
            most,
            now: Some(&now),
            on_start: None,
        });
        cluster(&mut space(&ids, rows.clone(), dim), 3, work, exact_limit).unwrap()
    };
    for exact_limit in [MAX_TRACKS, 100, 9] {
        let alone = find(1, exact_limit);
        assert!(alone.len() > 1);
        for most in [2, 3, 8] {
            let members = |c: &[TrackCluster]| -> Vec<Vec<String>> {
                c.iter().map(|c| c.members.clone()).collect()
            };
            assert_eq!(members(&alone), members(&find(most, exact_limit)));
        }
    }
}

/// The projection's `sin` and `cos` are the system's. Every value of the app's projection (its
/// rows have 960 + 384 values) is the one drawn on an Apple Silicon Mac, to the bit.
#[test]
fn the_projection_is_the_same_on_every_machine() {
    let mut digest = 0xcbf2_9ce4_8422_2325u64;
    for byte in projection(960 + 384).iter().flat_map(|v| v.to_le_bytes()) {
        digest = (digest ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    assert_eq!(digest, 0xc5458567e04c372e, "{digest:#018x}");
}
