// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest/.../library/PlaylistArtworkTest.kt. The coroutine-cancellation case is
// adapted: Rust has no cancellation between a durable write and its return, so it checks that a
// committed write is what memory and a fresh reader both see.

mod common;

use common::*;
use lj_library::playlist::PlaylistSerializer;
use lj_library::{DefaultPlaylists, Playlist};

fn reload(store: &MemStore) -> Vec<Playlist> {
    DefaultPlaylists::new(store.clone()).all().unwrap()
}

#[test]
fn custom_cover_survives_restart_rename_membership_and_ordering_changes() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    let original = playlists.create("Mix", &track_ids(&["one"])).unwrap();
    playlists.create("Other", &[]).unwrap();
    assert!(playlists
        .set_artwork(
            &original.id,
            Some("b174a44e-3e93-42f5-a26a-0f4ad2577591.jpg")
        )
        .unwrap());
    playlists.rename(&original.id, "Renamed").unwrap();
    playlists
        .add_tracks(&original.id, &track_ids(&["two"]))
        .unwrap();
    playlists.remove_track(&original.id, &id("one")).unwrap();
    playlists.toggle_include_in_smart(&original.id).unwrap();
    playlists.move_to(&original.id, 0).unwrap();

    let restored = reload(&store)[0].clone();
    assert_eq!(original.id, restored.id);
    assert_eq!(original.created_at_ms, restored.created_at_ms);
    assert_eq!("Renamed", restored.name);
    assert_eq!(strings(&["two"]), restored.track_ids);
    assert!(restored.include_in_smart);
    assert_eq!(
        s("b174a44e-3e93-42f5-a26a-0f4ad2577591.jpg"),
        restored.custom_artwork_ref
    );
}

#[test]
fn restoring_automatic_cover_persists_for_an_empty_playlist() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    let created = playlists.create("Empty", &[]).unwrap();
    assert!(playlists
        .set_artwork(&created.id, Some("cover.jpg"))
        .unwrap());
    assert_eq!(s("cover.jpg"), reload(&store)[0].custom_artwork_ref);
    assert!(playlists.set_artwork(&created.id, None).unwrap());
    assert_eq!(None, reload(&store)[0].custom_artwork_ref);
    assert!(playlists.all().unwrap()[0].track_ids.is_empty());
}

#[test]
fn missing_playlist_and_unchanged_cover_do_not_write() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    let created = playlists.create("Mix", &[]).unwrap();
    playlists
        .set_artwork(&created.id, Some("cover.jpg"))
        .unwrap();
    let saved_writes = store.writes();
    assert!(playlists
        .set_artwork(&created.id, Some("cover.jpg"))
        .unwrap());
    assert!(!playlists
        .set_artwork("deleted", Some("unused-cover.jpg"))
        .unwrap());
    assert_eq!(saved_writes, store.writes());
    assert_eq!(
        s("cover.jpg"),
        playlists.all().unwrap()[0].custom_artwork_ref
    );
}

#[test]
fn failed_cover_change_or_reset_leaves_memory_and_disk_untouched() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    let created = playlists.create("Mix", &[]).unwrap();
    playlists
        .set_artwork(&created.id, Some("original.jpg"))
        .unwrap();
    let saved_lines = store.lines();
    store.set_fail_writes(true);
    assert!(playlists.set_artwork(&created.id, Some("new.jpg")).is_err());
    assert!(playlists.set_artwork(&created.id, None).is_err());
    assert_eq!(saved_lines, store.lines());
    assert_eq!(
        s("original.jpg"),
        playlists.all().unwrap()[0].custom_artwork_ref
    );
    store.set_fail_writes(false);
    assert_eq!(s("original.jpg"), reload(&store)[0].custom_artwork_ref);
}

#[test]
fn a_committed_cover_is_what_memory_and_a_fresh_reader_see() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    let created = playlists.create("Mix", &[]).unwrap();
    playlists
        .set_artwork(&created.id, Some("committed.jpg"))
        .unwrap();
    assert_eq!(
        s("committed.jpg"),
        playlists.all().unwrap()[0].custom_artwork_ref
    );
    assert_eq!(playlists.all().unwrap(), reload(&store));
}

#[test]
fn replacement_keeps_cover_and_blank_references_restore_automatic() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    playlists
        .replace_all(&[Playlist {
            custom_artwork_ref: s(" cover.jpg "),
            ..playlist("restored", "Mix", &["one", "one"], 0)
        }])
        .unwrap();
    let restored = reload(&store)[0].clone();
    assert_eq!(s("cover.jpg"), restored.custom_artwork_ref);
    assert_eq!(strings(&["one", "one"]), restored.track_ids);
    assert!(playlists.set_artwork(&restored.id, Some("  ")).unwrap());
    assert_eq!(None, reload(&store)[0].custom_artwork_ref);
}

#[test]
fn legacy_formats_continue_to_use_automatic_artwork() {
    let v1 = vec!["legacy", "Old Mix", "7", "a,b"];
    let v2 = vec!["v2", "6c6567616379", "4f6c64204d6978", "7", "61,62"];
    let mut v3 = vec!["v3"];
    v3.extend(&v2[1..]);
    v3.push("1");
    for fields in [v1, v2, v3] {
        let parsed = PlaylistSerializer::parse(&fields.join("\u{1f}")).expect("parsed");
        assert_eq!("legacy", parsed.id);
        assert_eq!("Old Mix", parsed.name);
        assert_eq!(strings(&["a", "b"]), parsed.track_ids);
        assert_eq!(None, parsed.custom_artwork_ref);
        assert_eq!(fields[0] == "v3", parsed.include_in_smart);
    }
}

#[test]
fn damaged_optional_cover_does_not_discard_playlist_membership() {
    let original = Playlist {
        include_in_smart: true,
        custom_artwork_ref: s("cover.jpg"),
        ..playlist("saved", "Mix", &["one"], 0)
    };
    let serialized = PlaylistSerializer::serialize(&original);
    let mut fields: Vec<&str> = serialized.split('\u{1f}').collect();
    fields[6] = "broken-hex";
    let without_cover = Playlist {
        custom_artwork_ref: None,
        ..original.clone()
    };
    assert_eq!(
        Some(without_cover.clone()),
        PlaylistSerializer::parse(&fields.join("\u{1f}"))
    );
    let mut v4: Vec<&str> = fields[..6].to_vec();
    v4[0] = "v4";
    assert_eq!(
        Some(without_cover),
        PlaylistSerializer::parse(&v4.join("\u{1f}"))
    );
}
