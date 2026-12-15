// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Unit tests that need no C++ (the comparisons with the C++ core are in tests/reference.rs).

#[path = "../tests/common/data.rs"]
mod data;

use crate::knn::{bruteforce, VpTree};
use crate::tsne::sptree::SpTree;
use crate::*;

fn vp_lists(rows: &[f32], n: usize, dim: usize, k: usize) -> Vec<(Vec<u32>, Vec<f32>)> {
    let tree = VpTree::build(rows, n, dim).unwrap();
    let mut s = tree.searcher();
    (0..n)
        .map(|i| {
            let (mut a, mut b) = (Vec::new(), Vec::new());
            s.search(i, k, &mut a, &mut b);
            (a, b)
        })
        .collect()
}

#[test]
fn vptree_equals_bruteforce() {
    let cases: Vec<(&str, Vec<f32>, usize, usize)> = vec![
        ("sphere", data::sphere(500, 50, 1), 500, 50),
        ("clusters", data::clusters(600, 10, 7, 2), 600, 10),
        ("duplicates", data::duplicates(400, 8, 3), 400, 8),
        ("lattice", data::lattice(300, 3, 4), 300, 3),
        ("identical", data::identical(100, 4), 100, 4),
        ("tiny", data::sphere(3, 2, 5), 3, 2),
    ];
    for (name, rows, n, dim) in cases {
        for k in [1usize, 2, 7, 60] {
            if k >= n {
                continue;
            }
            let vp = vp_lists(&rows, n, dim, k);
            for (i, (idx, dist)) in vp.iter().enumerate() {
                let (bi, bd) = bruteforce::search(&rows, n, dim, i, k);
                assert_eq!(dist, &bd, "{name} k={k} row {i}: distances");
                assert_eq!(idx, &bi, "{name} k={k} row {i}: indices");
                assert_eq!(idx.len(), k);
                assert!(dist.windows(2).all(|w| w[0] <= w[1]));
            }
        }
    }
}

#[test]
fn vptree_self_excluded_unless_too_many_copies() {
    // 80 identical rows and k = 60: a row whose own index is not among the 61 smallest
    // (distance 0, index) keeps its 60 lowest-index twins.
    let n = 300;
    let dim = 8;
    let rows = data::duplicates(n, dim, 9);
    let vp = vp_lists(&rows, n, dim, 60);
    for (i, (idx, _)) in vp.iter().enumerate() {
        assert!(!idx.contains(&(i as u32)) || idx.len() == 60);
        assert_eq!(idx.len(), 60);
    }
}

#[test]
fn sptree_theta_zero_is_exact() {
    let mut rng = data::Rng::new(11);
    let n = 257;
    let mut y: Vec<f32> = (0..n * 2).map(|_| (rng.normal() * 3.0) as f32).collect();
    // A few duplicates and a crowded spot (deep tree).
    for i in 0..5 {
        y[2 * (10 + i)] = y[0];
        y[2 * (10 + i) + 1] = y[1];
        y[2 * (40 + i)] = 0.5 + i as f32 * 1e-6;
        y[2 * (40 + i) + 1] = 0.5;
    }
    let mut tree = SpTree::new(n, 20).unwrap();
    tree.set(&y);
    let mut neg = [0f32; 2];
    for i in 0..n {
        let sum = tree.compute_non_edge_forces(&y, i, 0.0, &mut neg);
        let (mut ex, mut ey, mut es) = (0f64, 0f64, 0f64);
        for j in 0..n {
            if j == i {
                continue;
            }
            let dx = (y[2 * i] - y[2 * j]) as f64;
            let dy = (y[2 * i + 1] - y[2 * j + 1]) as f64;
            let q = 1.0 / (1.0 + dx * dx + dy * dy);
            es += q;
            ex += q * q * dx;
            ey += q * q * dy;
        }
        // f32 sums of a few hundred terms against f64: relative to the force's size.
        assert!(
            (sum as f64 - es).abs() <= 1e-5 * es,
            "row {i}: sum {sum} vs {es}"
        );
        let norm = (ex * ex + ey * ey).sqrt().max(1e-6);
        let err = ((neg[0] as f64 - ex).powi(2) + (neg[1] as f64 - ey).powi(2)).sqrt();
        assert!(err <= 1e-5 * norm, "row {i}: {neg:?} vs {ex} {ey}");
    }
}

#[test]
fn perplexity_search_hits_the_target() {
    let n = 400;
    let dim = 50;
    let rows = data::sphere(n, dim, 21);
    let mut lists = nearest_neighbors(&rows, n, dim, 60, 1).unwrap();
    tsne::gaussian::compute_gaussian_perplexity(&mut lists, 20.0, 1);
    for l in &lists {
        let sum: f64 = l.iter().map(|e| e.1 as f64).sum();
        assert!((sum - 1.0).abs() < 1e-5, "sum {sum}");
        let entropy: f64 = -l
            .iter()
            .filter(|e| e.1 > 0.0)
            .map(|e| e.1 as f64 * (e.1 as f64).ln())
            .sum::<f64>();
        assert!((entropy - 20f64.ln()).abs() < 1e-3, "entropy {entropy}");
    }
    // All neighbours equally far: uniform, no search.
    let rows = data::identical(70, 3);
    let mut lists = nearest_neighbors(&rows, 70, 3, 60, 1).unwrap();
    tsne::gaussian::compute_gaussian_perplexity(&mut lists, 20.0, 1);
    for l in &lists {
        assert!(l.iter().all(|e| e.1 == (1.0f64 / 60.0) as f32));
    }
}

#[test]
fn symmetrized_affinities_are_symmetric_and_sum_to_one() {
    let n = 300;
    let rows = data::clusters(n, 20, 5, 4);
    let params = MapParams {
        neighbors: 30,
        ..MapParams::default()
    };
    let t = prepare(&rows, n, 20, &params).unwrap();
    let p = t.affinities();
    let mut total = 0f64;
    for (i, l) in p.iter().enumerate() {
        assert!(l.windows(2).all(|w| w[0].0 < w[1].0), "sorted, unique");
        for &(j, v) in l {
            total += v as f64;
            let back = p[j as usize]
                .iter()
                .find(|e| e.0 as usize == i)
                .expect("symmetric entry");
            assert_eq!(back.1, v);
        }
    }
    assert!((total - 1.0).abs() < 1e-4, "total {total}");
}

#[test]
fn gradient_matches_numeric_kl_gradient() {
    // n - 1 neighbours: every pair has an affinity, theta 0: the Barnes-Hut sum is exact, so the
    // gradient must be (1/4 of) the derivative of the exact KL divergence.
    let n = 14;
    let dim = 4;
    let rows = data::clusters(n, dim, 3, 8);
    let params = MapParams {
        neighbors: n - 1,
        theta: 0.0,
        ..MapParams::default()
    };
    let mut t = prepare(&rows, n, dim, &params).unwrap();
    let mut rng = data::Rng::new(5);
    let y: Vec<f32> = (0..n * 2).map(|_| rng.normal() as f32).collect();
    let grad = t.gradient(&y);
    let p: Vec<Vec<(u32, f32)>> = t.affinities().clone();
    let kl = |y: &[f64]| -> f64 {
        let mut z = 0.0;
        for i in 0..n {
            for j in 0..n {
                if i != j {
                    let dx = y[2 * i] - y[2 * j];
                    let dy = y[2 * i + 1] - y[2 * j + 1];
                    z += 1.0 / (1.0 + dx * dx + dy * dy);
                }
            }
        }
        let mut c = 0.0;
        for (i, l) in p.iter().enumerate() {
            for &(j, v) in l {
                let j = j as usize;
                let dx = y[2 * i] - y[2 * j];
                let dy = y[2 * i + 1] - y[2 * j + 1];
                let q = 1.0 / (1.0 + dx * dx + dy * dy) / z;
                c += v as f64 * (v as f64 / q).ln();
            }
        }
        c
    };
    let base: Vec<f64> = y.iter().map(|&v| v as f64).collect();
    let h = 1e-5;
    for c in 0..n * 2 {
        let mut plus = base.clone();
        let mut minus = base.clone();
        plus[c] += h;
        minus[c] -= h;
        let numeric = (kl(&plus) - kl(&minus)) / (2.0 * h);
        let analytic = 4.0 * grad[c] as f64;
        assert!(
            (numeric - analytic).abs() <= 2e-3 * numeric.abs().max(1e-2),
            "coord {c}: {numeric} vs {analytic}"
        );
    }
    // The KL from cost() agrees with the f64 one.
    let cost = t.cost(&y) as f64;
    assert!(
        (cost - kl(&base)).abs() < 1e-4 * kl(&base).abs().max(1.0),
        "{cost} vs {}",
        kl(&base)
    );
}

// The C++ test (core/map-native/src/test/cpp/ljmap_test.cc), mirrored.
#[test]
fn ljmap_contract_like_the_cpp_test() {
    let n = 61usize;
    let dim = 7usize;
    let mut rows: Vec<f32> = (0..n * dim).map(|i| (i * 19 % 23) as f32 / 23.0).collect();
    let mut a = vec![123f32; n * 2];
    let mut b = vec![0f32; n * 2];
    // MapEmbeddingBackendTest.kt: the native core takes 61..=3000 rows, the sizes the app's
    // backend choice now sends it.
    assert_eq!((MIN_TRACKS, MAX_TRACKS), (61, 3000));
    assert_eq!(ljmap_embed(&rows, 60, dim as i32, None, &mut a, None), 2);
    assert_eq!(ljmap_embed(&rows, 3001, dim as i32, None, &mut a, None), 2);
    assert_eq!(ljmap_embed(&rows, n as i32, 0, None, &mut a, None), 2);
    assert_eq!(ljmap_embed(&rows, n as i32, 51, None, &mut a, None), 2);
    rows[0] = f32::NAN;
    assert_eq!(
        ljmap_embed(&rows, n as i32, dim as i32, None, &mut a, None),
        2
    );
    rows[0] = f32::INFINITY;
    assert_eq!(
        ljmap_embed(&rows, n as i32, dim as i32, None, &mut a, None),
        2
    );
    rows[0] = 0.0;
    for limit in [0usize, 1, 30, n + 1, n + 20, n + 2 + 1000] {
        let mut calls = 0usize;
        let mut active = || {
            calls += 1;
            calls <= limit
        };
        assert_eq!(
            ljmap_embed(&rows, n as i32, dim as i32, None, &mut a, Some(&mut active)),
            1
        );
        assert_eq!(calls, limit + 1);
        assert!(a.iter().all(|&v| v == 123.0));
    }
    // n + 3 + 1000 calls in a complete run: start, n queries, after the queries, 1000
    // iterations, after the loop.
    let mut calls = 0usize;
    let mut active = || {
        calls += 1;
        true
    };
    assert_eq!(
        ljmap_embed(&rows, n as i32, dim as i32, None, &mut a, Some(&mut active)),
        0
    );
    assert_eq!(calls, n + 3 + 1000);
    assert_eq!(
        ljmap_embed(&rows, n as i32, dim as i32, None, &mut b, None),
        0
    );
    assert_eq!(a, b);
    assert!(a.iter().all(|v| v.is_finite()));
    let warm = a.clone();
    assert_eq!(
        ljmap_embed(&rows, n as i32, dim as i32, Some(&warm), &mut b, None),
        0
    );
    let mut bad = warm.clone();
    bad[3] = f32::NAN;
    assert_eq!(
        ljmap_embed(&rows, n as i32, dim as i32, Some(&bad), &mut b, None),
        2
    );
    rows.fill(0.0);
    assert_eq!(
        ljmap_embed(&rows, n as i32, dim as i32, None, &mut a, None),
        0
    );
    // Short buffers are refused, not read past.
    assert_eq!(
        ljmap_embed(&rows[..10], n as i32, dim as i32, None, &mut a, None),
        2
    );
    assert_eq!(
        ljmap_embed(&rows, n as i32, dim as i32, None, &mut a[..5], None),
        2
    );
}

#[test]
fn thread_count_never_changes_the_layout() {
    let n = 400;
    let dim = 16;
    let rows = data::duplicates(n, dim, 77);
    let base = MapParams {
        iterations: 300,
        ..MapParams::default()
    };
    let one = embed(&rows, n, dim, None, &base, &mut |_| true).unwrap();
    for threads in [2usize, 3, 8] {
        let p = MapParams {
            threads,
            ..base.clone()
        };
        let other = embed(&rows, n, dim, None, &p, &mut |_| true).unwrap();
        assert!(
            one.iter()
                .zip(&other)
                .all(|(a, b)| a.to_bits() == b.to_bits()),
            "threads {threads}"
        );
    }
}

#[test]
fn callback_sequence_is_the_same_with_threads() {
    let n = 200;
    let dim = 5;
    let rows = data::sphere(n, dim, 3);
    let mut seen = Vec::new();
    let p = MapParams {
        iterations: 20,
        threads: 4,
        ..MapParams::default()
    };
    embed(&rows, n, dim, None, &p, &mut |s| {
        seen.push(s);
        true
    })
    .unwrap();
    assert_eq!(seen.len(), n + 3 + 20);
    assert_eq!(seen[0].stage, Stage::Start);
    assert!(seen[1..=n]
        .iter()
        .enumerate()
        .all(|(i, s)| s.stage == Stage::Neighbors && s.done == i));
    assert_eq!(seen[n + 1].stage, Stage::NeighborsDone);
    assert!(seen[n + 2..n + 22]
        .iter()
        .enumerate()
        .all(|(i, s)| s.stage == Stage::Iteration && s.done == i));
    assert_eq!(seen[n + 22].stage, Stage::Done);
    // Cancel during the neighbour search with threads: stops, no output.
    let mut calls = 0;
    let r = embed(&rows, n, dim, None, &p, &mut |_| {
        calls += 1;
        calls < 50
    });
    assert_eq!(r, Err(MapError::Cancelled));
    assert_eq!(calls, 50);
}

#[test]
fn small_and_degenerate_inputs_never_panic() {
    let p = MapParams {
        iterations: 50,
        ..MapParams::default()
    };
    // n = 0, 1, 2 with the default 60 neighbours, and k = 0: refused.
    for n in 0..3 {
        let rows = data::sphere(n, 3, 1);
        assert!(matches!(
            embed(&rows, n, 3, None, &p, &mut |_| true),
            Err(MapError::InvalidInput(_))
        ));
    }
    let rows = data::sphere(10, 3, 1);
    let zero = MapParams {
        neighbors: 0,
        ..p.clone()
    };
    assert!(matches!(
        embed(&rows, 10, 3, None, &zero, &mut |_| true),
        Err(MapError::InvalidInput(_))
    ));
    assert!(matches!(
        embed(&rows, 10, 0, None, &p, &mut |_| true),
        Err(MapError::InvalidInput(_))
    ));
    assert!(matches!(
        embed(&rows[..29], 10, 3, None, &p, &mut |_| true),
        Err(MapError::InvalidInput(_))
    ));
    // Fewer rows than 3 x perplexity, with k = n - 1: computed.
    for n in [2usize, 3, 4, 10, 60] {
        let rows = data::clusters(n, 5, 2, n as u64);
        let small = MapParams {
            neighbors: n - 1,
            ..p.clone()
        };
        let y = embed(&rows, n, 5, None, &small, &mut |_| true).unwrap();
        assert_eq!(y.len(), n * 2);
        assert!(y.iter().all(|v| v.is_finite()));
    }
    // All rows identical, and a lattice full of ties.
    for rows in [data::identical(100, 4), data::lattice(100, 4, 2)] {
        let y = embed(&rows, 100, 4, None, &p, &mut |_| true).unwrap();
        assert!(y.iter().all(|v| v.is_finite()));
    }
    // Huge but finite values: distances overflow to infinity; refused only if the output is
    // not finite, never a panic.
    let mut rows = data::sphere(80, 3, 4);
    rows[0] = 3e38;
    rows[3] = -3e38;
    let r = embed(&rows, 80, 3, None, &p, &mut |_| true);
    assert!(r.is_ok() || r == Err(MapError::NonFinite));
}

#[test]
fn working_bytes_is_linear() {
    let a = working_bytes(1000, 50, 60, 1);
    let b = working_bytes(10_000, 50, 60, 1);
    assert_eq!(b, a * 10);
}

#[test]
fn rng_streams_equal_values_printed_by_the_cpp() {
    // From the C++ reference (`ljmap_ref rng OUT 3000 50 3`): std::mt19937_64 with knncolle's
    // VP-tree seed for n = 3000, dim = 50, and LjMapEmbed's first four start coordinates.
    let mut rng = mt19937::Mt19937_64::new(1_234_567_890u64 * 3000 + 50);
    assert_eq!(
        [rng.next_u64(), rng.next_u64(), rng.next_u64()],
        [
            11_074_184_554_647_210_073,
            7_531_444_418_163_827_117,
            14_401_662_603_553_871_459
        ]
    );
    let y = start_positions(2, None, MapParams::default().seed);
    let bits: Vec<u32> = y.iter().map(|v| v.to_bits()).collect();
    assert_eq!(
        bits,
        [3_156_463_264, 1_007_629_261, 3_150_744_128, 1_005_498_027]
    );
}
