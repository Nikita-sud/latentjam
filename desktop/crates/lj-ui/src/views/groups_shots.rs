// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Whole albums, artists, genres and folders selected: what the bar says, what the menu does with
//! their songs, and what the queue says it plays from.

use iced::keyboard::{key::Named, Key, Modifiers};
use iced::Point;
use lj_player::QueueSourceKind;

use super::library_shots::{at, choose, items, press_at, show, shows, song, window};
use super::sound_shots::{renderer, scratch, texts};
use crate::app::extra::{Dialog, X};
use crate::app::{Act, App, Message, Page, RowEvent};
use crate::strings as s;
use crate::ui::selection::Mods;

const CTRL: Mods = Mods {
    toggle: true,
    range: false,
};
const SHIFT: Mods = Mods {
    toggle: false,
    range: true,
};

/// "Duet" is Ann's and Bob's, so both artists together have five songs and not six.
fn songs() -> Vec<lj_core::Track> {
    vec![
        song("top/a", "Apple", &["Ann"], "First", 1, 2001),
        song("top/a", "Banana", &["Ann"], "First", 2, 2001),
        song("top/a/deep", "Duet", &["Ann", "Bob"], "Second", 1, 2002),
        song("top/b", "Cherry", &["Bob"], "Third", 1, 1999),
        song("top/b", "Damson", &["Bob"], "Third", 2, 1999),
        song("top", "Elder", &["Cid"], "Zero", 1, 1990),
    ]
}

fn open(a: &mut App, n: usize, mods: Mods) {
    let _ = a.update(Message::Row(RowEvent::Open(n, mods)));
}

fn names(a: &App) -> Vec<String> {
    (a.list.picked.1.iter())
        .map(|&i| a.lib.title(i).to_string())
        .collect()
}

fn key(a: &mut App, k: Named) {
    let _ = a.update(Message::Key(Key::Named(k), Modifiers::empty()));
}

fn all(a: &mut App) {
    let primary = if cfg!(target_os = "macos") {
        Modifiers::LOGO
    } else {
        Modifiers::CTRL
    };
    let _ = a.update(Message::Key(Key::Character("a".into()), primary));
}

fn source(a: &App) -> (QueueSourceKind, String) {
    let source = a.ps.source.as_ref().expect("a queue was started");
    (source.kind, a.playing_from())
}

#[test]
fn albums_are_selected_with_ctrl_and_shift_and_opened_with_a_plain_click() {
    let root = scratch("groups-albums");
    let r = renderer();
    let mut a = window(&root, songs());
    let _ = a.update(Message::Go(Page::Albums));
    // First, Second, Third, Zero.
    open(&mut a, 0, CTRL);
    assert!(shows(&a, &r, "1 album \u{2022} 2 tracks"));
    open(&mut a, 2, SHIFT);
    assert!(shows(&a, &r, "3 albums \u{2022} 5 tracks"));
    assert_eq!(names(&a), ["Apple", "Banana", "Duet", "Cherry", "Damson"]);
    open(&mut a, 1, CTRL);
    assert!(shows(&a, &r, "2 albums \u{2022} 4 tracks"));

    // The menu acts on the songs of both; the queue is of albums, not of one.
    let _ = a.update(Message::Row(RowEvent::Context(2, Point::new(300.0, 300.0))));
    choose(&mut a, s::play());
    assert_eq!(
        source(&a),
        (QueueSourceKind::Collection, s::tab_albums().to_string())
    );
    // One album: its own name, and its own words for the editor.
    let _ = a.update(Message::Row(RowEvent::Context(1, Point::new(300.0, 300.0))));
    assert!(items(&a).iter().any(|i| i.label == s::edit_album()));
    choose(&mut a, s::shuffle());
    assert_eq!(
        source(&a),
        (QueueSourceKind::LibraryGroup, "Second".to_string())
    );

    // Esc takes the selection back; a click opens.
    key(&mut a, Named::Escape);
    assert!(!a.picking() && a.page == Page::Albums);
    let card = texts(&r, &a).into_iter().find(|(t, _)| t == "First");
    let card = card.unwrap().1;
    press_at(&mut a, &r, card.center());
    assert!(matches!(&a.page, Page::Album(k) if *k == a.lib.album_key(at(&a, "Apple")).unwrap()));
    assert!(a.list.sel.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_song_of_two_selected_artists_counts_once() {
    let root = scratch("groups-artists");
    let r = renderer();
    let mut a = window(&root, songs());
    let _ = a.update(Message::Go(Page::Artists));
    open(&mut a, 0, CTRL);
    open(&mut a, 1, CTRL);
    assert!(shows(&a, &r, "2 artists \u{2022} 5 tracks"));
    let mut once = names(&a);
    once.sort();
    once.dedup();
    assert_eq!(once.len(), 5);
    let _ = a.update(Message::X(X::Favorite(a.list.picked.1.clone())));
    assert!(a.x.stores.all_favorite(&a.ids(&a.list.picked.1)));

    all(&mut a);
    assert!(shows(&a, &r, "3 artists \u{2022} 6 tracks"));
    // Delete asks its question about every song.
    let _ = a.update(Message::X(X::Delete(a.list.picked.1.clone())));
    assert!(matches!(&a.x.dialog, Some(Dialog::Delete(ask)) if ask.targets.len() == 6));
    key(&mut a, Named::Escape);
    assert_eq!(a.list.sel.len(), 3, "the question's Esc is its own");

    let _ = a.update(Message::Go(Page::Genres));
    all(&mut a);
    assert!(shows(&a, &r, "1 genre \u{2022} 6 tracks"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn folders_and_the_songs_beside_them_are_selected_together() {
    let root = scratch("groups-folders");
    let r = renderer();
    let mut a = window(&root, songs());
    let _ = a.update(Message::Go(Page::Folders));
    // a, b, and "Elder" beside them.
    assert_eq!(a.list.sections.count(), 3);
    open(&mut a, 0, CTRL);
    assert!(shows(&a, &r, "1 folder \u{2022} 3 tracks"));
    let _ = a.update(Message::Act(Act::Play(a.list.picked.1.clone(), 0)));
    assert_eq!(source(&a), (QueueSourceKind::LibraryGroup, "a".to_string()));
    let _ = a.update(Message::Row(RowEvent::Press(2, CTRL)));
    assert!(shows(&a, &r, "1 folder \u{2022} 4 tracks"));
    assert_eq!(names(&a).last().map(String::as_str), Some("Elder"));
    all(&mut a);
    assert!(shows(&a, &r, "2 folders \u{2022} 6 tracks"));

    // The song alone is a song: its own menu and its own place in the list.
    let _ = a.update(Message::Row(RowEvent::Press(2, Mods::default())));
    assert!(!a.picking());
    let _ = a.update(Message::Row(RowEvent::Context(2, Point::new(300.0, 300.0))));
    let play = items(&a).into_iter().find(|i| i.label == s::play());
    let elder = at(&a, "Elder");
    assert!(
        matches!(play.and_then(|i| i.action.as_ref()), Some(Act::Play(l, 0)) if l[..] == [elder])
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_keyboard_walks_the_groups_and_enter_opens_one() {
    let root = scratch("groups-keys");
    let mut a = window(&root, songs());
    let _ = a.update(Message::Go(Page::Artists));
    key(&mut a, Named::ArrowDown);
    key(&mut a, Named::ArrowDown);
    assert_eq!(a.list.sel.rows().collect::<Vec<_>>(), [1]);
    key(&mut a, Named::Enter);
    assert_eq!(
        Some(a.page.clone()),
        a.lib.artist_named("Bob").map(Page::Artist)
    );

    // Enter on several plays them.
    let _ = a.update(Message::Go(Page::Artists));
    open(&mut a, 0, CTRL);
    open(&mut a, 1, CTRL);
    key(&mut a, Named::Enter);
    assert_eq!(a.page, Page::Artists);
    assert_eq!(
        source(&a),
        (QueueSourceKind::Collection, s::tab_artists().to_string())
    );

    // In the grid: along a row, and down the column past the letters between.
    let mut many = Vec::new();
    for i in 0..40 {
        many.push(song(
            "m",
            &format!("T{i}"),
            &["Ann"],
            &format!("A{i:02}"),
            1,
            2000,
        ));
    }
    many.push(song("m", "Last", &["Ann"], "B", 1, 2000));
    show(&mut a, many);
    let _ = a.update(Message::Go(Page::Albums));
    let cursor = |a: &App| a.list.sel.cursor();
    key(&mut a, Named::ArrowRight);
    assert_eq!(cursor(&a), None, "the arrow seeks until a card is chosen");
    key(&mut a, Named::ArrowDown);
    key(&mut a, Named::ArrowRight);
    assert_eq!(cursor(&a), Some(1));
    key(&mut a, Named::ArrowDown);
    let columns = cursor(&a).unwrap() - 1;
    assert!(columns > 1, "{columns}");
    key(&mut a, Named::End);
    assert_eq!(cursor(&a), Some(40));
    key(&mut a, Named::ArrowUp);
    assert_eq!(cursor(&a).map(|n| n % columns), Some(0));
    key(&mut a, Named::ArrowUp);
    key(&mut a, Named::Home);
    key(&mut a, Named::ArrowLeft);
    assert_eq!(cursor(&a), Some(0));
    let _ = std::fs::remove_dir_all(&root);
}

/// A row's number means another album after a new order or a scan: what is selected stays what it
/// was, or a Delete would take other files.
#[test]
fn a_selection_stays_on_its_albums_when_the_page_is_laid_out_again() {
    let root = scratch("groups-stay");
    let mut a = window(&root, songs());
    let _ = a.update(Message::Go(Page::Albums));
    open(&mut a, 0, CTRL);
    open(&mut a, 1, CTRL);
    let before = names(&a);
    let _ = a.update(Message::ToggleSortDir);
    assert_eq!(a.list.sel.rows().collect::<Vec<_>>(), [2, 3]);
    let sorted = |mut v: Vec<String>| {
        v.sort();
        v
    };
    assert_eq!(sorted(names(&a)), sorted(before));
    // A scan finds an album before them and one of them gone.
    let mut now = songs();
    now.retain(|t| t.album.as_deref() != Some("Second"));
    now.push(song("new", "Early", &["Ann"], "AAA", 1, 2020));
    show(&mut a, now);
    assert_eq!(names(&a), ["Apple", "Banana"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// "Select all" and the menu beside it stay in the bar at every width: a button there is no room
/// for goes, and the menu has it.
#[test]
fn the_bar_of_a_selection_fits_every_window() {
    let root = scratch("groups-bar");
    let r = renderer();
    let mut a = window(&root, songs());
    for width in [420.0, 600.0, 720.0, 820.0, 900.0, 1000.0, 1100.0, 1280.0] {
        let _ = a.update(Message::Resized(iced::Size::new(width, 800.0)));
        for page in [Page::Tracks, Page::Albums] {
            let _ = a.update(Message::Go(page));
            all(&mut a);
            let shown = texts(&r, &a);
            let of = |words: &str| shown.iter().rev().find(|(t, _)| t == words).map(|t| t.1);
            assert!(of(&a.picked_words()).is_some(), "{width}");
            let last = of(s::select_all()).unwrap();
            // Its own words whole, and 36 px for the menu after its padding.
            assert!(last.width > 50.0, "{width}: {last:?}");
            assert!(
                last.x + last.width + 10.0 + 36.0 <= width,
                "{width}: {last:?}"
            );
            if width == 420.0 || width == 1280.0 {
                assert_eq!(of(s::edit_tags()).is_some(), width == 1280.0);
            }
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// How long a selection of everything takes to work out in a library of 100,000 songs.
#[test]
#[ignore]
fn groups_scale() {
    let root = scratch("groups-scale");
    let songs = (0..100_000)
        .map(|i| {
            let (artist, album) = (format!("Artist {}", i % 8_000), format!("Al {}", i / 10));
            let mut t = song("m", &format!("T{i}"), &[&artist], &album, 1, 2000);
            t.genre = Some(format!("Genre {}", i % 400));
            t
        })
        .collect();
    let mut a = window(&root, songs);
    for page in [Page::Albums, Page::Artists, Page::Genres, Page::Tracks] {
        let _ = a.update(Message::Go(page.clone()));
        let began = std::time::Instant::now();
        all(&mut a);
        eprintln!("{page:?}: all {:?}", began.elapsed());
        assert_eq!(a.list.picked.1.len(), 100_000);
        let began = std::time::Instant::now();
        let _ = a.update(Message::Nothing);
        eprintln!("  nothing: {:?}", began.elapsed());
        let began = std::time::Instant::now();
        let _ = a.update(Message::ToggleSortDir);
        eprintln!("  laid out again: {:?}", began.elapsed());
    }
    let _ = std::fs::remove_dir_all(&root);
}
