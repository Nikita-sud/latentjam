// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! SMART for the desktop player: the ported engine (lj-smart) over the rows the analysis process
//! stored, on a thread of its own, answering the player's top-up requests as the phone's
//! `EngineNextTrackChooser` and `PlaybackController.appendSmartNext` do (AppGraph.kt 289-311,
//! PlaybackController.ios.kt 1570-1635).
//!
//! - [`descriptor`]: the library's tracks as SMART reads them, field for field what the analysis
//!   was given, so its stored rows are recognised.
//! - [`continuation`]: the track that keeps the music going when SMART abstains.
//! - [`map`]: the Map's layout and the library's regions, as the window reads them.
//! - [`map_service`]: the thread that finds the regions and lays the Map out.
//! - `seeds`: the song SMART starts from, analysed first when it is not analysed yet.
//! - [`service`]: the thread, its inputs and its status.

#![forbid(unsafe_code)]

pub mod continuation;
pub mod descriptor;
pub mod map;
pub mod map_service;
mod seeds;
pub mod service;

pub use seeds::{AnalyseFirst, PLANNED_START_WAIT, SEED_WAIT};
pub use service::{
    load_knowledge, PlannedQueue, SemanticAnswer, ServiceConfig, SmartService, SmartSettings,
    SmartStatus,
};
