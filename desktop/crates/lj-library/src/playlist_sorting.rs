// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: library/PlaylistSorting.kt

use std::collections::HashMap;

use crate::album_sorting::compare_missing_last;
use crate::catalog::{albums_of, has_album_title, in_album_order};
use crate::kt;
use crate::song_sorting::{
    self, compare_sort_keys, sort_key, SongSort, SongSortDirection, LAST_SORT_KEY,
};
use crate::track::{Track, TrackDescriptor, TrackId};

/// How the tracks on one playlist's page, or on Favorites, are shown. Never written back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaylistSort {
    /// The playlist's editable playback order.
    Custom,
    /// When each track joined the playlist (or was hearted).
    Recent,
    Title,
    Artist,
    /// Album, then disc and track number within it.
    Album,
    Duration,
    /// How often each track was listened to; most first.
    Plays,
}

impl PlaylistSort {
    pub const ALL: [PlaylistSort; 7] = [
        PlaylistSort::Custom,
        PlaylistSort::Recent,
        PlaylistSort::Title,
        PlaylistSort::Artist,
        PlaylistSort::Album,
        PlaylistSort::Duration,
        PlaylistSort::Plays,
    ];

    /// Newest first, A–Z, shortest first.
    pub fn default_direction(self) -> SongSortDirection {
        match self {
            PlaylistSort::Recent | PlaylistSort::Plays => SongSortDirection::Descending,
            _ => SongSortDirection::Ascending,
        }
    }

    /// [`PlaylistSort::Custom`] is the playlist's own order and runs one way only.
    pub fn has_direction(self) -> bool {
        self != PlaylistSort::Custom
    }
}

/// Orders a playlist's tracks for its page. `stored` is the order the store keeps them in;
/// `stored_newest_first` is true for Favorites (a heart puts its track on top). `plays` gives each
/// track's listens, read by [`PlaylistSort::Plays`]. Every order is stable.
pub fn sort(
    stored: &[Track],
    by: PlaylistSort,
    direction: SongSortDirection,
    stored_newest_first: bool,
    plays: &dyn Fn(&TrackId) -> i32,
) -> Vec<Track> {
    match by {
        PlaylistSort::Custom => stored.to_vec(),
        PlaylistSort::Recent => {
            if stored_newest_first == (direction == SongSortDirection::Descending) {
                stored.to_vec()
            } else {
                stored.iter().rev().cloned().collect()
            }
        }
        PlaylistSort::Title => song_sorting::sort(stored, SongSort::Title, direction),
        PlaylistSort::Artist => song_sorting::sort(stored, SongSort::Artist, direction),
        PlaylistSort::Album => by_album(stored, direction),
        PlaylistSort::Duration => {
            let mut sorted = stored.to_vec();
            // The scan gives a length it could not read as 0.
            let known = |t: &Track| t.duration_ms.filter(|&ms| ms > 0);
            sorted.sort_by(|l, r| compare_missing_last(known(l), known(r), direction));
            sorted
        }
        PlaylistSort::Plays => {
            // Read once per track; Kotlin's `associate` keeps the last value of a repeated id.
            let counts: HashMap<&TrackId, i32> =
                stored.iter().map(|t| (&t.id, plays(&t.id))).collect();
            let mut sorted = stored.to_vec();
            sorted.sort_by(|l, r| {
                let a = counts.get(&l.id).copied().unwrap_or(0);
                let b = counts.get(&r.id).copied().unwrap_or(0);
                match direction {
                    SongSortDirection::Ascending => a.cmp(&b),
                    SongSortDirection::Descending => b.cmp(&a),
                }
            });
            sorted
        }
    }
}

/// Albums run in `direction`; an album's own tracks always run as the album page lists them.
/// Albums are told apart exactly as the Albums tab tells them apart; tracks without an album
/// come last, in the stored order.
fn by_album(stored: &[Track], direction: SongSortDirection) -> Vec<Track> {
    let (titled, untitled): (Vec<Track>, Vec<Track>) =
        stored.iter().cloned().partition(|t| has_album_title(t));
    let mut albums: Vec<(String, String, Vec<Track>)> = albums_of(&titled)
        .into_iter()
        .map(|tracks| {
            let owner = tracks
                .iter()
                .map(|t| album_owner_key(t))
                .find(|k| k != LAST_SORT_KEY)
                .unwrap_or_else(|| LAST_SORT_KEY.to_string());
            let title = sort_key(tracks.first().and_then(|t| t.album.as_deref()));
            (title, owner, tracks)
        })
        .collect();
    albums.sort_by(|l, r| {
        compare_sort_keys(&l.0, &r.0, direction)
            .then_with(|| compare_sort_keys(&l.1, &r.1, direction))
    });
    let mut out: Vec<Track> = albums
        .into_iter()
        .flat_map(|(_, _, tracks)| in_album_order(&tracks))
        .collect();
    out.extend(untitled);
    out
}

/// Whose album a track is on, as the catalog reads it: the album artist, else the artist.
fn album_owner_key(track: &TrackDescriptor) -> String {
    sort_key(
        track
            .album_artist
            .as_deref()
            .filter(|a| !kt::is_blank(a))
            .or(track.artist.as_deref()),
    )
}
