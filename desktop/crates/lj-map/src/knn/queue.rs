// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from knncolle (include/knncolle/NeighborQueue.hpp), Copyright (c) 2023 Aaron Lun,
// MIT License.

//! knncolle's `NeighborQueue`: a max-heap of `(distance, index)` that keeps the `k` smallest.
//!
//! The C++ uses `std::priority_queue<std::pair<Distance, Index>>`. Pairs order by distance, then
//! by index, and indices are unique, so the top is always one definite element: which elements
//! stay and the order they come out in do not depend on the heap's internals, and Rust's
//! `BinaryHeap` gives the same results.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Entry {
    pub distance: f32,
    pub index: u32,
}

impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Entry {}
impl PartialOrd for Entry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Entry {
    /// `std::pair<float, int>::operator<`: distance first (with `<` only, as C++), then index.
    fn cmp(&self, other: &Self) -> Ordering {
        if self.distance < other.distance {
            Ordering::Less
        } else if other.distance < self.distance {
            Ordering::Greater
        } else {
            self.index.cmp(&other.index)
        }
    }
}

pub(crate) struct NeighborQueue {
    heap: BinaryHeap<Entry>,
    capacity: usize,
    full: bool,
}

impl NeighborQueue {
    pub fn new() -> Self {
        Self {
            heap: BinaryHeap::new(),
            capacity: 1,
            full: false,
        }
    }

    pub fn reset(&mut self, k: usize) {
        self.capacity = k;
        self.full = false;
        self.heap.clear();
    }

    pub fn is_full(&self) -> bool {
        self.full
    }

    /// The largest kept distance. Only called when full (so never empty).
    pub fn limit(&self) -> f32 {
        self.heap.peek().map_or(f32::INFINITY, |e| e.distance)
    }

    pub fn add(&mut self, index: u32, distance: f32) {
        self.heap.push(Entry { distance, index });
        if self.full {
            self.heap.pop();
        } else if self.heap.len() == self.capacity {
            self.full = true;
        }
    }

    /// `report(indices, distances, self)`: ascending, `own` removed (its first occurrence); if
    /// `own` was not among them (too many duplicates), the farthest is dropped instead.
    pub fn report_without(&mut self, own: u32, indices: &mut Vec<u32>, distances: &mut Vec<f32>) {
        indices.clear();
        distances.clear();
        let mut found = false;
        while let Some(top) = self.heap.pop() {
            if !found && top.index == own {
                found = true;
            } else {
                indices.push(top.index);
                distances.push(top.distance);
            }
        }
        indices.reverse();
        distances.reverse();
        if !found {
            indices.pop();
            distances.pop();
        }
    }
}
