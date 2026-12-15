// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! SmartSnapshotHubPenaltyTest.kt and BatchDotFallbackTest.kt.

#![allow(clippy::needless_range_loop)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use lj_playback::random::KotlinRandom;
use lj_smart::snapshot::hub::compute_hub_penalty_matrix;
use lj_smart::snapshot::{
    batch_dots, BatchDotProducts, BuildOptions, SmartSnapshot, SmartTrack, AUDIO_DIM,
};

const DIM: usize = AUDIO_DIM;

fn normalize_row(flat: &mut [f32], base: usize) {
    let mut sum_sq = 0f64;
    for d in 0..DIM {
        sum_sq += f64::from(flat[base + d]) * f64::from(flat[base + d]);
    }
    let inv = (1.0 / sum_sq.sqrt()) as f32;
    for d in 0..DIM {
        flat[base + d] *= inv;
    }
}

fn random_unit_rows(n: usize, seed: i32) -> Vec<f32> {
    let mut rng = KotlinRandom::new(seed);
    let mut flat = vec![0f32; n * DIM];
    for i in 0..n {
        let base = i * DIM;
        for d in 0..DIM {
            flat[base + d] = rng.next_float() - 0.5;
        }
        normalize_row(&mut flat, base);
    }
    flat
}

/// The historical exact all-pairs CSLS score, reimplemented independently.
fn brute_force_reference(flat: &[f32], n: usize, k: usize) -> Vec<f32> {
    let mut r = vec![0f32; n];
    for i in 0..n {
        let mut cos = Vec::with_capacity(n - 1);
        for j in 0..n {
            if j == i {
                continue;
            }
            let mut dot = 0f32;
            for d in 0..DIM {
                dot += flat[i * DIM + d] * flat[j * DIM + d];
            }
            cos.push(dot);
        }
        cos.sort_by(|a, b| b.total_cmp(a));
        let mut sum = 0f32;
        for c in cos.iter().take(k) {
            sum += c;
        }
        r[i] = sum / k as f32;
    }
    let mut total = 0f32;
    for v in &r {
        total += v;
    }
    let mean = total / n as f32;
    for v in r.iter_mut() {
        *v -= mean;
    }
    r
}

#[test]
fn exact_path_matches_brute_force_reference() {
    let n = 60;
    let flat = random_unit_rows(n, 7);
    let got = compute_hub_penalty_matrix(&flat, n, n).unwrap();
    let reference = brute_force_reference(&flat, n, 10);
    for i in 0..n {
        assert!((reference[i] - got[i]).abs() <= 1e-5, "row {i}");
    }
}

#[test]
fn sampled_path_is_deterministic_zero_mean_and_orders_hubs_above_isolates() {
    let n_cluster = 200;
    let n_isolated = 40;
    let n = n_cluster + n_isolated;
    let mut rng = KotlinRandom::new(11);
    let mut flat = vec![0f32; n * DIM];
    for i in 0..n_cluster {
        let base = i * DIM;
        flat[base] = 1.0;
        for d in 1..DIM {
            flat[base + d] = (rng.next_float() - 0.5) * 0.05;
        }
        normalize_row(&mut flat, base);
    }
    for i in 0..n_isolated {
        let base = (n_cluster + i) * DIM;
        flat[base + 1 + i] = 1.0;
    }
    let a = compute_hub_penalty_matrix(&flat, n, 64).unwrap();
    let b = compute_hub_penalty_matrix(&flat, n, 64).unwrap();
    assert_eq!(
        a.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
        b.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
        "seeded sample must be deterministic"
    );
    let mut mean = 0f32;
    for x in &a {
        mean += x;
    }
    assert!(
        (mean / n as f32).abs() <= 1e-4,
        "zero-mean is part of the contract"
    );
    let worst_cluster = a[..n_cluster].iter().copied().fold(f32::INFINITY, f32::min);
    let best_isolated = a[n_cluster..]
        .iter()
        .copied()
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(
        worst_cluster > best_isolated,
        "every cluster row ({worst_cluster}) must out-hub every isolated row ({best_isolated})"
    );
}

#[test]
fn single_track_library_gets_zero_penalty() {
    let flat = random_unit_rows(1, 3);
    let got = compute_hub_penalty_matrix(&flat, 1, 1024).unwrap();
    assert_eq!(got[0], 0.0);
}

#[test]
fn a_wrongly_sized_matrix_is_refused() {
    assert!(compute_hub_penalty_matrix(&[0.0; 10], 1, 1024).is_none());
}

struct Unavailable(AtomicUsize);

impl BatchDotProducts for Unavailable {
    fn compute(
        &self,
        _: &[f32],
        _: usize,
        _: &[f32],
        _: usize,
        _: &[usize],
        _: usize,
        _: &mut [f32],
    ) -> bool {
        self.0.fetch_add(1, Ordering::SeqCst);
        false
    }
}

#[test]
fn an_unavailable_platform_kernel_preserves_portable_scores_and_skipped_rows() {
    let unavailable = Arc::new(Unavailable(AtomicUsize::new(0)));
    let mut audio = vec![0f32; AUDIO_DIM];
    audio[0] = 1.0;
    let track = SmartTrack::new("seed", &audio);
    let snapshot = SmartSnapshot::build_with::<()>(
        &[track],
        BuildOptions {
            kernel: unavailable.clone(),
            ..BuildOptions::default()
        },
    )
    .unwrap();
    let n = 4_101;
    let dim = 17;
    let matrix: Vec<f32> = (0..n * dim)
        .map(|i| ((i % 37) as i32 - 18) as f32 / 37.0)
        .collect();
    let query: Vec<f32> = (0..dim + 3)
        .map(|i| ((i % 11) as i32 - 5) as f32 / 11.0)
        .collect();
    let rows: Vec<usize> = (0..n).map(|i| n - i - 1).collect();
    let mut expected = vec![-1234.5f32; n];
    let mut actual = expected.clone();
    assert!(batch_dots(
        &matrix,
        dim,
        &query,
        3,
        &rows,
        4_096,
        &mut expected
    ));
    snapshot.batch_dots(&matrix, dim, &query, 3, &rows, 4_096, &mut actual);
    assert_eq!(1, unavailable.0.load(Ordering::SeqCst));
    assert_eq!(bits(&expected), bits(&actual));
    // Small batches bypass the platform call but keep the same output contract.
    batch_dots(&matrix, dim, &query, 3, &rows, 9, &mut expected);
    snapshot.batch_dots(&matrix, dim, &query, 3, &rows, 9, &mut actual);
    assert_eq!(1, unavailable.0.load(Ordering::SeqCst));
    assert_eq!(bits(&expected), bits(&actual));
}

#[test]
fn batch_dots_refuses_rows_out_of_range_and_leaves_out_untouched() {
    let matrix = vec![1f32; 8];
    let query = vec![1f32; 4];
    let mut out = vec![7f32; 3];
    assert!(!batch_dots(&matrix, 4, &query, 0, &[0, 2], 2, &mut out));
    assert!(!batch_dots(&matrix, 4, &query, 1, &[0], 1, &mut out));
    assert_eq!(out, [7.0, 7.0, 7.0]);
    assert!(batch_dots(&matrix, 4, &query, 0, &[1, 0], 2, &mut out));
    assert_eq!(out, [4.0, 4.0, 7.0]);
}

fn bits(v: &[f32]) -> Vec<u32> {
    v.iter().map(|x| x.to_bits()).collect()
}
