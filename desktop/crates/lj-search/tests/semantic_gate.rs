// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `SemanticGateTest.kt` (composeApp commonTest).

use lj_search::gate::{gate, TOP_K};
use lj_search::ScoredTrack;

fn scores(values: &[f32]) -> Vec<ScoredTrack> {
    let mut out: Vec<ScoredTrack> = values
        .iter()
        .enumerate()
        .map(|(i, &v)| ScoredTrack {
            id: format!("t{i}"),
            score: v,
        })
        .collect();
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    out
}

#[test]
fn tight_cluster_fires() {
    let values: Vec<f32> = (0..160)
        .map(|i| match i {
            7 => 0.80,
            i if i < 50 => 0.50,
            i if i < 150 => 0.10,
            _ => 0.0,
        })
        .collect();
    let ranked = scores(&values);
    let result = gate(&ranked, |_| true);
    assert_eq!(result.len(), TOP_K);
    assert_eq!(result[0].score, 0.80);
}

#[test]
fn diffuse_blob_gated_by_margin() {
    let values: Vec<f32> = (0..160).map(|i| if i == 0 { 0.60 } else { 0.50 }).collect();
    assert!(gate(&scores(&values), |_| true).is_empty());
}

#[test]
fn weak_top1_gated_by_threshold() {
    let values: Vec<f32> = (0..160).map(|i| if i == 0 { 0.40 } else { 0.02 }).collect();
    assert!(gate(&scores(&values), |_| true).is_empty());
}

#[test]
fn too_few_rows_declines() {
    let values: Vec<f32> = (0..100).map(|i| if i == 0 { 0.90 } else { 0.01 }).collect();
    assert!(gate(&scores(&values), |_| true).is_empty());
}
