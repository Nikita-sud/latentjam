// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `TsneTest.kt` and `TsnePackedTest.kt` (`core/smart/src/commonTest/.../cluster`), test for test.

use super::*;

fn embed_plain(rows: &[f32], n: usize, dim: usize, seed: i32) -> Vec<f32> {
    embed(rows, n, dim, seed, None, &mut || true)
}

fn point_distance(out: &[f32], i: usize, j: usize) -> f32 {
    let dx = out[i * 2] - out[j * 2];
    let dy = out[i * 2 + 1] - out[j * 2 + 1];
    (dx * dx + dy * dy).sqrt()
}

fn mean_distance(out: &[f32], pair: impl Fn(usize, usize) -> bool) -> f32 {
    let mut sum = 0.0f32;
    let mut count = 0;
    let n = out.len() / 2;
    for i in 0..n {
        for j in i + 1..n {
            if !pair(i, j) {
                continue;
            }
            sum += point_distance(out, i, j);
            count += 1;
        }
    }
    if count == 0 {
        0.0
    } else {
        sum / count as f32
    }
}

fn drift(a: &[f32], b: &[f32]) -> f32 {
    let mut sum = 0.0f32;
    for i in 0..a.len() {
        let delta = a[i] - b[i];
        sum += delta * delta;
    }
    sum.sqrt()
}

#[test]
#[should_panic(expected = "rows.size was 10, expected n * dim = 16")]
fn embed_rejects_a_rows_array_that_does_not_match_n_times_dim() {
    embed_plain(&[0.0; 10], 4, 4, 1);
}

#[test]
fn embed_separates_three_planted_clusters() {
    let per_cluster = 30;
    let dim = 8;
    let n = per_cluster * 3;
    let mut rows = vec![0.0f32; n * dim];
    let mut state: i64 = 99;
    let mut noise = || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((state as u64 >> 33) as f32 / (1i64 << 31) as f32) - 0.5
    };
    for c in 0..3 {
        for i in 0..per_cluster {
            let row = c * per_cluster + i;
            for d in 0..dim {
                rows[row * dim + d] = (if d == c { 6.0 } else { 0.0 }) + noise() * 0.4;
            }
        }
    }
    let out = embed_plain(&rows, n, dim, 5);
    assert_eq!(n * 2, out.len());
    let within = mean_distance(&out, |a, b| a / per_cluster == b / per_cluster);
    let between = mean_distance(&out, |a, b| a / per_cluster != b / per_cluster);
    assert!(
        between > within * 2.0,
        "clusters did not separate: within={within} between={between}"
    );
}

fn stranded_point_ratio(rows: &[f32], n: usize, dim: usize, seed: i32) -> f32 {
    let out = embed_plain(rows, n, dim, seed);
    let mut cx = 0.0f32;
    let mut cy = 0.0f32;
    for i in 1..n {
        cx += out[i * 2];
        cy += out[i * 2 + 1];
    }
    cx /= (n - 1) as f32;
    cy /= (n - 1) as f32;
    let mut mean_radius = 0.0f32;
    for i in 1..n {
        let dx = out[i * 2] - cx;
        let dy = out[i * 2 + 1] - cy;
        mean_radius += (dx * dx + dy * dy).sqrt();
    }
    mean_radius /= (n - 1) as f32;
    let dx0 = out[0] - cx;
    let dy0 = out[1] - cy;
    (dx0 * dx0 + dy0 * dy0).sqrt() / mean_radius
}

#[test]
fn embed_does_not_strand_a_point_whose_perplexity_search_converges_on_step_0() {
    let dim = 20;
    let n = dim + 1;
    let scale = 3.0f32;
    let mut rows = vec![0.0f32; n * dim];
    for i in 1..n {
        rows[i * dim + (i - 1)] = scale;
    }
    let seeds = [
        1, 3, 5, 7, 9, 11, 13, 17, 19, 23, 29, 31, 101, 2025, 31337, 99991,
    ];
    let mut ratio_sum = 0.0f32;
    for seed in seeds {
        ratio_sum += stranded_point_ratio(&rows, n, dim, seed);
    }
    let mean_ratio = ratio_sum / seeds.len() as f32;
    assert!(mean_ratio < 1.3, "meanRatio={mean_ratio}");
}

#[test]
fn embed_stops_iterating_once_is_active_turns_false() {
    let n = 30;
    let dim = 4;
    let rows: Vec<f32> = (0..n * dim).map(|i| ((i * 13) % 7) as f32).collect();
    let mut calls = 0;
    let abort_after = 5;
    embed(&rows, n, dim, 3, None, &mut || {
        calls += 1;
        calls <= abort_after
    });
    assert_eq!(abort_after + 2, calls);
}

#[test]
fn embed_consults_is_active_before_affinities_does_any_quadratic_work() {
    let n = 200;
    let dim = 4;
    let rows: Vec<f32> = (0..n * dim).map(|i| ((i * 13) % 7) as f32).collect();
    let mut calls = 0;
    let out = embed(&rows, n, dim, 1, None, &mut || {
        calls += 1;
        false
    });
    assert_eq!(2, calls);
    assert_eq!(n * 2, out.len());
    assert!(out.iter().all(|v| v.is_finite()));
}

#[test]
fn embed_also_aborts_mid_affinities_from_the_perplexity_search_loop() {
    let n = 60;
    let dim = 4;
    let rows: Vec<f32> = (0..n * dim).map(|i| ((i * 13) % 7) as f32).collect();
    let mut calls = 0;
    let abort_after = 1;
    embed(&rows, n, dim, 1, None, &mut || {
        calls += 1;
        calls <= abort_after
    });
    assert_eq!(abort_after + 2, calls);
}

#[test]
fn embed_returns_a_well_formed_but_under_converged_result_when_aborted_immediately() {
    let n = 12;
    let dim = 4;
    let rows: Vec<f32> = (0..n * dim).map(|i| ((i * 3) % 9) as f32 - 4.0).collect();
    let out = embed(&rows, n, dim, 1, None, &mut || false);
    assert_eq!(n * 2, out.len());
    assert!(out.iter().all(|v| v.is_finite()));
}

#[test]
fn embed_is_deterministic_for_a_fixed_seed() {
    let n = 40;
    let dim = 6;
    let rows: Vec<f32> = (0..n * dim).map(|i| ((i * 17) % 13) as f32 - 6.0).collect();
    let a = embed_plain(&rows, n, dim, 2);
    let b = embed_plain(&rows, n, dim, 2);
    let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&a), bits(&b));
}

#[test]
fn embed_started_from_a_layout_stays_nearer_it_than_a_cold_run() {
    let n = 90;
    let dim = 6;
    let rows: Vec<f32> = (0..n * dim).map(|i| ((i * 29) % 19) as f32 - 9.0).collect();
    let reference = embed_plain(&rows, n, dim, 1);
    let warm = embed(&rows, n, dim, 8, Some(&reference), &mut || true);
    let cold = embed_plain(&rows, n, dim, 8);
    assert!(drift(&warm, &reference) < drift(&cold, &reference));
}

#[test]
fn embed_uses_the_real_data_instead_of_collapsing_to_uniform_affinities_at_small_n() {
    let dim = 6;
    let n = 12;
    let mut rows = vec![0.0f32; n * dim];
    rows[dim] = 0.02;
    rows[2 * dim] = 4.0;
    rows[3 * dim] = -4.0;
    for i in 4..n {
        rows[i * dim + 1 + (i - 4) % 4] = if i % 2 == 0 { 1.0 } else { -1.0 };
    }
    let out = embed_plain(&rows, n, dim, 11);
    let close = point_distance(&out, 0, 1);
    let far = point_distance(&out, 2, 3);
    assert!(close < far, "close={close} far={far}");
}

// ------------------------------------------------------------------ TsnePackedTest.kt

fn packed_rows(n: usize, dim: usize) -> Vec<f32> {
    (0..n * dim)
        .map(|i| ((i * 19) % 23) as f32 / 23.0)
        .collect()
}

#[test]
fn aborted_affinities_discard_partial_rows_without_another_matrix_allocation() {
    let n = 73;
    let dim = 7;
    let rows = packed_rows(n, dim);
    for abort_after in [0, 1, n / 2, n - 1] {
        let mut calls = 0;
        let packed = affinities(&rows, n, dim, &mut || {
            calls += 1;
            calls - 1 < abort_after
        });
        assert_eq!(vec![0.0f32; n * (n - 1) / 2], packed);
        assert_eq!(abort_after + 1, calls);
    }
}

#[test]
fn packed_affinities_equal_a_separate_dense_conditional_calculation() {
    for n in [3usize, 12, 21, 73] {
        let dim = 7;
        let rows = packed_rows(n, dim);
        let mut conditional = vec![0.0f32; n * n];
        for i in 0..n {
            let distances: Vec<f32> = (0..n)
                .map(|j| {
                    let mut distance = 0.0f32;
                    for d in 0..dim {
                        let delta = rows[i * dim + d] - rows[j * dim + d];
                        distance += delta * delta;
                    }
                    distance
                })
                .collect();
            let mut beta = 1.0f32;
            let mut low = 0.0f32;
            let mut high = f32::MAX;
            let target = ln_f32(20.0f32.min(2.0f32.max((n - 1) as f32 / 3.0)));
            for _ in 0..60 {
                let mut sum = 0.0f32;
                let mut weighted = 0.0f32;
                for j in 0..n {
                    if j == i {
                        continue;
                    }
                    let probability = exp_f32(-distances[j] * beta);
                    conditional[i * n + j] = probability;
                    sum += probability;
                    weighted += distances[j] * probability;
                }
                sum = at_least(sum, 1e-12);
                let error = ln_f32(sum) + beta * weighted / sum - target;
                for j in 0..n {
                    conditional[i * n + j] /= sum;
                }
                if error > 0.0 {
                    low = beta;
                    beta = if high == f32::MAX {
                        beta * 2.0
                    } else {
                        (beta + high) / 2.0
                    };
                } else {
                    high = beta;
                    beta = (beta + low) / 2.0;
                }
                if error > -1e-5 && error < 1e-5 {
                    break;
                }
            }
        }
        let packed = affinities(&rows, n, dim, &mut || true);
        assert_eq!(n * (n - 1) / 2, packed.len());
        let mut pair = 0;
        for i in 0..n {
            for j in i + 1..n {
                let expected = at_least(
                    (conditional[i * n + j] + conditional[j * n + i]) / (2.0 * n as f32),
                    1e-12,
                );
                assert_eq!(
                    expected.to_bits(),
                    packed[pair].to_bits(),
                    "n={n} pair=({i},{j})"
                );
                pair += 1;
            }
        }
    }
}

#[test]
fn one_force_per_pair_preserves_dense_gradient_including_accumulation_order() {
    let n = 73;
    let y: Vec<f32> = (0..n * 2).map(|i| ((i * 37) % 31) as f32 - 15.0).collect();
    let mut dense_p = vec![0.0f32; n * n];
    let mut dense_q = vec![0.0f32; n * n];
    let mut packed_p = vec![0.0f32; n * (n - 1) / 2];
    let mut packed_q = vec![0.0f32; packed_p.len()];
    let mut pair = 0;
    let mut sum = 0.0f32;
    for i in 0..n {
        for j in i + 1..n {
            let dx = y[i * 2] - y[j * 2];
            let dy = y[i * 2 + 1] - y[j * 2 + 1];
            let q = 1.0 / (1.0 + dx * dx + dy * dy);
            let p = ((pair * 17) % 41 + 1) as f32 / (n * n) as f32;
            dense_p[i * n + j] = p;
            dense_p[j * n + i] = p;
            dense_q[i * n + j] = q;
            dense_q[j * n + i] = q;
            packed_p[pair] = p;
            packed_q[pair] = q;
            pair += 1;
            sum += 2.0 * q;
        }
    }
    for scale in [1.0f32, 12.0] {
        let mut expected = vec![0.0f32; n * 2];
        for i in 0..n {
            for j in 0..n {
                if i == j {
                    continue;
                }
                let q = dense_q[i * n + j];
                let force = (scale * dense_p[i * n + j] - q / sum) * q;
                expected[i * 2] += 4.0 * force * (y[i * 2] - y[j * 2]);
                expected[i * 2 + 1] += 4.0 * force * (y[i * 2 + 1] - y[j * 2 + 1]);
            }
        }
        let mut actual = vec![99.0f32; n * 2];
        gradient(&y, n, &packed_p, &packed_q, sum, scale, &mut actual);
        let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&expected), bits(&actual), "exaggeration={scale}");
    }
}

/// The normalizer as the Kotlin adds it up: every pair in row order.
fn plain_sum(xs: &[f32], ys: &[f32]) -> f32 {
    let mut sum = 0.0f32;
    for i in 0..xs.len() {
        for j in i + 1..xs.len() {
            let dx = xs[i] - xs[j];
            let dy = ys[i] - ys[j];
            sum += 2.0 * (1.0 / (1.0 + dx * dx + dy * dy));
        }
    }
    sum
}

#[test]
fn the_normalizer_added_up_by_rows_has_the_running_sums_bits() {
    let mut random = XorShift::new(7);
    for n in [3usize, 16, 17, 18, 60, 333, 700] {
        for spread in [0.0f32, 1e-3, 0.3, 1.0, 9.0, 80.0, 4e3, 1e20, f32::NAN] {
            let mut points = |grid: bool| -> Vec<f32> {
                (0..n)
                    .map(|_| {
                        let v = random.next() * spread;
                        // Whole steps make terms that lie exactly halfway far more often.
                        if grid {
                            (v * 4.0).round() / 4.0
                        } else {
                            v
                        }
                    })
                    .collect()
            };
            for grid in [false, true] {
                let mut frame = Frame {
                    x: points(grid),
                    y: points(grid),
                    tops: vec![0.0; n],
                    inv_sum: 0.0,
                    scale: 1.0,
                };
                let expected = plain_sum(&frame.x, &frame.y);
                // The first pass finds each row's power of two, the second is given it.
                for pass in 0..2 {
                    let mut sum = 0.0f32;
                    for i in 0..n {
                        let rounded = rounded_row(&frame, i, frame.tops[i]);
                        sum = add_row(&mut frame, i, rounded, sum);
                    }
                    assert!(
                        sum.to_bits() == expected.to_bits() || (sum.is_nan() && expected.is_nan()),
                        "n={n} spread={spread} grid={grid} pass={pass}: {sum} for {expected}"
                    );
                }
            }
        }
    }
}
