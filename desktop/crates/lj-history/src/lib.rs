// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The listening history of LatentJam desktop: a port of the app's `core/history` module.
//!
//! Every file this crate writes has the phone's format byte for byte, and every reader keeps the
//! phone's tolerance, so a history moved between the phone and the desktop reads the same on both.
//! Each store module's documentation gives its file name, line format and version rules.
//!
//! The crate is synchronous: each store holds its own lock and every method takes `&self`, so the
//! playback thread can record a listen while the statistics page reads.

#![forbid(unsafe_code)]

pub mod error;
pub mod favorite_times;
pub mod favorites;
pub mod files;
pub mod foryou;
pub mod history;
pub mod insights;
pub mod kotlin;
pub mod library_stats;
pub mod linked;
pub mod normalization;
pub mod overview;
pub mod personal;
pub mod recent_searches;
pub mod smart_exclusions;
pub mod smart_log;
pub mod smart_outcome;
pub mod smart_presses;
pub mod smart_recorder;
pub mod time;
pub mod tracker;
pub mod types;

pub use error::{Error, Result};
pub use history::{ChangeWatch, HistoryStore, ListenReader, ListeningHistory, MemoryHistoryStore};
pub use normalization::{normalize, NormalizedHistory};
pub use time::{FixedOffset, LocalOffset, LocalTimePoint};
pub use tracker::{HistorySessionTracker, ListenStartSignal, Snapshot};
pub use types::{
    ListenEvent, ListenOrigin, ListenStart, PickSurface, TrackDescriptor, TrackId, TrackStats,
};
