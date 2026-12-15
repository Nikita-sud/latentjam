// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Minimal mirrors of the Kotlin value types the personal layer reads, field for field where they
//! exist: `SmartHistoryEvent` and the fields of `TrackDescriptor` (both `smart/TrackTypes.kt`) and
//! of `Playlist` (`core/library`) that this layer uses. The integration of the engine will unify
//! them with the other modules' types.

use lj_history::types::TrackId;

/// `SmartHistoryEvent`: one local listening observation supplied to SMART queue planning, oldest
/// first. [played_fraction] is clamped by the engine.
#[derive(Clone, Debug, PartialEq)]
pub struct SmartHistoryEvent {
    pub track_id: TrackId,
    pub started_at_ms: i64,
    pub played_fraction: f32,
    pub completed: bool,
    pub skipped: bool,
}

/// The fields of `TrackDescriptor` this layer reads. Every field but [id] is optional, as in
/// Kotlin; the Kotlin class has more (audio and artwork locators, genre, year, energy, …) that the
/// personal layer never reads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackDescriptor {
    pub id: TrackId,
    pub title: Option<String>,
    /// The display credit ("X feat. Y").
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_ms: Option<i64>,
    /// Credited individuals from the file's own tags; empty means unknown.
    pub artists: Vec<String>,
    pub track_number: Option<i32>,
    pub disc_number: Option<i32>,
    pub album_artist: Option<String>,
    /// The album the platform's scanner reported where [album] is no longer it.
    pub scanner_album: Option<String>,
}

impl TrackDescriptor {
    /// A descriptor with only an id (the Kotlin factory's defaults for the rest).
    pub fn new(id: impl Into<TrackId>) -> Self {
        TrackDescriptor {
            id: id.into(),
            ..TrackDescriptor::default()
        }
    }

    /// `rankingAlbum`: the scanner's album where the library corrected it, else [album].
    pub fn ranking_album(&self) -> Option<&str> {
        self.scanner_album.as_deref().or(self.album.as_deref())
    }
}

/// The fields of the library's `Playlist` the SMART policy reads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SmartPlaylist {
    pub track_ids: Vec<String>,
    /// The listener asked SMART to keep this playlist's tracks together.
    pub include_in_smart: bool,
}
