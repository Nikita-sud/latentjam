// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `CentredRows` (CentredRows.kt): a centred, renormalised space of the snapshot, read row by row.
//!
//! Every value is the float the dense centred matrix held: [`CentredRows::recomputed`] repeats the
//! build's own operations per element (`(raw − mean) × rowScale`, in that order),
//! [`CentredRows::indexed`] keeps one row per distinct vector, and every sum runs over `d` ascending.
//! A row without a vector reads as zeros.

#![allow(clippy::needless_range_loop)]

use std::sync::Arc;

use super::kernel::{batch_dots, BatchDotProducts};
use super::rows::ScaledRows;

/// `CentredRows.BLOCK`: rows centred per kernel call.
pub const BLOCK: usize = 256;

/// `CentredRows.KERNEL_MIN_ROWS`: the platform kernel is asked from this many rows.
pub const KERNEL_MIN_ROWS: usize = 2_048;

#[derive(Debug, Clone)]
enum Kind {
    /// `MatrixCentredRows`: a dense matrix.
    Matrix(Vec<f32>),
    /// `RecomputedCentredRows`: `(raw[r][d] − mean[d]) × scales[r]`.
    Recomputed {
        raw: Arc<ScaledRows>,
        mean: Vec<f32>,
        scales: Vec<f32>,
    },
    /// `IndexedCentredRows`: distinct rows (flat) and the stored row of each row (`None`: absent).
    Indexed {
        store: Vec<f32>,
        index: Vec<Option<usize>>,
    },
}

/// `CentredRows`: `size` rows of `dim` floats, `has` false for rows without a vector.
#[derive(Debug, Clone)]
pub struct CentredRows {
    size: usize,
    dim: usize,
    has: Option<Vec<bool>>,
    kind: Kind,
}

impl CentredRows {
    /// `MatrixCentredRows(matrix, dim, has)`: `matrix.len() / dim` rows.
    pub fn matrix(matrix: Vec<f32>, dim: usize, has: Option<Vec<bool>>) -> CentredRows {
        let size = matrix.len().checked_div(dim).unwrap_or(0);
        CentredRows {
            size,
            dim,
            has,
            kind: Kind::Matrix(matrix),
        }
    }

    /// `RecomputedCentredRows(raw, mean, scales, has)`.
    pub fn recomputed(
        raw: Arc<ScaledRows>,
        mean: Vec<f32>,
        scales: Vec<f32>,
        has: Option<Vec<bool>>,
    ) -> CentredRows {
        CentredRows {
            size: raw.size(),
            dim: raw.dim(),
            has,
            kind: Kind::Recomputed { raw, mean, scales },
        }
    }

    /// `IndexedCentredRows(store, dim, index, has)`: `store` holds the distinct rows end to end.
    pub fn indexed(
        store: Vec<f32>,
        dim: usize,
        index: Vec<Option<usize>>,
        has: Vec<bool>,
    ) -> CentredRows {
        CentredRows {
            size: index.len(),
            dim,
            has: Some(has),
            kind: Kind::Indexed { store, index },
        }
    }

    /// Rows.
    pub fn size(&self) -> usize {
        self.size
    }

    /// Row width.
    pub fn dim(&self) -> usize {
        self.dim
    }

    /// `has`: which rows carry a vector (`None`: all of them).
    pub fn has(&self) -> Option<&[bool]> {
        self.has.as_deref()
    }

    /// `IndexedCentredRows.storedRows`: distinct rows held (`None` for the other kinds).
    pub fn stored_rows(&self) -> Option<usize> {
        match &self.kind {
            Kind::Indexed { store, .. } => Some(store.len().checked_div(self.dim).unwrap_or(0)),
            _ => None,
        }
    }

    /// `present(row)`; false for a row out of range.
    pub fn present(&self, row: usize) -> bool {
        row < self.size && self.has.as_ref().is_none_or(|h| h[row])
    }

    /// The stored row an indexed row reads, `None` when absent.
    fn indexed_row(index: &[Option<usize>], row: usize) -> Option<usize> {
        index.get(row).copied().flatten()
    }

    /// Element `d` of a present recomputed row.
    #[inline]
    fn at(raw: &ScaledRows, mean: &[f32], scales: &[f32], row: usize, d: usize) -> f32 {
        (raw.get(row, d) - mean[d]) * scales[row]
    }

    /// `copyRow(row, out, offset)`: row `row`'s centred floats into `out[offset..offset + dim]`; zeros
    /// for a row without a vector (or out of range). Does nothing when `out` is too short.
    pub fn copy_row(&self, row: usize, out: &mut [f32], offset: usize) {
        let dim = self.dim;
        let Some(slot) = out.get_mut(offset..offset + dim) else {
            return;
        };
        if row >= self.size {
            slot.fill(0.0);
            return;
        }
        match &self.kind {
            Kind::Matrix(m) => slot.copy_from_slice(&m[row * dim..(row + 1) * dim]),
            Kind::Recomputed { raw, mean, scales } => {
                if !self.present(row) {
                    slot.fill(0.0);
                    return;
                }
                // `copy_into` then `(slot[d] - mean[d]) * scale`, fused into one pass.
                raw.centre_into(row, mean, scales[row], slot);
            }
            Kind::Indexed { store, index } => match Self::indexed_row(index, row) {
                None => slot.fill(0.0),
                Some(u) => slot.copy_from_slice(&store[u * dim..(u + 1) * dim]),
            },
        }
    }

    /// `row(row)`: a fresh copy of row `row`.
    pub fn row(&self, row: usize) -> Vec<f32> {
        let mut out = vec![0f32; self.dim];
        self.copy_row(row, &mut out, 0);
        out
    }

    /// `dot(rowA, rowB)`: `Σ c[a][d] · c[b][d]`, `d` ascending; 0 when either row is absent.
    pub fn dot(&self, row_a: usize, row_b: usize) -> f32 {
        let dim = self.dim;
        if row_a >= self.size || row_b >= self.size {
            return 0.0;
        }
        match &self.kind {
            Kind::Matrix(m) => {
                let mut dot = 0f32;
                let (a, b) = (row_a * dim, row_b * dim);
                for d in 0..dim {
                    dot += m[a + d] * m[b + d];
                }
                dot
            }
            Kind::Recomputed { raw, mean, scales } => {
                if !self.present(row_a) || !self.present(row_b) {
                    return 0.0;
                }
                let mut dot = 0f32;
                for d in 0..dim {
                    dot += Self::at(raw, mean, scales, row_a, d)
                        * Self::at(raw, mean, scales, row_b, d);
                }
                dot
            }
            Kind::Indexed { store, index } => {
                let (Some(a), Some(b)) = (
                    Self::indexed_row(index, row_a),
                    Self::indexed_row(index, row_b),
                ) else {
                    return 0.0;
                };
                let va = &store[a * dim..(a + 1) * dim];
                let vb = &store[b * dim..(b + 1) * dim];
                let mut dot = 0f32;
                for d in 0..dim {
                    dot += va[d] * vb[d];
                }
                dot
            }
        }
    }

    /// `dotWith(query, row)`: `Σ query[d] · c[row][d]`, `d` ascending (an absent row sums `query[d] · 0`).
    /// 0 when the query is shorter than a row or the row is out of range.
    pub fn dot_with(&self, query: &[f32], row: usize) -> f32 {
        let dim = self.dim;
        if query.len() < dim || row >= self.size {
            return 0.0;
        }
        let mut dot = 0f32;
        match &self.kind {
            Kind::Matrix(m) => {
                let base = row * dim;
                for d in 0..dim {
                    dot += query[d] * m[base + d];
                }
            }
            Kind::Recomputed { raw, mean, scales } => {
                if !self.present(row) {
                    for d in 0..dim {
                        dot += query[d] * 0f32;
                    }
                    return dot;
                }
                for d in 0..dim {
                    dot += query[d] * Self::at(raw, mean, scales, row, d);
                }
            }
            Kind::Indexed { store, index } => match Self::indexed_row(index, row) {
                None => {
                    for d in 0..dim {
                        dot += query[d] * 0f32;
                    }
                }
                Some(u) => {
                    let v = &store[u * dim..(u + 1) * dim];
                    for d in 0..dim {
                        dot += query[d] * v[d];
                    }
                }
            },
        }
        dot
    }

    /// `dots(reference, rows, count, out, kernel)`: `out[rows[i]] = dot(reference, rows[i])` for the
    /// first `count` of `rows`, rows centred [`BLOCK`] at a time into one buffer and summed by
    /// `kernel` from [`KERNEL_MIN_ROWS`] rows (else, or when it declines, by [`batch_dots`]). Does
    /// nothing when a row or `out` is out of range.
    pub fn dots(
        &self,
        reference: usize,
        rows: &[usize],
        count: usize,
        out: &mut [f32],
        kernel: Option<&dyn BatchDotProducts>,
    ) {
        if count == 0 || count > rows.len() || rows[..count].iter().any(|&r| r >= out.len()) {
            return;
        }
        let dim = self.dim;
        let query = self.row(reference);
        if count >= PARALLEL_MIN_ROWS && crate::parallel::workers().threads > 1 {
            self.dots_in_parallel(&query, &rows[..count], out);
            return;
        }
        let block_rows = BLOCK.min(count);
        let mut buffer = vec![0f32; block_rows * dim];
        let local: Vec<usize> = (0..block_rows).collect();
        let mut block_out = vec![0f32; block_rows];
        let use_kernel = kernel.is_some() && count >= KERNEL_MIN_ROWS && dim >= 16;
        let mut kernel_works = use_kernel;
        let mut start = 0;
        while start < count {
            let n = block_rows.min(count - start);
            for j in 0..n {
                self.copy_row(rows[start + j], &mut buffer, j * dim);
            }
            let done = kernel_works
                && kernel
                    .is_some_and(|k| k.compute(&buffer, dim, &query, 0, &local, n, &mut block_out));
            if !done {
                kernel_works = false;
                batch_dots(&buffer, dim, &query, 0, &local, n, &mut block_out);
            }
            for j in 0..n {
                out[rows[start + j]] = block_out[j];
            }
            start += n;
        }
    }

    /// [`Self::dots`] over [`crate::parallel`]'s workers, [`PARALLEL_CHUNK`] rows per task: each
    /// row's dot is still `batch_dots`' sum of its centred values with `query` (`d` ascending
    /// from `+0.0`), which depends on that row alone, so how the rows are split changes nothing.
    /// A platform kernel must give `batch_dots`' floats, so it is not asked here (the snapshot's
    /// is `Portable`, which is `batch_dots`). The golden replay runs through this path from the
    /// 3,030-track library up.
    fn dots_in_parallel(&self, query: &[f32], rows: &[usize], out: &mut [f32]) {
        let dim = self.dim;
        let parts = crate::parallel::map_ranges(rows.len(), PARALLEL_CHUNK, |part| {
            let rows = &rows[part];
            let mut buffer = vec![0f32; BLOCK.min(rows.len()) * dim];
            let local: Vec<usize> = (0..BLOCK.min(rows.len())).collect();
            let mut dots = vec![0f32; rows.len()];
            for (b, block) in rows.chunks(BLOCK).enumerate() {
                for (j, &row) in block.iter().enumerate() {
                    self.copy_row(row, &mut buffer, j * dim);
                }
                let out = &mut dots[b * BLOCK..b * BLOCK + block.len()];
                batch_dots(&buffer, dim, query, 0, &local, block.len(), out);
            }
            dots
        });
        for (&row, dot) in rows.iter().zip(parts.into_iter().flatten()) {
            out[row] = dot;
        }
    }
}

/// Rows from which [`CentredRows::dots`] spreads over the workers (below, one thread is quicker
/// than starting them).
pub const PARALLEL_MIN_ROWS: usize = 2_048;

/// Rows per task of [`CentredRows::dots`] over the workers.
const PARALLEL_CHUNK: usize = 1_024;
