// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The engine's value types (`TrackTypes.kt`, core/smart, `smart`; `Playlist`, core/library):
//! one track's facts, one listening observation, and a playlist as SMART reads it. Every module
//! of the crate uses these.

use lj_history::types::TrackId;

/// A track's facts as the caller gives them (`TrackDescriptor`, TrackTypes.kt), field for field.
/// Every field but `id` is optional; `artists` empty means "unknown", never "solo".
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackDescriptor {
    /// Stable identifier (`TrackId.value`).
    pub id: String,
    /// Title tag.
    pub title: Option<String>,
    /// Artist tag, the display credit ("X feat. Y").
    pub artist: Option<String>,
    /// Album tag, as the library shows it.
    pub album: Option<String>,
    /// Genre tag.
    pub genre: Option<String>,
    /// Duration in milliseconds.
    pub duration_ms: Option<i64>,
    /// Locator of the raw audio.
    pub audio_uri: Option<String>,
    /// Locator of the cover art.
    pub artwork_uri: Option<String>,
    /// When the track appeared in the library (epoch ms).
    pub added_at_ms: Option<i64>,
    /// User-facing source folder.
    pub folder_path: Option<String>,
    /// Release year (the edition's).
    pub year: Option<i32>,
    /// Loudness in `[0, 1]`.
    pub energy: Option<f32>,
    /// Opaque revision of the media bytes.
    pub source_revision: Option<String>,
    /// Credited individuals read from the file's own tags (Picard's `ARTISTS`).
    pub artists: Vec<String>,
    /// First-release year.
    pub original_year: Option<i32>,
    /// File size in bytes.
    pub size_bytes: Option<i64>,
    /// File name with its extension.
    pub file_name: Option<String>,
    /// Vocal language as the tags state it.
    pub language: Option<String>,
    /// Position on its disc.
    pub track_number: Option<i32>,
    /// Disc of a multi-disc release.
    pub disc_number: Option<i32>,
    /// The album's own artist.
    pub album_artist: Option<String>,
    /// The album's cover locator when `artwork_uri` is the track's own.
    pub album_artwork_uri: Option<String>,
    /// The storage volume the file is on.
    pub storage_volume: Option<String>,
    /// When the file was last modified (epoch ms).
    pub modified_at_ms: Option<i64>,
    /// The album the platform's scanner reported, where `album` is no longer it.
    pub scanner_album: Option<String>,
}

impl TrackDescriptor {
    /// A descriptor with only its id (the Kotlin constructor's defaults for the rest).
    pub fn new(id: impl Into<String>) -> TrackDescriptor {
        TrackDescriptor {
            id: id.into(),
            ..TrackDescriptor::default()
        }
    }

    /// `rankingAlbum`: the scanner's album where the library corrected it, else `album`.
    pub fn ranking_album(&self) -> Option<&str> {
        self.scanner_album.as_deref().or(self.album.as_deref())
    }

    /// The id as the history's `TrackId`.
    pub fn track_id(&self) -> TrackId {
        TrackId::new(&self.id)
    }
}

/// `SmartHistoryEvent` (TrackTypes.kt): one local listening observation supplied to SMART queue
/// planning, oldest first. `played_fraction` is clamped by the engine.
#[derive(Clone, Debug, PartialEq)]
pub struct SmartHistoryEvent {
    /// `trackId`.
    pub track_id: TrackId,
    /// `startedAtMs`.
    pub started_at_ms: i64,
    /// `playedFraction`.
    pub played_fraction: f32,
    /// `completed`.
    pub completed: bool,
    /// `skipped`.
    pub skipped: bool,
}

/// The fields of the library's `Playlist` (core/library `Playlist.kt`) the SMART policy reads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SmartPlaylist {
    /// `trackIds`, in playlist order.
    pub track_ids: Vec<String>,
    /// `includeInSmart`: the listener asked SMART to keep this playlist's tracks together.
    pub include_in_smart: bool,
}
