// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Temporary tracks (port of `TemporaryTracks.kt`).
//!
//! A temporary track is a file another app opened in LatentJam ("Open with") that is not in the
//! library. It plays from the app's own copy of the file and is a guest of the player only: it
//! writes no listening history, feeds no SMART plan or personal signal, and nothing of the library
//! (favourites, playlists, hiding, tags, the map) can name it. Library ids never take this form.

use crate::model::TrackId;

/// The id prefix of a temporary track.
pub const TEMPORARY_TRACK_ID_PREFIX: &str = "ext:";

/// Whether `id` names a temporary track (see [`TEMPORARY_TRACK_ID_PREFIX`]).
pub fn is_temporary_track_id(id: &str) -> bool {
    id.starts_with(TEMPORARY_TRACK_ID_PREFIX)
}

/// Kotlin's `TrackId.isTemporary` extension property.
pub trait TemporaryTrackIdExt {
    /// Whether this id names a temporary track (see [`TEMPORARY_TRACK_ID_PREFIX`]).
    fn is_temporary(&self) -> bool;
}

impl TemporaryTrackIdExt for TrackId {
    fn is_temporary(&self) -> bool {
        is_temporary_track_id(&self.0)
    }
}

/// The id of the temporary track whose bytes hash to `content_hash`, so the same file opened
/// again keeps its id.
pub fn temporary_track_id(content_hash: &str) -> TrackId {
    TrackId(format!("{TEMPORARY_TRACK_ID_PREFIX}{content_hash}"))
}
