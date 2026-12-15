// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The library's regions (Kotlin `core/smart/.../smart/cluster`). Only the region's value type is
//! ported so far: the For You page reads regions; finding them (`LibraryWorlds.discover`, the
//! vector fusion and the clustering) is not ported yet.

/// `LibraryWorlds.kt`: a region with its name, members and content route.
pub mod library_worlds;

pub use library_worlds::{
    LibraryWorld, LibraryWorldContent, LibraryWorldNameSource, LibraryWorldSemanticTitle,
};
