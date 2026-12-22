// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The library's regions (Kotlin `core/smart/.../smart/cluster`): k-means and average-linkage
//! clustering of the fused vector space (`lj_map::kt::library_vector_fusion`), naming the regions
//! from tags, playlists and albums, keeping their identity between visits, and the whole refresh
//! as the app runs it ([`regions`]). Each module names the Kotlin file it ports.

/// `AverageLinkageClustering.kt`: UPGMA regions, exact up to 3,000 tracks, sampled above.
pub mod average_linkage;
/// `LibraryWorlds.kt`: a region with its name, members and content route, and its discovery.
pub mod library_worlds;
/// `MapMemoryBudget` (`MapEmbeddingBackend.kt`), its region half.
pub mod map_memory_budget;
/// Regions that keep their identity across rediscoveries (`RegionIdentity.kt`).
pub mod region_identity;
/// The refresh as the app runs it (`LibraryRegionsService.kt`, `RegionIdentityKeeper.kt`).
pub mod regions;
/// `TrackClustering.kt`: spherical k-means.
pub mod track_clustering;
/// `TrackSemantics.kt`: the semantic head's output contract.
pub mod track_semantics;
/// The cancellation and the threads a discovery runs under.
pub mod work;
/// `WorldNamingGroups.kt`: playlists and albums a region may be named after.
pub mod world_naming_groups;

pub use library_worlds::{
    LibraryWorld, LibraryWorldContent, LibraryWorldNameSource, LibraryWorldSemanticTitle,
};
pub use track_clustering::{Cancelled, TrackCluster, TrackClusterMembership};
pub use track_semantics::{SemanticLabel, TrackSemantics};
pub use work::Work;
pub use world_naming_groups::WorldNamingGroups;
