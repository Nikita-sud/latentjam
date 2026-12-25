// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Opening a folder plays the audio files directly in it, in natural name order; a folder of
//! folders plays what is in its sub-folders.

use std::path::{Path, PathBuf};

#[test]
fn a_folder_opens_as_its_audio_files_in_name_order() {
    let dir = std::env::temp_dir().join(format!("lj-open-folder-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    for name in [
        "10 Outro.flac",
        "2 Intro.MP3",
        "cover.jpg",
        "notes.txt",
        "1 Start.opus",
    ] {
        std::fs::write(dir.join(name), b"x").unwrap();
    }
    std::fs::write(dir.join("sub").join("deep.mp3"), b"x").unwrap();
    let single = dir.join("notes.txt");
    let got = lj_player::expand_opened(&[dir.clone(), single.clone()]);
    let want: Vec<PathBuf> = ["1 Start.opus", "2 Intro.MP3", "10 Outro.flac"]
        .iter()
        .map(|n| dir.join(n))
        .chain([single])
        .collect();
    assert_eq!(got, want);
    let _ = std::fs::remove_dir_all(&dir);
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-open-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn touch(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"x").unwrap();
}

#[test]
fn a_folder_of_album_folders_opens_as_the_albums_in_order() {
    let artist = scratch("artist");
    for f in [
        "10 Late/2 b.mp3",
        "10 Late/1 a.mp3",
        "2 Early/1 x.flac",
        "2 Early/CD 2/1 y.flac",
        "2 Early/cover.jpg",
        ".hidden/1 z.mp3",
    ] {
        touch(&artist.join(f));
    }
    std::fs::write(artist.join("folder.jpg"), b"x").unwrap();
    let got = lj_player::expand_opened(std::slice::from_ref(&artist));
    // Sub-folders first, in natural order, then the folder's own files.
    let want: Vec<PathBuf> = [
        "2 Early/CD 2/1 y.flac",
        "2 Early/1 x.flac",
        "10 Late/1 a.mp3",
        "10 Late/2 b.mp3",
    ]
    .iter()
    .map(|n| artist.join(n))
    .collect();
    assert_eq!(got, want);
    let _ = std::fs::remove_dir_all(&artist);
}

#[test]
fn a_folder_with_its_own_files_does_not_descend() {
    let dir = scratch("own");
    touch(&dir.join("1 a.mp3"));
    touch(&dir.join("Bonus/1 b.mp3"));
    assert_eq!(
        lj_player::expand_opened(std::slice::from_ref(&dir)),
        vec![dir.join("1 a.mp3")]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn descending_stops_at_the_depth_limit() {
    let dir = scratch("deep");
    let mut at = dir.clone();
    for level in 1..=lj_player::OPEN_DEPTH + 1 {
        at = at.join(format!("d{level}"));
        touch(&at.join(format!("{level}.mp3")));
    }
    let got = lj_player::expand_opened(std::slice::from_ref(&dir));
    assert_eq!(got.len(), lj_player::OPEN_DEPTH);
    assert!(got
        .iter()
        .all(|p| !p.ends_with(format!("{}.mp3", lj_player::OPEN_DEPTH + 1))));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn descending_stops_at_the_file_limit() {
    let dir = scratch("many");
    let per = lj_player::OPEN_LIMIT / 2 + 1;
    for album in ["A", "B", "C"] {
        for i in 0..per {
            touch(&dir.join(album).join(format!("{i}.mp3")));
        }
    }
    let got = lj_player::expand_opened(std::slice::from_ref(&dir));
    assert_eq!(got.len(), lj_player::OPEN_LIMIT);
    assert_eq!(got[0], dir.join("A").join("0.mp3"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A long walk calls back on the way, so that the song playing is fed.
#[test]
fn a_walk_through_many_folders_calls_back_in_each() {
    let dir = scratch("walk");
    for i in 0..50 {
        let album = dir.join(format!("album {i}"));
        std::fs::create_dir_all(&album).unwrap();
        std::fs::write(album.join("song.mp3"), b"x").unwrap();
    }
    let mut calls = 0;
    let paths = std::slice::from_ref(&dir);
    let got = lj_player::expand_opened_with(paths, &mut || calls += 1);
    assert_eq!(got.len(), 50);
    assert_eq!(got, lj_player::expand_opened(paths));
    assert!(calls >= 50, "{calls}");
    let _ = std::fs::remove_dir_all(&dir);
}
