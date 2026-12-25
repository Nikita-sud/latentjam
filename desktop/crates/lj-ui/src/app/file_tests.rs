// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What the menus do with a song's file besides deleting it: "Show in folder" and, for a file
//! opened from outside, "Add to library". No file manager is asked here; the clock is pinned and nothing plays.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use lj_player::TrackDescriptor;

use super::add_file::Af;
use super::delete_tests::{finish, press, renderer, scratch, shows, song, tracks, window};
use super::extra::{Dialog, FileTrouble, X};
use super::library::Lib;
use super::*;
use crate::strings as s;
use crate::ui::menu::Entry;

/// What the menu's item `label` does; `None` when it is off or not there.
fn act_of(entries: &[Entry<Act>], label: &str) -> Option<Act> {
    entries.iter().find_map(|e| match e {
        Entry::Item(i) if i.label == label => i.action.clone(),
        _ => None,
    })
}

fn shown_by(entries: &[Entry<Act>]) -> Option<PathBuf> {
    match act_of(entries, s::show_in_folder())? {
        Act::X(X::ShowInFolder(path)) => Some(path),
        other => panic!("{other:?}"),
    }
}

#[test]
fn every_menu_of_a_track_shows_its_own_file() {
    let root = scratch("show");
    let tracks = tracks(&root);
    let (mut a, _) = window(&root, &tracks, &[]);
    let n = song(&a, &tracks[3].path);
    let menu = a.track_menu(Arc::from([n]), 0);
    assert_eq!(shown_by(&menu), Some(tracks[3].path.clone()));

    // The queue: a song of the library, and a file opened from outside.
    let outside = root.join("elsewhere/a file, 'two'.mp3");
    let mut opened = TrackDescriptor::titled("ext:1", "Opened");
    opened.audio_uri = Some(outside.to_string_lossy().into_owned());
    a.ps.queue = vec![TrackDescriptor::from(&tracks[4]), opened.clone()].into();
    a.ps.queue_index = 1;
    a.ps.track = Some(opened);
    assert_eq!(shown_by(&a.queue_menu(0)), Some(tracks[4].path.clone()));
    assert_eq!(shown_by(&a.queue_menu(1)), Some(outside.clone()));
    assert_eq!(shown_by(&a.player_menu()), Some(outside.clone()));
    a.ps.track = None;
    assert_eq!(shown_by(&a.player_menu()), None);

    // Nothing is there: told, with the place.
    let task = a.update(Message::X(X::ShowInFolder(outside.clone())));
    let told = finish(task);
    assert!(
        matches!(&told[..], [Message::X(X::FileNotShown(FileTrouble::Missing(p)))] if *p == outside),
        "{told:?}"
    );
    for m in told {
        let _ = a.update(m);
    }
    let words = a.x.snack.as_ref().map(|s| s.text.clone()).unwrap();
    assert!(words.contains(&*outside.to_string_lossy()), "{words}");
    let _ = std::fs::remove_dir_all(&root);
}

/// A file opened from outside plays; its bytes are its own.
fn open(a: &mut App, file: &Path) {
    std::fs::write(file, vec![5u8; 3 << 20]).unwrap();
    let mut opened = TrackDescriptor::titled("ext:1", "Opened");
    opened.audio_uri = Some(file.to_string_lossy().into_owned());
    a.ps.queue = vec![opened.clone()].into();
    a.ps.queue_index = 0;
    a.ps.track = Some(opened);
}

/// Runs what follows `m`, but for the scan and the snackbar's end.
fn run(a: &mut App, m: Message) {
    for m in finish(a.update(m)) {
        if matches!(m, Message::X(X::AddFile(_))) {
            let _ = a.update(m);
        }
    }
}

fn told(a: &App) -> Option<String> {
    a.x.snack.as_ref().map(|s| s.text.clone())
}

fn start(a: &App) -> Message {
    Message::Act(act_of(&a.player_menu(), s::add_to_library()).expect("Add to library"))
}

#[test]
fn a_file_from_outside_is_copied_into_the_library_only_after_a_yes() {
    let root = scratch("add");
    let tracks = tracks(&root);
    let r = renderer();
    let (mut a, _) = window(&root, &tracks, &[]);
    a.x.scanned_once = true;
    let music = root.join("music");
    let other = root.join("more music");
    std::fs::create_dir_all(&other).unwrap();
    a.library.add_folder(other.clone()).unwrap();
    // A song of the library has no such item.
    let list: Arc<[usize]> = Arc::from([0]);
    assert!(act_of(&a.track_menu(list, 0), s::add_to_library()).is_none());

    // Another song has the file's name in the chosen folder.
    let file = root.join("elsewhere/t03.mp3");
    std::fs::write(other.join("t03.mp3"), "another").unwrap();
    open(&mut a, &file);
    assert!(act_of(&a.queue_menu(0), s::add_to_library()).is_some());
    let m = start(&a);
    run(&mut a, m);
    let Some(Dialog::AddFile(ask)) = &a.x.dialog else {
        panic!("the question first")
    };
    assert_eq!(ask.folders.len(), 2);
    let first = ask.folders[0].clone();
    assert!(shows(&r, &a, &first.to_string_lossy()));
    assert!(shows(&r, &a, s::add_to_library()));

    // Cancel: nothing was written.
    let count = || std::fs::read_dir(&other).unwrap().count();
    let _ = a.update(Message::X(X::Cancel));
    assert!(a.x.dialog.is_none() && count() == 1);

    let m = start(&a);
    run(&mut a, m);
    for m in press(&r, &a, "more music") {
        let _ = a.update(m);
    }
    assert!(shows(&r, &a, &other.to_string_lossy()));
    let yes = press(&r, &a, s::add_to_library());
    assert!(
        matches!(yes[..], [Message::X(X::AddFile(Af::Confirm))]),
        "{yes:?}"
    );
    for m in yes {
        run(&mut a, m);
    }
    let copy = other.join("t03 (2).mp3");
    assert_eq!(std::fs::read(&copy).unwrap(), std::fs::read(&file).unwrap());
    assert_eq!(std::fs::read(other.join("t03.mp3")).unwrap(), b"another");
    assert_eq!(count(), 2, "no temporary file stays");
    assert_eq!(std::fs::read(music.join("t03.mp3")).unwrap(), b"file 3");
    assert!(a.x.dialog.is_none() && a.scanning.is_some());
    assert_eq!(told(&a).as_deref(), Some(s::added_to_library()));

    // Again: the same content is there.
    a.x.snack = None;
    let m = start(&a);
    run(&mut a, m);
    let _ = a.update(Message::X(X::AddFile(Af::Folder(1))));
    run(&mut a, Message::X(X::AddFile(Af::Confirm)));
    assert_eq!(told(&a).as_deref(), Some(s::already_in_library()));
    assert_eq!(count(), 2);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_copy_is_stopped_by_cancel_and_a_failure_is_told() {
    let root = scratch("add-stop");
    let tracks = tracks(&root);
    let (mut a, _) = window(&root, &tracks, &[]);
    a.x.scanned_once = true;
    let r = renderer();
    let file = root.join("elsewhere/new.mp3");
    open(&mut a, &file);
    let m = start(&a);
    run(&mut a, m);
    let task = a.update(Message::X(X::AddFile(Af::Confirm)));
    assert!(shows(&r, &a, s::cancel()));
    // A second yes starts no second copy.
    assert!(finish(a.update(Message::X(X::AddFile(Af::Confirm)))).is_empty());
    let _ = a.update(Message::X(X::Cancel));
    assert!(a.x.dialog.is_none());
    // It was stopped, or had ended before: either way what is said is what happened.
    for m in finish(task) {
        let _ = a.update(m);
    }
    let there = root.join("music/new.mp3").exists();
    assert_eq!(told(&a).is_some(), there);
    let odd = std::fs::read_dir(root.join("music")).unwrap().flatten();
    assert!(!odd
        .into_iter()
        .any(|e| e.file_name().to_string_lossy().contains("ljtmp")));

    let _ = std::fs::remove_file(root.join("music/new.mp3"));
    a.x.snack = None;
    let failed = |kind: std::io::ErrorKind| {
        let result = Arc::new(Err(std::io::Error::from(kind)));
        Message::X(X::AddFile(Af::Done(
            0,
            file.clone(),
            root.join("music"),
            result,
        )))
    };
    let _ = a.update(failed(std::io::ErrorKind::StorageFull));
    assert!(told(&a)
        .unwrap()
        .contains(&*root.join("music").to_string_lossy()));
    a.x.snack = None;
    let _ = a.update(failed(std::io::ErrorKind::PermissionDenied));
    assert_eq!(told(&a).as_deref(), Some(s::add_to_library_failed()));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_file_is_not_copied_where_it_already_is_or_without_a_folder() {
    let root = scratch("add-none");
    let tracks = tracks(&root);
    let (mut a, _) = window(&root, &tracks, &[]);
    a.x.scanned_once = true;
    let r = renderer();
    // New in the music folder since the last scan: read again, not copied.
    let inside = root.join("music/new.mp3");
    open(&mut a, &inside);
    let count = std::fs::read_dir(root.join("music")).unwrap().count();
    let m = start(&a);
    run(&mut a, m);
    assert!(a.x.dialog.is_none() && a.scanning.is_some());
    assert_eq!(
        std::fs::read_dir(root.join("music")).unwrap().count(),
        count
    );

    // A hidden song of the library: said so.
    a.x.snack = None;
    a.x.scanned = Arc::from(tracks.clone());
    let id = tracks[2].id.0.clone();
    a.x.stores.hidden_set.insert(id);
    let mut opened = TrackDescriptor::titled("ext:2", "Hidden");
    opened.audio_uri = Some(tracks[2].path.to_string_lossy().into_owned());
    a.ps.track = Some(opened);
    let m = start(&a);
    run(&mut a, m);
    assert!(told(&a).unwrap().contains(s::hidden_tracks()));

    // The only folder is on a drive that is away.
    open(&mut a, &root.join("elsewhere/new.mp3"));
    std::fs::rename(root.join("music"), root.join("away")).unwrap();
    let m = start(&a);
    run(&mut a, m);
    assert!(shows(&r, &a, s::add_file_no_folder()));
    assert!(shows(&r, &a, s::add_folder()));
    assert!(finish(a.update(Message::X(X::AddFile(Af::Confirm)))).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_file_added_at_the_place_of_a_hidden_song_is_shown() {
    let root = scratch("add-hidden");
    let tracks = tracks(&root);
    let (mut a, _) = window(&root, &tracks, &[]);
    a.x.scanned_once = true;
    let id = |name: &str| lj_core::track_key(&root.join("music").join(name)).0;
    let hidden = [id("gone.mp3"), id("other.mp3")];
    a.x.stores.hide(&hidden).unwrap();
    open(&mut a, &root.join("elsewhere/gone.mp3"));
    let add = |a: &mut App| {
        a.x.snack = None;
        let m = start(a);
        run(a, m);
        run(a, Message::X(X::AddFile(Af::Confirm)));
        assert!(root.join("music/gone.mp3").is_file() && a.scanning.is_some());
    };
    add(&mut a);
    assert_eq!(told(&a).as_deref(), Some(s::added_to_library()));
    // The other song was not asked for.
    assert!(a.x.stores.hidden_set.iter().eq([&hidden[1]]));

    // The hidden list cannot be written: it stays hidden, and that is said.
    std::fs::remove_file(root.join("music/gone.mp3")).unwrap();
    a.x.stores.hide(&hidden).unwrap();
    let list = (a.deps.dirs.data).join(lj_library::hidden_tracks::HIDDEN_TRACKS_FILE_NAME);
    std::fs::remove_file(&list).unwrap();
    std::fs::create_dir(&list).unwrap();
    add(&mut a);
    assert_eq!(told(&a).as_deref(), Some(s::manage_failed()));
    let _ = std::fs::remove_dir_all(&root);
}

/// Before the first scan ends every file looks new: the question waits, and a song the library
/// turns out to have is not copied a second time.
#[test]
fn a_file_added_before_the_library_is_read_waits_for_it() {
    let root = scratch("add-early");
    let tracks = tracks(&root);
    let (mut a, _) = window(&root, &tracks, &[]);
    a.scanning = Some(Default::default());
    a.x.scanned_once = false;
    let m = Message::X(X::AddFile(Af::Start(tracks[1].path.clone())));
    let _ = a.update(m);
    assert_eq!(told(&a).as_deref(), Some(s::reading_library()));
    assert!(a.x.add_waiting.len() == 1 && a.x.dialog.is_none());

    a.x.scanned = Arc::from(tracks.clone());
    a.x.scanned_once = true;
    let lib = Arc::new(Lib::build(Arc::from(tracks)));
    let _ = a.update(Message::LibraryReady(a.scan_generation, lib));
    // Below the words still showing, not over them.
    let words = told(&a).expect("an answer");
    assert_eq!(words.lines().last(), Some(s::already_in_library()));
    assert!(a.x.add_waiting.is_empty() && a.scanning.is_none());
    let _ = std::fs::remove_dir_all(&root);
}

/// Files that waited for the library, and a dialog open when it comes: their questions follow,
/// one after the other.
#[test]
fn a_file_that_waited_is_asked_about_after_the_dialog_that_is_open() {
    let root = scratch("add-behind");
    let tracks = tracks(&root);
    let (mut a, _) = window(&root, &tracks, &[]);
    a.scanning = Some(Default::default());
    a.x.scanned_once = false;
    std::fs::create_dir_all(root.join("elsewhere")).unwrap();
    let files = ["one.mp3", "two.mp3"].map(|name| root.join("elsewhere").join(name));
    for file in &files {
        std::fs::write(file, b"x").unwrap();
        for _ in 0..2 {
            let _ = a.update(Message::X(X::AddFile(Af::Start(file.clone()))));
        }
    }
    assert_eq!(a.x.add_waiting, files);

    /// Does `m` and all that comes of it.
    fn run(a: &mut App, m: Message) {
        let mut next = vec![m];
        while let Some(m) = next.pop() {
            let task = a.update(m);
            next.extend(finish(task));
        }
    }
    let asked = |a: &App| match &a.x.dialog {
        Some(Dialog::AddFile(ask)) => Some(ask.file.clone()),
        _ => None,
    };
    a.x.scanned = Arc::from(tracks.clone());
    a.x.scanned_once = true;
    a.x.dialog = Some(Dialog::HowSmart);
    let lib = Arc::new(Lib::build(Arc::from(tracks)));
    let _ = a.update(Message::LibraryReady(a.scan_generation, lib));
    assert!(matches!(a.x.dialog, Some(Dialog::HowSmart)));
    // The first question is on its way when another dialog opens.
    a.x.dialog = None;
    let task = a.held_file();
    a.x.dialog = Some(Dialog::HowSmart);
    for m in finish(task) {
        run(&mut a, m);
    }
    assert_eq!(a.x.add_waiting.len(), 2);
    run(&mut a, Message::X(X::Cancel));
    let first = asked(&a).expect("the first question");
    run(&mut a, Message::X(X::Cancel));
    let second = asked(&a).expect("the second question");
    run(&mut a, Message::X(X::Cancel));
    assert!(a.x.dialog.is_none() && a.x.add_waiting.is_empty());
    let mut both = [first, second];
    both.sort();
    assert_eq!(both, files);
    let _ = std::fs::remove_dir_all(&root);
}
