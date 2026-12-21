// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The map as the phone computes it by default: the Kotlin layout of
//! `core/smart/.../smart/cluster` (exact t-SNE up to 2,000 tracks, Barnes-Hut t-SNE up to
//! 10,000, after a streamed PCA to 50 dimensions), and the vector space it reads. Each module
//! names the Kotlin file it ports; the floats are computed in the same order, and `exp`/`log`
//! are fdlibm's (what the JVM gives), so the result is the same on every platform.

/// `BarnesHutTsne.kt`: the app's own Barnes-Hut t-SNE, above 2,000 tracks.
pub mod barnes_hut_tsne;
/// fdlibm's `exp` and `log`: what Kotlin's `exp`/`ln` give on the JVM.
pub mod fdlibm;
/// Four floats at a time, each as exact as one.
mod lanes;
/// `LayoutAnchor.kt`: 2-D Procrustes alignment to the previous layout.
pub mod layout_anchor;
/// Progress reports and the cancellation callback of the layout's long work.
pub mod layout_progress;
/// `LibraryLayout.kt`: the Map's layout (compute, warm start, alignment, normalization).
pub mod library_layout;
/// `LibraryLayoutRefresh.kt`: refreshing small changes instead of rebuilding.
pub mod library_layout_refresh;
/// `LibraryLayout.kt`'s IndexStore codec (keys and the finite float-pair fingerprint).
pub mod library_layout_store;
/// `LibraryVectorFusion.kt`: the fused audio + metadata space of the library.
pub mod library_vector_fusion;
/// `LibraryVectorRows.kt`: the rows of that space, read on demand.
pub mod library_vector_rows;
/// `MapEmbeddingBackend.kt`: the backends and `MapMemoryBudget`.
pub mod map_embedding_backend;
/// `MapRebuild.kt`, `MapWorkBudget.kt`, `MapPageCache.kt`: the app's pure rebuild decisions.
pub mod map_rebuild;
/// `MapRefreshState.kt` and the file store: the refresh state and its "LJMR" format.
pub mod map_refresh_state;
/// `Pca.kt`: randomized subspace iteration, held and streamed.
pub mod pca;
/// `BarnesHutTsne.kt`'s quadtree and the repulsion read from it.
pub mod quad_tree;
/// Squared distances of one row to many at once.
mod row_lanes;
/// `SampledTsne.kt`'s reduction: the streamed layout's mean, centring and PCA.
pub mod sampled_tsne;
#[cfg(test)]
mod test_support;
/// `Tsne.kt`: exact t-SNE (packed P/Q), up to 2,000 tracks.
pub mod tsne;
/// The threads the layout's long stages may use.
pub mod workers;
