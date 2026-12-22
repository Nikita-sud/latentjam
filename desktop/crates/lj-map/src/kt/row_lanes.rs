// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Squared distances from one row to every row of a matrix, [`LANES`] rows at a time.
//!
//! Each distance is the plain loop's: `sum += (a[d] - b[d])²` from the first column to the last,
//! in `f32`. Only different pairs run side by side, so every value keeps its bits (and
//! `(a - b)² == (b - a)²` makes the order of the two rows irrelevant).

use std::array::from_fn;

use super::lanes::F4;

/// Rows measured side by side.
pub(crate) const LANES: usize = 16;

/// A row-major `n x dim` matrix, regrouped so that [`LANES`] rows' values of a column lie together.
pub(crate) struct RowLanes {
    /// `dim` groups per block of rows; the last block is padded with zeros.
    groups: Vec<[F4; LANES / 4]>,
    n: usize,
    dim: usize,
}

impl RowLanes {
    pub(crate) fn new(rows: &[f32], n: usize, dim: usize) -> RowLanes {
        let blocks = n.div_ceil(LANES);
        let mut groups = Vec::with_capacity(blocks * dim);
        for b in 0..blocks {
            let value = |lane: usize, d: usize| match b * LANES + lane {
                i if i < n => rows[i * dim + d],
                _ => 0.0,
            };
            for d in 0..dim {
                groups.push(from_fn(|g| F4::new(from_fn(|l| value(g * 4 + l, d)))));
            }
        }
        RowLanes { groups, n, dim }
    }

    /// `each(start, distances)` for every block of rows `start..start + distances.len()`, in order:
    /// their squared distances to `row`.
    #[inline(always)]
    pub(crate) fn distances(&self, row: &[f32], mut each: impl FnMut(usize, &[f32])) {
        let row = &row[..self.dim];
        for (b, block) in self.groups.chunks_exact(self.dim).enumerate() {
            let mut sums = [F4::splat(0.0); LANES / 4];
            for (group, &value) in block.iter().zip(row) {
                let value = F4::splat(value);
                for (sum, &other) in sums.iter_mut().zip(group) {
                    let delta = value - other;
                    *sum = *sum + delta * delta;
                }
            }
            let mut distances = [0.0f32; LANES];
            for (four, sum) in distances.as_chunks_mut::<4>().0.iter_mut().zip(sums) {
                *four = sum.array();
            }
            let start = b * LANES;
            each(start, &distances[..LANES.min(self.n - start)]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_distance_has_the_plain_loops_bits() {
        for (n, dim) in [(1, 3), (15, 1), (16, 50), (17, 7), (100, 50)] {
            let rows: Vec<f32> = (0..n * dim)
                .map(|i| ((i * 7919 % 1000) as f32 - 500.0) * 0.013)
                .collect();
            let lanes = RowLanes::new(&rows, n, dim);
            for i in 0..n {
                let mut next = 0;
                lanes.distances(&rows[i * dim..(i + 1) * dim], |start, distances| {
                    assert_eq!(start, next);
                    for (l, value) in distances.iter().enumerate() {
                        let j = start + l;
                        let mut sum = 0.0f32;
                        for d in 0..dim {
                            let delta = rows[i.min(j) * dim + d] - rows[i.max(j) * dim + d];
                            sum += delta * delta;
                        }
                        assert_eq!(value.to_bits(), sum.to_bits(), "{i} to {j}");
                    }
                    next += distances.len();
                });
                assert_eq!(next, n);
            }
        }
    }
}
