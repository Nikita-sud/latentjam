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
/// then [`HUB_ROW_BLOCK`] rows at a time scored against them.
pub fn compute_hub_penalty(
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
