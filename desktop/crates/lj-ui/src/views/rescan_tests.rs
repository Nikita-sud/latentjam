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
use lj_player::{QueueSourceKind, TrackDescriptor};

use super::library_shots::{at, items, press_at, show, shows, song, window};
use super::sound_shots::{renderer, scratch, texts};
use super::transfer_shots::finish;
use crate::app::extra::{Dialog, PlDrag, PlRef, X};
use crate::app::keys::Action;
use crate::app::m3u::{read_files, M3};
use crate::app::{App, Message, Page, Panel, QueueEvent, RowEvent};
use crate::strings as s;
use crate::ui::selection::{Mods, Step};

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

fn key(a: &mut App, k: Action) {
    let _ = a.update(Message::MenuAction(k));
}

/// The player's report of a queue of these songs, the row `playing` in it.
fn queue(a: &mut App, songs: &[&str], playing: i32) {
    let all = six();
    let rows: Vec<TrackDescriptor> = (songs.iter())
        .map(|q| TrackDescriptor::from(all.iter().find(|t| t.title == *q).unwrap()))
        .collect();
    let mut state = a.ps.clone();
    state.track = rows.get(playing as usize).cloned();
    state.queue = Arc::from(rows);
    state.queue_index = playing;
    let _ = a.update(Message::Player(Box::new(state)));
}

/// The queue's row the keys act on, by its song.
fn queue_row(a: &App) -> Option<String> {
    a.queue_sel.and_then(|i| a.ps.queue[i].title.clone())
}

fn hidden(a: &App) -> usize {
    a.x.stores.hidden_set.len()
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
fn an_albums_page_follows_its_songs_or_gives_way_to_the_list() {
    let root = scratch("rescan-album");
    let r = renderer();
    let mut a = window(&root, six());
    let page = |a: &App, title| Page::Album(a.lib.album_key(at(a, title)).unwrap());
    let named = |album: &str| {
        let rename = |mut t: Track| {
            if t.title == "C" || t.title == "D" {
                t.album = Some(album.into());
            }
            t
        };
        six().into_iter().map(rename).collect::<Vec<_>>()
    };
    let _ = a.update(Message::Go(Page::Albums));
    let old = page(&a, "C");
    let _ = a.update(Message::Go(old.clone()));
    press(&mut a, 1);
    // Renamed in the tag editor: the same songs under the album's new name.
    show(&mut a, named("Bob Live"));
    assert_ne!(a.page, old);
    assert_eq!(a.page, page(&a, "C"));
    assert_eq!(titles(&a), ["C", "D"]);
    assert_eq!(picked(&a), ["D"]);
    // And on the way back.
    let _ = a.update(Message::Go(Page::Artist(Some("Bob".into()))));
    show(&mut a, named("Bob at Home"));
    let _ = a.update(Message::Back);
    assert_eq!(
        (&a.page, titles(&a)),
        (&page(&a, "C"), vec!["C".into(), "D".into()])
    );
    // Its songs gone, the list opens, and Back does not come to it again.
    let gone = a.page.clone();
    lose(&mut a, &["C", "D"]);
    let _ = texts(&r, &a);
    assert_eq!(a.page, Page::Albums);
    assert!(a.back.iter().all(|(p, _)| *p != gone), "{:?}", a.back);
}

#[test]
fn a_folders_and_a_playlists_page_give_way_to_their_list_once_gone() {
    let root = scratch("rescan-gone");
    let mut a = window(&root, six());
    let _ = a.update(Message::Go(Page::Folders));
    let n = (0..a.list.sections.count())
        .find(|&n| a.folder_at(n).is_some_and(|f| f.name() == "Bob"))
        .expect("Bob's folder");
    open(&mut a, n);
    let folder = a.page.clone();
    assert!(matches!(folder, Page::Folder(_)));
    lose(&mut a, &["A"]);
    assert_eq!(a.page, folder);
    lose(&mut a, &["C", "D"]);
    assert_eq!(a.page, Page::Folders);
    assert!(a.back.iter().all(|(p, _)| *p != folder), "{:?}", a.back);

    // A playlist the restored lists do not have.
    let list = a.x.stores.create_playlist("One", &[]).unwrap().id;
    let _ = a.update(Message::Go(Page::Playlist(PlRef::User(list.clone()))));
    show(&mut a, six());
    assert!(matches!(a.page, Page::Playlist(_)));
    a.x.stores.delete_playlist(&list, false).unwrap();
    show(&mut a, six());
    assert_eq!(a.page, Page::Playlists);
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
fn a_row_of_the_queue_stays_in_hand_while_the_queue_changes() {
    let root = scratch("rescan-queue");
    let mut a = window(&root, six());
    a.panel = Some(Panel::Queue);
    queue(&mut a, &["A", "B", "C", "D"], 0);
    let _ = a.update(Message::Queue(QueueEvent::Press(2)));
    assert_eq!(queue_row(&a).as_deref(), Some("C"));
    // A row above it goes (its file was deleted), one is added at the end.
    queue(&mut a, &["A", "C", "D", "E"], 0);
    assert_eq!(queue_row(&a).as_deref(), Some("C"));
    // Another queue without it: no row of it is selected.
    queue(&mut a, &["E", "F"], 0);
    assert_eq!(queue_row(&a), None);

    // The menu of a row: of the same song, or closed.
    let menu = |a: &mut App, i| {
        let _ = a.update(Message::Queue(QueueEvent::Context(i, Point::ORIGIN)));
    };
    let removes = |a: &App| {
        let item = items(a).into_iter().find(|i| i.label == s::remove());
        item.map(|i| format!("{:?}", i.action))
    };
    queue(&mut a, &["A", "B", "C", "D"], 0);
    menu(&mut a, 2);
    assert_eq!(removes(&a).as_deref(), Some("Some(QueueRemove(2))"));
    queue(&mut a, &["B", "C", "D"], 0);
    assert_eq!(removes(&a).as_deref(), Some("Some(QueueRemove(1))"));
    queue(&mut a, &["B", "D"], 0);
    assert_eq!(removes(&a), None);
    // "Play next" is after the song that plays now, not the one before it.
    queue(&mut a, &["A", "B", "C", "D"], 0);
    menu(&mut a, 3);
    queue(&mut a, &["A", "B", "C", "D"], 1);
    let next = items(&a).into_iter().find(|i| i.label == s::play_next());
    let next = next.map(|i| format!("{:?}", i.action));
    assert_eq!(next.as_deref(), Some("Some(QueueMove(3, 2))"));

    // Removed twice in a row: the one after them is next, however late the player says so.
    let _ = a.update(Message::Queue(QueueEvent::Press(1)));
    key(&mut a, Action::Delete);
    key(&mut a, Action::Delete);
    queue(&mut a, &["A", "C", "D"], 0);
    queue(&mut a, &["A", "D"], 0);
    assert_eq!(queue_row(&a).as_deref(), Some("D"));
    queue(&mut a, &["D"], 0);
    assert_eq!(queue_row(&a).as_deref(), Some("D"));

    // A lifted row that is gone when it is let go moves nothing.
    let _ = a.update(Message::CloseMenu);
    queue(&mut a, &["A", "B", "C", "D"], 0);
    let _ = a.update(Message::Queue(QueueEvent::DragStart(2)));
    queue(&mut a, &["B", "D", "E", "F"], 0);
    assert_eq!(a.drag, None);
    let _ = a.update(Message::Queue(QueueEvent::Drop(2, 0)));
    assert_eq!(queue_row(&a), None);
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
fn a_lifted_playlist_moves_itself_when_another_one_comes_meanwhile() {
    let root = scratch("rescan-playlists");
    let mut a = window(&root, six());
    let songs = [at(&a, "A")];
    let ids = a.ids(&songs);
    for name in ["Three", "Two", "One"] {
        a.x.stores.create_playlist(name, &ids).unwrap();
    }
    let names = |a: &App| -> Vec<String> {
        (a.x.stores.playlist_list.iter())
            .map(|p| p.name.clone())
            .collect()
    };
    let _ = a.update(Message::Go(Page::Playlists));
    let drag = |a: &mut App, d| {
        let _ = a.update(Message::X(X::PlDrag(d)));
    };
    drag(&mut a, PlDrag::Start(1));
    // A new one goes first, as an imported one does.
    a.x.stores.create_playlist("New", &ids).unwrap();
    a.rebuild_now();
    drag(&mut a, PlDrag::Drop(1, 0));
    assert_eq!(names(&a), ["Two", "New", "One", "Three"]);
    assert_eq!(a.x.pl_lifted, None);

    // Gone when it is let go: nothing moves.
    drag(&mut a, PlDrag::Start(0));
    let two = a.x.stores.playlist_list[0].id.clone();
    a.x.stores.delete_playlist(&two, false).unwrap();
    a.rebuild_now();
    drag(&mut a, PlDrag::Drop(0, 2));
    assert_eq!(names(&a), ["New", "One", "Three"]);
}

#[test]
fn a_playlists_lifted_song_moves_itself_when_the_list_is_laid_out_again() {
    let root = scratch("rescan-playlist-list");
    let mut a = window(&root, six());
    let songs: Vec<usize> = ["A", "B", "C", "D"].iter().map(|t| at(&a, t)).collect();
    let ids = a.ids(&songs);
    let list = a.x.stores.create_playlist("One", &ids).unwrap().id;
    let _ = a.update(Message::Go(Page::Playlist(PlRef::User(list.clone()))));
    let _ = a.update(Message::X(X::PlDrag(PlDrag::Start(2))));
    a.x.stores.remove_from_playlist(&list, &ids[..1]).unwrap();
    a.rebuild_now();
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

#[test]
fn the_keys_act_on_the_list_clicked_last() {
    let root = scratch("rescan-keys");
    let mut a = window(&root, six());
    let _ = a.update(Message::Go(Page::Tracks));
    a.panel = Some(Panel::Queue);
    queue(&mut a, &["A", "B", "C"], 0);
    press(&mut a, 4);
    let _ = a.update(Message::Queue(QueueEvent::Press(1)));
    assert!(a.list.sel.is_empty(), "one list shows a selection");
    key(&mut a, Action::DeleteFromDevice);
    assert!(a.x.dialog.is_none(), "no song of the page is asked about");
    key(&mut a, Action::Delete);
    assert_eq!(hidden(&a), 0, "no song of the page is removed");
    assert_eq!(a.ps.queue.len(), 2, "the queue's row is");
    key(&mut a, Action::Favorite);
    let ids = &a.x.stores.favorite_list;
    assert_eq!(ids, &[six()[2].id.0.clone()], "the row after it");
    // The page clicked after the queue: its song again.
    press(&mut a, 4);
    assert_eq!(a.queue_sel, None);
    key(&mut a, Action::Delete);
    assert_eq!(hidden(&a), 1);
}

/// Ctrl+click takes a row out again: the keys act on the one still selected, or on none.
#[test]
fn the_keys_leave_a_row_taken_out_of_the_selection_alone() {
    let root = scratch("rescan-taken-out");
    let mut a = window(&root, six());
    let _ = a.update(Message::Go(Page::Tracks));
    let ctrl = Mods {
        toggle: true,
        range: false,
    };
    press(&mut a, 0);
    for _ in 0..2 {
        let _ = a.update(Message::Row(RowEvent::Press(2, ctrl)));
    }
    key(&mut a, Action::Info);
    assert_eq!(dialog_song(&a), titles(&a).first().cloned());
    a.x.dialog = None;
    let _ = a.update(Message::Row(RowEvent::Press(0, ctrl)));
    key(&mut a, Action::Enter);
    assert!(a.ps.source.is_none(), "nothing is selected, nothing plays");
    let _ = std::fs::remove_dir_all(root);
}

/// On For You the keys act on the card the arrows chose; Space with nothing loaded plays all
/// songs, not "For You".
#[test]
fn for_yous_keys_act_on_its_card_and_space_plays_the_tracks() {
    let root = scratch("rescan-card-keys");
    let mut a = window(&root, six());
    let _ = a.update(Message::Go(Page::ForYou));
    a.foryou_build_now();
    key(&mut a, Action::Toggle);
    let kind = a.ps.source.as_ref().map(|s| s.kind);
    assert_eq!(kind, Some(QueueSourceKind::Tracks));

    queue(&mut a, &["A", "B"], 0);
    let mut songs = 0;
    for n in 0..a.foryou_card_count() {
        a.fy.cursor = Some(n);
        let Some(card) = a.foryou_ringed() else {
            continue;
        };
        let before = a.x.stores.favorite_list.clone();
        key(&mut a, Action::Favorite);
        match card {
            Some(song) => {
                songs += 1;
                let id = &a.lib.core[song].id.0;
                let hearted = |list: &[String]| list.contains(id);
                assert_ne!(hearted(&before), hearted(&a.x.stores.favorite_list));
            }
            None => assert_eq!(before, a.x.stores.favorite_list),
        }
    }
    assert!(songs > 0, "no song card on the page");
    let _ = std::fs::remove_dir_all(root);
}

/// A page with a cursor of its own (For You's cards, the Map's regions, Settings' pages) takes the
/// keys over from the queue when its cursor moves, and gives them up to a row picked there.
#[test]
fn the_keys_act_on_a_pages_own_cursor_or_the_queue_whichever_was_used_last() {
    use crate::app::map::Mp;
    use crate::app::page_order::{order, Po};
    use iced::keyboard::{key::Named, Key, Modifiers};
    let root = scratch("rescan-cursors");
    let mut a = window(&root, six());
    a.panel = Some(Panel::Queue);
    queue(&mut a, &["A", "B", "C"], 0);
    let pick = |a: &mut App| {
        let _ = a.update(Message::Queue(QueueEvent::Press(1)));
        assert_eq!(a.queue_sel, Some(1));
    };
    let _ = a.update(Message::Go(Page::ForYou));
    a.foryou_build_now();
    for arrow in [Named::ArrowRight, Named::ArrowDown] {
        pick(&mut a);
        assert_eq!(a.fy.cursor, None, "the queue has the keys");
        let _ = a.update(Message::Key(Key::Named(arrow), Modifiers::empty()));
        assert!(a.fy.cursor.is_some());
        assert_eq!(a.queue_sel, None, "{arrow:?}: the card has the keys");
    }

    pick(&mut a);
    let _ = a.update(Message::Map(Mp::Label(0)));
    assert_eq!(a.queue_sel, None, "the region has the keys");

    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(crate::app::extra::Section::Pages)));
    pick(&mut a);
    let first = order(&a.settings)[0];
    let _ = a.update(Message::Pages(Po::Choose(first)));
    assert_eq!(a.queue_sel, None, "the row of Pages has the keys");
    pick(&mut a);
    key(&mut a, Action::MoveItem(1));
    assert_eq!(order(&a.settings)[0], first, "the page stays");
    assert_eq!(queue_row(&a).as_deref(), Some("B"));
    assert_eq!(a.queue_sel, Some(2), "the queue's row moves");
}

#[test]
fn over_the_big_player_no_key_reaches_the_page_behind_it() {
    let root = scratch("rescan-big");
    let mut a = window(&root, six());
    let _ = a.update(Message::Go(Page::Tracks));
    queue(&mut a, &["A", "B", "C"], 0);
    press(&mut a, 4);
    let _ = a.update(Message::BigPlayer(true));
    key(&mut a, Action::Enter);
    assert!(a.ps.source.is_none(), "nothing started from the page");
    key(&mut a, Action::Delete);
    key(&mut a, Action::DeleteFromDevice);
    assert!(hidden(&a) == 0 && a.x.dialog.is_none());
    key(&mut a, Action::SelectAll);
    assert_eq!(a.list.sel.len(), 1);
    key(&mut a, Action::Favorite);
    assert_eq!(a.x.stores.favorite_list, [six()[0].id.0.clone()]);
    key(&mut a, Action::Info);
    assert_eq!(dialog_song(&a).as_deref(), Some("A"));
    key(&mut a, Action::Escape);
    key(&mut a, Action::Escape);
    assert!(!a.big, "Esc closes what is in front");
    assert_eq!(a.list.sel.len(), 1);
}

/// A narrow window with the queue or the lyrics open shows no page either: the keys act on the
/// playing song or the queue's row, and Esc closes the panel.
#[test]
fn in_a_narrow_window_no_key_reaches_the_page_under_the_panel() {
    let root = scratch("rescan-narrow");
    let mut a = window(&root, six());
    let _ = a.update(Message::Go(Page::Tracks));
    a.size = Size::new(700.0, 600.0);
    press(&mut a, 4);
    queue(&mut a, &["A", "B", "C"], 0);
    for panel in [Panel::Queue, Panel::Lyrics] {
        a.panel = Some(panel);
        assert!(a.page_hidden());
        key(&mut a, Action::Enter);
        assert!(a.ps.source.is_none(), "nothing started from the page");
        key(&mut a, Action::Delete);
        key(&mut a, Action::DeleteFromDevice);
        assert!(hidden(&a) == 0 && a.x.dialog.is_none());
        assert_eq!(a.ps.queue.len(), 3);
        key(&mut a, Action::SelectAll);
        key(&mut a, Action::Move(Step::Down, false));
        let rows: Vec<usize> = a.list.sel.rows().collect();
        assert_eq!(rows, [4], "{panel:?}");
        key(&mut a, Action::Info);
        assert_eq!(dialog_song(&a).as_deref(), Some("A"), "the song playing");
        key(&mut a, Action::Escape);
        assert!(a.x.dialog.is_none() && a.panel == Some(panel));
        key(&mut a, Action::Escape);
        assert_eq!(a.panel, None, "Esc closes what is in front");
        assert_eq!(a.list.sel.len(), 1);
    }
    a.panel = Some(Panel::Queue);
    key(&mut a, Action::Favorite);
    assert_eq!(a.x.stores.favorite_list, [six()[0].id.0.clone()]);

    // A row picked in the queue has the keys, as beside the page.
    let _ = a.update(Message::Queue(QueueEvent::Press(1)));
    key(&mut a, Action::Info);
    assert_eq!(dialog_song(&a).as_deref(), Some("B"));
    key(&mut a, Action::Escape);
    key(&mut a, Action::MoveItem(1));
    assert_eq!(a.queue_sel, Some(2));
    key(&mut a, Action::Delete);
    assert_eq!((a.ps.queue.len(), hidden(&a)), (2, 0));

    // Wide, the page is beside the panel.
    a.size = Size::new(1280.0, 900.0);
    assert!(!a.page_hidden());
    press(&mut a, 4);
    key(&mut a, Action::Delete);
    assert_eq!(hidden(&a), 1);
}

/// The search field is on the page in a narrow window: whatever asks for a search shows it.
#[test]
fn a_search_asked_for_under_the_panel_or_the_big_player_is_seen() {
    let root = scratch("rescan-narrow-search");
    let r = renderer();
    let mut a = window(&root, six());
    a.search_run_all();
    let _ = a.update(Message::SearchInput("Ann".into()));
    a.search_run_all();
    let count = s::search_count(2);
    queue(&mut a, &["A", "B", "C"], 0);
    a.size = Size::new(700.0, 600.0);
    a.panel = Some(Panel::Queue);
    assert!(!shows(&a, &r, &count));
    key(&mut a, Action::Search);
    assert_eq!((&a.page, a.panel), (&Page::Search, None));
    assert_eq!(a.search, "Ann", "what was typed stays");
    assert!(shows(&a, &r, &count));

    // "Playing from" a search, clicked where the page is covered.
    a.ps.source = Some(Arc::new(lj_player::QueueSource::named(
        QueueSourceKind::Search,
        "Ann",
    )));
    a.panel = Some(Panel::Lyrics);
    let _ = a.update(Message::OpenSource);
    assert!(a.panel.is_none() && shows(&a, &r, &count));
    let _ = a.update(Message::BigPlayer(true));
    assert!(a.big);
    let _ = a.update(Message::OpenSource);
    assert!(!a.big && shows(&a, &r, &count));

    // Beside the page, the panel stays.
    a.size = Size::new(1280.0, 900.0);
    a.panel = Some(Panel::Queue);
    key(&mut a, Action::Search);
    assert_eq!(a.panel, Some(Panel::Queue));
}

/// The way back is seen: it uncovers the page first, and only then goes to the one before.
#[test]
fn back_in_a_narrow_window_closes_the_panel_before_it_leaves_the_page() {
    let root = scratch("rescan-narrow-back");
    let mut a = window(&root, six());
    let _ = a.update(Message::Go(Page::Artists));
    open(&mut a, 1);
    let artist = a.page.clone();
    assert_ne!(artist, Page::Artists);
    for panel in [Panel::Queue, Panel::Lyrics] {
        a.size = Size::new(700.0, 600.0);
        a.panel = Some(panel);
        key(&mut a, Action::Back);
        assert_eq!((&a.page, a.panel), (&artist, None), "{panel:?}");
    }
    key(&mut a, Action::Back);
    assert_eq!(a.page, Page::Artists);

    // Beside the page, the panel stays.
    a.size = Size::new(1280.0, 900.0);
    open(&mut a, 1);
    a.panel = Some(Panel::Queue);
    key(&mut a, Action::Back);
    assert_eq!((&a.page, a.panel), (&Page::Artists, Some(Panel::Queue)));
}

/// The pages with keys of their own give them up under a narrow window's panel too.
#[test]
fn under_a_narrow_panel_the_pages_own_keys_rest() {
    use crate::app::page_order::{order, Po};
    use iced::keyboard::{key::Named, Key, Modifiers};
    let root = scratch("rescan-narrow-own");
    let mut a = window(&root, six());
    a.size = Size::new(700.0, 600.0);
    let right = Key::Named(Named::ArrowRight);
    let none = Modifiers::empty();

    let _ = a.update(Message::Go(Page::ForYou));
    a.foryou_build_now();
    assert!(a.foryou_in_view());
    assert!(a.foryou_key_for(&right, none).is_some());
    a.panel = Some(Panel::Lyrics);
    assert!(!a.foryou_in_view());
    assert_eq!(a.foryou_key_for(&right, none), None);
    key(&mut a, Action::Move(Step::Down, false));
    assert_eq!(a.fy.cursor, None);

    let _ = a.update(Message::Go(Page::Albums));
    press(&mut a, 0);
    a.panel = Some(Panel::Lyrics);
    let _ = a.update(Message::Key(right, none));
    assert_eq!(a.list.sel.cursor(), Some(0), "the arrow seeks");
    // With nothing to play yet, Space starts the page, not the album selected on it.
    let kind = |a: &App| a.ps.source.as_ref().map(|s| s.kind);
    key(&mut a, Action::Toggle);
    assert_ne!(kind(&a), Some(QueueSourceKind::LibraryGroup));
    a.panel = None;
    key(&mut a, Action::Toggle);
    assert_eq!(kind(&a), Some(QueueSourceKind::LibraryGroup));

    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(crate::app::extra::Section::Pages)));
    let first = order(&a.settings)[0];
    let _ = a.update(Message::Pages(Po::Choose(first)));
    a.panel = Some(Panel::Lyrics);
    key(&mut a, Action::MoveItem(1));
    assert_eq!(order(&a.settings)[0], first);
    a.panel = None;
    key(&mut a, Action::MoveItem(1));
    assert_eq!(order(&a.settings)[1], first);
}

/// "Import M3U"'s answer for one file that holds the song "A".
fn offer(a: &App, root: &std::path::Path, name: &str) -> Message {
    let file: PathBuf = root.join(name);
    std::fs::write(&file, format!("#EXTM3U\n{}\n", six()[0].path.display())).unwrap();
    Message::M3u(M3::Read(Arc::new(read_files(&[file], &a.lib.tracks))))
}

#[test]
fn a_playlist_file_waits_for_the_dialog_that_holds_work() {
    use crate::app::tagform::{Field, TagForm};
    let root = scratch("rescan-m3u");
    let mut a = window(&root, six());
    let editor = |a: &mut App, saving: bool| {
        let tags = lj_tags::TagSnapshot::new(lj_tags::TagFormat::Flac, "FLAC");
        let mut form = TagForm::new(PathBuf::new(), six()[0].id.0.clone(), &tags);
        form.set(Field::Title, "Typed".into());
        a.x.dialog = Some(Dialog::Tags {
            song: subject(),
            form: Some(Box::new(form)),
            error: None,
            saving,
            discard: false,
        });
    };
    for saving in [true, false] {
        editor(&mut a, saving);
        for name in ["one.m3u", "two.m3u"] {
            let m = offer(&a, &root, name);
            let _ = a.update(m);
            assert!(matches!(a.x.dialog, Some(Dialog::Tags { .. })), "{saving}");
        }
        let _ = a.update(Message::X(X::Discard));
        let Some(Dialog::M3u(offer)) = &a.x.dialog else {
            panic!("the files waited, saving: {saving}");
        };
        assert_eq!(offer.files.len(), 2);
        let _ = a.update(Message::X(X::Cancel));
        assert!(a.x.dialog.is_none());
    }
    // A preset's name being typed.
    let value = "Mine".to_string();
    let save = crate::app::eq_presets::EqDialog::Save { value };
    a.x.dialog = Some(Dialog::EqPreset(save));
    let m = offer(&a, &root, "three.m3u");
    let _ = a.update(m);
    assert!(matches!(a.x.dialog, Some(Dialog::EqPreset(_))));
    let _ = a.update(Message::X(X::Cancel));
    assert!(matches!(a.x.dialog, Some(Dialog::M3u(_))));
}

/// The end of a job started before does not take the Undo of what was done meanwhile.
#[test]
fn a_finished_save_leaves_the_undo_on_screen() {
    use crate::app::extra::Undo;
    use crate::app::interrupted::{Finished, Is};
    let root = scratch("rescan-undo-stays");
    let mut a = window(&root, six());
    let _ = a.snack("Hidden".into(), Some(Undo::Hide(vec!["id".into()])));
    let done = Arc::new(vec![("k".into(), Finished::Restored)]);
    let _ = a.update(Message::Interrupted(Is::Finished(done)));
    let snack = a.x.snack.as_ref().unwrap();
    assert!(snack.undo.is_some());
    assert!(snack.text.starts_with("Hidden\n"), "{}", snack.text);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_search_result_comes_into_view_whole_under_its_caption() {
    let root = scratch("rescan-search");
    let r = renderer();
    let mut a = window(&root, six());
    a.search_run_all();
    let _ = a.update(Message::SearchInput("Ann".into()));
    a.search_run_all();
    assert_eq!(titles(&a).len(), 2);
    let texts = texts(&r, &a);
    let y = |words: &str| {
        let found = texts.iter().find(|(t, _)| t == words);
        found.unwrap_or_else(|| panic!("no {words}")).1.y
    };
    let caption = y(&s::search_count(2));
    // The rows start where the keyboard takes them to start.
    assert!(caption < crate::theme::size::HEADER + a.list_top());
    assert_eq!(a.list_top(), 28.0);
}

#[test]
fn an_empty_playlist_says_it_is_empty() {
    let root = scratch("rescan-empty");
    let r = renderer();
    let mut a = window(&root, six());
    let mine = a.x.stores.create_playlist("Mine", &[]).unwrap().id;
    for page in [PlRef::User(mine), PlRef::Auto(AutoPlaylistKind::Favorites)] {
        let _ = a.update(Message::Go(Page::Playlist(page.clone())));
        assert!(!shows(&a, &r, s::playlists_empty()), "{page:?}");
    }
}

#[test]
fn settings_say_all_of_why_nothing_is_analysed() {
    use crate::i18n::Lang;
    let root = scratch("rescan-no-models");
    let r = renderer();
    let mut a = window(&root, six());
    a.x.analysis.state = lj_app_analysis::State::NoModels;
    let _ = a.update(Message::Go(Page::Settings));
    a.x.section = crate::app::extra::Section::Smart;
    a.x.section_open = true;
    a.size = Size::new(700.0, 3000.0);
    for lang in Lang::ALL {
        crate::i18n::set(lang);
        let line = texts(&r, &a)
            .into_iter()
            .find(|(t, _)| t == s::analysis_no_models());
        let Some((_, line)) = line else {
            // A right-to-left paragraph is drawn line by line.
            assert!(lang.right_to_left(), "{lang:?}");
            continue;
        };
        let whole = crate::ui::widgets::clip::line(
            s::analysis_no_models(),
            crate::theme::BODY,
            f32::INFINITY,
        );
        use iced::advanced::text::Paragraph as _;
        let rows = (whole.min_bounds().width / line.width).ceil();
        assert!(line.height >= rows * 18.0, "{lang:?}: {line:?}");
    }
    crate::i18n::set(Lang::En);
}

/// Every dialog's answers, at the narrowest window, in every language: a label is shown whole.
#[test]
fn a_dialogs_buttons_fit_in_every_language() {
    use crate::app::eq_presets::EqDialog;
    use crate::app::{add_file, backup, delete, duplicates, listens};
    use crate::i18n::{self, Lang};
    use iced::advanced::text::Paragraph as _;
    let root = scratch("rescan-buttons");
    let r = renderer();
    let mut a = window(&root, six());
    let _ = a.update(Message::Go(Page::Settings));
    let read = |a: &App, names: &[&str]| {
        let files: Vec<PathBuf> = names.iter().map(|n| root.join(n)).collect();
        for f in &files {
            std::fs::write(f, six()[0].path.to_string_lossy().as_bytes()).unwrap();
        }
        Arc::new(read_files(&files, &a.lib.tracks))
    };
    let (one, two) = (read(&a, &["1.m3u"]), read(&a, &["1.m3u", "2.m3u"]));
    let tags = |discard| Dialog::Tags {
        song: subject(),
        form: None,
        error: None,
        saving: false,
        discard,
    };
    let ask = |replace| {
        Dialog::Backup(Box::new(backup::Ask {
            path: PathBuf::new(),
            sections: Default::default(),
            replace,
        }))
    };
    let name = |rename: Option<&str>| Dialog::Name {
        rename: rename.map(str::to_string),
        songs: Vec::new(),
        value: "Road".into(),
        failed: false,
    };
    let preset = || "Bass".to_string();
    let dialogs: Vec<Box<dyn Fn() -> Dialog + '_>> = vec![
        Box::new(|| name(None)),
        Box::new(|| name(Some("x"))),
        Box::new(|| tags(false)),
        Box::new(|| tags(true)),
        Box::new(|| Dialog::HistoryOff),
        Box::new(|| Dialog::ClearHistory),
        Box::new(|| Dialog::AnalysisRetry(None)),
        Box::new(|| Dialog::Output),
        Box::new(|| Dialog::RestoreHidden),
        Box::new(|| Dialog::ClearExclusions),
        Box::new(|| Dialog::SearchesOff),
        Box::new(|| Dialog::ClearSearches),
        Box::new(|| Dialog::AnalysisFailures),
        Box::new(|| Dialog::RebuildSmart),
        Box::new(|| Dialog::EqPreset(EqDialog::Save { value: preset() })),
        Box::new(|| Dialog::EqPreset(EqDialog::Delete { name: preset() })),
        Box::new(|| Dialog::HowSmart),
        Box::new(|| Dialog::M3u(one.clone())),
        Box::new(|| Dialog::M3u(two.clone())),
        Box::new(|| ask(false)),
        Box::new(|| ask(true)),
        Box::new(|| {
            Dialog::HistoryImported(Box::new(listens::Summary {
                report: Default::default(),
                offer_habits: true,
            }))
        }),
        Box::new(|| {
            Dialog::Duplicates(Box::new(duplicates::Ask {
                merges: Vec::new(),
                recommended: false,
                delete_files: false,
                can_delete: false,
                error: None,
            }))
        }),
        Box::new(|| {
            Dialog::Delete(Box::new(delete::Ask {
                targets: Vec::new(),
                title: None,
            }))
        }),
        Box::new(|| {
            Dialog::AddFile(Box::new(add_file::Ask {
                file: PathBuf::new(),
                folders: vec!["/m".into()],
                chosen: 0,
                copying: None,
            }))
        }),
    ];
    let mut cut = Vec::new();
    for lang in Lang::ALL {
        i18n::set(lang);
        let labels = [
            s::cancel(),
            s::close(),
            s::save(),
            s::create(),
            s::rename(),
            s::discard(),
            s::keep_editing(),
            s::delete_existing(),
            s::keep_existing(),
            s::delete(),
            s::clear(),
            s::restore(),
            s::smart_rebuild(),
            s::analysis_retry_continue_no(),
            s::analysis_retry_continue_yes(),
            s::analysis_retry_all(),
            s::add_favorite(),
            s::new_playlist(),
            &s::new_playlist_count(2),
            s::backup_replace(),
            s::backup_merge(),
            s::history_import_habits_on(),
            s::add_to_library(),
        ]
        .map(str::to_string);
        for width in [390.0, 1280.0] {
            a.size = Size::new(width, 800.0);
            for (n, dialog) in dialogs.iter().enumerate() {
                a.x.dialog = Some(dialog());
                for (words, b) in texts(&r, &a) {
                    // A title in the same words is larger than a button's.
                    if b.height > 18.5 || !labels.contains(&words) {
                        continue;
                    }
                    let ty = crate::theme::Type::new(13.0, 18.0, crate::theme::MEDIUM);
                    let whole = crate::ui::widgets::clip::line(&words, ty, f32::INFINITY);
                    // The ruler shapes a label up to 2 % wider than the button does.
                    if whole.min_bounds().width * 0.98 > b.width + 1.0 || b.x < 0.0 {
                        cut.push(format!("{lang:?} {width} dialog {n}: {words}"));
                    }
                }
            }
        }
    }
    i18n::set(Lang::En);
    assert!(cut.is_empty(), "{cut:#?}");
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

/// The player's report: `song` plays for the `number`-th start, 20 s long, at `position_ms`.
fn plays(a: &mut App, song: &str, number: i64, position_ms: i64) {
    queue(a, &["A", "B"], i32::from(song == "B"));
    let mut state = a.ps.clone();
    if let Some(t) = state.track.as_mut() {
        t.duration_ms = Some(20_000);
    }
    state.duration_ms = 20_000;
    state.play_number = Some(number);
    state.position_ms = position_ms;
    // As the player's listener does: on macOS the window takes the position from there. A fresh
    // one: the test's own empty player answers the seeks at 0, from its thread, at any moment.
    a.patch = crate::patch::Shared::new(crate::patch::Mode::get());
    a.patch.note_position(position_ms);
    let _ = a.update(Message::Player(Box::new(state)));
}

/// What a press goes on doing belongs to the song it was made in: the end of the song ends it.
#[test]
fn an_arrow_held_to_an_end_of_the_song_leaves_what_plays_next_alone() {
    use iced::keyboard::{key::Named, Key, Modifiers};
    let root = scratch("rescan-held");
    let mut a = window(&root, six());
    let _ = a.update(Message::Go(Page::Tracks));
    let press = |a: &mut App, k: Named| {
        let _ = a.update(Message::Key(Key::Named(k), Modifiers::empty()));
        a.ps.position_ms
    };
    let held = |a: &mut App, k: Named, m: Modifiers| {
        let _ = a.update(Message::KeyHeld(Key::Named(k), m));
        a.ps.position_ms
    };
    let none = Modifiers::empty();
    let (left, right) = (Named::ArrowLeft, Named::ArrowRight);

    plays(&mut a, "A", 1, 0);
    assert_eq!(press(&mut a, right), 5_000);
    assert_eq!(held(&mut a, right, none), 10_000);
    // Repeat one: the song begins again before the end the tags tell.
    plays(&mut a, "A", 2, 0);
    assert_eq!(held(&mut a, right, none), 0);
    assert_eq!(press(&mut a, right), 5_000);
    assert_eq!(held(&mut a, right, Modifiers::SHIFT), 20_000);
    plays(&mut a, "B", 3, 1_000);
    assert_eq!(held(&mut a, right, none), 1_000);
    assert_eq!(press(&mut a, right), 6_000);

    // Held at the start, the song is not begun again and again.
    assert_eq!(press(&mut a, left), 1_000);
    assert_eq!(held(&mut a, left, none), 0);
    plays(&mut a, "B", 3, 2_000);
    assert_eq!(held(&mut a, left, none), 2_000);

    // A heart is given once.
    let f = || Key::Character("f".into());
    let _ = a.update(Message::Key(f(), none));
    let _ = a.update(Message::KeyHeld(f(), none));
    assert_eq!(a.x.stores.favorite_list.len(), 1);
}

/// A drag of the seek line belongs to the play it began in, and goes with its line.
#[test]
fn a_seek_line_held_into_the_next_song_seeks_nothing_there() {
    let root = scratch("rescan-held-line");
    let mut a = window(&root, six());
    let drag = |a: &mut App, ms: f32| {
        let _ = a.update(Message::SeekPreview(ms));
        a.seeking
    };
    let let_go = |a: &mut App| {
        let _ = a.update(Message::SeekCommit);
        assert_eq!(a.seeking, None);
        a.ps.position_ms
    };
    plays(&mut a, "A", 1, 1_000);
    assert_eq!(drag(&mut a, 8_000.0), Some(8_000.0));
    plays(&mut a, "A", 1, 2_000);
    assert_eq!(a.seeking, Some(8_000.0), "the same play goes on");
    assert_eq!(let_go(&mut a), 8_000);

    // The song ends under the hand: the line shows the next one at once.
    assert_eq!(drag(&mut a, 9_000.0), Some(9_000.0));
    plays(&mut a, "B", 2, 500);
    assert_eq!(a.seeking, None);
    assert_eq!(drag(&mut a, 9_500.0), None, "the same drag");
    assert_eq!(let_go(&mut a), 500);
    // The next drag is this song's own.
    assert_eq!(drag(&mut a, 4_000.0), Some(4_000.0));
    assert_eq!(let_go(&mut a), 4_000);

    // Repeat one: the same song begun again is another play.
    assert_eq!(drag(&mut a, 5_000.0), Some(5_000.0));
    plays(&mut a, "B", 3, 0);
    assert_eq!(drag(&mut a, 6_000.0), None);
    assert_eq!(let_go(&mut a), 0);

    // The big player opens or closes, or the bar gets narrow: the line held is gone, and tells
    // of no release.
    assert_eq!(drag(&mut a, 5_000.0), Some(5_000.0));
    key(&mut a, Action::BigPlayer);
    assert!(a.big);
    assert_eq!(a.seeking, None);
    assert_eq!(drag(&mut a, 6_000.0), Some(6_000.0), "the other line's own");
    key(&mut a, Action::BigPlayer);
    assert_eq!(a.seeking, None);
    assert_eq!(drag(&mut a, 7_000.0), Some(7_000.0));
    let _ = a.update(Message::Resized(Size::new(700.0, 600.0)));
    assert_eq!(a.seeking, None);
    assert_eq!(a.ps.position_ms, 0, "nothing was sought");
}

/// The seek line is held by the pointer alone: a key or a turn of the wheel with Ctrl over it
/// sets no place that is never let go.
#[test]
fn keys_over_the_seek_line_do_not_hold_it() {
    use iced::keyboard::{self, key};
    use iced::{mouse, Event};
    let root = scratch("rescan-line-keys");
    let r = renderer();
    let mut a = window(&root, six());
    plays(&mut a, "A", 1, 10_000);
    let clock = (texts(&r, &a).into_iter())
        .filter(|(t, _)| *t == s::time(10_000))
        .map(|(_, b)| b)
        .max_by(|x, y| x.y.total_cmp(&y.y))
        .expect("the position");
    let on = Point::new(clock.x + clock.width + 40.0, clock.center_y());
    let hear = |events: Vec<Event>| {
        super::sound_shots::hear_any(&r, &a, events.into_iter().map(|e| (e, on)))
    };
    let button = Event::Mouse;
    let said = hear(vec![
        button(mouse::Event::ButtonPressed(mouse::Button::Left)),
        button(mouse::Event::ButtonReleased(mouse::Button::Left)),
    ]);
    let held = |said: &[Message]| said.iter().any(|m| matches!(m, Message::SeekPreview(_)));
    assert!(held(&said), "the pointer is on the line: {said:?}");
    assert!(said.iter().any(|m| matches!(m, Message::SeekCommit)));

    let up = keyboard::Key::Named(key::Named::ArrowUp);
    let said = hear(vec![Event::Keyboard(keyboard::Event::KeyPressed {
        key: up.clone(),
        modified_key: up,
        physical_key: key::Physical::Code(key::Code::ArrowUp),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::empty(),
        text: None,
        repeat: false,
    })]);
    assert!(!held(&said), "{said:?}");
    let ctrl = keyboard::Modifiers::CTRL;
    let delta = mouse::ScrollDelta::Lines { x: 0.0, y: 1.0 };
    let said = hear(vec![
        Event::Keyboard(keyboard::Event::ModifiersChanged(ctrl)),
        button(mouse::Event::WheelScrolled { delta }),
    ]);
    assert!(!held(&said), "{said:?}");
    assert!(said.iter().any(|m| matches!(m, Message::SeekWheel(_))));
}

/// A flick over the seek line goes on by itself; it too ends with the song.
#[test]
fn the_wheel_turned_to_the_end_of_the_song_leaves_the_next_one_alone() {
    use crate::app::clock::Clock;
    let root = scratch("rescan-wheel");
    let mut a = window(&root, six());
    let turn = |a: &mut App, at: i64, dy: f32| {
        let zone = lj_platform::LocalZone::utc_fallback();
        a.set_clock(Clock::pinned(1_797_424_200_000 + at, zone));
        let _ = a.update(Message::SeekWheel(dy));
        a.ps.position_ms
    };
    plays(&mut a, "A", 1, 10_000);
    assert_eq!(turn(&mut a, 0, 1.0), 15_000);
    assert_eq!(turn(&mut a, 16, 0.5), 20_000);
    plays(&mut a, "B", 2, 0);
    // Each turn is near the one before, however long it takes in all.
    assert_eq!(turn(&mut a, 200, 0.5), 0);
    assert_eq!(turn(&mut a, 400, 0.5), 0);
    assert_eq!(turn(&mut a, 1_000, 1.0), 5_000);
    // Back at once is meant.
    assert_eq!(turn(&mut a, 1_016, -1.0), 0);
}

/// The system tells the files of one drop one by one: they are one queue, however many they are.
#[test]
fn every_file_of_a_large_drop_arrives_at_once_and_in_order() {
    let root = scratch("rescan-drop");
    let r = renderer();
    let mut a = window(&root, six());
    let file = |n: usize| root.join(format!("{n:03}.flac"));
    let drops = (0..300).map(|n| {
        let dropped = iced::window::Event::FileDropped(file(n));
        (iced::Event::Window(dropped), Point::ORIGIN)
    });
    let said = super::sound_shots::hear_any(&r, &a, drops);
    assert_eq!(said.len(), 300);
    for m in said {
        assert!(matches!(m, Message::M3u(M3::Dropped(_))));
        let _ = a.update(m);
    }
    assert_eq!(a.x.dropped, (0..300).map(file).collect::<Vec<_>>());
    let _ = a.update(Message::M3u(M3::DropsDone));
    assert!(a.x.dropped.is_empty());
}

/// A library whose songs name no album: the page says so, offers no dead button, and Space plays
/// the songs there are.
#[test]
fn albums_without_an_album_say_so_and_space_plays_the_tracks() {
    let root = scratch("rescan-no-albums");
    let mut songs = six();
    for song in &mut songs {
        song.album = None;
    }
    let mut a = window(&root, songs);
    let _ = a.update(Message::Go(Page::Albums));
    assert!(a.lib.catalog.albums.is_empty());
    assert_eq!(a.page_songs().len(), a.lib.songs.len());
    key(&mut a, Action::Toggle);
    let kind = a.ps.source.as_ref().map(|s| s.kind);
    assert_eq!(kind, Some(QueueSourceKind::Tracks));
    let _ = std::fs::remove_dir_all(root);
}
