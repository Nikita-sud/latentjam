// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from qdtsne (include/qdtsne/Status.hpp):
//   Copyright (c) 2014, Laurens van der Maaten (Delft University of Technology), BSD-4-Clause
//   (full notice in this crate's README; "This product includes software developed by the
//   Delft University of Technology."), with modifications Copyright (c) 2021 Aaron Lun, MIT
//   License.

//! The t-SNE gradient descent (qdtsne's `Status<2, int, float>`): attractive forces over the
//! sparse affinities, Barnes-Hut repulsion, gains, momentum, early exaggeration, re-centring.
//! `f32` throughout, except that the learning rate is a `double` in the C++ options, so the
//! velocity update is computed in `f64` and rounded once, as there.

use super::sptree::SpTree;
use crate::knn::{MapAlloc, NeighborList};
use crate::parallel;

const DIM: usize = 2;

/// qdtsne `Options`, the fields the core uses (C++ types kept: `double` stays `f64`).
#[derive(Clone, Debug, PartialEq)]
pub struct TsneOptions {
    pub theta: f64,
    pub max_iterations: usize,
    pub early_exaggeration_iterations: usize,
    pub exaggeration_factor: f64,
    pub momentum_switch_iterations: usize,
    pub start_momentum: f64,
    pub final_momentum: f64,
    pub eta: f64,
    pub max_depth: usize,
    pub num_threads: usize,
}

/// The optimiser state. Create with [`Tsne::new`] from symmetrized affinities.
pub struct Tsne {
    neighbors: NeighborList,
    d_y: Vec<f32>,
    u_y: Vec<f32>,
    gains: Vec<f32>,
    pos_f: Vec<f32>,
    neg_f: Vec<f32>,
    non_edge_sum: f32,
    tree: SpTree,
    parallel_buffer: Vec<f32>,
    options: TsneOptions,
    iter: usize,
}

fn sign(x: f32) -> f32 {
    if x == 0.0 {
        0.0
    } else if x < 0.0 {
        -1.0
    } else {
        1.0
    }
}

fn try_vec(len: usize, value: f32) -> Result<Vec<f32>, MapAlloc> {
    let mut v = Vec::new();
    v.try_reserve_exact(len).map_err(|_| MapAlloc)?;
    v.resize(len, value);
    Ok(v)
}

impl Tsne {
    pub fn new(neighbors: NeighborList, options: TsneOptions) -> Result<Self, MapAlloc> {
        let n = neighbors.len();
        let size = n * DIM;
        let tree = SpTree::new(n, options.max_depth)?;
        let parallel_buffer = if options.num_threads > 1 {
            try_vec(n, 0.0)?
        } else {
            Vec::new()
        };
        Ok(Self {
            neighbors,
            d_y: try_vec(size, 0.0)?,
            u_y: try_vec(size, 0.0)?,
            gains: try_vec(size, 1.0)?,
            pos_f: try_vec(size, 0.0)?,
            neg_f: try_vec(size, 0.0)?,
            non_edge_sum: 0.0,
            tree,
            parallel_buffer,
            options,
            iter: 0,
        })
    }

    /// Iterations run so far.
    pub fn iteration(&self) -> usize {
        self.iter
    }

    pub fn num_observations(&self) -> usize {
        self.neighbors.len()
    }

    /// The affinities (after symmetrization).
    pub fn affinities(&self) -> &NeighborList {
        &self.neighbors
    }

    /// Heap bytes held, an estimate from capacities.
    pub fn heap_bytes(&self) -> usize {
        let lists: usize = self.neighbors.iter().map(|l| l.capacity() * 8 + 24).sum();
        lists
            + (self.d_y.capacity()
                + self.u_y.capacity()
                + self.gains.capacity()
                + self.pos_f.capacity()
                + self.neg_f.capacity()
                + self.parallel_buffer.capacity())
                * 4
            + self.tree.node_capacity() * super::sptree::NODE_BYTES
            + self.neighbors.len() * 16
    }

    /// `run(Y, limit)`: iterates until `iteration() == limit`.
    pub fn run(&mut self, y: &mut [f32], limit: usize) {
        let o = &self.options;
        let mut multiplier = if self.iter < o.early_exaggeration_iterations {
            o.exaggeration_factor as f32
        } else {
            1.0
        };
        let mut momentum = if self.iter < o.momentum_switch_iterations {
            o.start_momentum as f32
        } else {
            o.final_momentum as f32
        };
        while self.iter < limit {
            if self.iter == self.options.early_exaggeration_iterations {
                multiplier = 1.0;
            }
            if self.iter == self.options.momentum_switch_iterations {
                momentum = self.options.final_momentum as f32;
            }
            self.iterate(y, multiplier, momentum);
            self.iter += 1;
        }
    }

    fn iterate(&mut self, y: &mut [f32], multiplier: f32, momentum: f32) {
        self.compute_gradient(y, multiplier);

        for i in 0..self.gains.len() {
            let g = self.gains[i];
            let candidate = if sign(self.d_y[i]) != sign(self.u_y[i]) {
                g + 0.2f32
            } else {
                g * 0.8f32
            };
            // std::max(0.01f, candidate)
            self.gains[i] = if 0.01f32 < candidate {
                candidate
            } else {
                0.01f32
            };
        }

        let eta = self.options.eta;
        for i in 0..self.gains.len() {
            let velocity =
                (momentum * self.u_y[i]) as f64 - eta * self.gains[i] as f64 * self.d_y[i] as f64;
            self.u_y[i] = velocity as f32;
            y[i] += self.u_y[i];
        }

        let num_obs = self.num_observations();
        let mut means = [0f32; DIM];
        for i in 0..num_obs {
            for d in 0..DIM {
                means[d] += y[d + DIM * i];
            }
        }
        for mean in &mut means {
            *mean /= num_obs as f32;
        }
        for i in 0..num_obs {
            for d in 0..DIM {
                y[d + DIM * i] -= means[d];
            }
        }
    }

    fn compute_gradient(&mut self, y: &[f32], multiplier: f32) {
        self.tree.set(y);
        self.compute_edge_forces(y, multiplier);
        self.neg_f.fill(0.0);
        self.compute_non_edge_forces(y);
        for i in 0..self.d_y.len() {
            self.d_y[i] = self.pos_f[i] - (self.neg_f[i] / self.non_edge_sum);
        }
    }

    fn compute_edge_forces(&mut self, y: &[f32], multiplier: f32) {
        self.pos_f.fill(0.0);
        let neighbors = &self.neighbors;
        let ranges = parallel::ranges(self.options.num_threads, neighbors.len());
        let chunks = parallel::split(self.pos_f.as_mut_slice(), &ranges, DIM);
        parallel::run(&ranges, chunks, |start, chunk: &mut [f32]| {
            for (local, pos_out) in chunk.as_chunks_mut::<DIM>().0.iter_mut().enumerate() {
                let i = start + local;
                let me = &y[i * DIM..i * DIM + DIM];
                for &(j, p) in &neighbors[i] {
                    let other = &y[j as usize * DIM..j as usize * DIM + DIM];
                    let mut sqdist = 0f32;
                    for d in 0..DIM {
                        let delta = me[d] - other[d];
                        sqdist += delta * delta;
                    }
                    let mult = multiplier * p / (1.0f32 + sqdist);
                    for d in 0..DIM {
                        pos_out[d] += mult * (me[d] - other[d]);
                    }
                }
            }
        });
    }

    fn compute_non_edge_forces(&mut self, y: &[f32]) {
        let theta = self.options.theta as f32;
        let num_obs = self.num_observations();
        let tree = &self.tree;
        if self.options.num_threads > 1 {
            let ranges = parallel::ranges(self.options.num_threads, num_obs);
            let forces = parallel::split(self.neg_f.as_mut_slice(), &ranges, DIM);
            let sums = parallel::split(self.parallel_buffer.as_mut_slice(), &ranges, 1);
            let chunks: Vec<_> = forces.into_iter().zip(sums).collect();
            parallel::run(
                &ranges,
                chunks,
                |start, (force, sum): (&mut [f32], &mut [f32])| {
                    for (local, (neg, s)) in force
                        .as_chunks_mut::<DIM>()
                        .0
                        .iter_mut()
                        .zip(sum.iter_mut())
                        .enumerate()
                    {
                        *s = tree.compute_non_edge_forces(y, start + local, theta, &mut neg[..]);
                    }
                },
            );
            // std::accumulate from 0, in index order: the same sum as the serial loop below.
            let mut total = 0f32;
            for &s in &self.parallel_buffer {
                total += s;
            }
            self.non_edge_sum = total;
            return;
        }
        let mut total = 0f32;
        for i in 0..num_obs {
            total +=
                tree.compute_non_edge_forces(y, i, theta, &mut self.neg_f[i * DIM..i * DIM + DIM]);
        }
        self.non_edge_sum = total;
    }

    /// The gradient qdtsne descends at `y` without exaggeration (the KL gradient divided by 4),
    /// `2 * n` values. Inspection only: later iterations do not depend on this call.
    pub fn gradient(&mut self, y: &[f32]) -> Vec<f32> {
        self.compute_gradient(y, 1.0);
        self.d_y.clone()
    }

    /// The Kullback-Leibler divergence of the current `y` (qdtsne `cost`), without exaggeration.
    /// Rebuilds the tree on `y`; does not change later iterations.
    pub fn cost(&mut self, y: &[f32]) -> f32 {
        self.tree.set(y);
        self.neg_f.fill(0.0);
        self.compute_non_edge_forces(y);
        let lim = f32::MIN_POSITIVE;
        let mut total = 0f32;
        for i in 0..self.num_observations() {
            let me = &y[i * DIM..i * DIM + DIM];
            for &(j, p) in &self.neighbors[i] {
                let other = &y[j as usize * DIM..j as usize * DIM + DIM];
                let mut sqdist = 0f32;
                for d in 0..DIM {
                    let delta = me[d] - other[d];
                    sqdist += delta * delta;
                }
                let qprob = (1.0f32 / (1.0f32 + sqdist)) / self.non_edge_sum;
                let pp = if lim < p { p } else { lim };
                let qq = if lim < qprob { qprob } else { lim };
                total += p * crate::math::logf(pp / qq);
            }
        }
        total
    }
}
