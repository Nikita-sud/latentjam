// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The CSLS hub penalty (`SmartSnapshot.computeHubPenalty`, SmartSnapshot.kt:355-435, and `HubPass`,
//! SmartSnapshot.kt:748-835): a track's mean centred cosine to its [`HUB_TOPK`] nearest neighbours,
//! zero-meaned across the library. Up to [`HUB_ANCHOR_SAMPLE`] rows every row is a neighbour
//! candidate (exact all pairs); above it each row meets a seeded sample of that many anchors,
//! drawn by Kotlin's `Random(0x1A7E47L)` Fisher–Yates.

#![allow(clippy::needless_range_loop)]

use lj_playback::random::KotlinRandom;

use super::centred::CentredRows;
use super::kernel::{batch_dots, BatchDotProducts, Portable};
use lj_smart_kernels as kernels;

/// `SmartSnapshot.HUB_TOPK`: CSLS neighbourhood size.
pub const HUB_TOPK: usize = 10;

/// `SmartSnapshot.HUB_ROW_BLOCK`: rows scored against the anchors per pass.
pub const HUB_ROW_BLOCK: usize = 128;

/// `SmartSnapshot.HUB_ANCHOR_SAMPLE`: libraries above this many rows score against a seeded sample.
pub const HUB_ANCHOR_SAMPLE: usize = 1024;

/// `SmartSnapshot.HUB_ANCHOR_SEED`: the seed of the anchor permutation (a `Long` seed).
pub const HUB_ANCHOR_SEED: i64 = 0x1A7E47;

/// `HubPass`: one hub-penalty computation fed a block of rows at a time. The anchors are added
/// first, in candidate order ([`HubPass::anchor_row`]); every block is then scored against them and
/// [`HubPass::finish`] zero-means the result.
pub struct HubPass<'k> {
    n: usize,
    dim: usize,
    kernel: &'k dyn BatchDotProducts,
    anchors: Option<Vec<usize>>,
    candidates: usize,
    k: usize,
    penalty: Vec<f32>,
    anchor_rows: Vec<f32>,
    anchor_count: usize,
    top: Vec<f32>,
    local: Vec<usize>,
    dots: Vec<f32>,
}

impl<'k> HubPass<'k> {
    /// `HubPass(n, dim, anchorLimit, scratch, kernel)`.
    pub fn new(
        n: usize,
        dim: usize,
        anchor_limit: usize,
        kernel: &'k dyn BatchDotProducts,
    ) -> HubPass<'k> {
        let anchors = if n > anchor_limit {
            let mut perm: Vec<usize> = (0..n).collect();
            let mut rng = KotlinRandom::from_long(HUB_ANCHOR_SEED);
            for i in (1..n).rev() {
                // `nextInt(i + 1)`: `i + 1 ≤ n`, an `Int` in the Kotlin.
                let j = rng.next_int_until(i as i32 + 1) as usize;
                perm.swap(i, j);
            }
            perm.truncate(anchor_limit);
            Some(perm)
        } else {
            None
        };
        let candidates = anchors.as_ref().map_or(n, Vec::len);
        // `HUB_TOPK.coerceAtMost(candidates - 1)`, negative (no candidate) read as 0.
        let k = HUB_TOPK.min(candidates.saturating_sub(1));
        let block = HUB_ROW_BLOCK.min(n);
        HubPass {
            n,
            dim,
            kernel,
            anchors,
            candidates,
            k,
            penalty: vec![0f32; n],
            anchor_rows: Vec::new(),
            anchor_count: 0,
            top: vec![0f32; block * k],
            local: (0..block).collect(),
            dots: vec![0f32; block],
        }
    }

    /// `candidates`: the anchors each row meets.
    pub fn candidates(&self) -> usize {
        self.candidates
    }

    /// `k`: neighbours averaged (0: no penalty).
    pub fn k(&self) -> usize {
        self.k
    }

    /// `anchorRow(c)`: the row of candidate `c`.
    pub fn anchor_row(&self, c: usize) -> usize {
        self.anchors.as_ref().map_or(c, |a| a[c])
    }

    /// `addAnchor(row)`: the next candidate's centred row (`dim` floats; others are ignored).
    pub fn add_anchor(&mut self, row: &[f32]) {
        if self.k == 0 || row.len() != self.dim {
            return;
        }
        self.anchor_rows.extend_from_slice(row);
        self.anchor_count += 1;
    }

    /// `sealAnchors()`: no more anchors.
    pub fn seal_anchors(&mut self) {
        self.anchor_rows.shrink_to_fit();
    }

    /// `score(rows, start, count)`: scores rows `start..start + count` (at most [`HUB_ROW_BLOCK`]),
    /// laid out end to end in `rows`. Does nothing when the block does not fit or not every anchor
    /// was added.
    pub fn score(&mut self, rows: &[f32], start: usize, count: usize) {
        let (dim, k) = (self.dim, self.k);
        if k == 0
            || count > self.local.len()
            || rows.len() < count * dim
            || start + count > self.n
            || self.anchor_count != self.candidates
        {
            return;
        }
        self.top[..count * k].fill(f32::NEG_INFINITY);
        for c in 0..self.candidates {
            let j = self.anchor_row(c);
            let values = &self.anchor_rows[c * dim..(c + 1) * dim];
            if !self
                .kernel
                .compute(rows, dim, values, 0, &self.local, count, &mut self.dots)
            {
                batch_dots(rows, dim, values, 0, &self.local, count, &mut self.dots);
            }
            for r in 0..count {
                if j == start + r {
                    continue;
                }
                let dot = self.dots[r];
                let t0 = r * k;
                let mut min_idx = 0;
                for t in 1..k {
                    if self.top[t0 + t] < self.top[t0 + min_idx] {
                        min_idx = t;
                    }
                }
                if dot > self.top[t0 + min_idx] {
                    self.top[t0 + min_idx] = dot;
                }
            }
        }
        for r in 0..count {
            let mut sum = 0f32;
            for t in 0..k {
                sum += self.top[r * k + t];
            }
            self.penalty[start + r] = sum / k as f32;
        }
    }

    /// `finish()`: the penalties, zero-meaned across the library (a float mean, rows in order).
    pub fn finish(mut self) -> Vec<f32> {
        let mut mean = 0f32;
        for &v in &self.penalty {
            mean += v;
        }
        mean /= self.n as f32;
        for v in self.penalty.iter_mut() {
            *v -= mean;
        }
        self.penalty
    }
}

/// `computeHubPenalty(centered: CentredRows, anchorLimit, scratch, kernel)`: the anchors centred once,
/// then every row scored against them, rows in blocks spread over [`crate::parallel`]'s workers.
///
/// The floats are [`HubPass`]'s (kept as the reference; `tests/snapshot_hub_parallel.rs` compares the two
/// bit for bit, the golden replay end to end):
/// - each row's dot product with each anchor is the one `batch_dots` sums ([`kernels::anchor_dots_4`]:
///   eight anchors side by side, each sum on its own, `d` ascending from `+0.0`);
/// - each row meets the anchors in candidate order, skipping itself, through the same top-k update
///   (the first smallest kept value is replaced by a larger dot), and averages its top values in
///   slot order: a row's penalty depends on that row alone, so the block a row falls in, and the
///   thread that takes the block, change nothing;
/// - the zero-meaning runs over the rows in order, as [`HubPass::finish`].
///
/// `kernel` is not called: a platform kernel must give `batch_dots`' floats, which this pass gives.
pub fn compute_hub_penalty(
    centered: &CentredRows,
    anchor_limit: usize,
    kernel: &dyn BatchDotProducts,
) -> Vec<f32> {
    let n = centered.size();
    let dim = centered.dim();
    let pass = HubPass::new(n, dim, anchor_limit, kernel);
    let k = pass.k();
    if k == 0 {
        return vec![0f32; n];
    }
    let candidates = pass.candidates();
    let anchor_rows: Vec<usize> = (0..candidates).map(|c| pass.anchor_row(c)).collect();
    drop(pass);
    let mut anchors = vec![0f32; candidates * dim];
    for (c, &row) in anchor_rows.iter().enumerate() {
        centered.copy_row(row, &mut anchors, c * dim);
    }
    let groups = kernels::transpose_anchors(&anchors, dim);
    drop(anchors);
    let blocks = crate::parallel::map_ranges(n, HUB_BLOCK, |range| {
        hub_block(centered, range, &groups, &anchor_rows, k)
    });
    let mut penalty: Vec<f32> = Vec::with_capacity(n);
    for b in blocks {
        penalty.extend(b);
    }
    // `finish()`.
    let mut mean = 0f32;
    for &v in &penalty {
        mean += v;
    }
    mean /= n as f32;
    for v in penalty.iter_mut() {
        *v -= mean;
    }
    penalty
}

/// Rows scored per task of [`compute_hub_penalty`].
const HUB_BLOCK: usize = 64;

/// The mean of the `k` best dots of each row of `range` against the anchors (`HubPass.score`).
fn hub_block(
    centered: &CentredRows,
    range: std::ops::Range<usize>,
    groups: &[f32],
    anchor_rows: &[usize],
    k: usize,
) -> Vec<f32> {
    let dim = centered.dim();
    let (start, count) = (range.start, range.len());
    let mut rows = vec![0f32; count * dim];
    for r in 0..count {
        centered.copy_row(start + r, &mut rows, r * dim);
    }
    let mut top = vec![f32::NEG_INFINITY; count * k];
    let lanes_per_group = kernels::LANES;
    let group_len = dim * lanes_per_group;
    // `HubPass.score`'s update for row `r` meeting anchors `first..` with `dots`.
    let mut meet = |r: usize, first: usize, dots: &[f32]| {
        let top = &mut top[r * k..(r + 1) * k];
        for (l, &dot) in dots.iter().enumerate() {
            if anchor_rows[first + l] == start + r {
                continue;
            }
            let mut min_idx = 0;
            for t in 1..k {
                if top[t] < top[min_idx] {
                    min_idx = t;
                }
            }
            if dot > top[min_idx] {
                top[min_idx] = dot;
            }
        }
    };
    for (g, group) in groups.chunks_exact(group_len).enumerate() {
        let first = g * lanes_per_group;
        let live = lanes_per_group.min(anchor_rows.len() - first);
        let mut r = 0;
        while r + 4 <= count {
            let quad: [&[f32]; 4] =
                std::array::from_fn(|q| &rows[(r + q) * dim..(r + q + 1) * dim]);
            let dots = kernels::anchor_dots_4(quad, group, dim);
            for (q, d) in dots.iter().enumerate() {
                meet(r + q, first, &d[..live]);
            }
            r += 4;
        }
        while r < count {
            let dots = kernels::anchor_dots_1(&rows[r * dim..(r + 1) * dim], group, dim);
            meet(r, first, &dots[..live]);
            r += 1;
        }
    }
    (0..count)
        .map(|r| {
            let mut sum = 0f32;
            for t in 0..k {
                sum += top[r * k + t];
            }
            sum / k as f32
        })
        .collect()
}

/// The reference form of [`compute_hub_penalty`]: [`HubPass`] fed [`HUB_ROW_BLOCK`] rows at a time,
/// one anchor at a time through `kernel` (as the Kotlin runs it).
pub fn compute_hub_penalty_reference(
    centered: &CentredRows,
    anchor_limit: usize,
    kernel: &dyn BatchDotProducts,
) -> Vec<f32> {
    let n = centered.size();
    let dim = centered.dim();
    let mut pass = HubPass::new(n, dim, anchor_limit, kernel);
    if pass.k() == 0 {
        return vec![0f32; n];
    }
    let mut row = vec![0f32; dim];
    for c in 0..pass.candidates() {
        centered.copy_row(pass.anchor_row(c), &mut row, 0);
        pass.add_anchor(&row);
    }
    pass.seal_anchors();
    let mut rows = vec![0f32; HUB_ROW_BLOCK.min(n) * dim];
    let mut start = 0;
    while start < n {
        let count = HUB_ROW_BLOCK.min(n - start);
        for r in 0..count {
            centered.copy_row(start + r, &mut rows, r * dim);
        }
        pass.score(&rows, start, count);
        start += count;
    }
    pass.finish()
}

/// `computeHubPenalty(centered: FloatArray, n, anchorLimit)`: over a dense matrix of `n` centred
/// rows, `AUDIO_DIM` wide. `None` when the matrix is not `n × AUDIO_DIM` (the Kotlin `require`).
pub fn compute_hub_penalty_matrix(
    centered: &[f32],
    n: usize,
    anchor_limit: usize,
) -> Option<Vec<f32>> {
    let dim = super::AUDIO_DIM;
    if Some(centered.len()) != n.checked_mul(dim) {
        return None;
    }
    let rows = CentredRows::matrix(centered.to_vec(), dim, None);
    Some(compute_hub_penalty(&rows, anchor_limit, &Portable))
}
