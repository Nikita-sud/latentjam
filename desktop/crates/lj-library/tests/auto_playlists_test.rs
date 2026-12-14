// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest/.../library/AutoPlaylistsTest.kt

mod common;

use common::*;
use lj_library::auto_playlists::build;
use lj_library::{AutoPlaylistKind, Track};

fn a() -> Track {
    d("a").arc()
}

fn b() -> Track {
    d("b").arc()
}

#[test]
fn favorites_keep_their_own_order_and_drop_deleted_tracks() {
    let derived = build(&[a(), b()], &[], &[], &track_ids(&["b", "deleted", "a"]));
    let favorites: Vec<_> = derived
        .iter()
        .filter(|p| p.kind == AutoPlaylistKind::Favorites)
        .collect();
    assert_eq!(1, favorites.len());
    assert_eq!(vec![b(), a()], favorites[0].tracks);
}

#[test]
fn empty_favorites_produce_no_playlist() {
    let derived = build(&[a()], &[], &[], &[]);
    assert!(derived
        .iter()
        .all(|p| p.kind != AutoPlaylistKind::Favorites));
}

#[test]
fn suggestion_lists_are_not_playlists() {
    let day = 24i64 * 60 * 60 * 1000;
    let derived = build(&[a(), b()], &[(id("a"), 12)], &[(id("a"), day)], &[id("a")]);
    let kinds: Vec<AutoPlaylistKind> = derived.iter().map(|p| p.kind).collect();
    assert_eq!(
        vec![
            AutoPlaylistKind::Favorites,
            AutoPlaylistKind::MostPlayed,
            AutoPlaylistKind::RecentlyPlayed
        ],
        kinds
    );
    let names: Vec<&str> = AutoPlaylistKind::ALL.iter().map(|k| k.name()).collect();
    assert_eq!(
        vec![
            "FAVORITES",
            "RECENTLY_ADDED",
            "MOST_PLAYED",
            "RECENTLY_PLAYED"
        ],
        names
    );
}
