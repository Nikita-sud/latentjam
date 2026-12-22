// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The library pages as the phone has them (playlists, artists, folders, the queue's "Add to
//! playlist"), pressed in the real window with no screen: what a click or a menu item does is
//! looked up in the files and in the window's texts.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::{Point, Rectangle, Size};
use lj_core::{Track, TrackId};
use lj_player::TrackDescriptor;

use super::sound_shots::{click, deps, renderer, scratch, texts};
use crate::app::extra::X;
use crate::app::library::Lib;
use crate::app::{Act, App, Message};
use crate::strings as s;
use crate::ui::menu::{Entry, Item};

/// A song of the stand: `/music/<folder>/<title>.flac`.
fn song(folder: &str, title: &str, artists: &[&str], album: &str, n: u32, year: i32) -> Track {
    let path = PathBuf::from(format!("/music/{folder}/{title}.flac"));
    Track {
        id: TrackId(path.to_string_lossy().into_owned()),
        path,
        title: title.to_string(),
        artists: artists.iter().map(|a| a.to_string()).collect(),
        album: (!album.is_empty()).then(|| album.to_string()),
        album_artist: None,
        track_number: Some(n),
        disc_number: None,
        year: (year > 0).then_some(year),
        genre: Some("Rock".into()),
        duration_ms: 200_000,
        file_size: 1,
        mtime_ms: i64::from(n),
    }
}

/// A window over `songs`, its data folder in `root`.
fn window(root: &Path, songs: Vec<Track>) -> App {
    let (mut a, _) = App::boot(deps(root));
    a.set_clock(super::smart_shots::stand_clock());
    show(&mut a, songs);
    a.size = Size::new(1280.0, 900.0);
    a
}

/// The library read again: these songs now.
fn show(a: &mut App, songs: Vec<Track>) {
    a.x.scanned = Arc::from(songs.clone());
    let _ = a.update(Message::LibraryReady(
        a.scan_generation,
        Arc::new(Lib::build(Arc::from(songs))),
    ));
}

fn id(a: &App, title: &str) -> String {
    a.lib.core[at(a, title)].id.0.clone()
}

/// The song's place in the library.
fn at(a: &App, title: &str) -> usize {
    (a.lib.core.iter().position(|t| t.title == title)).unwrap_or_else(|| panic!("no {title}"))
}

fn songs_of(a: &App, titles: &[&str]) -> Arc<[usize]> {
    titles.iter().map(|t| at(a, t)).collect()
}

fn told(a: &App) -> Option<&str> {
    a.x.snack.as_ref().map(|n| n.text.as_str())
}

/// Presses what shows `words` (the last of them drawn) and runs what that gives.
fn press(a: &mut App, r: &iced::Renderer, words: &str) {
    let shown = texts(r, a);
    let place: Rectangle = (shown.iter().rev().find(|(t, _)| t == words))
        .unwrap_or_else(|| panic!("no {words:?} in {shown:?}"))
        .1;
    press_at(a, r, place.center());
}

fn press_at(a: &mut App, r: &iced::Renderer, at: Point) {
    for m in click(r, a, at) {
        let _ = a.update(m);
    }
}

fn shows(a: &App, r: &iced::Renderer, words: &str) -> bool {
    texts(r, a).iter().any(|(t, _)| t == words)
}

/// The open menu's items; a submenu's follow their parent.
fn items(a: &App) -> Vec<&Item<Act>> {
    fn walk<'a>(entries: &'a [Entry<Act>], out: &mut Vec<&'a Item<Act>>) {
        for e in entries {
            if let Entry::Item(i) = e {
                out.push(i);
                walk(i.submenu.as_deref().unwrap_or_default(), out);
            }
        }
    }
    let mut out = Vec::new();
    if let Some(m) = &a.menu {
        walk(&m.entries, &mut out);
    }
    out
}

/// Chooses the menu item `label` (the last of that name).
fn choose(a: &mut App, label: &str) {
    let act = (items(a).into_iter().rev().find(|i| i.label == label))
        .unwrap_or_else(|| panic!("no {label:?} in the menu"))
        .action
        .clone()
        .unwrap_or_else(|| panic!("{label:?} is disabled"));
    let _ = a.update(Message::Act(act));
}

fn rock() -> Vec<Track> {
    vec![
        song("rock", "Apple", &["Ann"], "First", 1, 2001),
        song("rock", "Banana", &["Ann"], "First", 2, 2001),
        song("jazz", "Cherry", &["Bob"], "Second", 1, 1999),
    ]
}

#[test]
fn the_queue_is_saved_as_a_playlist_in_its_order_without_opened_files() {
    let root = scratch("lib-save-queue");
    let r = renderer();
    let mut a = window(&root, rock());
    let _ = a.update(Message::TogglePanel(crate::app::Panel::Queue));
    // The head's button: left of Close, which ends 6 px before the window's edge.
    let button = |a: &App, r: &iced::Renderer| {
        let title = texts(r, a)
            .into_iter()
            .find(|(t, _)| t.starts_with(s::queue()) && t != s::queue_empty());
        let y = title.expect("the queue's title").1.center().y;
        Point::new(a.size.width - 6.0 - 32.0 - 4.0 - 16.0, y)
    };
    // An empty queue: nothing to save, no button.
    let nothing = button(&a, &r);
    press_at(&mut a, &r, nothing);
    assert!(a.menu.is_none());

    let mut queue = a.descriptors(&songs_of(&a, &["Cherry", "Apple"]));
    let mut opened: TrackDescriptor = queue[0].clone();
    opened.id = lj_player::TrackId("/tmp/opened.mp3".into());
    queue.insert(1, opened);
    a.ps.queue = Arc::from(queue);
    let place = button(&a, &r);
    press_at(&mut a, &r, place);
    choose(&mut a, s::new_playlist());
    // A scan that moves the songs while the name is typed changes nothing of what is saved.
    let mut more = rock();
    more.insert(0, song("rock", "Aardvark", &["Ann"], "First", 3, 2001));
    show(&mut a, more);
    let _ = a.update(Message::X(X::Name("From SMART".into())));
    let _ = a.update(Message::X(X::Submit));
    let want = [id(&a, "Cherry"), id(&a, "Apple")];
    assert_eq!(a.x.stores.playlist_list[0].name, "From SMART");
    assert_eq!(a.x.stores.playlist_list[0].track_ids, want);

    // And into a playlist there is: only what it does not hold yet.
    let _ = a.x.stores.create_playlist("Mine", &[id(&a, "Apple")]);
    let place = button(&a, &r);
    press_at(&mut a, &r, place);
    choose(&mut a, "Mine");
    let mine = &a.x.stores.playlist_list[0];
    assert_eq!(mine.track_ids, [id(&a, "Apple"), id(&a, "Cherry")]);

    // Nothing of the queue in the library: the menu says so, nothing can be chosen.
    a.ps.queue = Arc::from(vec![a.ps.queue[1].clone()]);
    let place = button(&a, &r);
    press_at(&mut a, &r, place);
    assert!(!items(&a).is_empty() && items(&a).iter().all(|i| !i.enabled()));
    let _ = std::fs::remove_dir_all(&root);
}
