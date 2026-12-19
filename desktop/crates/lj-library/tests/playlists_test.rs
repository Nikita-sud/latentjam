// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest/.../library/PlaylistsTest.kt

mod common;

use std::collections::HashSet;

use common::*;
use lj_library::auto_playlists;
use lj_library::playlist::PlaylistSerializer;
use lj_library::{AutoPlaylistKind, DefaultPlaylists, Playlist, Track, TrackDescriptor};

#[test]
fn a_deleted_playlist_is_put_back_where_it_was_with_everything_it_held() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    playlists.create("First", &[]).unwrap();
    let middle = playlists.create("Middle", &track_ids(&["1", "2"])).unwrap();
    let last = playlists.create("Last", &[]).unwrap();
    playlists
        .add_tracks(&middle.id, &track_ids(&["3"]))
        .unwrap();
    playlists.remove_track(&middle.id, &id("1")).unwrap();
    playlists.toggle_include_in_smart(&middle.id).unwrap();
    playlists
        .set_artwork(&middle.id, Some("cover-token"))
        .unwrap();
    let before = playlists.all().unwrap();
    let stored = before.iter().find(|p| p.id == middle.id).unwrap().clone();
    let index = before.iter().position(|p| *p == stored).unwrap() as i64;

    playlists.delete(&middle.id).unwrap();
    let without: Vec<Playlist> = before.iter().filter(|p| **p != stored).cloned().collect();
    assert_eq!(without, playlists.all().unwrap());
    assert!(playlists.restore(&stored, index).unwrap());
    assert_eq!(before, playlists.all().unwrap());
    assert_eq!(
        before,
        DefaultPlaylists::new(MemStore::with(store.lines()))
            .all()
            .unwrap()
    );
    assert!(playlists.restore(&stored, 0).unwrap());
    assert_eq!(before, playlists.all().unwrap());
    playlists.delete(&middle.id).unwrap();
    playlists.delete(&last.id).unwrap();
    assert!(playlists.restore(&stored, index + 5).unwrap());
    assert_eq!(&stored, playlists.all().unwrap().last().unwrap());
}

#[test]
fn create_add_and_read_back() {
    let playlists = DefaultPlaylists::new(MemStore::default());
    let created = playlists.create("Workout", &[]).unwrap();
    playlists
        .add_tracks(&created.id, &track_ids(&["1", "2"]))
        .unwrap();
    let all = playlists.all().unwrap();
    assert_eq!(1, all.len());
    assert_eq!("Workout", all[0].name);
    assert_eq!(strings(&["1", "2"]), all[0].track_ids);
}

#[test]
fn create_with_initial_tracks_uses_one_transactional_write() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    let created = playlists
        .create("Road trip", &track_ids(&["one", "one", "two"]))
        .unwrap();
    assert_eq!(1, store.writes());
    assert_eq!(strings(&["one", "two"]), created.track_ids);
    assert_eq!(created.track_ids, playlists.all().unwrap()[0].track_ids);
}

#[test]
fn adding_the_same_track_twice_is_a_no_op() {
    let playlists = DefaultPlaylists::new(MemStore::default());
    let created = playlists.create("Mix", &[]).unwrap();
    playlists
        .add_tracks(&created.id, &track_ids(&["1"]))
        .unwrap();
    playlists
        .add_tracks(&created.id, &track_ids(&["1", "2"]))
        .unwrap();
    assert_eq!(strings(&["1", "2"]), playlists.all().unwrap()[0].track_ids);
}

#[test]
fn duplicate_tracks_within_one_add_are_stored_once_in_first_seen_order() {
    let playlists = DefaultPlaylists::new(MemStore::default());
    let created = playlists.create("Mix", &[]).unwrap();
    playlists
        .add_tracks(&created.id, &track_ids(&["1", "1", "2", "1", "2"]))
        .unwrap();
    assert_eq!(strings(&["1", "2"]), playlists.all().unwrap()[0].track_ids);
}

#[test]
fn remove_and_delete() {
    let playlists = DefaultPlaylists::new(MemStore::default());
    let created = playlists.create("Mix", &[]).unwrap();
    playlists
        .add_tracks(&created.id, &track_ids(&["1", "2"]))
        .unwrap();
    playlists.remove_track(&created.id, &id("1")).unwrap();
    assert_eq!(strings(&["2"]), playlists.all().unwrap()[0].track_ids);
    playlists.delete(&created.id).unwrap();
    assert!(playlists.all().unwrap().is_empty());
}

#[test]
fn removing_a_selection_uses_one_transactional_write() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    let created = playlists.create("Mix", &[]).unwrap();
    playlists
        .add_tracks(&created.id, &track_ids(&["1", "2", "3"]))
        .unwrap();
    let before_removal = store.writes();
    let change = playlists
        .remove_tracks(&created.id, &track_ids(&["1", "3"]))
        .unwrap()
        .expect("change");
    assert_eq!(before_removal + 1, store.writes());
    assert_eq!(track_ids(&["1", "2", "3"]), change.before);
    assert_eq!(track_ids(&["2"]), change.after);
    assert_eq!(strings(&["2"]), playlists.all().unwrap()[0].track_ids);
}

#[test]
fn ordered_undo_uses_compare_and_set_and_cannot_clobber_a_newer_edit() {
    let playlists = DefaultPlaylists::new(MemStore::default());
    let created = playlists
        .create("Mix", &track_ids(&["1", "2", "3"]))
        .unwrap();
    let change = playlists
        .remove_tracks(&created.id, &track_ids(&["1", "3"]))
        .unwrap()
        .expect("change");
    assert!(playlists
        .restore_tracks_if_unchanged(&created.id, &change)
        .unwrap());
    assert_eq!(
        strings(&["1", "2", "3"]),
        playlists.all().unwrap()[0].track_ids
    );
    playlists
        .remove_tracks(&created.id, &track_ids(&["1", "3"]))
        .unwrap();
    playlists
        .add_tracks(&created.id, &track_ids(&["4"]))
        .unwrap();
    assert!(!playlists
        .restore_tracks_if_unchanged(&created.id, &change)
        .unwrap());
    assert_eq!(strings(&["2", "4"]), playlists.all().unwrap()[0].track_ids);
}

#[test]
fn rename_falls_back_for_blank_names() {
    let playlists = DefaultPlaylists::new(MemStore::default());
    let created = playlists.create("Mix", &[]).unwrap();
    playlists.rename(&created.id, "   ").unwrap();
    assert_eq!("Untitled playlist", playlists.all().unwrap()[0].name);
}

#[test]
fn survives_reload_including_awkward_names() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    let created = playlists.create("Rock | Metal, vol.2", &[]).unwrap();
    playlists
        .add_tracks(&created.id, &track_ids(&["7"]))
        .unwrap();
    let reloaded = DefaultPlaylists::new(store).all().unwrap();
    assert_eq!("Rock | Metal, vol.2", reloaded[0].name);
    assert_eq!(strings(&["7"]), reloaded[0].track_ids);
}

#[test]
fn arbitrary_track_ids_round_trip_without_delimiter_corruption() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    let created = playlists
        .create("Paths \u{001f} and Unicode 🎧", &[])
        .unwrap();
    let values = ["Earth, Wind & Fire.mp3", "folder/a\u{001f}b|c,曲.mp3"];
    playlists
        .add_tracks(&created.id, &track_ids(&values))
        .unwrap();
    let reloaded = DefaultPlaylists::new(store).all().unwrap();
    assert_eq!("Paths \u{001f} and Unicode 🎧", reloaded[0].name);
    assert_eq!(strings(&values), reloaded[0].track_ids);
}

#[test]
fn duplicate_track_occurrences_from_storage_keep_their_order() {
    let duplicated = playlist("old", "Legacy", &["one", "one", "two", "one"], 1);
    let store = MemStore::with(vec![PlaylistSerializer::serialize(&duplicated)]);
    assert_eq!(
        strings(&["one", "one", "two", "one"]),
        DefaultPlaylists::new(store).all().unwrap()[0].track_ids
    );
}

#[test]
// The phone's test keeps the first and drops the later one (Playlist.kt `ensureLoaded`); here the
// later one is kept under a free id of its own.
fn duplicate_playlist_ids_from_storage_keep_the_first_id_and_give_the_later_one_a_free_id() {
    let first = playlist(
        "duplicate",
        "  First  ",
        &["one", "one", "", "two", "one"],
        1,
    );
    let middle = playlist("middle", "Middle", &["three", "three"], 2);
    let later_duplicate = playlist("duplicate", "Later duplicate", &["four"], 3);
    let store = MemStore::with(
        [&first, &middle, &later_duplicate]
            .iter()
            .map(|p| PlaylistSerializer::serialize(p))
            .collect(),
    );
    let playlists = DefaultPlaylists::new(store.clone());
    let restored = playlists.all().unwrap();
    let ids: Vec<&str> = restored.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(vec!["duplicate", "middle", "duplicate-2"], ids);
    assert_eq!("Later duplicate", restored[2].name);
    assert_eq!(strings(&["four"]), restored[2].track_ids);
    assert_eq!("First", restored[0].name);
    assert_eq!(
        strings(&["one", "one", "two", "one"]),
        restored[0].track_ids
    );
    assert_eq!(strings(&["three", "three"]), restored[1].track_ids);

    playlists
        .add_tracks(&first.id, &track_ids(&["five"]))
        .unwrap();
    let after = DefaultPlaylists::new(store).all().unwrap();
    assert_eq!(3, after.len());
    assert_eq!("duplicate-2", after[2].id);
    assert_eq!("First", after[0].name);
    assert_eq!(
        strings(&["one", "one", "two", "one", "five"]),
        after[0].track_ids
    );
}

#[test]
fn a_failed_write_does_not_publish_an_in_memory_playlist() {
    let store = MemStore::default();
    store.set_fail_writes(true);
    let playlists = DefaultPlaylists::new(store.clone());
    assert!(playlists.create("Lost", &[]).is_err());
    assert!(playlists.all().unwrap().is_empty());
    store.set_fail_writes(false);
    assert_eq!("Saved", playlists.create("Saved", &[]).unwrap().name);
}

#[test]
fn a_failed_initial_read_is_retried_instead_of_becoming_an_empty_loaded_store() {
    let original = playlist("old", "Existing", &["track"], 1);
    let store = MemStore::with(vec![PlaylistSerializer::serialize(&original)]);
    store.set_fail_reads(true);
    let playlists = DefaultPlaylists::new(store.clone());
    assert!(playlists.all().is_err());
    store.set_fail_reads(false);
    assert_eq!(vec![original], playlists.all().unwrap());
}

#[test]
fn corrupt_lines_are_skipped() {
    let store = MemStore::with(strings(&["nonsense", ""]));
    assert!(DefaultPlaylists::new(store).all().unwrap().is_empty());
    assert_eq!(None, PlaylistSerializer::parse("a|b|c|d"));
}

fn track(id: &str, added: Option<i64>) -> Track {
    TrackDescriptor {
        title: Some(format!("t{id}")),
        added_at_ms: added,
        ..d(id)
    }
    .arc()
}

#[test]
fn auto_playlists_rank_by_recency_and_count() {
    let tracks = vec![
        track("1", Some(100)),
        track("2", Some(300)),
        track("3", Some(200)),
    ];
    let auto = auto_playlists::build(
        &tracks,
        &[(id("1"), 5), (id("3"), 9)],
        &[(id("1"), 50), (id("3"), 90)],
        &[],
    );
    assert_eq!(3, auto.len());
    let of = |kind| ids(&auto.iter().find(|p| p.kind == kind).unwrap().tracks);
    assert_eq!(
        strings(&["2", "3", "1"]),
        of(AutoPlaylistKind::RecentlyAdded)
    );
    assert_eq!(strings(&["3", "1"]), of(AutoPlaylistKind::MostPlayed));
    assert_eq!(strings(&["3", "1"]), of(AutoPlaylistKind::RecentlyPlayed));
}

#[test]
fn empty_auto_playlists_are_dropped() {
    assert!(auto_playlists::build(&[track("1", None)], &[], &[], &[]).is_empty());
    assert!(auto_playlists::build(&[], &[], &[], &[]).is_empty());
}

#[test]
fn a_line_this_version_cannot_read_is_kept_through_every_later_save() {
    let seed = MemStore::default();
    let road = DefaultPlaylists::new(seed.clone())
        .create("Road", &track_ids(&["1"]))
        .unwrap();
    let later = "v9\u{001f}something a later version wrote".to_string();
    let mut lines = seed.lines();
    lines.extend([later.clone(), String::new(), "   ".to_string()]);
    let store = MemStore::with(lines);
    let playlists = DefaultPlaylists::new(store.clone());
    let names: Vec<String> = playlists
        .all()
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert_eq!(strings(&["Road"]), names);
    assert!(playlists.holds_unread_playlists().unwrap());
    assert!(!DefaultPlaylists::new(seed)
        .holds_unread_playlists()
        .unwrap());

    playlists.rename(&road.id, "Road trip").unwrap();
    playlists.create("New", &[]).unwrap();
    playlists.add_tracks(&road.id, &track_ids(&["2"])).unwrap();
    assert_eq!(1, store.lines().iter().filter(|l| **l == later).count());
    assert_eq!(3, store.lines().len());
    let reread: HashSet<String> = DefaultPlaylists::new(store.clone())
        .all()
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert_eq!(
        reread,
        ["Road trip", "New"].iter().map(|s| s.to_string()).collect()
    );
    playlists.replace_all(&[]).unwrap();
    assert_eq!(vec![later], store.lines());
}
