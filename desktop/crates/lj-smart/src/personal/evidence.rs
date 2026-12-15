// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A library track as SMART's personal evidence keys it: port of `personalTrack` in
//! `core/history/.../PersonalEvidence.kt`. Its sibling `personalListen` is already ported as
//! [lj_history::personal::personal_listen] and is re-exported here.
//!
//! The version key is `songVersionKey(track, artistKey, v2 = true)` from `MetadataRerank.kt`
//! ([crate::text::metadata::song_version_key]).

use lj_history::kotlin;

pub use lj_history::personal::{personal_listen, PersonalListen, PersonalStart, FOR_YOU_PARENT};

use super::model::PersonalTrack;
use crate::kt::strings::lowercase;
use crate::text::metadata::song_version_key;
use crate::types::TrackDescriptor;

/// `personalTrack`: a library track as the personal evidence keys it, its version group, artists
/// and release (the album the scanner reported, lower case, with the album artist).
pub fn personal_track(track: &TrackDescriptor, artists: Vec<String>) -> PersonalTrack {
    let artist_key = artists.first().map_or("", String::as_str);
    let key = song_version_key(track, Some(artist_key), true);
    let album = track
        .ranking_album()
        .map(kotlin::trim)
        .filter(|a| !a.is_empty())
        .map(|a| {
            let album_artist = track
                .album_artist
                .as_deref()
                .map(|aa| lowercase(kotlin::trim(aa)))
                .unwrap_or_default();
            format!("{}|{}", lowercase(a), album_artist)
        });
    PersonalTrack {
        id: track.track_id(),
        key,
        artists,
        album,
        track_number: track.track_number,
        disc_number: track.disc_number,
        duration_ms: track.duration_ms,
    }
}
