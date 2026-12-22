// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `Pca.kt` (`core/smart/.../smart/cluster`): randomized subspace iteration, enough of a PCA to
//! feed t-SNE. The leading directions come from multiplying a seeded random basis through the
//! covariance [`ITERATIONS`] times and re-orthonormalizing (modified Gram-Schmidt). Input rows must
//! already be mean-centered. Every `f32` sum runs in the Kotlin's row and dimension order, so the
//! held ([`reduce`]) and streamed ([`sampled_tsne::reduce`]) paths agree bit for bit.
//!
//! [`sampled_tsne::reduce`]: super::sampled_tsne::reduce

use super::lanes::F4;
use super::layout_progress::{no_progress, Control};
use super::tsne::XorShift;

/// `Pca.ITERATIONS`: subspace iterations.
pub(crate) const ITERATIONS: usize = 4;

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

/// Rows of `k` values in groups of four, the last filled up with zeros: the form the streamed
/// passes keep the basis, the projections and `rows^T * projected` in.
pub(crate) fn groups_of(k: usize) -> usize {
    k.div_ceil(4)
}

/// The groups of `COMPONENTS` values: kept in registers over a whole pass.
const COMPONENT_GROUPS: usize = super::library_layout::COMPONENTS.div_ceil(4);

pub(crate) fn pack(rows: &[f32], k: usize) -> Vec<F4> {
    let padded =
        |row: &[f32], g: usize| std::array::from_fn(|l| *row.get(g * 4 + l).unwrap_or(&0.0));
    rows.chunks_exact(k)
        .flat_map(|row| (0..groups_of(k)).map(move |g| F4::new(padded(row, g))))
        .collect()
}

/// Undoes [`pack`].
pub(crate) fn unpack(groups: &[F4], k: usize, out: &mut [f32]) {
    for (row, out) in groups
        .chunks_exact(groups_of(k))
        .zip(out.chunks_exact_mut(k))
    {
        for (four, out) in row.iter().zip(out.chunks_mut(4)) {
            out.copy_from_slice(&four.array()[..out.len()]);
        }
    }
}

/// `sums[c] += value * terms[c]` for every `(value, terms)` in turn, skipping zero values as
/// [`project`] does: a projection adds up a row's dimensions, and `rows^T * projected` a
/// dimension's rows. The components are independent of each other, so they run side by side.
pub(crate) fn add_up<'a>(sums: &mut [F4], terms: impl Iterator<Item = (f32, &'a [F4])>) {
    let terms = terms.filter(|&(value, _)| value != 0.0);
    match <&mut [F4; COMPONENT_GROUPS]>::try_from(&mut *sums) {
        Ok(sums) => {
            let mut kept = *sums;
            for (value, terms) in terms {
                let value = F4::splat(value);
                let terms: &[F4; COMPONENT_GROUPS] = terms.try_into().expect("a row of groups");
                for g in 0..COMPONENT_GROUPS {
                    kept[g] = kept[g] + value * terms[g];
                }
            }
            *sums = kept;
        }
        Err(_) => {
            for (value, terms) in terms {
                let value = F4::splat(value);
                for (sum, &term) in sums.iter_mut().zip(terms) {
                    *sum = *sum + value * term;
                }
            }
        }
    }
}

/// `Pca.initialBasis`: a seeded xorshift basis, orthonormalized.
pub(crate) fn initial_basis(dim: usize, k: usize, seed: i32) -> Vec<f32> {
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
pub(crate) fn orthonormalize(basis: &mut [f32], dim: usize, k: usize) {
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
