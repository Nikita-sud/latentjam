// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `SemanticZ` (SemanticZ.kt): pool-relative z-scores of a semantic space's cosines, the live parts
//! (`poolZ` over snapshot rows and `combine`). `directionZ` and the matrix overload of `poolZ` are
//! not ported: nothing in the app calls them.

use super::centred::CentredRows;
use crate::kt::{coerce_at_least_f32 as coerce_at_least, coerce_in_f32 as coerce_in};

/// `SemanticZ.Z_CLIP`: symmetric clip.
pub const Z_CLIP: f32 = 3.0;
/// `SemanticZ.STD_FLOOR`: floor on the pool's spread.
pub const STD_FLOOR: f32 = 0.05;
/// `SemanticZ.MIN_VALID`: pool members with a vector needed for usable statistics.
pub const MIN_VALID: usize = 10;

/// `SemanticZ.poolZ(rows, refRow, poolRows)`: z-scores of `cos(ref, candidate)` over the pool, NaN
/// where the candidate has no vector; `None` without the space, when the reference has no vector,
/// or when fewer than [`MIN_VALID`] candidates have one. Pool rows out of range count as without.
pub fn pool_z(rows: Option<&CentredRows>, ref_row: usize, pool_rows: &[usize]) -> Option<Vec<f32>> {
    let rows = rows?;
    let has = rows.has()?;
    if ref_row >= has.len() || !has[ref_row] {
        return None;
    }
    let n = pool_rows.len();
    let mut sims = vec![0f32; n];
    let mut valid = vec![false; n];
    let mut valid_count = 0usize;
    for k in 0..n {
        let row = pool_rows[k];
        if row >= has.len() || !has[row] {
            continue;
        }
        sims[k] = rows.dot(ref_row, row);
        valid[k] = true;
        valid_count += 1;
    }
    if valid_count < MIN_VALID {
        return None;
    }
    let mut mean = 0f64;
    for k in 0..n {
        if valid[k] {
            mean += f64::from(sims[k]);
        }
    }
    mean /= valid_count as f64;
    let mut var_sum = 0f64;
    for k in 0..n {
        if valid[k] {
            let d = f64::from(sims[k]) - mean;
            var_sum += d * d;
        }
    }
    let std = coerce_at_least((var_sum / valid_count as f64).sqrt() as f32, STD_FLOOR);
    let mean_f = mean as f32;
    Some(
        (0..n)
            .map(|k| {
                if valid[k] {
                    coerce_in((sims[k] - mean_f) / std, -Z_CLIP, Z_CLIP)
                } else {
                    f32::NAN
                }
            })
            .collect(),
    )
}

/// `SemanticZ.combine(zA, zB, size)`: the mean of the two where both are known, the known one,
/// else 0.
pub fn combine(z_a: Option<&[f32]>, z_b: Option<&[f32]>, size: usize) -> Vec<f32> {
    (0..size)
        .map(|k| {
            let a = z_a.and_then(|z| z.get(k).copied()).filter(|v| !v.is_nan());
            let b = z_b.and_then(|z| z.get(k).copied()).filter(|v| !v.is_nan());
            match (a, b) {
                (Some(a), Some(b)) => (a + b) / 2.0,
                (Some(a), None) => a,
                (None, Some(b)) => b,
                (None, None) => 0.0,
            }
        })
        .collect()
}
