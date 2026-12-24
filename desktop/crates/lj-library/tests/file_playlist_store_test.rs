// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// The file-backed store: no Kotlin test (the app's store is platform code), so these check what
// the app's file holds and what reading it back must give.

use std::fs;
use std::path::PathBuf;

use lj_library::playlist::{
    read_lines, FilePlaylistStore, PlaylistSerializer, PLAYLISTS_FILE_NAME,
};
use lj_library::{DefaultPlaylists, PlaylistStore, TrackId};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-library-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_missing_file_is_an_empty_store_and_writes_create_it() {
    let dir = scratch("missing");
    let mut store = FilePlaylistStore::in_dir(&dir);
    assert!(store.read().unwrap().is_empty());
    store
        .write(&["one".to_string(), "two".to_string()])
        .unwrap();
    assert_eq!(
        "one\ntwo",
        fs::read_to_string(dir.join(PLAYLISTS_FILE_NAME)).unwrap()
    );
    assert_eq!(
        vec!["one".to_string(), "two".to_string()],
        store.read().unwrap()
    );
    // Nothing but the file is left behind.
    assert_eq!(1, fs::read_dir(&dir).unwrap().count());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn playlists_survive_a_restart_through_the_file() {
    let dir = scratch("restart");
    let ids: Vec<TrackId> = ["a", "Кино", "b,\u{1f}"]
        .iter()
        .map(|s| TrackId::new(*s))
        .collect();
    let created = {
        let playlists = DefaultPlaylists::new(FilePlaylistStore::in_dir(&dir));
        let p = playlists.create("Mix «1»", &ids).unwrap();
        playlists.set_artwork(&p.id, Some("cover.jpg")).unwrap();
        playlists.all().unwrap()
    };
    let reopened = DefaultPlaylists::new(FilePlaylistStore::in_dir(&dir))
        .all()
        .unwrap();
    assert_eq!(created, reopened);
    let text = fs::read_to_string(dir.join(PLAYLISTS_FILE_NAME)).unwrap();
    assert_eq!(PlaylistSerializer::serialize(&created[0]), text);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn files_with_windows_line_ends_or_a_final_newline_read_as_kotlin_read_lines() {
    assert_eq!(vec!["a", "b", "c"], read_lines("a\r\nb\rc"));
    assert_eq!(vec!["a"], read_lines("a\n"));
    assert_eq!(vec!["a", ""], read_lines("a\n\n"));
    assert!(read_lines("").is_empty());
    let dir = scratch("crlf");
    let p = lj_library::Playlist::new("p", "Mix", vec!["a".to_string()]);
    let line = PlaylistSerializer::serialize(&p);
    fs::write(dir.join(PLAYLISTS_FILE_NAME), format!("{line}\r\n")).unwrap();
    assert_eq!(
        vec![p],
        DefaultPlaylists::new(FilePlaylistStore::in_dir(&dir))
            .all()
            .unwrap()
    );
    fs::remove_dir_all(&dir).unwrap();
}

/// An antivirus or the search indexer holds the file for a moment: the save waits for it.
#[cfg(windows)]
#[test]
fn a_save_waits_for_a_program_that_holds_the_file_for_a_moment() {
    use lj_library::playlist::PlaylistStore;
    use std::os::windows::fs::OpenOptionsExt;
    let dir = std::env::temp_dir().join(format!("lj-library-busy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut store = lj_library::FilePlaylistStore::in_dir(&dir);
    store.write(&["old".to_string()]).unwrap();
    // Shared for reading only, so nothing can be renamed over it.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(dir.join("playlists.txt"))
        .unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(50));
        drop(held);
    });
    store.write(&["new".to_string()]).unwrap();
    release.join().unwrap();
    assert_eq!(store.read().unwrap(), ["new"]);
    let _ = std::fs::remove_dir_all(&dir);
}
