// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Batched dot products (`batchDots` and `BatchDotProducts`, SmartSnapshot.kt:685-745).
//!
//! Every sum starts at `+0.0` and adds `row[d] * query[offset + d]` for `d` ascending, each product
//! and each addition rounded on its own (no fused multiply-add). Four rows go side by side, as in
//! the Kotlin, but their sums never mix, so each is the float a loop over one row gives.
//!
//! The phone's JNI kernel (`core/ort-ops/src/main/cpp/ljdots.cc`, built with `-ffp-contract=off`
//! and `#pragma clang fp contract(off)`) keeps the same order: NEON lanes hold eight independent
//! rows, each lane adds `vmulq_n_f32` products to its own accumulator from `+0.0` in ascending `d`,
//! and the ragged tail continues the same scalar sum. So its floats equal the portable ones (on
//! AArch64, where NEON arithmetic follows the FPCR, which Android leaves in IEEE mode).

/// `BatchDotProducts`: an optional platform kernel for [`batch_dots`]. `false` leaves `out` untouched
/// and asks for the portable implementation. A kernel must give the portable floats bit for bit.
pub trait BatchDotProducts: Send + Sync {
    /// `out[rows[i]] = Σ matrix[rows[i] · dim + d] · query[offset + d]` for the first `count` rows.
    #[allow(clippy::too_many_arguments)]
    fn compute(
        &self,
        matrix: &[f32],
        dim: usize,
        query: &[f32],
        offset: usize,
        rows: &[usize],
        count: usize,
        out: &mut [f32],
    ) -> bool;
}

/// `BatchDotProducts.Portable`: [`batch_dots`], always available.
#[derive(Debug, Clone, Copy, Default)]
pub struct Portable;

impl BatchDotProducts for Portable {
    fn compute(
        &self,
        matrix: &[f32],
        dim: usize,
        query: &[f32],
        offset: usize,
        rows: &[usize],
        count: usize,
        out: &mut [f32],
    ) -> bool {
        batch_dots(matrix, dim, query, offset, rows, count, out)
    }
}

/// Whether a [`batch_dots`] call stays inside its slices.
pub(crate) fn batch_fits(
    matrix: &[f32],
    dim: usize,
    query: &[f32],
    offset: usize,
    rows: &[usize],
    count: usize,
    out: &[f32],
) -> bool {
    if count > rows.len() || offset.checked_add(dim).is_none_or(|end| end > query.len()) {
        return false;
    }
    rows[..count].iter().all(|&r| {
        r < out.len()
            && r.checked_mul(dim)
                .and_then(|base| base.checked_add(dim))
                .is_some_and(|end| end <= matrix.len())
    })
}

/// `batchDots` (SmartSnapshot.kt:691): `out[rows[i]] = Σ matrix[rows[i] · dim + d] · query[offset + d]`,
/// `d` ascending, for the first `count` of `rows`, four rows at a time with one accumulator each.
///
/// Answers `false` and leaves `out` untouched when a row, the query or `out` is out of range (the
/// Kotlin throws there).
pub fn batch_dots(
    matrix: &[f32],
    dim: usize,
    query: &[f32],
    offset: usize,
    rows: &[usize],
    count: usize,
    out: &mut [f32],
) -> bool {
    if !batch_fits(matrix, dim, query, offset, rows, count, out) {
        return false;
    }
    let q = &query[offset..offset + dim];
    let mut index = 0;
    while index + 4 <= count {
        let r0 = &matrix[rows[index] * dim..rows[index] * dim + dim];
        let r1 = &matrix[rows[index + 1] * dim..rows[index + 1] * dim + dim];
        let r2 = &matrix[rows[index + 2] * dim..rows[index + 2] * dim + dim];
        let r3 = &matrix[rows[index + 3] * dim..rows[index + 3] * dim + dim];
        let mut dot0 = 0f32;
        let mut dot1 = 0f32;
        let mut dot2 = 0f32;
        let mut dot3 = 0f32;
        for d in 0..dim {
            let qd = q[d];
            dot0 += r0[d] * qd;
            dot1 += r1[d] * qd;
            dot2 += r2[d] * qd;
            dot3 += r3[d] * qd;
        }
        out[rows[index]] = dot0;
        out[rows[index + 1]] = dot1;
        out[rows[index + 2]] = dot2;
        out[rows[index + 3]] = dot3;
        index += 4;
    }
    while index < count {
        let row = &matrix[rows[index] * dim..rows[index] * dim + dim];
        let mut dot = 0f32;
        for d in 0..dim {
            dot += row[d] * q[d];
        }
        out[rows[index]] = dot;
        index += 1;
    }
    true
}
