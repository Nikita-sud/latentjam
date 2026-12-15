// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The reduction of `SampledTsne.kt` (`core/smart/.../smart/cluster`) that the map's streamed
//! layout runs: the mean over every row, then each row centered and re-normalized as
//! `LibraryLayout.reduceForEmbedding` does with a held matrix, reduced to PCA-50 and normalized
//! again. The "sample and place" prototype itself (`sampleRows`, `embed`) is not used by the app's
//! layout and is not ported.

use super::layout_progress::{Control, LayoutStage};
use super::library_layout_refresh::{map_refresh_rows, ReductionCapture};
use super::pca::{self, ROW_POLL};

/// `SampledTsne.reduce`: row-major `n x k` unit rows, or `None` when cancelled. With `sample`
/// `None` the basis comes from every row through [`pca::reduce_streamed`] (bit-identical to the
/// held-matrix path); otherwise it is fitted on the sample's rows only. `capture` collects the
/// mean, the basis and the raw rows' hashes for the Map's refresh state.
#[allow(clippy::too_many_arguments)]
pub fn reduce(
    source: &mut dyn FnMut(usize, &mut [f32]),
    n: usize,
    dim: usize,
    sample: Option<&[usize]>,
    components: usize,
    seed: i32,
    capture: Option<&mut ReductionCapture>,
    control: &mut Control,
) -> Option<Vec<f32>> {
    let mut row = vec![0.0f32; dim];
    // Float sums in row order, exactly as LibraryLayout's in-place centering accumulates.
    let mut mean = vec![0.0f32; dim];
    let total = 6 * n;
    for i in 0..n {
        if i % ROW_POLL == 0 {
            if !control.is_active() {
                return None;
            }
            control.report(LayoutStage::Reduce, i, total);
        }
        source(i, &mut row);
        for d in 0..dim {
            mean[d] += row[d];
        }
    }
    for value in mean.iter_mut() {
        *value /= n as f32;
    }
    let mut hashes = capture.as_ref().map(|_| vec![0i64; n]);
    let mut prepared = |i: usize, out: &mut [f32]| {
        source(i, out);
        // Every pass overwrites, so the hash kept is the final projection pass's raw row.
        if let Some(hashes) = hashes.as_mut() {
            hashes[i] = map_refresh_rows::hash(out, dim);
        }
        center_and_unitize(out, &mean, dim);
    };
    let Some(sample) = sample else {
        let mut basis = Vec::new();
        let mut out = pca::reduce_streamed(
            &mut prepared,
            n,
            dim,
            components,
            seed,
            control,
            capture.is_some().then_some(&mut basis),
        )?;
        if let Some(capture) = capture {
            capture.basis = Some(basis);
            capture.mean = Some(mean.clone());
            capture.hashes = hashes;
        }
        let k = out.len() / n;
        for i in 0..n {
            unitize(&mut out, i * k, k);
        }
        return Some(out);
    };
    let s = sample.len();
    let mut sample_matrix = vec![0.0f32; s * dim];
    for (slot, &i) in sample.iter().enumerate() {
        if slot % ROW_POLL == 0 && !control.is_active() {
            return None;
        }
        prepared(i, &mut row);
        sample_matrix[slot * dim..(slot + 1) * dim].copy_from_slice(&row);
    }
    let basis = pca::basis(&sample_matrix, s, dim, components, seed, control)?;
    drop(sample_matrix);
    let k = basis.len() / dim;
    let mut out = vec![0.0f32; n * k];
    for i in 0..n {
        if i % ROW_POLL == 0 && !control.is_active() {
            return None;
        }
        prepared(i, &mut row);
        pca::project(&row, dim, &basis, k, &mut out, i * k);
        unitize(&mut out, i * k, k);
    }
    Some(out)
}

/// `SampledTsne.centerAndUnitize`.
pub fn center_and_unitize(row: &mut [f32], mean: &[f32], dim: usize) {
    for d in 0..dim {
        row[d] -= mean[d];
    }
    unitize(row, 0, dim);
}

/// `SampledTsne.unitize`: `values[offset..offset + dim]` to unit length unless it is ~0.
pub fn unitize(values: &mut [f32], offset: usize, dim: usize) {
    let mut norm = 0.0f32;
    for d in 0..dim {
        norm += values[offset + d] * values[offset + d];
    }
    norm = norm.sqrt();
    if norm < 1e-12 {
        return;
    }
    for d in 0..dim {
        values[offset + d] /= norm;
    }
}
