// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The reduction of `SampledTsne.kt` (`core/smart/.../smart/cluster`) that the map's streamed
//! layout runs: the mean over every row, then each row centered and re-normalized as
//! `LibraryLayout.reduceForEmbedding` does with a held matrix, reduced to PCA-50 and normalized
//! again. The "sample and place" prototype itself (`sampleRows`, `embed`) is not used by the app's
//! layout and is not ported.

use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use super::lanes::F4;
use super::layout_progress::{Control, LayoutStage};
use super::library_layout_refresh::{map_refresh_rows, ReductionCapture};
use super::library_vector_rows::SharedRead;
use super::pca::{self, ROW_POLL};
use super::workers::{lots, own, team};

/// Where a reduction gets its rows: `read(row, out)` copies one of them.
pub enum RowReader<'a> {
    /// One at a time, in order.
    InTurn(&'a mut dyn FnMut(usize, &mut [f32])),
    /// From several threads at once, each block of [`ROW_POLL`] rows read before the next.
    Shared(SharedRead<'a>),
}

/// `SampledTsne.reduce`: row-major `n x k` unit rows, or `None` when cancelled. With `sample`
/// `None` the basis comes from every row ([`reduce_rows`]); otherwise it is fitted on the sample's
/// rows only. `capture` collects the mean, the basis and the raw rows' hashes for the Map's
/// refresh state.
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
    let Some(sample) = sample else {
        let source = RowReader::InTurn(source);
        return reduce_rows(source, n, dim, components, seed, capture, control);
    };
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
    let mut prepared = |i: usize, out: &mut [f32]| {
        source(i, out);
        center_and_unitize(out, &mean, dim);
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

/// Rows and dimensions one task takes of a block of [`ROW_POLL`] rows.
const ROWS_PER_TASK: usize = 16;
const DIMS_PER_TASK: usize = 64;

/// Some of a block's rows, as one task prepares them.
struct Lot {
    rows: Vec<f32>,
    /// The rows in the current basis ([`pca::pack`]ed).
    projected: Vec<F4>,
    hashes: Vec<i64>,
}

/// A round over one block of rows, which starts at row `start` and has `count` of them.
#[derive(Clone, Copy)]
enum Round {
    /// Reads the raw rows.
    Read { start: usize, count: usize },
    /// Reads them, takes the mean off, makes them unit rows and projects them; `last` on the pass
    /// whose raw rows are hashed.
    Project {
        start: usize,
        count: usize,
        last: bool,
    },
    /// Adds the block to `rows^T * projected`, a task taking some of the dimensions.
    Accumulate { count: usize },
}

/// What the rounds of a pass read.
struct Frame {
    mean: Vec<f32>,
    /// `dim x k`, [`pca::pack`]ed.
    basis: Vec<F4>,
}

/// `SampledTsne.reduce` over every row, through `Pca.reduceStreamed`: bit-identical to the
/// held-matrix reduction while only `n x k` and one block of rows are held. Each subspace
/// iteration is one fused pass over the rows.
///
/// Progress: `Reduce` rows of `6 n`: the mean pass, the subspace passes, the projection pass.
pub fn reduce_rows(
    mut source: RowReader,
    n: usize,
    dim: usize,
    components: usize,
    seed: i32,
    capture: Option<&mut ReductionCapture>,
    control: &mut Control,
) -> Option<Vec<f32>> {
    assert!(n > 0 && dim > 0, "Empty matrix has no principal components");
    let k = components.min(dim).min(n);
    let total = 6 * n;
    let (groups, zero) = (pca::groups_of(k), F4::splat(0.0));
    let hashing = capture.is_some();
    let workers = control.workers();
    let block = ROW_POLL.min(n);
    let block_lots: Vec<RwLock<Lot>> = (0..block)
        .step_by(ROWS_PER_TASK)
        .map(|first| {
            let rows = ROWS_PER_TASK.min(block - first);
            RwLock::new(Lot {
                rows: vec![0.0; rows * dim],
                projected: vec![zero; rows * groups],
                hashes: vec![0; rows],
            })
        })
        .collect();
    let frame = RwLock::new(Frame {
        mean: vec![0.0; dim],
        basis: Vec::new(),
    });
    let mut next = vec![zero; dim * groups];
    let next_lots = lots(&mut next, DIMS_PER_TASK * groups);
    let shared = match &source {
        RowReader::Shared(read) => Some(*read),
        RowReader::InTurn(_) => None,
    };
    let work = |round: Round, task: usize| match round {
        Round::Read { start, count } | Round::Project { start, count, .. } => {
            let mut lot = write(&block_lots[task]);
            let Lot {
                rows,
                projected,
                hashes,
            } = &mut *lot;
            let first = task * ROWS_PER_TASK;
            let taken = ROWS_PER_TASK.min(count - first);
            let rows = &mut rows[..taken * dim];
            if let Some(read) = shared {
                for (slot, row) in rows.chunks_exact_mut(dim).enumerate() {
                    read(start + first + slot, row);
                }
            }
            let Round::Project { last, .. } = round else {
                return;
            };
            if last && hashing {
                for (hash, row) in hashes.iter_mut().zip(rows.chunks_exact(dim)) {
                    *hash = map_refresh_rows::hash(row, dim);
                }
            }
            let frame = read(&frame);
            for (row, projected) in rows
                .chunks_exact_mut(dim)
                .zip(projected.chunks_exact_mut(groups))
            {
                center_and_unitize(row, &frame.mean, dim);
                projected.fill(zero);
                let basis = frame.basis.chunks_exact(groups);
                pca::add_up(projected, row.iter().copied().zip(basis));
            }
        }
        Round::Accumulate { count } => {
            let block: Vec<_> = block_lots[..count.div_ceil(ROWS_PER_TASK)]
                .iter()
                .map(read)
                .collect();
            let mut column = [0.0f32; ROW_POLL];
            for (slot, out) in own(&next_lots[task]).chunks_exact_mut(groups).enumerate() {
                let d = task * DIMS_PER_TASK + slot;
                let rows = block.iter().flat_map(|lot| lot.rows.chunks_exact(dim));
                for (value, row) in column[..count].iter_mut().zip(rows) {
                    *value = row[d];
                }
                let projected = block.iter().flat_map(|l| l.projected.chunks_exact(groups));
                pca::add_up(out, column[..count].iter().copied().zip(projected));
            }
        }
    };

    let mut basis = Vec::new();
    let mut out = vec![0.0f32; n * k];
    let mut hashes = vec![0i64; if hashing { n } else { 0 }];
    let done = team(&workers, work, |team| {
        // Six passes over the rows; the block goes round by round.
        for pass in 0..2 + pca::ITERATIONS {
            let mean_pass = pass == 0;
            let last = pass == 1 + pca::ITERATIONS;
            if !mean_pass && !last && !control.is_active() {
                return false;
            }
            for start in (0..n).step_by(ROW_POLL) {
                if !control.is_active() {
                    return false;
                }
                control.report(LayoutStage::Reduce, n * pass + start, total);
                let threads = workers.allowed();
                let count = ROW_POLL.min(n - start);
                let tasks = count.div_ceil(ROWS_PER_TASK);
                if let RowReader::InTurn(read) = &mut source {
                    for (task, lot) in block_lots[..tasks].iter().enumerate() {
                        let first = start + task * ROWS_PER_TASK;
                        let rows = &mut write(lot).rows;
                        for (i, row) in (first..start + count).zip(rows.chunks_exact_mut(dim)) {
                            read(i, row);
                        }
                    }
                }
                if mean_pass {
                    team.all(Round::Read { start, count }, tasks, threads);
                    // Float sums in row order, exactly as LibraryLayout's in-place centering
                    // accumulates.
                    let mean = &mut write(&frame).mean;
                    for (task, lot) in block_lots[..tasks].iter().enumerate() {
                        let lot = read(lot);
                        let rows = lot.rows.chunks_exact(dim);
                        for row in rows.take(count - task * ROWS_PER_TASK) {
                            for (mean, &value) in mean.iter_mut().zip(row) {
                                *mean += value;
                            }
                        }
                    }
                    continue;
                }
                team.all(Round::Project { start, count, last }, tasks, threads);
                if !last {
                    team.all(Round::Accumulate { count }, next_lots.len(), threads);
                    continue;
                }
                for (task, lot) in block_lots[..tasks].iter().enumerate() {
                    let first = task * ROWS_PER_TASK;
                    let rows = start + first..start + count.min(first + ROWS_PER_TASK);
                    let lot = read(lot);
                    let projected = &lot.projected[..rows.len() * groups];
                    pca::unpack(projected, k, &mut out[rows.start * k..rows.end * k]);
                    if hashing {
                        hashes[rows.clone()].copy_from_slice(&lot.hashes[..rows.len()]);
                    }
                }
            }
            let mut frame = write(&frame);
            if mean_pass {
                for value in frame.mean.iter_mut() {
                    *value /= n as f32;
                }
                basis = pca::initial_basis(dim, k, seed);
            } else if !last {
                for (basis, next) in basis.chunks_mut(DIMS_PER_TASK * k).zip(&next_lots) {
                    let mut next = own(next);
                    pca::unpack(&next, k, basis);
                    next.fill(zero);
                }
                pca::orthonormalize(&mut basis, dim, k);
            }
            frame.basis = pca::pack(&basis, k);
        }
        control.report(LayoutStage::Reduce, total, total);
        true
    });
    if !done {
        return None;
    }
    if let Some(capture) = capture {
        let frame = frame.into_inner().unwrap_or_else(PoisonError::into_inner);
        capture.basis = Some(basis);
        capture.mean = Some(frame.mean);
        capture.hashes = Some(hashes);
    }
    for i in 0..n {
        unitize(&mut out, i * k, k);
    }
    Some(out)
}

fn read<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(PoisonError::into_inner)
}

fn write<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(PoisonError::into_inner)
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
