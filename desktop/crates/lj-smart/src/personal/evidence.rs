// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A library track as SMART's personal evidence keys it: port of `personalTrack` in
//! `core/history/.../PersonalEvidence.kt`. Its sibling `personalListen` is already ported as
//! [lj_history::personal::personal_listen] and is re-exported here.
//!
//! `songVersionKey` (`smart/chain/MetadataRerank.kt`, ported with the text module) is injected:
//! [SongVersionKey] receives the descriptor and the artist key (the first artist key, or empty)
//! and must answer `songVersionKey(track, artistKey, v2 = true)`.

use lj_history::kotlin;

pub use lj_history::personal::{personal_listen, PersonalListen, PersonalStart, FOR_YOU_PARENT};

use super::model::PersonalTrack;
use super::types::TrackDescriptor;

/// `songVersionKey(track, artistKey, v2 = true)`, supplied by the text module.
pub type SongVersionKey<'a> = &'a dyn Fn(&TrackDescriptor, &str) -> String;

/// `personalTrack`: a library track as the personal evidence keys it, its version group, artists
/// and release (the album the scanner reported, lower case, with the album artist).
pub fn personal_track(
    track: &TrackDescriptor,
    artists: Vec<String>,
    song_version_key: SongVersionKey,
) -> PersonalTrack {
    let artist_key = artists.first().map_or("", String::as_str);
    let key = song_version_key(track, artist_key);
    let album = track
        .ranking_album()
        .map(kotlin::trim)
        .filter(|a| !a.is_empty())
        .map(|a| {
            let album_artist = track
                .album_artist
                .as_deref()
                .map(|aa| kotlin::lowercase(kotlin::trim(aa)))
                .unwrap_or_default();
            format!("{}|{}", kotlin::lowercase(a), album_artist)
        });
    PersonalTrack {
        id: track.id.clone(),
        key,
        artists,
        album,
        track_number: track.track_number,
        disc_number: track.disc_number,
        duration_ms: track.duration_ms,
    }
}
