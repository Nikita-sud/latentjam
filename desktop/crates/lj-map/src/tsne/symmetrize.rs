// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from qdtsne (include/qdtsne/symmetrize.hpp), Copyright (c) 2021 Aaron Lun,
// MIT License.

//! `P = (P + Pᵀ) / (2 · sum)` over the sparse neighbour lists, in qdtsne's order.

use crate::knn::NeighborList;
use std::cmp::Ordering;

/// `std::pair<int, float>::operator<`.
fn pair_order(a: &(u32, f32), b: &(u32, f32)) -> Ordering {
    match a.0.cmp(&b.0) {
        Ordering::Equal => {
            if a.1 < b.1 {
                Ordering::Less
            } else if b.1 < a.1 {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        }
        other => other,
    }
}

/// Symmetrizes in place. Lists may grow (a neighbour that does not list `i` gains `i`).
pub fn symmetrize_matrix(x: &mut NeighborList) {
    let num_points = x.len();
    let mut last = vec![0usize; num_points];
    let mut original = vec![0usize; num_points];

    let mut total = 0f32;
    for i in 0..num_points {
        let current = &mut x[i];
        // Indices within a list are unique, so any correct sort gives std::sort's result.
        current.sort_unstable_by(pair_order);
        original[i] = current.len();
        for y in current.iter() {
            total += y.1;
        }
    }

    for i in 0..num_points {
        // The C++ range-for also visits entries appended to x[i] by earlier points.
        let mut slot = 0;
        while slot < x[i].len() {
            let (j, value) = x[i][slot];
            let j = j as usize;
            let limits = original[j];
            let mut curlast = last[j];
            while curlast < limits && (x[j][curlast].0 as usize) < i {
                curlast += 1;
            }
            last[j] = curlast;
            if curlast < limits && x[j][curlast].0 as usize == i {
                if i < j {
                    let combined = value + x[j][curlast].1;
                    x[i][slot].1 = combined;
                    x[j][curlast].1 = combined;
                }
            } else {
                x[j].push((i as u32, value));
            }
            slot += 1;
        }
    }

    total *= 2.0;
    for current in x.iter_mut() {
        for y in current.iter_mut() {
            y.1 /= total;
        }
        current.sort_unstable_by(pair_order);
    }
}
