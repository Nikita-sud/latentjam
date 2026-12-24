// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window while the library or the queue changes under it (a scan ends, a song is removed, the
//! player goes on): what is open, selected or held stays on the same songs, and the keys act on
//! the list the listener used last.

use std::path::PathBuf;
use std::sync::Arc;

use iced::{Point, Size};
use lj_core::library::{ScanProgress, ScanStats};
use lj_core::{ScanReach, Track};
use lj_library::AutoPlaylistKind;
use lj_player::TrackDescriptor;

use super::library_shots::{at, items, press_at, show, shows, song, window};
use super::sound_shots::{renderer, scratch, texts};
use super::transfer_shots::finish;
use crate::app::extra::{Dialog, PlDrag, PlRef, X};
use crate::app::keys::Action;
use crate::app::m3u::{read_files, M3};
use crate::app::{App, Message, Page, Panel, QueueEvent, RowEvent};
use crate::strings as s;
use crate::ui::selection::Mods;

/// Six songs of three artists and three genres, "A" to "F" by title.
fn six() -> Vec<Track> {
    [
        ("A", "Ann", "Blues"),
        ("B", "Ann", "Blues"),
        ("C", "Bob", "Jazz"),
        ("D", "Bob", "Jazz"),
        ("E", "Cid", "Rock"),
        ("F", "Cid", "Rock"),
    ]
    .into_iter()
    .zip(1..)
    .map(|((title, artist, genre), n)| Track {
        genre: Some(genre.into()),
        ..song(artist, title, &[artist], artist, n, 2000)
    })
    .collect()
}

/// The library read again without the songs of these titles.
fn lose(a: &mut App, gone: &[&str]) {
    let left = a.lib.core.iter().filter(|t| !gone.contains(&&*t.title));
    let left = left.cloned().collect();
    show(a, left);
}

fn titles(a: &App) -> Vec<String> {
    (a.page_songs().iter())
        .map(|&i| a.lib.title(i).to_string())
        .collect()
}

fn picked(a: &App) -> Vec<String> {
    (a.list.picked.1.iter())
        .map(|&i| a.lib.title(i).to_string())
        .collect()
}

fn open(a: &mut App, n: usize) {
    let _ = a.update(Message::Row(RowEvent::Open(n, Mods::default())));
}

fn press(a: &mut App, n: usize) {
    let _ = a.update(Message::Row(RowEvent::Press(n, Mods::default())));
}

#[test]
fn a_mix_keeps_its_songs_when_the_library_changes() {
    let root = scratch("rescan-mix");
    let r = renderer();
    let mut a = window(&root, six());
    let songs = [at(&a, "D"), at(&a, "F")];
    a.fy.mix = Some(("m".into(), "Mix".into(), mix_of(&a, &songs)));
    let _ = a.update(Message::Go(Page::Mix("m".into())));
    assert_eq!(titles(&a), ["D", "F"]);
    lose(&mut a, &["A"]);
    assert_eq!(titles(&a), ["D", "F"]);
    lose(&mut a, &["B", "C", "D"]);
    let _ = texts(&r, &a);
    assert_eq!(titles(&a), ["F"]);
    // Back from the hidden ones: a song that returns is in the mix again.
    show(&mut a, six());
    assert_eq!(titles(&a), ["D", "F"]);
}

#[test]
fn an_artists_and_a_genres_page_stay_theirs_or_give_way_to_the_list() {
    for (list, name) in [(Page::Artists, "artist"), (Page::Genres, "genre")] {
        let root = scratch(&format!("rescan-{name}"));
        let mut a = window(&root, six());
        let _ = a.update(Message::Go(list.clone()));
        open(&mut a, 1);
        assert_eq!(titles(&a), ["C", "D"], "{name}");
        let page = a.page.clone();
        // The first of the list goes: every later one moves up.
        lose(&mut a, &["A", "B"]);
        assert_eq!(titles(&a), ["C", "D"], "{name}");
        // On the way back as well.
        let album = a.lib.album_key(at(&a, "C")).unwrap();
        let _ = a.update(Message::Go(Page::Album(album)));
        show(&mut a, six());
        let _ = a.update(Message::Back);
        assert_eq!((titles(&a), &a.page), (vec!["C".into(), "D".into()], &page));
        // Its songs gone, its list opens, and Back does not come to it again.
        lose(&mut a, &["C", "D"]);
        assert_eq!(a.page, list);
        assert!(a.back.iter().all(|(p, _)| *p != page), "{:?}", a.back);
    }
}

#[test]
fn information_and_the_tag_editor_name_the_song_they_were_opened_for() {
    let root = scratch("rescan-dialogs");
    let r = renderer();
    let mut a = window(&root, six());
    let e = at(&a, "E");
    let read = a.update(Message::X(X::Info(e)));
    lose(&mut a, &["A"]);
    for m in finish(read) {
        let _ = a.update(m);
    }
    let _ = a.update(Message::Go(Page::Settings));
    assert!(shows(&a, &r, s::info_file()));
    let edit = texts(&r, &a).into_iter().find(|(t, _)| t == s::edit_tags());
    let edit = edit.expect("Edit tags").1;
    lose(&mut a, &["B"]);
    press_at(&mut a, &r, Point::new(edit.center_x(), edit.center_y()));
    assert!(matches!(a.x.dialog, Some(Dialog::Tags { .. })));
    assert_eq!(dialog_song(&a).as_deref(), Some("E"));
    lose(&mut a, &["C"]);
    assert_eq!(dialog_song(&a).as_deref(), Some("E"));
    lose(&mut a, &["E"]);
    assert_eq!(dialog_song(&a).as_deref(), Some("E"));
}

#[test]
fn one_selected_song_stays_selected_through_a_scan_and_a_new_order() {
    let root = scratch("rescan-one");
    let mut a = window(&root, six());
    let _ = a.update(Message::Go(Page::Tracks));
    press(&mut a, 3);
    assert_eq!(picked(&a), ["D"]);
    lose(&mut a, &["A"]);
    assert_eq!(picked(&a), ["D"]);
    assert_eq!(a.list.sel.cursor(), Some(2));
    let _ = a.update(Message::ToggleSortDir);
    assert_eq!(picked(&a), ["D"]);
    // Gone itself: nothing is selected, not its neighbour.
    lose(&mut a, &["D"]);
    assert_eq!(picked(&a), Vec::<String>::new());
    assert_eq!(a.list.sel.cursor(), None);
}

#[test]
fn a_lifted_playlist_row_moves_itself_when_a_scan_ends_meanwhile() {
    let root = scratch("rescan-playlist");
    let mut a = window(&root, six());
    let songs: Vec<usize> = ["A", "B", "C", "D"].iter().map(|t| at(&a, t)).collect();
    let ids = a.ids(&songs);
    let list = a.x.stores.create_playlist("One", &ids).unwrap().id;
    let _ = a.update(Message::Go(Page::Playlist(PlRef::User(list.clone()))));
    let _ = a.update(Message::X(X::PlDrag(PlDrag::Start(2))));
    lose(&mut a, &["A"]);
    assert_eq!(titles(&a), ["B", "C", "D"]);
    let _ = a.update(Message::X(X::PlDrag(PlDrag::Drop(2, 0))));
    assert_eq!(titles(&a), ["C", "B", "D"]);
}

#[test]
fn an_older_library_does_not_replace_a_newer_one() {
    let root = scratch("rescan-order");
    let mut a = window(&root, six());
    let hide = |a: &mut App, title: &str| {
        let id = a.lib.core[at(a, title)].id.0.clone();
        a.x.stores.hide(&[id]).unwrap();
        a.rebuild_library()
    };
    let first = hide(&mut a, "A");
    let second = hide(&mut a, "B");
    for task in [second, first] {
        for m in finish(task) {
            let _ = a.update(m);
        }
    }
    assert_eq!(a.lib.core.len(), 4, "both songs stay hidden");
}

#[test]
fn a_song_removed_during_a_scan_does_not_end_it() {
    let root = scratch("rescan-scanning");
    let mut a = window(&root, six());
    // As `start_scan` leaves it, with no scan behind it.
    a.scan_generation += 1;
    a.scanning = Some(ScanProgress::default());
    let id = a.lib.core[0].id.0.clone();
    a.x.stores.hide(&[id]).unwrap();
    for m in finish(a.rebuild_library()) {
        let _ = a.update(m);
    }
    assert_eq!(a.lib.core.len(), 5);
    assert!(a.scanning.is_some(), "the scan goes on");
    let done = Message::ScanFinished(
        a.scan_generation,
        Arc::from(six()),
        Arc::new(ScanStats::default()),
        Arc::new(ScanReach::nowhere()),
    );
    for m in finish(a.update(done)) {
        let _ = a.update(m);
    }
    assert!(a.scanning.is_none());
}

#[test]
fn a_scan_of_the_last_folder_taken_off_brings_nothing_back() {
    let root = scratch("rescan-folder");
    let mut a = window(&root, six());
    let music = root.join("music");
    std::fs::create_dir_all(&music).unwrap();
    a.library.add_folder(music.clone()).unwrap();
    let folder = a.library.folders()[0].clone();
    a.scan_generation += 1;
    a.scanning = Some(ScanProgress::default());
    let late = Message::ScanFinished(
        a.scan_generation,
        Arc::from(six()),
        Arc::new(ScanStats::default()),
        Arc::new(ScanReach::nowhere()),
    );
    let gone = a.update(Message::X(X::RemoveFolder(folder)));
    for m in finish(gone) {
        let _ = a.update(m);
    }
    assert!(a.scanning.is_none(), "no scan is waited for");
    for m in finish(a.update(late)) {
        let _ = a.update(m);
    }
    assert!(a.lib.core.is_empty() && a.x.scanned.is_empty());
}

fn mix_of(a: &App, songs: &[usize]) -> Arc<[String]> {
    a.ids(songs).into()
}

fn subject() -> Arc<Track> {
    Arc::new(six().remove(0))
}

fn dialog_song(a: &App) -> Option<String> {
    match a.x.dialog.as_ref()? {
        Dialog::Info(info) => Some(info.song.title.clone()),
        Dialog::Tags { song, .. } => Some(song.title.clone()),
        _ => None,
    }
}
