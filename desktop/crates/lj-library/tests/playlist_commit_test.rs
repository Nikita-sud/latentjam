// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest/.../library/PlaylistCommitTest.kt. Kotlin cancels the caller between the
// durable write and its return; Rust has no such point, so the adapted case checks what the
// Kotlin one guards: after every kind of edit, memory equals what a fresh reader sees, and the
// next edit keeps it.

mod common;

use common::*;
use lj_library::playlist::PlaylistSerializer;
use lj_library::{DefaultPlaylists, Playlist};

type Mutation = fn(&DefaultPlaylists<MemStore>);

#[test]
fn after_any_durable_edit_memory_and_disk_agree() {
    let mutations: Vec<(&str, Mutation)> = vec![
        ("create", |p| {
            p.create("New", &[]).unwrap();
        }),
        ("rename", |p| p.rename("first", "Renamed").unwrap()),
        ("delete", |p| p.delete("first").unwrap()),
        ("move", |p| p.move_to("first", 1).unwrap()),
        ("SMART", |p| {
            p.toggle_include_in_smart("first").unwrap();
        }),
        ("add", |p| {
            p.add_tracks("first", &track_ids(&["new"])).unwrap()
        }),
        ("remove", |p| {
            p.remove_track("first", &id("one")).unwrap();
        }),
        ("undo", |p| {
            p.replace_tracks_if_unchanged(
                "first",
                &track_ids(&["one"]),
                &track_ids(&["new"]),
                None,
                None,
            )
            .unwrap();
        }),
        ("restore", |p| {
            p.replace_all(&[Playlist::new("restored", "Restored", Vec::new())])
                .unwrap()
        }),
    ];
    for (name, mutate) in mutations {
        let first = Playlist {
            custom_artwork_ref: s("cover.jpg"),
            ..playlist("first", "Mix", &["one"], 0)
        };
        let second = playlist("second", "Other", &[], 0);
        let store = MemStore::with(vec![
            PlaylistSerializer::serialize(&first),
            PlaylistSerializer::serialize(&second),
        ]);
        let playlists = DefaultPlaylists::new(store.clone());
        mutate(&playlists);
        let saved = DefaultPlaylists::new(store.clone()).all().unwrap();
        assert_eq!(
            saved,
            playlists.all().unwrap(),
            "{name} must publish its durable result"
        );
        playlists
            .set_artwork(&saved[0].id, Some("later.jpg"))
            .unwrap();
        let expected: Vec<Playlist> = saved
            .iter()
            .enumerate()
            .map(|(i, p)| {
                if i == 0 {
                    Playlist {
                        custom_artwork_ref: s("later.jpg"),
                        ..p.clone()
                    }
                } else {
                    p.clone()
                }
            })
            .collect();
        assert_eq!(
            expected,
            DefaultPlaylists::new(store).all().unwrap(),
            "{name} must survive the next edit"
        );
    }
}

#[test]
fn blank_membership_does_not_appear_only_until_next_restart() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    let created = playlists.create("Mix", &[]).unwrap();
    playlists
        .add_tracks(&created.id, &track_ids(&["", " ", "one"]))
        .unwrap();
    assert_eq!(strings(&["one"]), playlists.all().unwrap()[0].track_ids);
    assert_eq!(
        playlists.all().unwrap(),
        DefaultPlaylists::new(store).all().unwrap()
    );
}
