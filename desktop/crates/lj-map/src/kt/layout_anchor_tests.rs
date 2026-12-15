// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `LayoutAnchorTest.kt` (`core/smart/src/commonTest/.../cluster`), test for test.

use super::*;

fn rmse(a: &[f32], b: &[f32]) -> f32 {
    let mut sum = 0.0f32;
    for i in 0..a.len() {
        let delta = a[i] - b[i];
        sum += delta * delta;
    }
    (sum / a.len() as f32).sqrt()
}

fn distance(points: &[f32], i: usize, j: usize) -> f32 {
    let dx = points[i * 2] - points[j * 2];
    let dy = points[i * 2 + 1] - points[j * 2 + 1];
    (dx * dx + dy * dy).sqrt()
}

fn rotate(points: &[f32], angle: f32, mirror: bool) -> Vec<f32> {
    let mut out = vec![0.0f32; points.len()];
    for i in 0..points.len() / 2 {
        let x = if mirror {
            -points[i * 2]
        } else {
            points[i * 2]
        };
        let y = points[i * 2 + 1];
        out[i * 2] = x * angle.cos() - y * angle.sin();
        out[i * 2 + 1] = x * angle.sin() + y * angle.cos();
    }
    out
}

#[test]
fn align_undoes_a_rotation() {
    let n = 25;
    let reference: Vec<f32> = (0..n * 2).map(|i| ((i * 13) % 17) as f32 - 8.0).collect();
    let aligned = align(&rotate(&reference, 0.698, false), &reference, n);
    assert!(rmse(&aligned, &reference) < 1e-3);
}

#[test]
fn align_undoes_a_reflection() {
    let n = 25;
    let reference: Vec<f32> = (0..n * 2).map(|i| ((i * 7) % 11) as f32 - 5.0).collect();
    let aligned = align(&rotate(&reference, 0.0, true), &reference, n);
    assert!(rmse(&aligned, &reference) < 1e-3);
}

#[test]
fn align_undoes_a_reflection_composed_with_a_rotation() {
    let n = 25;
    let reference: Vec<f32> = (0..n * 2).map(|i| ((i * 13) % 17) as f32 - 8.0).collect();
    let aligned = align(&rotate(&reference, 0.4, true), &reference, n);
    assert!(rmse(&aligned, &reference) < 1e-3);
}

#[test]
fn align_preserves_candidates_own_shape_so_it_cannot_be_a_copy_of_reference() {
    let n = 12;
    let reference: Vec<f32> = (0..n * 2).map(|i| ((i * 7) % 11) as f32 - 5.0).collect();
    let jitter = [
        0.3f32, -0.2, -0.5, 0.4, 0.1, 0.6, -0.3, -0.1, 0.2, -0.4, 0.5, 0.0, -0.2, 0.3, 0.4, -0.5,
        -0.1, 0.2, 0.3, -0.3, -0.4, 0.1, 0.2, -0.2,
    ];
    let candidate: Vec<f32> = (0..n * 2).map(|i| reference[i] + jitter[i]).collect();
    let aligned = align(&candidate, &reference, n);
    let mut saw_difference = false;
    for i in 0..n {
        for j in i + 1..n {
            let expected = distance(&candidate, i, j);
            assert!((distance(&aligned, i, j) - expected).abs() < 1e-3);
            if (expected - distance(&reference, i, j)).abs() > 1e-3 {
                saw_difference = true;
            }
        }
    }
    assert!(saw_difference);
}

#[test]
fn align_returns_a_defensive_copy_of_candidate_when_n_is_less_than_2() {
    // A Vec is always a copy: the Kotlin's `assertNotSame` holds by construction.
    let one = align(&[3.0, 4.0], &[9.0, -2.0], 1);
    assert_eq!(vec![3.0, 4.0], one);
    assert!(align(&[], &[], 0).is_empty());
}

#[test]
fn align_returns_a_copy_of_candidate_when_the_candidate_cloud_is_collapsed_to_a_point() {
    let n = 5;
    let candidate: Vec<f32> = (0..n * 2)
        .map(|i| if i % 2 == 0 { 2.0 } else { 3.0 })
        .collect();
    let reference: Vec<f32> = (0..n * 2).map(|i| ((i * 7) % 11) as f32 - 5.0).collect();
    let aligned = align(&candidate, &reference, n);
    assert_eq!(candidate, aligned);
    assert!(aligned.iter().all(|v| !v.is_nan()));
}

#[test]
fn align_returns_a_copy_of_candidate_when_the_reference_cloud_is_collapsed_to_a_point() {
    let n = 5;
    let candidate: Vec<f32> = (0..n * 2).map(|i| ((i * 7) % 11) as f32 - 5.0).collect();
    let reference: Vec<f32> = (0..n * 2)
        .map(|i| if i % 2 == 0 { -1.0 } else { 4.0 })
        .collect();
    let aligned = align(&candidate, &reference, n);
    assert_eq!(candidate, aligned);
    assert!(aligned.iter().all(|v| !v.is_nan()));
}
