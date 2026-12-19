// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// A playlist whose id another one in the store already has is never dropped: it is read under a
// free id of its own, with its cover, and new playlists never take an id that is in use.

mod common;

use std::collections::HashSet;

use common::*;
use lj_library::playlist::PlaylistSerializer;
use lj_library::{DefaultPlaylists, Playlist};

fn with_cover(mut p: Playlist, cover: &str) -> Playlist {
    p.custom_artwork_ref = Some(cover.to_string());
    p
}

#[test]
fn a_second_playlist_with_a_taken_id_is_kept_under_a_free_id_with_its_cover() {
    let first = playlist("pl-5-0", "Road", &["1"], 5);
    let second = with_cover(playlist("pl-5-0", "Night", &["2", "3"], 7), "night.jpg");
    // An id the renamed one must not take either.
    let third = playlist("pl-5-0-2", "Taken", &[], 9);
    let store = MemStore::with(vec![
        PlaylistSerializer::serialize(&first),
        PlaylistSerializer::serialize(&second),
        PlaylistSerializer::serialize(&third),
    ]);
    let playlists = DefaultPlaylists::new(store.clone());
    let all = playlists.all().unwrap();
    assert_eq!(3, all.len());
    assert_eq!(first, all[0]);
    assert_eq!(third, all[2]);
    let renamed = &all[1];
    assert_eq!("pl-5-0-3", renamed.id);
    assert_eq!(
        Playlist {
            id: renamed.id.clone(),
            ..second.clone()
        },
        *renamed
    );
    let unique: HashSet<&str> = all.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(3, unique.len());

    // The next save writes it under that id, and nothing is lost.
    playlists.rename("pl-5-0", "Road trip").unwrap();
    let reread = DefaultPlaylists::new(store.clone()).all().unwrap();
    assert_eq!(3, reread.len());
    assert_eq!(Some("night.jpg"), reread[1].custom_artwork_ref.as_deref());
    assert_eq!("Night", reread[1].name);
    assert_eq!("pl-5-0-3", reread[1].id);
}

#[test]
fn a_store_that_was_not_saved_reads_the_same_free_id_each_time() {
    let lines = vec![
        PlaylistSerializer::serialize(&playlist("x", "A", &[], 1)),
        PlaylistSerializer::serialize(&playlist("x", "B", &[], 2)),
        PlaylistSerializer::serialize(&playlist("x", "C", &[], 3)),
    ];
    let one = DefaultPlaylists::new(MemStore::with(lines.clone()))
        .all()
        .unwrap();
    let two = DefaultPlaylists::new(MemStore::with(lines)).all().unwrap();
    assert_eq!(one, two);
    let ids: Vec<&str> = one.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(vec!["x", "x-2", "x-3"], ids);
}

#[test]
fn a_new_playlist_never_takes_an_id_in_use() {
    // The clock stepped back: the id the clock gives is held already.
    let taken = playlist("pl-100-1", "Old", &[], 1);
    let other = playlist("pl-100-2", "Older", &[], 1);
    let store = MemStore::with(vec![
        PlaylistSerializer::serialize(&taken),
        PlaylistSerializer::serialize(&other),
    ]);
    let playlists = DefaultPlaylists::with_clock(store.clone(), Box::new(|| 100));
    let created = playlists.create("New", &[]).unwrap();
    assert!(!["pl-100-1", "pl-100-2"].contains(&created.id.as_str()));
    assert!(created.id.starts_with("pl-100-"), "{}", created.id);
    let again = playlists.create("Newer", &[]).unwrap();
    let all = playlists.all().unwrap();
    assert_eq!(4, all.len());
    let unique: HashSet<&str> = all.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(4, unique.len(), "{all:?}");
    assert_ne!(created.id, again.id);
}

#[test]
fn a_new_playlist_does_not_take_the_id_of_one_this_version_cannot_read() {
    // A later version's line: its id is still the second field, hex-encoded.
    let later = format!(
        "v9\u{1f}{}\u{1f}future",
        lj_library::kt::encode_hex("pl-100-0")
    );
    let store = MemStore::with(vec![later.clone()]);
    let playlists = DefaultPlaylists::with_clock(store.clone(), Box::new(|| 100));
    let created = playlists.create("New", &[]).unwrap();
    assert_ne!("pl-100-0", created.id);
    assert!(store.lines().contains(&later));
}

#[test]
fn a_line_with_a_blank_id_is_kept_unread() {
    let blank = "   \u{1f}Name\u{1f}5\u{1f}".to_string();
    assert!(PlaylistSerializer::parse(&blank).is_some_and(|p| p.id.trim().is_empty()));
    let store = MemStore::with(vec![blank.clone()]);
    let playlists = DefaultPlaylists::new(store.clone());
    assert!(playlists.all().unwrap().is_empty());
    assert!(playlists.holds_unread_playlists().unwrap());
    playlists.create("New", &[]).unwrap();
    assert!(store.lines().contains(&blank));
}
