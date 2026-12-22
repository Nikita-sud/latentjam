// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `BarnesHutTsne.kt` (`core/smart/.../smart/cluster`): Barnes-Hut t-SNE (van der Maaten, JMLR
//! 2014) as the app wrote it from the paper, the map's backend above
//! `LibraryLayout.EXACT_MAX_TRACKS` tracks.
//!
//! It keeps [`tsne`](super::tsne)'s perplexity, schedule, learning rate, gains, momentum,
//! recentering and start positions, and changes the two quadratic parts: input affinities over
//! the exact [`NEIGHBORS`] nearest rows (one max-heap per row, ties to the lower row), and
//! repulsion from a quadtree rebuilt every iteration (a cell whose side is below [`THETA`] times
//! its distance acts as one point at its centre of mass). Memory is linear in `n`.

use std::sync::{PoisonError, RwLock};

use super::fdlibm::{exp_f32, ln_f32};
use super::lanes::F4;
use super::layout_progress::{no_progress, Control, LayoutStage};
use super::quad_tree::{QuadTree, Repulsion, BRANCHES};
use super::row_lanes::RowLanes;
use super::tsne::{self, at_least};
use super::workers::{by_rows, lots, own, team};

/// `BarnesHutTsne.THETA`: the paper's accuracy/speed trade-off.
pub const THETA: f32 = 0.5;
/// `BarnesHutTsne.NEIGHBORS`: three times the perplexity.
pub const NEIGHBORS: usize = 60;

/// `BarnesHutTsne.workingBytes(n)`: upper bound on this object's own allocations for `n` rows.
pub fn working_bytes(n: usize) -> i64 {
    44 * n as i64 * NEIGHBORS as i64 + 512 * n as i64 + 4096
}

/// `BarnesHutTsne.embed` with a plain `isActive` and the default schedule.
pub fn embed(
    rows: &[f32],
    n: usize,
    dim: usize,
    seed: i32,
    initial: Option<&[f32]>,
    is_active: &mut dyn FnMut() -> bool,
) -> Vec<f32> {
    let mut progress = no_progress;
    let mut control = Control::new(is_active, &mut progress);
    embed_with(
        rows,
        n,
        dim,
        seed,
        initial,
        &mut control,
        tsne::ITERATIONS,
        tsne::EXAGGERATION_ITERATIONS,
        0,
    )
}

/// `BarnesHutTsne.embed`: row-major `n x 2`. `is_active` is polled before each neighbour row,
/// each bandwidth row and each optimizer iteration; a cancelled call returns a well-formed
/// partial result.
///
/// # Panics
/// When `n` or `dim` is 0, or `rows.len() != n * dim`.
#[allow(clippy::too_many_arguments)]
pub fn embed_with(
    rows: &[f32],
    n: usize,
    dim: usize,
    seed: i32,
    initial: Option<&[f32]>,
    control: &mut Control,
    iterations: usize,
    exaggeration_iterations: usize,
    schedule_offset: usize,
) -> Vec<f32> {
    assert!(n > 0 && dim > 0, "Cannot embed an empty matrix");
    assert!(
        rows.len() == n * dim,
        "rows.size was {}, expected n * dim = {} (n={n}, dim={dim})",
        rows.len(),
        n * dim
    );
    if n < 3 {
        return vec![0.0; n * 2];
    }
    embed_with_neighbours(
        rows,
        n,
        dim,
        seed,
        initial,
        control,
        iterations,
        exaggeration_iterations,
        schedule_offset,
    )
    .coordinates
}

/// `BarnesHutTsne.Embedding`: [`embed`]'s coordinates plus the neighbour lists behind them
/// (`None` when cancelled before them).
#[derive(Clone, Debug)]
pub struct Embedding {
    pub coordinates: Vec<f32>,
    pub neighbours: Option<Neighbours>,
}

/// `BarnesHutTsne.embedWithNeighbours`: [`embed`], also returning its neighbour lists.
#[allow(clippy::too_many_arguments)]
pub fn embed_with_neighbours(
    rows: &[f32],
    n: usize,
    dim: usize,
    seed: i32,
    initial: Option<&[f32]>,
    control: &mut Control,
    iterations: usize,
    exaggeration_iterations: usize,
    schedule_offset: usize,
) -> Embedding {
    if n < 3 {
        return Embedding {
            coordinates: vec![0.0; n * 2],
            neighbours: None,
        };
    }
    let k = (n - 1).min(NEIGHBORS);
    let Some(neighbours) = nearest_neighbours_with(rows, n, dim, k, control) else {
        return Embedding {
            coordinates: vec![0.0; n * 2],
            neighbours: None,
        };
    };
    let Some(p) = joint_probabilities_with(&neighbours, n, k, control) else {
        return Embedding {
            coordinates: vec![0.0; n * 2],
            neighbours: Some(neighbours),
        };
    };
    let mut y = tsne::initial_positions(n, seed, initial);
    optimize(
        &p,
        n,
        &mut y,
        control,
        iterations,
        exaggeration_iterations,
        schedule_offset,
    );
    Embedding {
        coordinates: y,
        neighbours: Some(neighbours),
    }
}

/// Points one task of an optimizer round takes: some thirty tasks a round at the smallest sizes
/// this optimizer runs for, so threads of unequal speed still finish together.
const POINTS_PER_TASK: usize = 64;

/// The two rounds of an iteration.
#[derive(Clone, Copy)]
enum Round {
    /// The tree's branches, then the attraction, which needs no tree: it keeps the other threads
    /// busy while one builds the largest branch.
    Pull,
    /// The repulsion, in the tree's order.
    Push,
}

/// What an iteration's tasks read.
struct Frame<'a> {
    y: &'a mut [f32],
    tree: QuadTree,
}

/// `BarnesHutTsne.optimize`: the gradient descent over sparse affinities `p`, in place on `y`.
pub fn optimize(
    p: &SparseAffinities,
    n: usize,
    y: &mut [f32],
    control: &mut Control,
    iterations: usize,
    exaggeration_iterations: usize,
    schedule_offset: usize,
) {
    let mut gains = vec![1.0f32; n * 2];
    let mut velocity = vec![0.0f32; n * 2];
    let mut grad = vec![0.0f32; n * 2];
    let mut repulsion = vec![Repulsion::default(); n];
    let mut attraction = vec![[0.0f32; 2]; n];
    let mut walked = vec![Repulsion::default(); n];

    let workers = control.workers();
    let frame = RwLock::new(Frame {
        y,
        tree: QuadTree::new(n),
    });
    let attraction = lots(&mut attraction, POINTS_PER_TASK);
    let walked = lots(&mut walked, POINTS_PER_TASK);
    let work = |round: Round, task: usize| {
        let frame = frame.read().unwrap_or_else(PoisonError::into_inner);
        match round {
            Round::Pull if task < BRANCHES => frame.tree.grow(task),
            Round::Pull => {
                let lot = task - BRANCHES;
                attract(
                    p,
                    frame.y,
                    lot * POINTS_PER_TASK,
                    &mut own(&attraction[lot]),
                );
            }
            Round::Push => frame
                .tree
                .repel_lot(task * POINTS_PER_TASK, &mut own(&walked[task])),
        }
    };
    team(&workers, work, |team| {
        for iteration in 0..iterations {
            if !control.is_active() {
                break;
            }
            let scale = if iteration < exaggeration_iterations {
                tsne::EXAGGERATION
            } else {
                1.0
            };
            let threads = workers.allowed();
            {
                let mut frame = frame.write().unwrap_or_else(PoisonError::into_inner);
                let Frame { y, tree } = &mut *frame;
                tree.split(y);
            }
            team.all(Round::Pull, BRANCHES + attraction.len(), threads);
            frame
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .tree
                .join();
            team.all(Round::Push, walked.len(), threads);

            let mut frame = frame.write().unwrap_or_else(PoisonError::into_inner);
            for (lot, rows) in walked
                .iter()
                .zip(frame.tree.order().chunks(POINTS_PER_TASK))
            {
                for (pushed, &row) in own(lot).iter().zip(rows) {
                    repulsion[row as usize] = *pushed;
                }
            }
            // The normalizer adds up whole points, in row order.
            let mut normalizer = 0.0f64;
            for r in &repulsion {
                normalizer += f64::from(r.z);
            }
            let sum = if normalizer <= 0.0 {
                1e-12f32
            } else {
                normalizer as f32
            };
            for (lot, base) in attraction.iter().zip((0..n).step_by(POINTS_PER_TASK)) {
                for (slot, pull) in own(lot).iter().enumerate() {
                    let i = base + slot;
                    grad[i * 2] = 4.0 * (scale * pull[0] - repulsion[i].x / sum);
                    grad[i * 2 + 1] = 4.0 * (scale * pull[1] - repulsion[i].y / sum);
                }
            }
            tsne::update(
                frame.y,
                n,
                &grad,
                &mut gains,
                &mut velocity,
                iteration + schedule_offset,
            );
            control.report(LayoutStage::Optimize, iteration + 1, iterations);
        }
    });
}

/// The attraction of the rows `first..first + out.len()`, each over its edges in order. Four
/// edges' terms are computed side by side and added one after the other.
fn attract(p: &SparseAffinities, y: &[f32], first: usize, out: &mut [[f32; 2]]) {
    let (y, _) = y.as_chunks::<2>();
    let one = F4::splat(1.0);
    for (slot, out) in out.iter_mut().enumerate() {
        let i = first + slot;
        let [ix, iy] = y[i];
        let mut ax = 0.0f32;
        let mut ay = 0.0f32;
        let edges = p.start[i]..p.start[i + 1];
        let (fours, last) = p.column[edges.clone()].as_chunks::<4>();
        let (values, last_values) = p.value[edges].as_chunks::<4>();
        let (x4, y4) = (F4::splat(ix), F4::splat(iy));
        for (js, &value) in fours.iter().zip(values) {
            let to = js.map(|j| y[j as usize]);
            let dx = x4 - F4::new(to.map(|t| t[0]));
            let dy = y4 - F4::new(to.map(|t| t[1]));
            let force = F4::new(value) / (one + dx * dx + dy * dy);
            for term in (force * dx).array() {
                ax += term;
            }
            for term in (force * dy).array() {
                ay += term;
            }
        }
        for (&j, &value) in last.iter().zip(last_values) {
            let to = y[j as usize];
            let dx = ix - to[0];
            let dy = iy - to[1];
            let force = value / (1.0 + dx * dx + dy * dy);
            ax += force * dx;
            ay += force * dy;
        }
        *out = [ax, ay];
    }
}

/// `BarnesHutTsne.Neighbours`: row-major `n x k`, nearest first; ties to the lower row index.
#[derive(Clone, Debug, PartialEq)]
pub struct Neighbours {
    pub index: Vec<i32>,
    pub distance: Vec<f32>,
}

/// `BarnesHutTsne.nearestNeighbours` with a plain `isActive`.
pub fn nearest_neighbours(
    rows: &[f32],
    n: usize,
    dim: usize,
    k: usize,
    is_active: &mut dyn FnMut() -> bool,
) -> Option<Neighbours> {
    let mut progress = no_progress;
    let mut control = Control::new(is_active, &mut progress);
    nearest_neighbours_with(rows, n, dim, k, &mut control)
}

/// True when `(value, candidate)` sorts after `(other, other_index)`: larger distance, then index.
#[inline]
fn after(value: f32, candidate: i32, other: f32, other_index: i32) -> bool {
    value > other || (value == other && candidate > other_index)
}

/// Places `(value, candidate)` at the root of a max-heap of `size` entries and restores order.
fn sift_down(index: &mut [i32], distance: &mut [f32], size: usize, value: f32, candidate: i32) {
    let mut slot = 0usize;
    loop {
        let left = 2 * slot + 1;
        if left >= size {
            break;
        }
        let right = left + 1;
        let mut larger = left;
        if right < size && after(distance[right], index[right], distance[left], index[left]) {
            larger = right;
        }
        if !after(distance[larger], index[larger], value, candidate) {
            break;
        }
        distance[slot] = distance[larger];
        index[slot] = index[larger];
        slot = larger;
    }
    distance[slot] = value;
    index[slot] = candidate;
}

/// `offer`: one candidate into a row's max-heap of at most `index.len()` entries, `count` filled.
#[inline]
fn offer(index: &mut [i32], distance: &mut [f32], count: &mut usize, candidate: i32, value: f32) {
    if *count < index.len() {
        let mut slot = *count;
        *count += 1;
        while slot > 0 {
            let parent = (slot - 1) / 2;
            if !after(value, candidate, distance[parent], index[parent]) {
                break;
            }
            distance[slot] = distance[parent];
            index[slot] = index[parent];
            slot = parent;
        }
        distance[slot] = value;
        index[slot] = candidate;
        return;
    }
    if !after(distance[0], index[0], value, candidate) {
        return;
    }
    sift_down(index, distance, index.len(), value, candidate);
}

/// The `index.len()` rows nearest to row `i` of `rows`, nearest first, ties to the lower row, into
/// `index` and `distance`. The order of `(distance, row)` is total, so a list does not depend on
/// how it was gathered.
pub(crate) fn nearest_of(
    lanes: &RowLanes,
    rows: &[f32],
    dim: usize,
    i: usize,
    index: &mut [i32],
    distance: &mut [f32],
) {
    let k = index.len();
    let mut count = 0usize;
    lanes.distances(&rows[i * dim..(i + 1) * dim], |start, values| {
        // Rows come in ascending order: one no nearer than the farthest kept never displaces it.
        if count == k {
            let farthest = distance[0];
            let nearer = values.iter().fold(false, |any, &v| any | (v < farthest));
            if !nearer {
                return;
            }
        }
        for (l, &value) in values.iter().enumerate() {
            if start + l != i {
                offer(index, distance, &mut count, (start + l) as i32, value);
            }
        }
    });
    // Pop the max-heap into ascending order.
    for size in (1..k).rev() {
        let value = distance[size];
        let candidate = index[size];
        distance[size] = distance[0];
        index[size] = index[0];
        sift_down(index, distance, size, value, candidate);
    }
}

/// Rows one task takes: fewer on one thread, so that a cancelled layout ends as soon as before.
fn rows_per_task(threads: usize) -> usize {
    if threads == 1 {
        8
    } else {
        32
    }
}

/// `BarnesHutTsne.nearestNeighbours`: exact `k` nearest by squared euclidean distance. `None`
/// when cancelled.
///
/// The Kotlin measures each pair once and offers it to both rows; here every row measures all the
/// others, so the rows are independent of each other.
pub fn nearest_neighbours_with(
    rows: &[f32],
    n: usize,
    dim: usize,
    k: usize,
    control: &mut Control,
) -> Option<Neighbours> {
    let mut index = vec![0i32; n * k];
    let mut distance = vec![0.0f32; n * k];
    let workers = control.workers();
    let lot = rows_per_task(workers.most);
    let alive = {
        let lanes = RowLanes::new(rows, n, dim);
        let index = lots(&mut index, lot * k);
        let distance = lots(&mut distance, lot * k);
        let work = |(), task: usize| {
            let (mut index, mut distance) = (own(&index[task]), own(&distance[task]));
            let lists = index.chunks_mut(k).zip(distance.chunks_mut(k));
            for (slot, (index, distance)) in lists.enumerate() {
                nearest_of(&lanes, rows, dim, task * lot + slot, index, distance);
            }
        };
        by_rows(&workers, LayoutStage::Neighbours, n, lot, 1, control, work)
    };
    alive.then_some(Neighbours { index, distance })
}

/// `BarnesHutTsne.SparseAffinities`: symmetric sparse P in CSR form; every pair in both rows.
#[derive(Clone, Debug, PartialEq)]
pub struct SparseAffinities {
    pub start: Vec<usize>,
    pub column: Vec<i32>,
    pub value: Vec<f32>,
}

/// `BarnesHutTsne.jointProbabilities` with a plain `isActive`.
pub fn joint_probabilities(
    neighbours: &Neighbours,
    n: usize,
    k: usize,
    is_active: &mut dyn FnMut() -> bool,
) -> Option<SparseAffinities> {
    let mut progress = no_progress;
    let mut control = Control::new(is_active, &mut progress);
    joint_probabilities_with(neighbours, n, k, &mut control)
}

/// One row's conditional probabilities over its neighbours' `distances`: `Tsne.affinities`'
/// bandwidth search for the entropy `target`.
fn bandwidth(distances: &[f32], target: f32, row: &mut [f32]) {
    let mut low = 0.0f32;
    let mut high = f32::MAX;
    let mut beta = 1.0f32;
    let mut row_sum = 1.0f32;
    for _ in 0..tsne::PERPLEXITY_STEPS {
        let mut sum = 0.0f32;
        let mut entropy_sum = 0.0f32;
        for (&distance, value_out) in distances.iter().zip(row.iter_mut()) {
            let value = exp_f32(-distance * beta);
            *value_out = value;
            sum += value;
            entropy_sum += distance * value;
        }
        if sum <= 0.0 {
            sum = 1e-12;
        }
        row_sum = sum;
        let error = ln_f32(sum) + beta * entropy_sum / sum - target;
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
        if error < tsne::PERPLEXITY_TOLERANCE && error > -tsne::PERPLEXITY_TOLERANCE {
            break;
        }
    }
    for value in row.iter_mut() {
        *value /= row_sum;
    }
}

/// `BarnesHutTsne.jointProbabilities`: per-row bandwidths over the `k` neighbours with
/// `Tsne.affinities`' search, then `p_ij = (p_j|i + p_i|j) / 2n`. `None` when cancelled.
pub fn joint_probabilities_with(
    neighbours: &Neighbours,
    n: usize,
    k: usize,
    control: &mut Control,
) -> Option<SparseAffinities> {
    let effective_perplexity = tsne::PERPLEXITY.min(2.0f32.max(k as f32 / 3.0));
    let target = ln_f32(effective_perplexity);
    let mut conditional = vec![0.0f32; n * k];
    let workers = control.workers();
    let lot = rows_per_task(workers.most);
    let alive = {
        let conditional = lots(&mut conditional, lot * k);
        let work = |(), task: usize| {
            for (slot, row) in own(&conditional[task]).chunks_exact_mut(k).enumerate() {
                let base = (task * lot + slot) * k;
                bandwidth(&neighbours.distance[base..base + k], target, row);
            }
        };
        by_rows(&workers, LayoutStage::Bandwidths, n, lot, 1, control, work)
    };
    if !alive {
        return None;
    }

    // Both directions of every neighbour edge, bucketed by row; then merge duplicates.
    let mut counts = vec![0usize; n + 1];
    for i in 0..n {
        for s in 0..k {
            counts[i + 1] += 1;
            counts[neighbours.index[i * k + s] as usize + 1] += 1;
        }
    }
    for i in 0..n {
        counts[i + 1] += counts[i];
    }
    let mut cursor = counts.clone();
    // Column in the high half, Float bits in the low half: sorting groups each column and fixes
    // the order in which a pair's two conditional values are added.
    let mut packed = vec![0i64; counts[n]];
    for i in 0..n {
        for s in 0..k {
            let j = neighbours.index[i * k + s] as usize;
            let bits = i64::from(conditional[i * k + s].to_bits());
            packed[cursor[i]] = ((j as i64) << 32) | bits;
            cursor[i] += 1;
            packed[cursor[j]] = ((i as i64) << 32) | bits;
            cursor[j] += 1;
        }
    }
    let mut start = vec![0usize; n + 1];
    let mut total = 0usize;
    for i in 0..n {
        packed[counts[i]..counts[i + 1]].sort_unstable();
        let mut previous = -1i64;
        for &entry in &packed[counts[i]..counts[i + 1]] {
            let column = entry >> 32;
            if column != previous {
                total += 1;
            }
            previous = column;
        }
        start[i + 1] = total;
    }
    let mut column = vec![0i32; total];
    let mut value = vec![0.0f32; total];
    let mut out = usize::MAX;
    for i in 0..n {
        let mut previous = -1i32;
        for &entry in &packed[counts[i]..counts[i + 1]] {
            let j = (entry >> 32) as i32;
            let conditional_value = f32::from_bits(entry as u32);
            if j != previous {
                out = out.wrapping_add(1);
                column[out] = j;
                value[out] = conditional_value;
            } else {
                value[out] += conditional_value;
            }
            previous = j;
        }
    }
    let denominator = 2.0 * n as f32;
    for v in value.iter_mut() {
        *v = at_least(*v / denominator, 1e-12);
    }
    Some(SparseAffinities {
        start,
        column,
        value,
    })
}

/// Kotlin's `minOf(Float, Float)` (`Math.min`): NaN wins, `-0.0` is below `0.0`.
#[inline]
pub(crate) fn java_min(a: f32, b: f32) -> f32 {
    if a.is_nan() {
        return a;
    }
    if a == 0.0 && b == 0.0 && b.is_sign_negative() {
        return b;
    }
    if a <= b {
        a
    } else {
        b
    }
}

/// Kotlin's `maxOf(Float, Float)` (`Math.max`): NaN wins, `0.0` is above `-0.0`.
#[inline]
pub(crate) fn java_max(a: f32, b: f32) -> f32 {
    if a.is_nan() {
        return a;
    }
    if a == 0.0 && b == 0.0 && a.is_sign_negative() {
        return b;
    }
    if a >= b {
        a
    } else {
        b
    }
}

#[cfg(test)]
#[path = "barnes_hut_tsne_tests.rs"]
mod tests;
