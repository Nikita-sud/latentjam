// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The SMART queue engine: given a library with stored vectors, the listening history and a seed
//! track, the next tracks to play. Ported from the app's Kotlin `core/smart` (the production
//! path only: no model runs while a queue is planned, it is arithmetic over stored vectors).
//!
//! Every module names the Kotlin file it ports. Decisions behave as the Kotlin does, and numeric
//! code keeps Kotlin's `Float`/`Double` types and order of operations, so that the same inputs
//! give the same queue as the phone: the reference is the Kotlin engine's own output for 1,468
//! calls over synthetic libraries (`SmartGoldenExport`, a host test of the app).

#![forbid(unsafe_code)]

/// The Kotlin/JVM number, string and math rules the port keeps.
pub mod kt;

/// The engine's value types: a track's facts, a listening observation, a playlist.
pub mod types;

pub use types::{SmartHistoryEvent, SmartPlaylist, TrackDescriptor};

/// Artists, genres, titles and other facts read from a track's tags.
pub mod text;

/// The library as the engine sees it at one moment: centred rows, hub penalty, energy ranks.
pub mod snapshot;

/// What the listening history says about this listener.
pub mod personal;

/// The chain: the walk, the metadata fallback, the journey order, the queue theme, the configuration.
pub mod chain;

/// The library's regions: clustering, naming, identity and the refresh pipeline.
pub mod cluster;

/// The engine's planning: restored rows, the press snapshot, the queue and the next-track chooser.
pub mod engine;

/// Test support: typed readers of the Kotlin engine's golden output and its inputs.
pub mod golden;

/// Bounded worker threads for the large scans (the desktop's addition).
pub mod parallel;

/// Stage timings on standard error, for measuring (`LJ_SMART_STAGES=1`).
pub mod stage;
