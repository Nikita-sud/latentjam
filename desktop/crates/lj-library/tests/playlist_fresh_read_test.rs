// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Every change starts from what the store holds now: two instances over one store (or one
// instance and anyone else writing its file) never write over each other's changes, and a store
// that cannot be read is never taken for an empty one.

mod common;

use std::fs;
use std::path::PathBuf;

use common::*;
use lj_library::playlist::{FilePlaylistStore, PlaylistSerializer};
use lj_library::DefaultPlaylists;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-library-fresh-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn names<S: lj_library::PlaylistStore>(playlists: &DefaultPlaylists<S>) -> Vec<String> {
    let mut out: Vec<String> = playlists
        .all()
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect();
    out.sort();
    out
}

#[test]
fn two_instances_over_one_store_keep_each_others_changes() {
    let store = MemStore::with(vec![PlaylistSerializer::serialize(&playlist(
        "old",
        "Old",
        &["t0"],
        1,
    ))]);
    let window = DefaultPlaylists::new(store.clone());
    let merge = DefaultPlaylists::new(store.clone());
    // Both have read the store.
    assert_eq!(names(&window), ["Old"]);
    assert_eq!(names(&merge), ["Old"]);

    let made = window
        .create("Made in the window", &track_ids(&["a"]))
        .unwrap();
    merge.add_tracks("old", &track_ids(&["t1"])).unwrap();
    let other = merge.create("Made by the merge", &[]).unwrap();
    window.rename("old", "Renamed").unwrap();
    merge.add_tracks(&made.id, &track_ids(&["b"])).unwrap();
    window.toggle_include_in_smart(&other.id).unwrap();

    let reread = DefaultPlaylists::new(store.clone()).all().unwrap();
    let by_id = |id: &str| reread.iter().find(|p| p.id == id).unwrap().clone();
    assert_eq!(reread.len(), 3, "{reread:?}");
    assert_eq!(by_id("old").name, "Renamed");
    assert_eq!(by_id("old").track_ids, strings(&["t0", "t1"]));
    assert_eq!(by_id(&made.id).track_ids, strings(&["a", "b"]));
    assert!(by_id(&other.id).include_in_smart);
    // Each instance shows what the store holds, not what it last wrote.
    assert_eq!(window.all().unwrap(), reread);
    assert_eq!(merge.all().unwrap(), reread);
}

#[test]
fn a_new_id_avoids_one_another_instance_just_wrote() {
    // A clock that never moves: the id is made free by the playlists the store holds now.
    let store = MemStore::default();
    let a = DefaultPlaylists::with_clock(store.clone(), Box::new(|| 7));
    let b = DefaultPlaylists::with_clock(store.clone(), Box::new(|| 7));
    assert!(a.all().unwrap().is_empty() && b.all().unwrap().is_empty());
    let first = a.create("First", &[]).unwrap();
    let second = b.create("Second", &[]).unwrap();
    assert_ne!(first.id, second.id);
    assert_eq!(names(&a), ["First", "Second"]);
}

#[test]
fn two_instances_over_one_file_keep_each_others_changes() {
    let dir = scratch("two-files");
    let window = DefaultPlaylists::new(FilePlaylistStore::in_dir(&dir));
    let restore = DefaultPlaylists::new(FilePlaylistStore::in_dir(&dir));
    assert!(window.all().unwrap().is_empty());
    assert!(restore.all().unwrap().is_empty());
    let road = window.create("Road", &track_ids(&["a"])).unwrap();
    restore
        .replace_all(&[
            playlist(&road.id, "Road", &["a", "b"], road.created_at_ms),
            playlist("pl-restored", "Restored", &["c"], 2),
        ])
        .unwrap();
    // The window's next change starts from the restored file.
    window
        .add_tracks("pl-restored", &track_ids(&["d"]))
        .unwrap();
    let again = DefaultPlaylists::new(FilePlaylistStore::in_dir(&dir))
        .all()
        .unwrap();
    assert_eq!(again.len(), 2);
    assert_eq!(again[0].track_ids, strings(&["a", "b"]));
    assert_eq!(again[1].track_ids, strings(&["c", "d"]));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_store_that_cannot_be_read_now_is_not_written_from_what_was_read_before() {
    let store = MemStore::default();
    let playlists = DefaultPlaylists::new(store.clone());
    playlists.create("Mine", &[]).unwrap();
    // Someone else adds a playlist; then the store cannot be read.
    let theirs = PlaylistSerializer::serialize(&playlist("theirs", "Theirs", &["x"], 3));
    let mut lines = store.lines();
    lines.push(theirs);
    *store.lines.lock().unwrap() = lines.clone();
    let writes = store.writes();
    store.set_fail_reads(true);
    assert!(playlists.create("Lost?", &[]).is_err());
    assert!(playlists.delete("theirs").is_err());
    assert!(
        playlists.all().is_err(),
        "no list is made up while it cannot be read"
    );
    assert_eq!(store.writes(), writes, "nothing written");
    assert_eq!(store.lines(), lines, "the store is as it was");
    store.set_fail_reads(false);
    assert_eq!(names(&playlists), ["Mine", "Theirs"]);
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_read_is_left_untouched() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("unreadable");
    let path = dir.join(lj_library::playlist::PLAYLISTS_FILE_NAME);
    let playlists = DefaultPlaylists::new(FilePlaylistStore::in_dir(&dir));
    let kept = playlists.create("Kept", &track_ids(&["a"])).unwrap();
    let bytes = fs::read(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&path).is_ok() {
        // Run with rights that read any file (root): nothing to check here.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        return;
    }
    assert!(playlists.create("New", &[]).is_err());
    assert!(playlists.add_tracks(&kept.id, &track_ids(&["b"])).is_err());
    assert!(playlists.replace_all(&[]).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes, "the file is as it was");
    // Only the file is there: no temporary file was left.
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    fs::remove_dir_all(&dir).unwrap();
}
