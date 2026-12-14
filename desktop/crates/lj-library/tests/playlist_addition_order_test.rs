// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest/.../library/PlaylistAdditionOrderTest.kt

mod common;

use common::*;
use lj_library::playlist::{reconcile_playlist_added_order, PlaylistSerializer};
use lj_library::{DefaultPlaylists, Playlist};

fn with_added(id: &str, name: &str, tracks: &[&str], added: &[&str]) -> Playlist {
    Playlist {
        added_track_ids: strings(added),
        ..playlist(id, name, tracks, 0)
    }
}

fn reload(store: &MemStore) -> Playlist {
    let all = DefaultPlaylists::new(store.clone()).all().unwrap();
    assert_eq!(1, all.len());
    all.into_iter().next().unwrap()
}

#[test]
fn drag_and_later_additions_keep_two_orders_across_reloads() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    let created = playlists
        .create("Mix", &track_ids(&["a", "b", "c"]))
        .unwrap();
    assert!(playlists
        .replace_tracks_if_unchanged(
            &created.id,
            &track_ids(&["a", "b", "c"]),
            &track_ids(&["c", "a", "b"]),
            None,
            None
        )
        .unwrap());
    let reloaded = DefaultPlaylists::new(store.clone());
    reloaded
        .add_tracks(&created.id, &track_ids(&["b", "d", "d", "e"]))
        .unwrap();
    let saved = reload(&store);
    assert_eq!(strings(&["c", "a", "b", "d", "e"]), saved.track_ids);
    assert_eq!(strings(&["a", "b", "c", "d", "e"]), saved.added_track_ids);
}

#[test]
fn removal_undo_restores_chronology_and_a_real_readdition_is_new() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    playlists
        .replace_all(&[with_added("p", "Mix", &["c", "a", "b"], &["a", "b", "c"])])
        .unwrap();
    let before = playlists.all().unwrap()[0].clone();
    let change = playlists
        .remove_track("p", &id("a"))
        .unwrap()
        .expect("change");
    assert_eq!(
        strings(&["b", "c"]),
        playlists.all().unwrap()[0].added_track_ids
    );
    assert!(playlists.restore_tracks_if_unchanged("p", &change).unwrap());
    assert_eq!(before, reload(&store));
    playlists.remove_track("p", &id("a")).unwrap();
    playlists.add_tracks("p", &track_ids(&["a"])).unwrap();
    let after = reload(&store);
    assert_eq!(strings(&["c", "b", "a"]), after.track_ids);
    assert_eq!(strings(&["b", "c", "a"]), after.added_track_ids);
    assert!(!playlists.restore_tracks_if_unchanged("p", &change).unwrap());
}

#[test]
fn repeated_occurrences_and_missing_tracks_survive_reorder_and_undo() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    playlists
        .replace_all(&[playlist("p", "Mix", &["a", "missing", "b", "a"], 0)])
        .unwrap();
    assert!(playlists
        .replace_tracks_if_unchanged(
            "p",
            &track_ids(&["a", "missing", "b", "a"]),
            &track_ids(&["a", "a", "missing", "b"]),
            None,
            None
        )
        .unwrap());
    let moved = playlists.all().unwrap()[0].clone();
    assert_eq!(strings(&["a", "missing", "b", "a"]), moved.added_track_ids);
    let change = playlists
        .remove_tracks("p", &track_ids(&["a", "missing"]))
        .unwrap()
        .expect("change");
    assert!(playlists.restore_tracks_if_unchanged("p", &change).unwrap());
    assert_eq!(moved, reload(&store));
}

#[test]
fn legacy_stores_use_their_existing_order_as_the_chronology_baseline() {
    let expected = playlist("p", "Mix", &["a", "b", "a"], 7);
    let serialized = PlaylistSerializer::serialize(&expected);
    let modern: Vec<&str> = serialized.split('\u{1f}').collect();
    let version = |n: usize, tag: &str| {
        let mut fields: Vec<&str> = modern[..n].to_vec();
        fields[0] = tag;
        fields.join("\u{1f}")
    };
    let legacy = vec![
        ["p", "Mix", "7", "a,b,a"].join("\u{1f}"),
        version(5, "v2"),
        version(6, "v3"),
        version(7, "v4"),
    ];
    for line in legacy {
        let store = MemStore::with(vec![line]);
        let playlists = DefaultPlaylists::new(store.clone());
        assert_eq!(vec![expected.clone()], playlists.all().unwrap());
        assert!(playlists
            .replace_tracks_if_unchanged(
                "p",
                &track_ids(&["a", "b", "a"]),
                &track_ids(&["b", "a", "a"]),
                None,
                None
            )
            .unwrap());
        assert_eq!(expected.added_track_ids, reload(&store).added_track_ids);
    }
}

#[test]
fn a_failed_write_and_stale_undo_cannot_replace_either_order() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    playlists
        .replace_all(&[with_added("p", "Mix", &["c", "a", "b"], &["a", "b", "c"])])
        .unwrap();
    let before = playlists.all().unwrap()[0].clone();
    store.set_fail_writes(true);
    assert!(playlists.remove_track("p", &id("a")).is_err());
    assert_eq!(before, playlists.all().unwrap()[0]);
    assert_eq!(before, reload(&store));
    store.set_fail_writes(false);
    let change = playlists
        .remove_track("p", &id("a"))
        .unwrap()
        .expect("change");
    let current = playlists.all().unwrap()[0].clone();
    let mut reversed = current.clone();
    reversed.added_track_ids.reverse();
    playlists.replace_all(&[reversed]).unwrap();
    assert!(!playlists.restore_tracks_if_unchanged("p", &change).unwrap());
    assert_eq!(strings(&["c", "b"]), playlists.all().unwrap()[0].track_ids);
}

#[test]
fn store_round_trip_escapes_both_orders_and_repairs_damaged_chronology() {
    let p = Playlist {
        custom_artwork_ref: s("cover.jpg"),
        added_track_ids: strings(&["Кино", "b,\u{1f}", "Кино"]),
        ..playlist("p", "Mix", &["b,\u{1f}", "Кино", "Кино"], 0)
    };
    let encoded = PlaylistSerializer::serialize(&p);
    assert_eq!(Some(p.clone()), PlaylistSerializer::parse(&encoded));
    let cut = encoded.rfind('\u{1f}').unwrap();
    let damaged = format!("{}bad-hex", &encoded[..=cut]);
    let fallback = PlaylistSerializer::parse(&damaged).expect("parsed");
    assert_eq!(p.track_ids, fallback.track_ids);
    assert_eq!(p.track_ids, fallback.added_track_ids);
    assert_eq!(p.custom_artwork_ref, fallback.custom_artwork_ref);
    assert_eq!(
        strings(&["a", "b", "c", "a"]),
        reconcile_playlist_added_order(
            &strings(&["a", "unknown", "b", "b"]),
            &strings(&["c", "a", "b", "a"])
        )
    );
}
