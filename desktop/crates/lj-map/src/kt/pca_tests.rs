// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `PcaTest.kt` (`core/smart/src/commonTest/.../cluster`), test for test.

use super::super::library_layout;
use super::super::sampled_tsne;
use super::super::test_support::with_control;
use super::*;

fn center(rows: &mut [f32], n: usize, dim: usize) {
    for d in 0..dim {
        let mut mean = 0.0f32;
        for i in 0..n {
            mean += rows[i * dim + d];
        }
        mean /= n as f32;
        for i in 0..n {
            rows[i * dim + d] -= mean;
        }
    }
}

fn distance(rows: &[f32], i: usize, j: usize, dim: usize) -> f32 {
    let mut sum = 0.0f32;
    for d in 0..dim {
        let delta = rows[i * dim + d] - rows[j * dim + d];
        sum += delta * delta;
    }
    sum.sqrt()
}

#[test]
fn reduce_preserves_distances_for_data_on_a_low_rank_plane() {
    let n = 40;
    let dim = 5;
    let mut rows = vec![0.0f32; n * dim];
    for i in 0..n {
        let a = (i % 8) as f32 - 3.5;
        let b = (i / 8) as f32 - 2.0;
        rows[i * dim] = a;
        rows[i * dim + 1] = b;
        rows[i * dim + 2] = a + b;
        rows[i * dim + 3] = a - b;
        rows[i * dim + 4] = 0.0;
    }
    center(&mut rows, n, dim);
    let reduced = reduce(&rows, n, dim, 2, 7, &mut || true);
    assert_eq!(n * 2, reduced.len());
    let mut worst = 0.0f32;
    for i in 0..n {
        for j in i + 1..n {
            worst = worst.max((distance(&rows, i, j, dim) - distance(&reduced, i, j, 2)).abs());
        }
    }
    assert!(worst < 1e-2, "worst pairwise distance error was {worst}");
}

#[test]
fn reduce_is_deterministic_for_a_fixed_seed() {
    let n = 30;
    let dim = 12;
    let mut rows: Vec<f32> = (0..n * dim)
        .map(|i| ((i * 37) % 23) as f32 - 11.0)
        .collect();
    center(&mut rows, n, dim);
    let a = reduce(&rows, n, dim, 4, 3, &mut || true);
    let b = reduce(&rows, n, dim, 4, 3, &mut || true);
    assert_eq!(a, b);
}

#[test]
fn reduce_stops_iterating_once_is_active_turns_false() {
    let n = 20;
    let dim = 8;
    let mut rows: Vec<f32> = (0..n * dim).map(|i| ((i * 5) % 11) as f32 - 5.0).collect();
    center(&mut rows, n, dim);
    let mut calls = 0;
    reduce(&rows, n, dim, 3, 1, &mut || {
        calls += 1;
        calls <= 1
    });
    assert_eq!(2, calls);
}

#[test]
fn streamed_reduction_is_bit_identical_to_the_held_matrix() {
    let n = 300;
    let dim = 64;
    let mut state: i64 = 12345;
    let rows: Vec<f32> = (0..n * dim)
        .map(|i| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (((state as u64 >> 33) as i32 % 1000) as f32 / 1000.0)
                * if i % 3 == 0 { 0.0 } else { 1.0 }
        })
        .collect();
    let held = library_layout::reduce_for_embedding(&mut rows.clone(), n, dim);
    let mut source =
        |row: usize, out: &mut [f32]| out[..dim].copy_from_slice(&rows[row * dim..(row + 1) * dim]);
    let streamed = with_control(|control| {
        sampled_tsne::reduce(
            &mut source,
            n,
            dim,
            None,
            library_layout::COMPONENTS,
            0x1A_7E27,
            None,
            control,
        )
    })
    .unwrap();
    let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&held), bits(&streamed));
}
