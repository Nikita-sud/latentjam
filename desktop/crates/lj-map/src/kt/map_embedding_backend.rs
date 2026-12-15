// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `MapEmbeddingBackend.kt` (`core/smart/.../smart/cluster`): the three 2-D embedding backends
//! the layout chooses between, their result, `MapComputationUnavailable`, and `MapMemoryBudget`
//! (the conservative working-set estimates checked before any large allocation).

use std::fmt;

use super::barnes_hut_tsne::{self, Neighbours};
use super::layout_progress::Control;
use super::library_layout::{EXACT_MAX_TRACKS, MAX_TRACKS};
use super::library_vector_rows::CHUNK_ROWS;
use super::tsne;

/// The embedding seed every backend uses (`0x1A7E27`, `LibraryLayout.SEED`).
pub const SEED: i32 = 0x1A_7E27;

/// `MapEmbeddingResult`.
#[derive(Clone, Debug, PartialEq)]
pub enum MapEmbeddingResult {
    /// `Complete`: the coordinates, plus the 60-NN lists behind them when the backend has them
    /// (the Kotlin Barnes-Hut).
    Complete {
        coordinates: Vec<f32>,
        neighbours: Option<Neighbours>,
    },
    /// `Cancelled`.
    Cancelled,
    /// `Failed(reason)`.
    Failed(String),
}

/// `MapEmbeddingBackend` and its three objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapEmbeddingBackend {
    /// `ExactMapEmbedding`: [`tsne`], up to `EXACT_MAX_TRACKS`.
    Exact,
    /// `ApproximateMapEmbedding`: the Kotlin [`barnes_hut_tsne`], above it.
    Approximate,
    /// `BarnesHutMapEmbedding`: the native qdtsne core (this crate's [`crate::ljmap_embed`]),
    /// only behind the experimental build flag (off in every shipped build).
    BarnesHut,
}

/// `BarnesHutMapEmbedding.VERSION`: the experimental backend's layout identity.
pub const BARNES_HUT_VERSION: &str =
    "qdtsne-93f184ca-f32-vp60-p20-t0.5-i1000-e800-threads1-pca50-v1";

impl MapEmbeddingBackend {
    /// `embed(rows, n, dim, initial, isActive)`.
    pub fn embed(
        self,
        rows: &[f32],
        n: usize,
        dim: usize,
        initial: Option<&[f32]>,
        control: &mut Control,
    ) -> MapEmbeddingResult {
        match self {
            MapEmbeddingBackend::Exact => {
                if !control.is_active() {
                    return MapEmbeddingResult::Cancelled;
                }
                let result = tsne::embed_with(rows, n, dim, SEED, initial, control);
                if control.is_active() {
                    MapEmbeddingResult::Complete {
                        coordinates: result,
                        neighbours: None,
                    }
                } else {
                    MapEmbeddingResult::Cancelled
                }
            }
            MapEmbeddingBackend::Approximate => {
                if !control.is_active() {
                    return MapEmbeddingResult::Cancelled;
                }
                let embedding = barnes_hut_tsne::embed_with_neighbours(
                    rows,
                    n,
                    dim,
                    SEED,
                    initial,
                    control,
                    tsne::ITERATIONS,
                    tsne::EXAGGERATION_ITERATIONS,
                    0,
                );
                if !control.is_active() {
                    MapEmbeddingResult::Cancelled
                } else if embedding.coordinates.iter().all(|v| v.is_finite()) {
                    MapEmbeddingResult::Complete {
                        coordinates: embedding.coordinates,
                        neighbours: embedding.neighbours,
                    }
                } else {
                    MapEmbeddingResult::Failed("Non-finite coordinates".to_string())
                }
            }
            MapEmbeddingBackend::BarnesHut => {
                if n < 61 {
                    return MapEmbeddingBackend::Exact.embed(rows, n, dim, initial, control);
                }
                if !control.is_active() {
                    return MapEmbeddingResult::Cancelled;
                }
                let mut output = vec![0.0f32; n * 2];
                let mut is_active = || control.is_active();
                let status = crate::ljmap_embed(
                    rows,
                    n as i32,
                    dim as i32,
                    initial,
                    &mut output,
                    Some(&mut is_active),
                );
                match status {
                    0 => {
                        if control.is_active() && output.iter().all(|v| v.is_finite()) {
                            MapEmbeddingResult::Complete {
                                coordinates: output,
                                neighbours: None,
                            }
                        } else if !control.is_active() {
                            MapEmbeddingResult::Cancelled
                        } else {
                            MapEmbeddingResult::Failed("Non-finite coordinates".to_string())
                        }
                    }
                    1 => MapEmbeddingResult::Cancelled,
                    _ => MapEmbeddingResult::Failed(
                        "Native map backend unavailable or failed".to_string(),
                    ),
                }
            }
        }
    }
}

/// `MapComputationUnavailable`: a derived result is unavailable; callers keep the previous cache
/// and explain the failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapComputationUnavailable {
    pub reason: String,
    pub memory_limited: bool,
}

impl MapComputationUnavailable {
    /// `MapComputationUnavailable(reason, memoryLimited = false)`.
    pub fn new(reason: impl Into<String>) -> MapComputationUnavailable {
        MapComputationUnavailable {
            reason: reason.into(),
            memory_limited: false,
        }
    }

    /// The memory refusal every entry point throws before allocating.
    pub fn insufficient_memory() -> MapComputationUnavailable {
        MapComputationUnavailable {
            reason: "Insufficient memory for map projection".to_string(),
            memory_limited: true,
        }
    }
}

impl fmt::Display for MapComputationUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason)
    }
}

impl std::error::Error for MapComputationUnavailable {}

/// `MapMemoryBudget`: conservative working-set estimates in bytes. [`projection_bytes`] and
/// [`region_bytes`] include the fused input matrix (a check made before it is built); the `work`
/// variants exclude it (a check made when the caller's space already holds it).
///
/// [`projection_bytes`]: map_memory_budget::projection_bytes
/// [`region_bytes`]: map_memory_budget::region_bytes
pub mod map_memory_budget {
    use super::*;

    const RESERVE: i64 = 8 * 1024 * 1024;
    /// `AverageLinkageClustering.MAX_TRACKS` (lj-smart's `average_linkage`).
    const AVERAGE_LINKAGE_MAX_TRACKS: i64 = 3000;
    /// `AverageLinkageClustering.PROJECTION_DIM`.
    const AVERAGE_LINKAGE_PROJECTION_DIM: i64 = 128;
    /// `TrackClustering.MIN_CLUSTER_SIZE`.
    const MIN_CLUSTER_SIZE: i64 = 4;

    /// `projectionBytes(n, dim, experimental)`.
    ///
    /// # Panics
    /// When `n > MAX_TRACKS` or `dim` is outside `1..=1344` (the Kotlin `require`).
    pub fn projection_bytes(n: usize, dim: usize, experimental: bool) -> i64 {
        assert!(n <= MAX_TRACKS && (1..=1344).contains(&dim));
        let (ni, di) = (n as i64, dim as i64);
        let rows = 4 * ni * di;
        let pca = 8 * ni * 50 + 20 * di * 50;
        let embedding = if experimental && n >= 61 {
            // Neighbour lists, symmetric edges, VP-tree, optimizer and JNI/Swift copies.
            4 * ni * 50 * 3 + 128 * ni * 60
        } else if n > EXACT_MAX_TRACKS {
            barnes_hut_tsne::working_bytes(n)
        } else {
            4 * ni * (ni - 1) + 64 * ni
        };
        RESERVE + rows + pca.max(embedding)
    }

    /// `regionBytes(n, dim)` (the same figure as lj-smart's `cluster::map_memory_budget`).
    ///
    /// # Panics
    /// When `dim` is 0.
    pub fn region_bytes(n: usize, dim: usize) -> i64 {
        assert!(dim > 0);
        let (n, dim) = (n as i64, dim as i64);
        if n > AVERAGE_LINKAGE_MAX_TRACKS {
            let sample = AVERAGE_LINKAGE_MAX_TRACKS;
            let width = AVERAGE_LINKAGE_PROJECTION_DIM;
            let regions = n / MIN_CLUSTER_SIZE;
            return RESERVE
                + 4 * n * dim
                + 4 * (n + dim) * width
                + 4 * sample * dim
                + 4 * sample * (sample - 1)
                + 4 * regions * dim
                + 160 * n;
        }
        RESERVE + 8 * n * dim + 4 * n * (n - 1) + 128 * n
    }

    /// `projectionStreamedBytes`: [`projection_bytes`] for a layout over `LibraryVectorRows`: the
    /// `n x dim` input is never held, only one `CHUNK_ROWS` buffer of it.
    pub fn projection_streamed_bytes(n: usize, dim: usize, experimental: bool) -> i64 {
        projection_bytes(n, dim, experimental) - 4 * n as i64 * dim as i64
            + 4 * n.min(CHUNK_ROWS) as i64 * dim as i64
    }

    /// `projectionWorkBytes`: [`projection_bytes`] without the input the caller already holds.
    pub fn projection_work_bytes(n: usize, dim: usize, experimental: bool) -> i64 {
        projection_bytes(n, dim, experimental) - 4 * n as i64 * dim as i64
    }

    /// `regionWorkBytes`: [`region_bytes`] without the input the caller already holds.
    pub fn region_work_bytes(n: usize, dim: usize) -> i64 {
        region_bytes(n, dim) - 4 * n as i64 * dim as i64
    }
}

#[cfg(test)]
#[path = "map_embedding_backend_tests.rs"]
mod tests;
