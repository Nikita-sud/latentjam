// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Not a Kotlin port: the rename replacer on real files, with the cases where Windows differs from
// Unix. A rename over a file that is open is the usual state there: the player reads the track
// while its tags are saved.

use std::fs;
use std::io::Read;
use std::path::PathBuf;

use lj_tags::write::{AtomicReplacer, RenameReplacer};

struct Place {
    root: PathBuf,
    store: PathBuf,
    track: PathBuf,
}

impl Place {
    fn new(tag: &str) -> Place {
        let root =
            std::env::temp_dir().join(format!("lj-tags-rename-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let store = root.join("store");
        fs::create_dir_all(&store).unwrap();
        // Mixed case and a space: the volume check must not mind how the path is written.
        let music = root.join("My Music");
        fs::create_dir_all(&music).unwrap();
        let track = music.join("track.bin");
        fs::write(&track, b"old bytes").unwrap();
        fs::write(store.join("w1.staged"), b"new").unwrap();
        Place { root, store, track }
    }

    fn replacer(&self) -> RenameReplacer {
        let track = self.track.clone();
        RenameReplacer::for_volume(&self.store, &self.root, move |key: &str| {
            (key == "the-track").then(|| track.clone())
        })
        .expect("the store and the track are in one temp folder, so on one volume")
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn the_staged_file_takes_the_tracks_place() {
    let place = Place::new("plain");
    let replaced = place.replacer().replace("the-track", "w1.staged").unwrap();
    assert_eq!(3, replaced.len());
    drop(replaced);
    assert_eq!(b"new".to_vec(), fs::read(&place.track).unwrap());
    assert!(!place.store.join("w1.staged").exists());
}

#[test]
fn a_track_that_is_being_read_is_still_replaced() {
    let place = Place::new("open");
    let mut reader = fs::File::open(&place.track).unwrap();
    let mut first = [0u8; 3];
    reader.read_exact(&mut first).unwrap();

    let replaced = place.replacer().replace("the-track", "w1.staged").unwrap();
    drop(replaced);
    assert_eq!(b"new".to_vec(), fs::read(&place.track).unwrap());

    // The reader keeps the file it opened, to its end.
    let mut rest = Vec::new();
    reader.read_to_end(&mut rest).unwrap();
    assert_eq!(b"old".to_vec(), first.to_vec());
    assert_eq!(b" bytes".to_vec(), rest);
}

#[test]
fn an_unknown_key_replaces_nothing() {
    let place = Place::new("key");
    assert!(place.replacer().replace("another", "w1.staged").is_err());
    assert_eq!(b"old bytes".to_vec(), fs::read(&place.track).unwrap());
    assert!(place.store.join("w1.staged").exists());
}

#[test]
fn a_store_that_is_not_there_gives_no_replacer() {
    let place = Place::new("missing");
    let none = RenameReplacer::for_volume(&place.root.join("nowhere"), &place.root, |_: &str| None);
    assert!(none.is_none());
}

/// Explorer and music programs sort by "date created"; a tag edit must not make an old file new.
#[cfg(windows)]
#[test]
fn the_creation_date_of_the_track_is_kept() {
    use std::os::windows::fs::FileTimesExt;
    use std::time::{Duration, UNIX_EPOCH};

    let place = Place::new("created");
    // 2001-09-09, far from the moment the staged file was made.
    let long_ago = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    fs::OpenOptions::new()
        .write(true)
        .open(&place.track)
        .unwrap()
        .set_times(fs::FileTimes::new().set_created(long_ago))
        .unwrap();
    assert_eq!(
        long_ago,
        fs::metadata(&place.track).unwrap().created().unwrap()
    );

    drop(place.replacer().replace("the-track", "w1.staged").unwrap());
    assert_eq!(b"new".to_vec(), fs::read(&place.track).unwrap());
    assert_eq!(
        long_ago,
        fs::metadata(&place.track).unwrap().created().unwrap()
    );
}

/// The track's folder written the long way (`\\?\`) is the same volume as the store written the
/// short way.
#[cfg(windows)]
#[test]
fn the_long_path_form_is_the_same_volume() {
    let place = Place::new("verbatim");
    let long_form = fs::canonicalize(&place.root).unwrap();
    assert!(long_form.to_str().unwrap().starts_with(r"\\?\"));
    let some = RenameReplacer::for_volume(&place.store, &long_form, |_: &str| None);
    assert!(some.is_some());
}
