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

use super::fdlibm::{exp_f32, ln_f32};
use super::layout_progress::{no_progress, Control, LayoutStage};
use super::tsne::{self, at_least};

/// `BarnesHutTsne.THETA`: the paper's accuracy/speed trade-off.
pub const THETA: f32 = 0.5;
/// `BarnesHutTsne.NEIGHBORS`: three times the perplexity.
pub const NEIGHBORS: usize = 60;
/// `BarnesHutTsne.MAX_DEPTH`: cells holding exact duplicates stop splitting here.
const MAX_DEPTH: usize = 32;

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
    let mut repulsion = vec![0.0f32; n * 2];
    let mut tree = QuadTree::new(n);

    for iteration in 0..iterations {
        if !control.is_active() {
            break;
        }
        let scale = if iteration < exaggeration_iterations {
            tsne::EXAGGERATION
        } else {
            1.0
        };
        tree.build(y);
        let mut normalizer = 0.0f64;
        for i in 0..n {
            normalizer += tree.repel(i, y, &mut repulsion);
        }
        let sum = if normalizer <= 0.0 {
            1e-12f32
        } else {
            normalizer as f32
        };
        for i in 0..n {
            let ix = y[i * 2];
            let iy = y[i * 2 + 1];
            let mut ax = 0.0f32;
            let mut ay = 0.0f32;
            for edge in p.start[i]..p.start[i + 1] {
                let j = p.column[edge] as usize;
                let dx = ix - y[j * 2];
                let dy = iy - y[j * 2 + 1];
                let force = p.value[edge] / (1.0 + dx * dx + dy * dy);
                ax += force * dx;
                ay += force * dy;
            }
            grad[i * 2] = 4.0 * (scale * ax - repulsion[i * 2] / sum);
            grad[i * 2 + 1] = 4.0 * (scale * ay - repulsion[i * 2 + 1] / sum);
        }
        tsne::update(
            y,
            n,
            &grad,
            &mut gains,
            &mut velocity,
            iteration + schedule_offset,
        );
        control.report(LayoutStage::Optimize, iteration + 1, iterations);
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

/// `offer`: one candidate into row `row`'s bounded max-heap.
#[allow(clippy::too_many_arguments)]
#[inline]
fn offer(
    index: &mut [i32],
    distance: &mut [f32],
    filled: &mut [usize],
    k: usize,
    row: usize,
    candidate: i32,
    value: f32,
) {
    let base = row * k;
    let heap_index = &mut index[base..base + k];
    let heap_distance = &mut distance[base..base + k];
    let count = filled[row];
    if count < k {
        let mut slot = count;
        filled[row] = count + 1;
        while slot > 0 {
            let parent = (slot - 1) / 2;
            if !after(value, candidate, heap_distance[parent], heap_index[parent]) {
                break;
            }
            heap_distance[slot] = heap_distance[parent];
            heap_index[slot] = heap_index[parent];
            slot = parent;
        }
        heap_distance[slot] = value;
        heap_index[slot] = candidate;
        return;
    }
    if !after(heap_distance[0], heap_index[0], value, candidate) {
        return;
    }
    sift_down(heap_index, heap_distance, k, value, candidate);
}

/// `BarnesHutTsne.nearestNeighbours`: exact `k` nearest by squared euclidean distance; each pair
/// is measured once and offered to both rows. `None` when cancelled.
pub fn nearest_neighbours_with(
    rows: &[f32],
    n: usize,
    dim: usize,
    k: usize,
    control: &mut Control,
) -> Option<Neighbours> {
    let mut index = vec![0i32; n * k];
    let mut distance = vec![0.0f32; n * k];
    let mut filled = vec![0usize; n];
    for i in 0..n {
        if !control.is_active() {
            return None;
        }
        let a = i * dim;
        for j in i + 1..n {
            let b = j * dim;
            let mut sum = 0.0f32;
            for d in 0..dim {
                let delta = rows[a + d] - rows[b + d];
                sum += delta * delta;
            }
            offer(&mut index, &mut distance, &mut filled, k, i, j as i32, sum);
            offer(&mut index, &mut distance, &mut filled, k, j, i as i32, sum);
        }
        control.report(LayoutStage::Neighbours, i + 1, n);
    }
    // Pop each max-heap into ascending order, so a row never depends on how it was filled.
    for i in 0..n {
        let base = i * k;
        let heap_index = &mut index[base..base + k];
        let heap_distance = &mut distance[base..base + k];
        for size in (1..k).rev() {
            let value = heap_distance[size];
            let candidate = heap_index[size];
            heap_distance[size] = heap_distance[0];
            heap_index[size] = heap_index[0];
            sift_down(heap_index, heap_distance, size, value, candidate);
        }
    }
    Some(Neighbours { index, distance })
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
    let mut row = vec![0.0f32; k];
    for i in 0..n {
        if !control.is_active() {
            return None;
        }
        let base = i * k;
        let mut low = 0.0f32;
        let mut high = f32::MAX;
        let mut beta = 1.0f32;
        let mut row_sum = 1.0f32;
        for _ in 0..tsne::PERPLEXITY_STEPS {
            let mut sum = 0.0f32;
            let mut entropy_sum = 0.0f32;
            for s in 0..k {
                let distance = neighbours.distance[base + s];
                let value = exp_f32(-distance * beta);
                row[s] = value;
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
        for s in 0..k {
            conditional[base + s] = row[s] / row_sum;
        }
        control.report(LayoutStage::Bandwidths, i + 1, n);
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

/// `BarnesHutTsne.QuadTree`: a region quadtree over the current 2-D positions in flat arrays,
/// rebuilt in place. Each node owns a contiguous range of `order`; a node's children are four
/// consecutive nodes.
pub struct QuadTree {
    n: usize,
    order: Vec<i32>,
    scratch: Vec<i32>,
    min_x: Vec<f32>,
    min_y: Vec<f32>,
    side: Vec<f32>,
    mass_x: Vec<f32>,
    mass_y: Vec<f32>,
    first: Vec<usize>,
    last: Vec<usize>,
    child: Vec<i32>,
    depth: Vec<usize>,
    nodes: usize,
    stack: Vec<usize>,
    pending: Vec<usize>,
}

impl QuadTree {
    /// A tree for `n` points.
    pub fn new(n: usize) -> QuadTree {
        let capacity = 4 * n + 4;
        QuadTree {
            n,
            order: vec![0; n],
            scratch: vec![0; n],
            min_x: vec![0.0; capacity],
            min_y: vec![0.0; capacity],
            side: vec![0.0; capacity],
            mass_x: vec![0.0; capacity],
            mass_y: vec![0.0; capacity],
            first: vec![0; capacity],
            last: vec![0; capacity],
            child: vec![0; capacity],
            depth: vec![0; capacity],
            nodes: 0,
            stack: vec![0; 4 * MAX_DEPTH + 8],
            pending: vec![0; 4 * MAX_DEPTH + 8],
        }
    }

    /// `build`: the tree over `y` (`n x 2`).
    pub fn build(&mut self, y: &[f32]) {
        let n = self.n;
        let mut low_x = f32::MAX;
        let mut low_y = f32::MAX;
        let mut high_x = -f32::MAX;
        let mut high_y = -f32::MAX;
        for i in 0..n {
            self.order[i] = i as i32;
            low_x = java_min(low_x, y[i * 2]);
            high_x = java_max(high_x, y[i * 2]);
            low_y = java_min(low_y, y[i * 2 + 1]);
            high_y = java_max(high_y, y[i * 2 + 1]);
        }
        let span = java_max(high_x - low_x, high_y - low_y);
        self.nodes = 0;
        let root = self.add(low_x, low_y, span * 1.0001 + 1e-6, 0, n, 0);
        let mut top = 0usize;
        self.pending[top] = root;
        top += 1;
        while top > 0 {
            top -= 1;
            let node = self.pending[top];
            self.summarize(node, y);
            if self.last[node] - self.first[node] < 2 || self.depth[node] >= MAX_DEPTH {
                continue;
            }
            let half = self.side[node] / 2.0;
            let mid_x = self.min_x[node] + half;
            let mid_y = self.min_y[node] + half;
            let begin = self.first[node];
            let end = self.last[node];
            let mut quadrant_counts = [0usize; 4];
            let mut offsets = [0usize; 4];
            for m in begin..end {
                quadrant_counts[quadrant(self.order[m] as usize, y, mid_x, mid_y)] += 1;
            }
            offsets[0] = begin;
            for q in 1..4 {
                offsets[q] = offsets[q - 1] + quadrant_counts[q - 1];
            }
            let bounds = offsets;
            for m in begin..end {
                let point = self.order[m];
                let q = quadrant(point as usize, y, mid_x, mid_y);
                self.scratch[offsets[q]] = point;
                offsets[q] += 1;
            }
            self.order[begin..end].copy_from_slice(&self.scratch[begin..end]);
            self.ensure_capacity(self.nodes + 4);
            let children = self.nodes;
            for q in 0..4 {
                let x = self.min_x[node] + if q & 1 == 1 { half } else { 0.0 };
                let yy = self.min_y[node] + if q & 2 == 2 { half } else { 0.0 };
                let level = self.depth[node] + 1;
                self.add(
                    x,
                    yy,
                    half,
                    bounds[q],
                    bounds[q] + quadrant_counts[q],
                    level,
                );
            }
            self.child[node] = children as i32;
            // Reverse order keeps the depth-first stack bounded by 3 per level.
            for q in (0..4).rev() {
                if quadrant_counts[q] > 0 {
                    self.pending[top] = children + q;
                    top += 1;
                }
            }
        }
    }

    /// `repel`: adds point `i`'s unnormalized repulsion `sum_j w_ij^2 (y_i - y_j)` into
    /// `out[i * 2..]` and returns its share of the normalizer `sum_j w_ij`, `w = 1 / (1 + d^2)`.
    pub fn repel(&mut self, i: usize, y: &[f32], out: &mut [f32]) -> f64 {
        self.repel_at(y[i * 2], y[i * 2 + 1], i as i32, y, out, i)
    }

    /// `repelAt`: [`repel`](Self::repel) for a point at `(ix, iy)` that may not be in the tree;
    /// `skip` is the tree row to leave out (-1 for none), the result goes to `out[slot * 2..]`.
    pub fn repel_at(
        &mut self,
        ix: f32,
        iy: f32,
        skip: i32,
        y: &[f32],
        out: &mut [f32],
        slot: usize,
    ) -> f64 {
        let mut rx = 0.0f32;
        let mut ry = 0.0f32;
        let mut z = 0.0f32;
        let mut top = 0usize;
        self.stack[top] = 0;
        top += 1;
        while top > 0 {
            top -= 1;
            let node = self.stack[top];
            let count = self.last[node] - self.first[node];
            if count == 0 {
                continue;
            }
            if self.child[node] < 0 {
                for m in self.first[node]..self.last[node] {
                    let j = self.order[m];
                    if j == skip {
                        continue;
                    }
                    let j = j as usize;
                    let dx = ix - y[j * 2];
                    let dy = iy - y[j * 2 + 1];
                    let w = 1.0 / (1.0 + dx * dx + dy * dy);
                    z += w;
                    rx += w * w * dx;
                    ry += w * w * dy;
                }
                continue;
            }
            let dx = ix - self.mass_x[node];
            let dy = iy - self.mass_y[node];
            let squared = dx * dx + dy * dy;
            // A cell containing i can never pass: its centre of mass is within side * sqrt(2).
            if self.side[node] * self.side[node] < THETA * THETA * squared {
                let w = 1.0 / (1.0 + squared);
                let weight = count as f32 * w;
                z += weight;
                rx += weight * w * dx;
                ry += weight * w * dy;
            } else {
                let children = self.child[node] as usize;
                for q in (0..4).rev() {
                    self.stack[top] = children + q;
                    top += 1;
                }
            }
        }
        out[slot * 2] = rx;
        out[slot * 2 + 1] = ry;
        f64::from(z)
    }

    fn summarize(&mut self, node: usize, y: &[f32]) {
        let mut sx = 0.0f64;
        let mut sy = 0.0f64;
        for m in self.first[node]..self.last[node] {
            let point = self.order[m] as usize;
            sx += f64::from(y[point * 2]);
            sy += f64::from(y[point * 2 + 1]);
        }
        let count = self.last[node] - self.first[node];
        if count > 0 {
            self.mass_x[node] = (sx / count as f64) as f32;
            self.mass_y[node] = (sy / count as f64) as f32;
        }
    }

    fn add(&mut self, x: f32, y: f32, size: f32, begin: usize, end: usize, level: usize) -> usize {
        self.ensure_capacity(self.nodes + 1);
        let node = self.nodes;
        self.nodes += 1;
        self.min_x[node] = x;
        self.min_y[node] = y;
        self.side[node] = size;
        self.first[node] = begin;
        self.last[node] = end;
        self.child[node] = -1;
        self.depth[node] = level;
        node
    }

    fn ensure_capacity(&mut self, required: usize) {
        let capacity = self.min_x.len();
        if required <= capacity {
            return;
        }
        let capacity = required.max(capacity * 2);
        self.min_x.resize(capacity, 0.0);
        self.min_y.resize(capacity, 0.0);
        self.side.resize(capacity, 0.0);
        self.mass_x.resize(capacity, 0.0);
        self.mass_y.resize(capacity, 0.0);
        self.first.resize(capacity, 0);
        self.last.resize(capacity, 0);
        self.child.resize(capacity, 0);
        self.depth.resize(capacity, 0);
    }
}

#[inline]
fn quadrant(point: usize, y: &[f32], mid_x: f32, mid_y: f32) -> usize {
    (if y[point * 2] >= mid_x { 1 } else { 0 }) | (if y[point * 2 + 1] >= mid_y { 2 } else { 0 })
}

#[cfg(test)]
#[path = "barnes_hut_tsne_tests.rs"]
mod tests;
