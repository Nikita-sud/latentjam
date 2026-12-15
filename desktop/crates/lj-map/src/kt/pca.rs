// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `Pca.kt` (`core/smart/.../smart/cluster`): randomized subspace iteration, enough of a PCA to
//! feed t-SNE. The leading directions come from multiplying a seeded random basis through the
//! covariance [`ITERATIONS`] times and re-orthonormalizing (modified Gram-Schmidt). Input rows must
//! already be mean-centered. Every `f32` sum runs in the Kotlin's row and dimension order, so the
//! held ([`reduce`]) and streamed ([`reduce_streamed`]) paths agree bit for bit.

use super::layout_progress::{no_progress, Control, LayoutStage};
use super::tsne::XorShift;

/// `Pca.ITERATIONS`: subspace iterations.
const ITERATIONS: usize = 4;

/// `Pca.ROW_POLL`: rows between extra cancellation polls.
pub(crate) const ROW_POLL: usize = 256;

/// `Pca.reduce` with a plain `isActive`: row-major `n x k`, `k = min(components, dim, n)`.
/// A cancelled fit returns the projection it last computed (zeros before the first iteration).
///
/// # Panics
/// When `n` or `dim` is 0.
pub fn reduce(
    rows: &[f32],
    n: usize,
    dim: usize,
    components: usize,
    seed: i32,
    is_active: &mut dyn FnMut() -> bool,
) -> Vec<f32> {
    let mut progress = no_progress;
    let mut control = Control::new(is_active, &mut progress);
    reduce_with(rows, n, dim, components, seed, &mut control)
}

/// `Pca.reduce` with a [`Control`].
pub fn reduce_with(
    rows: &[f32],
    n: usize,
    dim: usize,
    components: usize,
    seed: i32,
    control: &mut Control,
) -> Vec<f32> {
    assert!(n > 0 && dim > 0, "Empty matrix has no principal components");
    let k = components.min(dim).min(n);
    let mut scratch = vec![0.0f32; n * k];
    let Some(basis) = fit(rows, n, dim, k, seed, &mut scratch, control) else {
        return scratch;
    };
    let mut out = vec![0.0f32; n * k];
    multiply(rows, n, dim, &basis, k, &mut out, control);
    out
}

/// `Pca.basis`: the leading directions as a `dim x k` column basis, without projecting; `None`
/// when cancelled.
///
/// # Panics
/// When `n` or `dim` is 0.
pub fn basis(
    rows: &[f32],
    n: usize,
    dim: usize,
    components: usize,
    seed: i32,
    control: &mut Control,
) -> Option<Vec<f32>> {
    assert!(n > 0 && dim > 0, "Empty matrix has no principal components");
    let k = components.min(dim).min(n);
    let mut scratch = vec![0.0f32; n * k];
    fit(rows, n, dim, k, seed, &mut scratch, control)
}

/// `Pca.project`: `out[out_offset..out_offset + k] = row * basis` for a `dim x k` basis.
pub fn project(
    row: &[f32],
    dim: usize,
    basis: &[f32],
    k: usize,
    out: &mut [f32],
    out_offset: usize,
) {
    out[out_offset..out_offset + k].fill(0.0);
    for d in 0..dim {
        let value = row[d];
        if value == 0.0 {
            continue;
        }
        let basis_base = d * k;
        for c in 0..k {
            out[out_offset + c] += value * basis[basis_base + c];
        }
    }
}

/// `Pca.reduceStreamed`: [`reduce`] over rows supplied one at a time by `read` (which must yield
/// the values `reduce` would find in its matrix). Each subspace iteration is one fused pass; the
/// result is bit-identical while only `n x k` is held. `basis_out` receives the final `dim x k`
/// basis. `None` when cancelled.
///
/// Progress: `Reduce` rows `n * (1 + pass)` onward of `6 n` (the caller's mean pass is the first).
///
/// # Panics
/// When `n` or `dim` is 0.
#[allow(clippy::too_many_arguments)]
pub fn reduce_streamed(
    read: &mut dyn FnMut(usize, &mut [f32]),
    n: usize,
    dim: usize,
    components: usize,
    seed: i32,
    control: &mut Control,
    basis_out: Option<&mut Vec<f32>>,
) -> Option<Vec<f32>> {
    assert!(n > 0 && dim > 0, "Empty matrix has no principal components");
    let k = components.min(dim).min(n);
    let mut basis = initial_basis(dim, k, seed);
    let mut row = vec![0.0f32; dim];
    let mut projected = vec![0.0f32; k];
    let total = 6 * n;
    for iteration in 0..ITERATIONS {
        if !control.is_active() {
            return None;
        }
        let mut next = vec![0.0f32; dim * k];
        for i in 0..n {
            if i % ROW_POLL == 0 {
                if !control.is_active() {
                    return None;
                }
                control.report(LayoutStage::Reduce, n * (1 + iteration) + i, total);
            }
            read(i, &mut row);
            project(&row, dim, &basis, k, &mut projected, 0);
            for d in 0..dim {
                let value = row[d];
                if value == 0.0 {
                    continue;
                }
                for c in 0..k {
                    next[d * k + c] += value * projected[c];
                }
            }
        }
        basis = next;
        orthonormalize(&mut basis, dim, k);
    }
    if let Some(out) = basis_out {
        out.clone_from(&basis);
    }
    let mut out = vec![0.0f32; n * k];
    for i in 0..n {
        if i % ROW_POLL == 0 {
            if !control.is_active() {
                return None;
            }
            control.report(LayoutStage::Reduce, n * (1 + ITERATIONS) + i, total);
        }
        read(i, &mut row);
        project(&row, dim, &basis, k, &mut out, i * k);
    }
    control.report(LayoutStage::Reduce, total, total);
    Some(out)
}

/// `Pca.initialBasis`: a seeded xorshift basis, orthonormalized.
fn initial_basis(dim: usize, k: usize, seed: i32) -> Vec<f32> {
    let mut random = XorShift::new(seed);
    let mut basis: Vec<f32> = (0..dim * k).map(|_| random.next()).collect();
    orthonormalize(&mut basis, dim, k);
    basis
}

fn fit(
    rows: &[f32],
    n: usize,
    dim: usize,
    k: usize,
    seed: i32,
    scratch: &mut [f32],
    control: &mut Control,
) -> Option<Vec<f32>> {
    let mut basis = initial_basis(dim, k, seed);
    for _ in 0..ITERATIONS {
        if !control.is_active() {
            return None;
        }
        // scratch = rows * basis
        if !multiply(rows, n, dim, &basis, k, scratch, control) {
            return None;
        }
        // basis = rows^T * scratch
        let mut next = vec![0.0f32; dim * k];
        for i in 0..n {
            if i % ROW_POLL == 0 && !control.is_active() {
                return None;
            }
            let row_base = i * dim;
            let scratch_base = i * k;
            for d in 0..dim {
                let value = rows[row_base + d];
                if value == 0.0 {
                    continue;
                }
                let next_base = d * k;
                for c in 0..k {
                    next[next_base + c] += value * scratch[scratch_base + c];
                }
            }
        }
        basis = next;
        orthonormalize(&mut basis, dim, k);
    }
    Some(basis)
}

fn multiply(
    rows: &[f32],
    n: usize,
    dim: usize,
    basis: &[f32],
    k: usize,
    out: &mut [f32],
    control: &mut Control,
) -> bool {
    out.fill(0.0);
    for i in 0..n {
        if i % ROW_POLL == 0 && !control.is_active() {
            return false;
        }
        let row_base = i * dim;
        let out_base = i * k;
        for d in 0..dim {
            let value = rows[row_base + d];
            if value == 0.0 {
                continue;
            }
            let basis_base = d * k;
            for c in 0..k {
                out[out_base + c] += value * basis[basis_base + c];
            }
        }
    }
    true
}

/// `Pca.orthonormalize`: modified Gram-Schmidt over the columns of a `dim x k` matrix; a collapsed
/// column is parked on an axis.
fn orthonormalize(basis: &mut [f32], dim: usize, k: usize) {
    for c in 0..k {
        for prev in 0..c {
            let mut dot = 0.0f32;
            for d in 0..dim {
                dot += basis[d * k + c] * basis[d * k + prev];
            }
            for d in 0..dim {
                basis[d * k + c] -= dot * basis[d * k + prev];
            }
        }
        let mut norm = 0.0f32;
        for d in 0..dim {
            let value = basis[d * k + c];
            norm += value * value;
        }
        norm = norm.sqrt();
        if norm < 1e-6 {
            for d in 0..dim {
                basis[d * k + c] = if d == c % dim { 1.0 } else { 0.0 };
            }
        } else {
            for d in 0..dim {
                basis[d * k + c] /= norm;
            }
        }
    }
}

#[cfg(test)]
#[path = "pca_tests.rs"]
mod tests;
