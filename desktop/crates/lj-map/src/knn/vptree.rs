// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from knncolle (include/knncolle/Vptree.hpp, distances.hpp), Copyright (c) 2023
// Aaron Lun, MIT License. knncolle adapts http://stevehanov.ca/blog/index.php?id=130.

//! knncolle's vantage-point tree with the Euclidean metric, `f32` data and distances, the
//! default seed (`1234567890 * n + dim`) and libc++'s `nth_element`, as `ljmap.cc` builds it.

use super::queue::NeighborQueue;
use super::{raw_distance, MapAlloc};
use crate::mt19937::Mt19937_64;
use crate::nth_element::nth_element;

const TERMINAL: u32 = 0;

#[derive(Clone, Copy, Default)]
struct Node {
    radius: f32,
    index: u32,
    left: u32,
    right: u32,
}

/// A built tree. Holds its own copy of the rows, reordered by node.
pub struct VpTree {
    dim: usize,
    n: usize,
    data: Vec<f32>,
    nodes: Vec<Node>,
    new_locations: Vec<u32>,
}

/// Reusable search state (knncolle's `VptreeSearcher`).
pub struct VpSearcher<'a> {
    tree: &'a VpTree,
    nearest: NeighborQueue,
    history: Vec<(bool, u32)>,
}

impl VpTree {
    /// Builds the tree over `rows` (`n * dim`, row-major). `n` must fit in `u32`.
    pub fn build(rows: &[f32], n: usize, dim: usize) -> Result<Self, MapAlloc> {
        let mut data = Vec::new();
        data.try_reserve_exact(n * dim).map_err(|_| MapAlloc)?;
        data.extend_from_slice(&rows[..n * dim]);
        let mut tree = Self {
            dim,
            n,
            data,
            nodes: Vec::new(),
            new_locations: Vec::new(),
        };
        if n > 0 {
            tree.build_nodes()?;
            tree.reorder()?;
        }
        Ok(tree)
    }

    fn build_nodes(&mut self) -> Result<(), MapAlloc> {
        let (n, dim) = (self.n, self.dim);
        let mut items: Vec<(f32, u32)> = Vec::new();
        items.try_reserve_exact(n).map_err(|_| MapAlloc)?;
        items.extend((0..n as u32).map(|i| (0.0f32, i)));
        let seed = 1_234_567_890u64
            .wrapping_mul(n as u64)
            .wrapping_add(dim as u64);
        let mut rng = Mt19937_64::new(seed);
        self.nodes.try_reserve_exact(n).map_err(|_| MapAlloc)?;
        // (lower, upper, node whose `right` gets the node built from that range)
        let mut history: Vec<(usize, usize, usize)> = Vec::new();
        let (mut lower, mut upper) = (0usize, n);
        // std::pair<float, int>::operator<, spelled as the C++ library spells it.
        #[allow(clippy::neg_cmp_op_on_partial_ord)]
        let less = |a: &(f32, u32), b: &(f32, u32)| a.0 < b.0 || (!(b.0 < a.0) && a.1 < b.1);
        loop {
            let me = self.nodes.len();
            self.nodes.push(Node::default());
            let gap = upper - lower;
            if gap == 1 {
                self.nodes[me].index = items[lower].1;
                let Some((l, u, parent)) = history.pop() else {
                    return Ok(());
                };
                // The pending right child is the node about to be pushed.
                self.nodes[parent].right = self.nodes.len() as u32;
                lower = l;
                upper = u;
                continue;
            }
            let vp = (rng.next_u64() % gap as u64) as usize + lower;
            items.swap(lower, vp);
            let vantage = items[lower].1 as usize;
            self.nodes[me].index = vantage as u32;
            let vrow = &self.data[vantage * dim..vantage * dim + dim];
            let lower_p1 = lower + 1;
            for item in &mut items[lower_p1..upper] {
                let at = item.1 as usize * dim;
                item.0 = raw_distance(vrow, &self.data[at..at + dim]);
            }
            if gap > 2 {
                let median = lower_p1 + (gap - 1) / 2;
                nth_element(&mut items[lower_p1..upper], median - lower_p1, less);
                self.nodes[me].radius = items[median].0.sqrt();
                history.push((median, upper, me));
                self.nodes[me].left = self.nodes.len() as u32;
                lower = lower_p1;
                upper = median;
            } else {
                let median = lower_p1;
                self.nodes[me].radius = items[median].0.sqrt();
                self.nodes[me].right = self.nodes.len() as u32;
                lower = median;
            }
        }
    }

    /// Moves row `nodes[o].index` to slot `o`, in place, following permutation cycles (as the
    /// C++ constructor does).
    fn reorder(&mut self) -> Result<(), MapAlloc> {
        let (n, dim) = (self.n, self.dim);
        let mut used = Vec::new();
        used.try_reserve_exact(n).map_err(|_| MapAlloc)?;
        used.resize(n, false);
        self.new_locations
            .try_reserve_exact(n)
            .map_err(|_| MapAlloc)?;
        self.new_locations.resize(n, 0);
        let mut buffer = vec![0f32; dim];
        for o in 0..n {
            if used[o] {
                continue;
            }
            let current = self.nodes[o].index as usize;
            self.new_locations[current] = o as u32;
            if current == o {
                continue;
            }
            buffer.copy_from_slice(&self.data[o * dim..o * dim + dim]);
            let mut optr = o;
            let mut replacement = current;
            loop {
                self.data
                    .copy_within(replacement * dim..replacement * dim + dim, optr * dim);
                used[replacement] = true;
                let next = self.nodes[replacement].index as usize;
                self.new_locations[next] = replacement as u32;
                optr = replacement;
                replacement = next;
                if replacement == o {
                    break;
                }
            }
            self.data[optr * dim..optr * dim + dim].copy_from_slice(&buffer);
        }
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.n
    }

    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    pub fn searcher(&self) -> VpSearcher<'_> {
        VpSearcher {
            tree: self,
            nearest: NeighborQueue::new(),
            history: Vec::new(),
        }
    }

    /// Bytes held by the tree.
    pub fn heap_bytes(&self) -> usize {
        self.data.capacity() * 4 + self.nodes.capacity() * 16 + self.new_locations.capacity() * 4
    }

    fn search_nn(
        &self,
        target: &[f32],
        nearest: &mut NeighborQueue,
        history: &mut Vec<(bool, u32)>,
    ) {
        history.clear();
        let dim = self.dim;
        let mut cur = 0usize;
        let mut max_dist = f32::MAX;
        loop {
            let dist_to_vp = raw_distance(&self.data[cur * dim..cur * dim + dim], target).sqrt();
            let node = self.nodes[cur];
            if dist_to_vp <= max_dist {
                nearest.add(node.index, dist_to_vp);
                if nearest.is_full() {
                    max_dist = nearest.limit();
                }
            }
            if dist_to_vp < node.radius {
                let can_left = node.left != TERMINAL;
                let can_right = node.right != TERMINAL && dist_to_vp + max_dist >= node.radius;
                if can_left {
                    if can_right {
                        history.push((false, cur as u32));
                    }
                    cur = node.left as usize;
                    continue;
                } else if can_right {
                    cur = node.right as usize;
                    continue;
                }
            } else {
                let can_right = node.right != TERMINAL;
                let can_left = node.left != TERMINAL && dist_to_vp - max_dist <= node.radius;
                if can_right {
                    if can_left {
                        history.push((true, cur as u32));
                    }
                    cur = node.right as usize;
                    continue;
                }
            }
            let Some((right, at)) = history.pop() else {
                return;
            };
            let at = self.nodes[at as usize];
            cur = if !right { at.right } else { at.left } as usize;
        }
    }
}

impl VpSearcher<'_> {
    /// `search(i, k, &indices, &distances)`: the `k` nearest neighbours of row `i`, itself
    /// excluded, ascending by (distance, index). Requires `1 <= k < n`.
    pub fn search(&mut self, i: usize, k: usize, indices: &mut Vec<u32>, distances: &mut Vec<f32>) {
        let tree = self.tree;
        self.nearest.reset(k + 1);
        let at = tree.new_locations[i] as usize * tree.dim;
        tree.search_nn(
            &tree.data[at..at + tree.dim],
            &mut self.nearest,
            &mut self.history,
        );
        self.nearest.report_without(i as u32, indices, distances);
    }
}
