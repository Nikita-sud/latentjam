// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest/.../library/PlaylistSmartOptInTest.kt and PlaylistsMoveTest.kt

mod common;

use common::*;
use lj_library::playlist::PlaylistSerializer;
use lj_library::{DefaultPlaylists, Playlist};

#[test]
fn toggle_flips_and_survives_reload() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    let created = playlists.create("Mood", &[]).unwrap();
    assert!(playlists.toggle_include_in_smart(&created.id).unwrap());
    assert!(DefaultPlaylists::new(store.clone()).all().unwrap()[0].include_in_smart);
    assert!(!playlists.toggle_include_in_smart(&created.id).unwrap());
    assert!(!DefaultPlaylists::new(store).all().unwrap()[0].include_in_smart);
}

#[test]
fn v2_lines_read_as_not_opted_in() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    let created = playlists.create("Mood", &track_ids(&["a"])).unwrap();
    playlists.toggle_include_in_smart(&created.id).unwrap();
    let line = store.lines()[0].clone();
    let mut fields: Vec<&str> = line.split('\u{1f}').take(5).collect();
    fields[0] = "v2";
    let v2 = MemStore::with(vec![fields.join("\u{1f}")]);
    let reloaded = DefaultPlaylists::new(v2).all().unwrap()[0].clone();
    assert!(!reloaded.include_in_smart);
    assert_eq!(created.id, reloaded.id);
    assert_eq!(strings(&["a"]), reloaded.track_ids);
}

#[test]
fn v3_rejects_corrupt_smart_flag() {
    let serialized = PlaylistSerializer::serialize(&Playlist {
        include_in_smart: true,
        ..Playlist::new("id", "Mood", Vec::new())
    });
    let mut fields: Vec<&str> = serialized.split('\u{1f}').take(6).collect();
    fields[0] = "v3";
    fields[5] = "yes";
    assert_eq!(None, PlaylistSerializer::parse(&fields.join("\u{1f}")));
}

// PlaylistsMoveTest.kt

fn order(playlists: &DefaultPlaylists<MemStore>) -> Vec<String> {
    playlists.all().unwrap().into_iter().map(|p| p.id).collect()
}

#[test]
fn move_reorders_and_persists() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    let a = playlists.create("A", &[]).unwrap();
    let b = playlists.create("B", &[]).unwrap();
    let c = playlists.create("C", &[]).unwrap();
    assert_eq!(
        vec![c.id.clone(), b.id.clone(), a.id.clone()],
        order(&playlists)
    );
    playlists.move_to(&a.id, 0).unwrap();
    assert_eq!(
        vec![a.id.clone(), c.id.clone(), b.id.clone()],
        order(&playlists)
    );
    assert_eq!(vec![a.id, c.id, b.id], order(&DefaultPlaylists::new(store)));
}

#[test]
fn out_of_range_target_clamps_and_unknown_id_is_a_no_op() {
    let playlists = DefaultPlaylists::new(MemStore::default());
    let a = playlists.create("A", &[]).unwrap();
    let b = playlists.create("B", &[]).unwrap();
    playlists.move_to(&b.id, 99).unwrap();
    assert_eq!(vec![a.id.clone(), b.id.clone()], order(&playlists));
    playlists.move_to("missing", 0).unwrap();
    assert_eq!(vec![a.id, b.id], order(&playlists));
}
