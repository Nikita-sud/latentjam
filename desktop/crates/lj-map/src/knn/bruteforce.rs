// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from knncolle (include/knncolle/Bruteforce.hpp), Copyright (c) 2023 Aaron Lun,
// MIT License.

//! knncolle's brute-force search with the Euclidean metric. `ljmap.cc` does not use it; it is
//! here as the exact oracle the VP-tree is tested against.
//!
//! Note the one place where it can legitimately differ from the VP-tree: it ranks by the squared
//! distance and takes the square root afterwards, the tree ranks by the root. Two different
//! squared distances whose roots round to the same `f32` then break the tie by index in the
//! tree but not here.

use super::queue::NeighborQueue;
use super::raw_distance;

/// The `k` nearest neighbours of row `i` of `rows` (`n * dim`), itself excluded, ascending.
/// Requires `1 <= k < n`.
pub fn search(rows: &[f32], n: usize, dim: usize, i: usize, k: usize) -> (Vec<u32>, Vec<f32>) {
    let mut nearest = NeighborQueue::new();
    nearest.reset(k + 1);
    let query = &rows[i * dim..i * dim + dim];
    let mut threshold = f32::INFINITY;
    for x in 0..n {
        let raw = raw_distance(query, &rows[x * dim..x * dim + dim]);
        if raw <= threshold {
            nearest.add(x as u32, raw);
            if nearest.is_full() {
                threshold = nearest.limit();
            }
        }
    }
    let (mut indices, mut distances) = (Vec::new(), Vec::new());
    nearest.report_without(i as u32, &mut indices, &mut distances);
    for d in &mut distances {
        *d = d.sqrt();
    }
    (indices, distances)
}
