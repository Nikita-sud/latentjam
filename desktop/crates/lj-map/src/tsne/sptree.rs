// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from qdtsne (include/qdtsne/SPTree.hpp):
//   Copyright (c) 2014, Laurens van der Maaten (Delft University of Technology), BSD-4-Clause
//   (full notice in this crate's README; "This product includes software developed by the
//   Delft University of Technology."), with modifications Copyright (c) 2021 Aaron Lun, MIT
//   License.

//! The 2-D space-partitioning tree (quadtree) behind the Barnes-Hut repulsive forces, as qdtsne
//! builds and walks it (without the leaf approximation, which `ljmap.cc` turns off).

/// Two output dimensions, four children per node.
const DIM: usize = 2;
const NCHILDREN: usize = 1 << DIM;

#[derive(Clone)]
struct Node {
    center_of_mass: [f32; DIM],
    children: [usize; NCHILDREN],
    midpoint: [f32; DIM],
    halfwidth: [f32; DIM],
    max_width: f32,
    /// The first point of this leaf (`SPTreeIndex index = -1` in the C++ for the root).
    index: usize,
    number: usize,
    is_leaf: bool,
}

impl Node {
    fn root() -> Self {
        Node {
            center_of_mass: [0.0; DIM],
            children: [0; NCHILDREN],
            midpoint: [0.0; DIM],
            halfwidth: [0.0; DIM],
            max_width: 0.0,
            index: usize::MAX,
            number: 1,
            is_leaf: true,
        }
    }

    fn leaf(index: usize, point: &[f32]) -> Self {
        let mut node = Self::root();
        node.center_of_mass.copy_from_slice(&point[..DIM]);
        node.index = index;
        node
    }
}

/// `std::max(a, b)` / `std::min(a, b)` for floats, as the C++ library defines them.
#[inline]
fn cmax(a: f32, b: f32) -> f32 {
    if a < b {
        b
    } else {
        a
    }
}
#[inline]
fn cmin(a: f32, b: f32) -> f32 {
    if b < a {
        b
    } else {
        a
    }
}

pub struct SpTree {
    npts: usize,
    maxdepth: usize,
    store: Vec<Node>,
    locations: Vec<usize>,
    first_assignment: Vec<usize>,
}

/// Bytes per tree node (for memory estimates).
pub const NODE_BYTES: usize = std::mem::size_of::<Node>();

impl SpTree {
    pub fn new(npts: usize, maxdepth: usize) -> Result<Self, crate::knn::MapAlloc> {
        let mut store = Vec::new();
        store
            .try_reserve_exact(Self::max_nodes(npts, maxdepth))
            .map_err(|_| crate::knn::MapAlloc)?;
        Ok(Self {
            npts,
            maxdepth,
            store,
            locations: vec![0; npts],
            first_assignment: vec![0; npts],
        })
    }

    /// `get_max_nnodes`: `2 * min(4^maxdepth, npts)`.
    pub fn max_nodes(npts: usize, maxdepth: usize) -> usize {
        let mut nleafs = 1usize;
        for _ in 0..maxdepth {
            if nleafs > npts / NCHILDREN {
                nleafs = npts;
                break;
            }
            nleafs *= NCHILDREN;
        }
        nleafs.saturating_mul(2)
    }

    pub fn node_capacity(&self) -> usize {
        self.store.capacity()
    }

    fn find_child(&self, parent: usize, point: &[f32], side: &mut [bool; DIM]) -> usize {
        let mut multiplier = 1usize;
        let mut child = 0usize;
        for d in 0..DIM {
            side[d] = point[d] >= self.store[parent].midpoint[d];
            child += multiplier * usize::from(side[d]);
            multiplier *= 2;
        }
        child
    }

    fn set_child_boundaries(&mut self, parent: usize, child: usize, keep: &[bool; DIM]) {
        let parental_mid = self.store[parent].midpoint;
        let parental_half = self.store[parent].halfwidth;
        let current = &mut self.store[child];
        for d in 0..DIM {
            current.halfwidth[d] = parental_half[d] / 2.0;
            if keep[d] {
                current.midpoint[d] = parental_mid[d] + current.halfwidth[d];
            } else {
                current.midpoint[d] = parental_mid[d] - current.halfwidth[d];
            }
        }
        // *std::max_element(parental.halfwidth): the first of equal maxima.
        let mut max = parental_half[0];
        for &h in &parental_half[1..] {
            if max < h {
                max = h;
            }
        }
        current.max_width = max;
    }

    /// Builds the tree over `y` (`npts * 2`, interleaved).
    pub fn set(&mut self, y: &[f32]) {
        self.store.clear();
        let mut root = Node::root();
        root.is_leaf = false;
        root.number = self.npts;
        {
            let mut min_y = [f32::MAX; DIM];
            let mut max_y = [f32::MIN; DIM];
            for n in 0..self.npts {
                for d in 0..DIM {
                    let curval = y[d + DIM * n];
                    root.midpoint[d] += curval;
                    min_y[d] = cmin(min_y[d], curval);
                    max_y[d] = cmax(max_y[d], curval);
                }
            }
            for d in 0..DIM {
                root.midpoint[d] /= self.npts as f32;
            }
            for d in 0..DIM {
                let mean = root.midpoint[d];
                root.halfwidth[d] = cmax(max_y[d] - mean, mean - min_y[d]) + 1e-5f32;
            }
        }
        self.store.push(root);

        let mut side = [false; DIM];
        for i in 0..self.npts {
            let point = &y[i * DIM..i * DIM + DIM];
            let mut parent = 0usize;
            for depth in 0..self.maxdepth {
                let child_idx = self.find_child(parent, point, &mut side);
                let mut current_loc = self.store[parent].children[child_idx];
                if current_loc == 0 {
                    current_loc = self.store.len();
                    self.store[parent].children[child_idx] = current_loc;
                    self.store.push(Node::leaf(i, point));
                    self.first_assignment[i] = i;
                    break;
                }

                if self.store[current_loc].is_leaf {
                    let center = self.store[current_loc].center_of_mass;
                    let nsame = (0..DIM).filter(|&d| center[d] == point[d]).count();
                    if nsame == DIM {
                        self.store[current_loc].number += 1;
                        self.first_assignment[i] = self.store[current_loc].index;
                        break;
                    }
                    if depth + 1 == self.maxdepth {
                        self.first_assignment[i] = self.store[current_loc].index;
                    } else {
                        let new_loc = self.store.len();
                        let copy = self.store[current_loc].clone();
                        self.store.push(copy);
                        self.store[current_loc].is_leaf = false;
                        self.set_child_boundaries(parent, current_loc, &side);
                        let moved = self.store[new_loc].center_of_mass;
                        let new_child_idx = self.find_child(current_loc, &moved, &mut side);
                        self.store[current_loc].children[new_child_idx] = new_loc;
                    }
                }

                let node = &mut self.store[current_loc];
                node.number += 1;
                let cum_size = node.number as f32;
                let mult1 = (cum_size - 1.0) / cum_size;
                for d in 0..DIM {
                    node.center_of_mass[d] *= mult1;
                    node.center_of_mass[d] += point[d] / cum_size;
                }
                parent = current_loc;
            }
        }

        for (n, node) in self.store.iter().enumerate() {
            if node.is_leaf {
                self.locations[node.index] = n;
            }
        }
        for i in 0..self.npts {
            let tmp = self.locations[self.first_assignment[i]];
            self.locations[i] = tmp;
        }
    }

    #[inline]
    fn compute_sqdist(point: &[f32], center: &[f32; DIM], diffs: &mut [f32; DIM]) -> f32 {
        let mut sqdist = 0f32;
        for d in 0..DIM {
            let delta = point[d] - center[d];
            diffs[d] = delta;
            sqdist += delta * delta;
        }
        sqdist
    }

    #[inline]
    fn add_non_edge_forces(diffs: &[f32; DIM], sqdist: f32, count: f32, neg_f: &mut [f32]) -> f32 {
        let div = 1.0f32 / (1.0f32 + sqdist);
        let total_prob = count * div;
        let mult = total_prob * div;
        for d in 0..DIM {
            neg_f[d] += mult * diffs[d];
        }
        total_prob
    }

    /// The repulsive force on point `index` (into `neg_f[0..2]`, overwritten) and its share of
    /// the normalising sum. `y` must be the array the tree was last `set` on.
    pub fn compute_non_edge_forces(
        &self,
        y: &[f32],
        index: usize,
        theta: f32,
        neg_f: &mut [f32],
    ) -> f32 {
        let mut sum_prob = 0f32;
        let point = &y[index * DIM..index * DIM + DIM];
        neg_f[..DIM].fill(0.0);
        for &child in &self.store[0].children {
            if child != 0 {
                sum_prob += self.walk(index, point, theta, neg_f, child);
            }
        }
        sum_prob
    }

    fn walk(
        &self,
        index: usize,
        point: &[f32],
        theta: f32,
        neg_f: &mut [f32],
        position: usize,
    ) -> f32 {
        let node = &self.store[position];
        let mut center = node.center_of_mass;
        let mut count = node.number;
        if position == self.locations[index] {
            if count == 1 {
                return 0.0;
            }
            let c = count as f32;
            for d in 0..DIM {
                center[d] = (node.center_of_mass[d] * c - point[d]) / (c - 1.0);
            }
            count -= 1;
        }
        let mut diffs = [0f32; DIM];
        let sqdist = Self::compute_sqdist(point, &center, &mut diffs);
        let skip_children = node.is_leaf || node.max_width < theta * sqdist.sqrt();
        if skip_children {
            return Self::add_non_edge_forces(&diffs, sqdist, count as f32, neg_f);
        }
        let mut sum_prob = 0f32;
        for &child in &node.children {
            if child != 0 {
                sum_prob += self.walk(index, point, theta, neg_f, child);
            }
        }
        sum_prob
    }
}
