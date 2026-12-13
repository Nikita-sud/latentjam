// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// raw_distance is derived from knncolle (include/knncolle/distances.hpp, EuclideanDistance),
// Copyright (c) 2023 Aaron Lun, MIT License.

//! Nearest neighbours, as `ljmap.cc` finds them: knncolle's VP-tree, Euclidean, `f32`.

pub mod bruteforce;
mod queue;
pub mod vptree;

use crate::parallel;
use crate::{Progress, Stage};

pub use vptree::{VpSearcher, VpTree};

/// Every point's neighbours as `(index, value)`: distances after the search, probabilities
/// after the affinity step (qdtsne's `NeighborList<int, float>`).
pub type NeighborList = Vec<Vec<(u32, f32)>>;

/// An allocation the crate asked for with `try_reserve` was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapAlloc;

/// knncolle's `EuclideanDistance::raw`: the sum of squared differences, in order, in `f32`.
#[inline]
pub fn raw_distance(x: &[f32], y: &[f32]) -> f32 {
    let mut out = 0f32;
    for (a, b) in x.iter().zip(y) {
        let delta = a - b;
        out += delta * delta;
    }
    out
}

pub(crate) enum KnnStop {
    Cancelled,
    Alloc,
}

/// The `k` nearest neighbours of every row, as the loop in `ljmap.cc` collects them. `control`
/// is called with `Stage::Neighbors` before every query, on this thread and in query order,
/// whatever `threads` is; with several threads the queries run in blocks, so a cancel is
/// noticed at the end of the block in flight.
pub(crate) fn neighbors(
    rows: &[f32],
    n: usize,
    dim: usize,
    k: usize,
    threads: usize,
    control: &mut dyn FnMut(Progress) -> bool,
) -> Result<NeighborList, KnnStop> {
    let tree = VpTree::build(rows, n, dim).map_err(|_| KnnStop::Alloc)?;
    let mut lists: NeighborList = Vec::new();
    lists.try_reserve_exact(n).map_err(|_| KnnStop::Alloc)?;
    lists.resize_with(n, Vec::new);
    let block = if threads <= 1 { 1 } else { 64 * threads };
    let mut start = 0;
    while start < n {
        let end = (start + block).min(n);
        for i in start..end {
            if !control(Progress {
                stage: Stage::Neighbors,
                done: i,
                total: n,
            }) {
                return Err(KnnStop::Cancelled);
            }
        }
        let slice = &mut lists[start..end];
        let ranges = parallel::ranges(threads, end - start);
        let chunks = parallel::split(slice, &ranges, 1);
        let tree = &tree;
        parallel::run(&ranges, chunks, |offset, chunk: &mut [Vec<(u32, f32)>]| {
            let mut searcher = tree.searcher();
            let (mut indices, mut distances) = (Vec::new(), Vec::new());
            for (j, out) in chunk.iter_mut().enumerate() {
                searcher.search(start + offset + j, k, &mut indices, &mut distances);
                out.reserve_exact(k);
                out.extend(indices.iter().copied().zip(distances.iter().copied()));
            }
        });
        start = end;
    }
    Ok(lists)
}
