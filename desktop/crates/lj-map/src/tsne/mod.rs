// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// initialize() is derived from qdtsne (include/qdtsne/initialize.hpp), Copyright (c) 2021
// Aaron Lun, MIT License.

//! qdtsne's Barnes-Hut t-SNE, the parts `ljmap.cc` uses: affinities from precomputed
//! neighbours (perplexity inferred as `K / 3`), symmetrization, the 2-D optimiser.

pub mod gaussian;
pub mod sptree;
pub mod status;
pub mod symmetrize;

use crate::knn::{MapAlloc, NeighborList};
pub use status::{Tsne, TsneOptions};

/// `qdtsne::initialize<2>(neighbors, options)` with `PrecomputedPerplexityPolicy::INFER`
/// (the default `ljmap.cc` keeps): perplexity = (neighbours of point 0) / 3, so 20 for 60.
pub fn initialize(mut neighbors: NeighborList, options: TsneOptions) -> Result<Tsne, MapAlloc> {
    // With no points the C++ keeps options.perplexity (20 in ljmap.cc); nothing uses it then.
    let perplexity = neighbors
        .first()
        .map_or(20.0, |first| first.len() as f32 / 3.0);
    gaussian::compute_gaussian_perplexity(&mut neighbors, perplexity, options.num_threads);
    symmetrize::symmetrize_matrix(&mut neighbors);
    Tsne::new(neighbors, options)
}
