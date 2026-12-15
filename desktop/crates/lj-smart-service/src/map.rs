// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Map and the library's regions for the window: what the map service publishes. The
//! layout (lj-map `kt`) and the regions (lj-smart `cluster`) are computed off the window's
//! thread, at low priority, and published as a [`MapSnapshot`] the window reads cheaply (every
//! field is shared, nothing is copied).

use std::sync::Arc;

use lj_map::kt::library_vector_fusion::LibraryVectorSource;
use lj_smart::cluster::LibraryWorld;

/// A laid-out library: `ids[i]` sits at `xy[i]`, both axes in `0..=1` (the phone's normalized
/// box: uniform scale, the shorter axis centred).
#[derive(Clone, Debug, PartialEq)]
pub struct MapLayout {
    pub ids: Arc<[String]>,
    pub xy: Arc<[[f32; 2]]>,
    /// The space it was laid out in.
    pub source: LibraryVectorSource,
}

/// Where the Map stands (the phone's `MapPageState`, plus what the desktop must say on its
/// own: SMART switched off, no library).
#[derive(Clone, Debug, PartialEq)]
pub enum MapPhase {
    /// "Use SMART" is off: nothing is read or computed.
    SmartOff,
    /// No tracks in the library.
    NoLibrary,
    /// The analysis has not covered the library yet (`MapPageState.Indexing`): `analysed` of
    /// `total` tracks have vectors; `running` false when it is paused or stopped.
    Indexing {
        analysed: usize,
        total: usize,
        running: bool,
    },
    /// The layout is being computed (`MapPageState.Building`): `fraction` in `0..=1`, honest
    /// (stage weights over measured shares); `since_ms` when it began (the phone shows the bar
    /// after a second).
    Building { fraction: f32, since_ms: i64 },
    /// A layout is shown; `rebuilding` while a newer one is computed behind it.
    Ready { rebuilding: bool },
    /// Above the phone's 10,000-track cap (`MapPageState.TooLarge`).
    TooLarge { tracks: usize },
    /// The memory budget refused the layout (`MapPageState.MemoryLimited`).
    MemoryLimited,
    /// Could not be computed (`MapPageState.Unavailable`), with a reason for the log.
    Unavailable { reason: String },
}

/// What the window reads. `revision` grows with every change.
#[derive(Clone, Debug, PartialEq)]
pub struct MapSnapshot {
    pub revision: u64,
    pub phase: MapPhase,
    /// The newest layout (kept while a newer one is computed).
    pub layout: Option<Arc<MapLayout>>,
    /// The regions, as the For You page and the Map read them (largest first, as discovered
    /// and named). Empty until found.
    pub worlds: Arc<[LibraryWorld]>,
    /// The library generation `worlds` were found for ([`MapService::set_library`]'s answer):
    /// a reader uses them only for that library (`worldLibraryIds == loadedIds`, App.kt).
    ///
    /// [`MapService::set_library`]: crate::map_service::MapService::set_library
    pub worlds_library: u64,
    /// Grows whenever `worlds` change by value (For You builds its page again on it).
    pub worlds_revision: u64,
    /// The regions the Map draws: `worlds`, or the one generic "Discovery mix" region when
    /// discovery found none for this library (`mapFallbackRegions`, MapTab.kt). Index `i` here is
    /// region `i` of the layout's dots. Never shown on For You.
    pub map_regions: Arc<[LibraryWorld]>,
    /// The share of the running layout done, `0..=1`, while one runs (also behind a shown map,
    /// `Ready { rebuilding: true }`); `None` otherwise.
    pub progress: Option<f32>,
}

impl Default for MapSnapshot {
    fn default() -> Self {
        MapSnapshot {
            revision: 0,
            phase: MapPhase::NoLibrary,
            layout: None,
            worlds: Arc::from(Vec::new()),
            worlds_library: 0,
            worlds_revision: 0,
            map_regions: Arc::from(Vec::new()),
            progress: None,
        }
    }
}
