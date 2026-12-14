// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: smart/TrackTypes.kt (TrackId, TrackDescriptor), which the library package is built on.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// Stable, opaque identifier of a track. Compared as Kotlin compares strings (UTF-16 units)
/// wherever an order is needed: see [`crate::kt::compare_utf16`]. It deliberately has no `Ord`,
/// since Rust's string order is not Kotlin's.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TrackId(pub String);

impl TrackId {
    pub fn new(value: impl Into<String>) -> TrackId {
        TrackId(value.into())
    }

    pub fn value(&self) -> &str {
        &self.0
    }
}

impl From<&str> for TrackId {
    fn from(value: &str) -> TrackId {
        TrackId(value.to_string())
    }
}

/// Everything the library knows about one track: Kotlin's `TrackDescriptor`. Every field but
/// [`id`](Self::id) is optional because real files lack any of them.
#[derive(Clone, Debug, Default)]
pub struct TrackDescriptor {
    pub id: TrackId,
    pub title: Option<String>,
    /// The display credit ("X feat. Y"); [`artists`](Self::artists) holds the individuals.
    pub artist: Option<String>,
    pub album: Option<String>,
    /// Possibly several genres joined "; " (see `lj_tags::genre_tags::split`).
    pub genre: Option<String>,
    pub duration_ms: Option<i64>,
    pub audio_uri: Option<String>,
    pub artwork_uri: Option<String>,
    pub added_at_ms: Option<i64>,
    /// Folder relative to the storage volume's root, `/`-separated.
    pub folder_path: Option<String>,
    pub year: Option<i32>,
    pub energy: Option<f32>,
    pub source_revision: Option<String>,
    /// Credited individuals from the file's own tags (a set; empty means "not read").
    pub artists: Vec<String>,
    pub original_year: Option<i32>,
    pub size_bytes: Option<i64>,
    /// File name with its extension.
    pub file_name: Option<String>,
    pub language: Option<String>,
    pub track_number: Option<i32>,
    pub disc_number: Option<i32>,
    pub album_artist: Option<String>,
    /// The album's cover when [`artwork_uri`](Self::artwork_uri) is this track's own.
    pub album_artwork_uri: Option<String>,
    /// The storage volume, as the platform names it; `None` where there is one store.
    pub storage_volume: Option<String>,
    pub modified_at_ms: Option<i64>,
    /// The album the platform's scanner reported where [`album`](Self::album) is no longer it.
    pub scanner_album: Option<String>,
}

/// Tracks are shared by every group and list that holds them, as Kotlin's lists share references.
pub type Track = Arc<TrackDescriptor>;

impl TrackDescriptor {
    /// A track with nothing known but its id.
    pub fn new(id: impl Into<String>) -> TrackDescriptor {
        TrackDescriptor {
            id: TrackId(id.into()),
            ..TrackDescriptor::default()
        }
    }

    /// The album SMART ranks with: the scanner's where the library corrected it.
    pub fn ranking_album(&self) -> Option<&str> {
        self.scanner_album.as_deref().or(self.album.as_deref())
    }
}

/// `Float` equality as the boxed comparison of the Kotlin data class: by bits, every NaN equal.
fn same_energy(a: Option<f32>, b: Option<f32>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => canonical_bits(x) == canonical_bits(y),
        _ => false,
    }
}

fn canonical_bits(x: f32) -> u32 {
    if x.is_nan() {
        0x7fc0_0000
    } else {
        x.to_bits()
    }
}

/// Value equality over every field, as Kotlin's `TrackDescriptor.equals`.
impl PartialEq for TrackDescriptor {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.title == other.title
            && self.artist == other.artist
            && self.album == other.album
            && self.genre == other.genre
            && self.duration_ms == other.duration_ms
            && self.audio_uri == other.audio_uri
            && self.artwork_uri == other.artwork_uri
            && self.added_at_ms == other.added_at_ms
            && self.folder_path == other.folder_path
            && self.year == other.year
            && same_energy(self.energy, other.energy)
            && self.source_revision == other.source_revision
            && self.artists == other.artists
            && self.original_year == other.original_year
            && self.size_bytes == other.size_bytes
            && self.file_name == other.file_name
            && self.language == other.language
            && self.track_number == other.track_number
            && self.disc_number == other.disc_number
            && self.album_artist == other.album_artist
            && self.album_artwork_uri == other.album_artwork_uri
            && self.storage_volume == other.storage_volume
            && self.modified_at_ms == other.modified_at_ms
            && self.scanner_album == other.scanner_album
    }
}

impl Eq for TrackDescriptor {}

impl Hash for TrackDescriptor {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Equal descriptors have equal ids; the id alone keeps hashing cheap.
        self.id.hash(state);
    }
}
