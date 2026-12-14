// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: library/AutoPlaylists.kt

use std::cmp::Reverse;
use std::collections::HashMap;

use crate::track::{Track, TrackId};

/// The kinds of playlist the app derives rather than the user curating.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AutoPlaylistKind {
    Favorites,
    RecentlyAdded,
    MostPlayed,
    RecentlyPlayed,
}

impl AutoPlaylistKind {
    pub const ALL: [AutoPlaylistKind; 4] = [
        AutoPlaylistKind::Favorites,
        AutoPlaylistKind::RecentlyAdded,
        AutoPlaylistKind::MostPlayed,
        AutoPlaylistKind::RecentlyPlayed,
    ];

    /// The Kotlin enum constant's name.
    pub fn name(self) -> &'static str {
        match self {
            AutoPlaylistKind::Favorites => "FAVORITES",
            AutoPlaylistKind::RecentlyAdded => "RECENTLY_ADDED",
            AutoPlaylistKind::MostPlayed => "MOST_PLAYED",
            AutoPlaylistKind::RecentlyPlayed => "RECENTLY_PLAYED",
        }
    }
}

/// A playlist computed from library and listening data, never stored. It has no title: the UI
/// turns the kind into a heading in the reader's language.
#[derive(Clone, Debug, PartialEq)]
pub struct AutoPlaylist {
    pub kind: AutoPlaylistKind,
    pub tracks: Vec<Track>,
}

const PLAYED_LIMIT: usize = 100;

/// Derives the playlists the app offers without being asked; empty ones are dropped.
///
/// `play_counts` and `last_played_at_ms` are given as entries in the order the caller's map
/// iterates (Kotlin passes `Map`s and its stable sort keeps that order among equal values), and
/// `favorites` in the order the store keeps them (newest first).
pub fn build(
    tracks: &[Track],
    play_counts: &[(TrackId, i32)],
    last_played_at_ms: &[(TrackId, i64)],
    favorites: &[TrackId],
) -> Vec<AutoPlaylist> {
    // `associateById`: the last track of a repeated id wins.
    let by_id: HashMap<&TrackId, &Track> = tracks.iter().map(|t| (&t.id, t)).collect();

    // The store's order IS the playlist's order; ids whose tracks left the device drop out.
    let hearted: Vec<Track> = favorites
        .iter()
        .filter_map(|id| by_id.get(id).map(|t| (*t).clone()))
        .collect();

    let mut recently_added: Vec<Track> = tracks
        .iter()
        .filter(|t| t.added_at_ms.is_some())
        .cloned()
        .collect();
    recently_added.sort_by_key(|t| Reverse(t.added_at_ms.unwrap_or(0)));

    let mut counts: Vec<&(TrackId, i32)> = play_counts.iter().filter(|e| e.1 > 0).collect();
    counts.sort_by_key(|e| Reverse(e.1));
    let most_played: Vec<Track> = counts
        .into_iter()
        .filter_map(|(id, _)| by_id.get(id).map(|t| (*t).clone()))
        .take(PLAYED_LIMIT)
        .collect();

    let mut played: Vec<&(TrackId, i64)> = last_played_at_ms.iter().filter(|e| e.1 > 0).collect();
    played.sort_by_key(|e| Reverse(e.1));
    let recently_played: Vec<Track> = played
        .into_iter()
        .filter_map(|(id, _)| by_id.get(id).map(|t| (*t).clone()))
        .take(PLAYED_LIMIT)
        .collect();

    [
        AutoPlaylist {
            kind: AutoPlaylistKind::Favorites,
            tracks: hearted,
        },
        AutoPlaylist {
            kind: AutoPlaylistKind::RecentlyAdded,
            tracks: recently_added,
        },
        AutoPlaylist {
            kind: AutoPlaylistKind::MostPlayed,
            tracks: most_played,
        },
        AutoPlaylist {
            kind: AutoPlaylistKind::RecentlyPlayed,
            tracks: recently_played,
        },
    ]
    .into_iter()
    .filter(|p| !p.tracks.is_empty())
    .collect()
}
