// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The library pages as the phone has them (playlists, artists, folders, the queue's "Add to
//! playlist"), pressed in the real window with no screen: what a click or a menu item does is
//! looked up in the files and in the window's texts.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::{Point, Size};
use lj_backup::settings::SortChoice;
use lj_core::{Track, TrackId};
use lj_history::files::names;
use lj_library::hidden_tracks::HIDDEN_TRACKS_FILE_NAME as HIDDEN;
use lj_library::{AlbumSort, AutoPlaylistKind, PlaylistSort, SongSortDirection};
use lj_player::TrackDescriptor;

use super::sound_shots::{click, deps, renderer, scratch, texts};
use super::transfer_shots::finish;
use crate::app::data::Stores;
use crate::app::extra::{BulkScope, Dialog, PlDrag, PlRef, X};
use crate::app::library::{Item, Lib};
use crate::app::{Act, App, MenuKind, Message, Page, RowEvent};
use crate::strings as s;
use crate::theme::size;
use crate::ui::menu::{Entry, Item as MenuItem};

/// A song of the stand: `/music/<folder>/<title>.flac`.
pub(super) fn song(
    folder: &str,
    title: &str,
    artists: &[&str],
    album: &str,
    n: u32,
    year: i32,
) -> Track {
    let path = PathBuf::from(format!("/music/{folder}/{title}.flac"));
    Track {
        id: TrackId(path.to_string_lossy().into_owned()),
        path,
        title: title.to_string(),
        artists: artists.iter().map(|a| a.to_string()).collect(),
        credit: None,
        album: (!album.is_empty()).then(|| album.to_string()),
        album_artist: None,
        track_number: Some(n),
        disc_number: None,
        year: (year > 0).then_some(year),
        original_year: None,
        genre: Some("Rock".into()),
        duration_ms: 200_000,
        file_size: 1,
        mtime_ms: i64::from(n),
        added_ms: i64::from(n),
    }
}

/// A window over `songs`, its data folder in `root`.
pub(super) fn window(root: &Path, songs: Vec<Track>) -> App {
    let (mut a, _) = App::boot(deps(root));
    a.set_clock(super::smart_shots::stand_clock());
    show(&mut a, songs);
    a.size = Size::new(1280.0, 900.0);
    a
}

/// The library read again: these songs now.
pub(super) fn show(a: &mut App, songs: Vec<Track>) {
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
pub(super) fn at(a: &App, title: &str) -> usize {
    (a.lib.core.iter().position(|t| t.title == title)).unwrap_or_else(|| panic!("no {title}"))
}

fn songs_of(a: &App, titles: &[&str]) -> Arc<[usize]> {
    titles.iter().map(|t| at(a, t)).collect()
}

pub(super) fn told(a: &App) -> Option<&str> {
    a.x.snack.as_ref().map(|n| n.text.as_str())
}

pub(super) fn press_at(a: &mut App, r: &iced::Renderer, at: Point) {
    for m in click(r, a, at) {
        let _ = a.update(m);
    }
}

pub(super) fn shows(a: &App, r: &iced::Renderer, words: &str) -> bool {
    texts(r, a).iter().any(|(t, _)| t == words)
}

/// The open menu's items; a submenu's follow their parent.
pub(super) fn items(a: &App) -> Vec<&MenuItem<Act>> {
    fn walk<'a>(entries: &'a [Entry<Act>], out: &mut Vec<&'a MenuItem<Act>>) {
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
pub(super) fn choose(a: &mut App, label: &str) {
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

const PLAYLISTS: &str = "playlists.txt";

/// Does `act` while the lists' files take no write (a folder with something in it is where each
/// is), then puts the files back. Another test's restore has every list read again
/// (`lj_backup::device`): done again when one came in between.
fn jammed(a: &mut App, root: &Path, act: &Message) {
    let files = [PLAYLISTS, names::FAVORITES, HIDDEN];
    let data = root.join("data");
    a.settle_lists();
    let before = a.x.snack.take();
    loop {
        let restores = lj_backup::device::restore_generation();
        a.x.stores = Stores::open(&data);
        a.x.snack = before.clone();
        for f in files {
            let _ = std::fs::rename(data.join(f), root.join(f));
            std::fs::create_dir_all(data.join(f).join("busy")).unwrap();
        }
        if let Message::X(X::PlDrag(PlDrag::Drop(from, _))) = act {
            let _ = a.update(Message::X(X::PlDrag(PlDrag::Start(*from))));
        }
        let _ = a.update(act.clone());
        a.settle_lists();
        for f in files {
            std::fs::remove_dir_all(data.join(f)).unwrap();
            let _ = std::fs::rename(root.join(f), data.join(f));
        }
        if restores == lj_backup::device::restore_generation() {
            return;
        }
    }
}

#[test]
fn a_heart_a_hiding_or_a_playlist_that_is_not_saved_says_so() {
    let root = scratch("lib-not-saved");
    let r = renderer();
    let mut a = window(&root, rock());
    let apple = id(&a, "Apple");
    let (p1, p2) = (at(&a, "Apple"), at(&a, "Banana"));
    let two = songs_of(&a, &["Apple", "Banana"]);
    let list = a.ids(&two);
    let mine = a.x.stores.create_playlist("Mine", &list).unwrap().id;
    let go = PlRef::User(mine.clone());
    let _ = a.update(Message::Go(Page::Playlist(go.clone())));
    let failing: Vec<(&str, X)> = vec![
        ("heart", X::Favorite(Arc::from([p1]))),
        ("hide", X::Hide(Arc::from([p1]))),
        ("add", X::AddTo(mine.clone(), Arc::from([at(&a, "Cherry")]))),
        ("remove", X::RemoveFromPlaylist(Arc::from([p2]))),
        ("smart", X::ToggleSmart(mine.clone())),
        ("hearts", X::AddAllFavorites(mine.clone())),
        ("drag", X::PlDrag(PlDrag::Drop(0, 1))),
        ("delete", X::DeletePlaylist(mine.clone())),
    ];
    for (what, m) in failing {
        a.x.snack = None;
        jammed(&mut a, &root, &Message::X(m));
        assert_eq!(told(&a), Some(s::manage_failed()), "{what}");
    }
    let pl = a.x.stores.playlist(&mine).unwrap();
    assert_eq!(pl.track_ids, list, "nothing changed");
    assert!(!pl.include_in_smart);
    assert!(!a.x.stores.is_favorite(&apple) && a.lib.by_id.contains_key(&apple));
    assert_eq!(a.page, Page::Playlist(go));

    // New and Rename keep their dialog, the name typed in it, and say it there.
    for open in [X::NewPlaylist(two.clone()), X::RenamePlaylist(mine.clone())] {
        let _ = a.update(Message::X(open));
        let _ = a.update(Message::X(X::Name("Road".into())));
        a.x.snack = None;
        assert!(!shows(&a, &r, s::manage_failed()));
        jammed(&mut a, &root, &Message::X(X::Submit));
        assert!(shows(&a, &r, s::manage_failed()));
        assert!(matches!(&a.x.dialog, Some(Dialog::Name { value, .. }) if value == "Road"));
    }
    // The file writable again: the same press saves.
    let _ = a.update(Message::X(X::Submit));
    a.settle_lists();
    assert!(a.x.dialog.is_none());
    assert_eq!(a.x.stores.playlist(&mine).unwrap().name, "Road");

    // An Undo that is not saved says so too.
    let _ = a.update(Message::X(X::RemoveFromPlaylist(Arc::from([p2]))));
    jammed(&mut a, &root, &Message::X(X::SnackAction));
    assert_eq!(told(&a), Some(s::manage_failed()));
    let _ = std::fs::remove_dir_all(&root);
}

/// The titles on the page, in its order.
fn titles(a: &App) -> Vec<&str> {
    let songs = a.page_songs();
    songs
        .iter()
        .map(|&i| a.lib.core[i].title.as_str())
        .collect()
}

#[test]
fn each_playlist_keeps_an_order_of_its_own_and_favorites_show_the_newest_heart_first() {
    let root = scratch("lib-orders");
    let mut a = window(&root, rock());
    let all = songs_of(&a, &["Cherry", "Apple", "Banana"]);
    let ids = a.ids(&all);
    let one = a.x.stores.create_playlist("One", &ids).unwrap().id;
    let two = a.x.stores.create_playlist("Two", &ids).unwrap().id;
    for i in all.iter() {
        let _ = a.update(Message::X(X::Favorite(Arc::from([*i]))));
    }
    let open = |a: &mut App, r: PlRef| {
        let _ = a.update(Message::Go(Page::Playlist(r)));
    };
    let hearts = PlRef::Auto(AutoPlaylistKind::Favorites);
    open(&mut a, hearts.clone());
    assert_eq!(titles(&a), ["Banana", "Apple", "Cherry"]);

    open(&mut a, PlRef::User(one.clone()));
    assert_eq!(titles(&a), ["Cherry", "Apple", "Banana"]);
    let _ = a.update(Message::X(X::SortPlaylist(PlaylistSort::Title)));
    assert_eq!(titles(&a), ["Apple", "Banana", "Cherry"]);
    let _ = a.update(Message::ToggleSortDir);
    assert_eq!(titles(&a), ["Cherry", "Banana", "Apple"]);
    // The others stay as they were.
    open(&mut a, PlRef::User(two.clone()));
    assert_eq!(titles(&a), ["Cherry", "Apple", "Banana"]);
    open(&mut a, hearts);
    assert_eq!(titles(&a), ["Banana", "Apple", "Cherry"]);
    // Favorites offer no Custom order.
    let menu = a.x_sort_menu().unwrap();
    let labels: Vec<&str> = (menu.iter())
        .filter_map(|e| match e {
            Entry::Item(i) => Some(i.label.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(labels.len(), 6);
    assert!(!labels.contains(&s::sort_custom()));

    // A job that ends meanwhile says so below the words with the Undo, not in their place.
    let _ = a.update(Message::X(X::DeletePlaylist(one.clone())));
    let words = told(&a).unwrap().to_string();
    let edit = a.x.snack.as_ref().unwrap().edit;
    assert!(edit.is_some());
    let _ = a.update(Message::Backup(crate::app::backup::Bk::Exported(Ok((
        0, None,
    )))));
    let snack = a.x.snack.as_ref().unwrap();
    assert_eq!(snack.text, format!("{words}\n{}", s::backup_exported()));
    assert!(snack.undo.is_some() && snack.edit == edit);
    let _ = a.update(Message::X(X::SnackAction));

    // Deleted and put back: its order too. Another start finds what was chosen.
    let _ = a.update(Message::X(X::DeletePlaylist(one.clone())));
    let _ = a.update(Message::X(X::SnackAction));
    open(&mut a, PlRef::User(one.clone()));
    assert_eq!(titles(&a), ["Cherry", "Banana", "Apple"]);
    let _ = a.update(Message::X(X::DeletePlaylist(one.clone())));
    a.settle_lists();
    drop(a);
    let mut a = window(&root, rock());
    assert_eq!(
        a.settings.playlist_orders.playlist(&one).0,
        PlaylistSort::Title
    );
    open(&mut a, PlRef::User(two));
    assert_eq!(
        a.settings.playlist_orders.playlist(&one).0,
        PlaylistSort::Custom
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// "Date added" is the day the song was first seen, not the file's date, which an edited tag moves:
/// on Tracks, in a folder and in "Recently added".
#[test]
fn date_added_is_not_the_files_date() {
    let root = scratch("lib-added");
    let mut songs = rock();
    for (t, (changed, added)) in songs.iter_mut().zip([(300, 1), (200, 3), (100, 2)]) {
        (t.mtime_ms, t.added_ms) = (changed, added);
    }
    let mut a = window(&root, songs);
    let _ = a.update(Message::Go(Page::Tracks));
    let _ = a.update(Message::Act(Act::SortTracks(lj_library::SongSort::Recent)));
    assert_eq!(titles(&a), ["Banana", "Cherry", "Apple"]);
    let _ = a.update(Message::Act(Act::SortTracks(
        lj_library::SongSort::Modified,
    )));
    assert_eq!(titles(&a), ["Apple", "Banana", "Cherry"]);
    let recent = PlRef::Auto(AutoPlaylistKind::RecentlyAdded);
    let _ = a.update(Message::Go(Page::Playlist(recent)));
    assert_eq!(titles(&a), ["Banana", "Cherry", "Apple"]);
    let _ = a.update(Message::X(X::SortFolders(lj_library::FolderSort::Recent)));
    let rock = (a
        .lib
        .tree
        .node(&crate::app::library::folder_key(&a.lib.core[0]).unwrap()))
    .unwrap()
    .key
    .clone();
    let _ = a.update(Message::Go(Page::Folder(rock)));
    assert_eq!(titles(&a), ["Banana", "Apple"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// The page's lines: album titles as "= title", songs by their names.
fn lines(a: &App) -> Vec<String> {
    (a.list.sections.items.iter())
        .map(|it| match it {
            Item::Chapter(t) => format!("= {t}"),
            Item::Row(_, i) => a.lib.core[*i].title.clone(),
            other => format!("{other:?}"),
        })
        .collect()
}

fn letters(a: &App) -> Vec<&str> {
    (a.list.sections.letters.iter())
        .map(|(l, _)| l.as_str())
        .collect()
}

/// Opens the page of the artist `name`.
fn artist(a: &mut App, name: &str) {
    let _ = a.update(Message::Go(Page::Artist(Some(name.into()))));
}

#[test]
fn an_artist_page_lists_albums_newest_first_with_their_titles_over_the_songs() {
    let root = scratch("lib-artist");
    let r = renderer();
    let mut a = window(
        &root,
        vec![
            song("a", "Zed", &["Ann"], "Old", 1, 1990),
            song("a", "Alpha", &["Ann"], "Old", 2, 1990),
            song("b", "Mid", &["Ann"], "New", 1, 2020),
            song("c", "Loose", &["Ann"], "", 1, 2024),
            song("d", "Other", &["Bob"], "Solo", 1, 2000),
        ],
    );
    artist(&mut a, "Ann");
    let unknown = format!("= {}", s::unknown_album());
    assert_eq!(
        lines(&a),
        [
            "= New",
            "Mid",
            "= Old",
            "Zed",
            "Alpha",
            unknown.as_str(),
            "Loose"
        ]
    );
    // By year there are no letters; the header has the order.
    assert!(letters(&a).is_empty());
    assert!(shows(&a, &r, s::sort_year()));

    // Oldest first, then by title; the songs without an album stay last.
    let _ = a.update(Message::ToggleSortDir);
    assert_eq!(lines(&a)[0], "= Old");
    assert_eq!(lines(&a)[5], unknown);
    let _ = a.update(Message::Act(Act::SortArtistAlbums(AlbumSort::Title)));
    assert_eq!(lines(&a)[0], "= New");
    assert_eq!(letters(&a), ["N", "O"]);
    assert!(shows(&a, &r, s::sort_title()));
    let kept = a.backup_settings().artist_album_sort;
    let title = SortChoice::new(AlbumSort::Title, SongSortDirection::Ascending);
    assert_eq!(kept, Some(title));

    // One album: a plain list, nothing to order.
    artist(&mut a, "Bob");
    assert_eq!(lines(&a), ["Other"]);
    assert!(!shows(&a, &r, s::sort_title()));
    // The Tracks page's own order is untouched.
    assert_eq!(a.settings.track_sort, "title");
    let _ = std::fs::remove_dir_all(&root);
}

/// The top of an artist's page and a genre's, as an album's: what it is, how much of it, and the
/// buttons that play it. The menus do not offer what the page is or has already.
#[test]
fn an_artist_and_a_genre_page_have_the_albums_header() {
    let root = scratch("lib-hero");
    let r = renderer();
    let mut songs = rock();
    for t in &mut songs {
        t.duration_ms = 20 * 60_000;
    }
    let of = |a: &App, artist: &str| {
        let i = a.lib.artist_named(artist).unwrap();
        let tracks = &a.lib.catalog.artists[i].tracks;
        a.lib.indices(tracks)
    };
    let mut a = window(&root, songs);
    let ann = of(&a, "Ann");
    let page_of = |a: &mut App| {
        let _ = a.update(Message::Menu(
            MenuKind::Page,
            iced::Rectangle::new(Point::new(900.0, 20.0), Size::new(36.0, 36.0)),
        ));
        let labels: Vec<String> = items(a).iter().map(|i| i.label.clone()).collect();
        labels
    };
    let of_row = |a: &mut App| {
        let _ = a.update(Message::Row(RowEvent::Context(0, Point::new(300.0, 300.0))));
        let labels: Vec<String> = items(a).iter().map(|i| i.label.clone()).collect();
        a.menu = None;
        labels
    };
    artist(&mut a, "Ann");
    for width in [1280.0, 420.0] {
        let _ = a.update(Message::Resized(Size::new(width, 800.0)));
        let albums = a.lib.catalog.artists[a.lib.artist_named("Ann").unwrap()].album_count;
        let line = format!(
            "{} \u{2022} {} \u{2022} {}",
            s::tracks(ann.len()),
            s::albums(albums),
            s::duration_words(20 * 60_000 * ann.len() as i64)
        );
        assert!(shows(&a, &r, "Ann"), "{width}");
        assert!(shows(&a, &r, &line), "{line} at {width}");
        // The first row is under it, where the pointer finds it.
        let first = titles(&a)[0].to_string();
        let row = texts(&r, &a)
            .into_iter()
            .find(|(t, _)| *t == first)
            .unwrap();
        assert!(row.1.y > a.hero_height(), "{:?} at {width}", row.1);
    }
    let _ = a.update(Message::Resized(Size::new(1280.0, 800.0)));
    assert_eq!(page_of(&mut a), [s::edit_artist(), s::select_all()]);
    let menu = of_row(&mut a);
    assert!(menu.iter().any(|l| l == s::go_to_album()));
    assert!(!menu.iter().any(|l| l == s::go_to_artist()));

    let _ = a.update(Message::Go(Page::Genre(Some("Rock".into()))));
    let line = format!("{} \u{2022} {}", s::tracks(3), s::duration_words(3_600_000));
    assert!(shows(&a, &r, &line));
    assert!(of_row(&mut a).iter().any(|l| l == s::go_to_artist()));

    let album = a.lib.album_key(ann[0]).unwrap();
    let _ = a.update(Message::Go(Page::Album(album)));
    assert!(!of_row(&mut a).iter().any(|l| l == s::go_to_album()));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_genre_and_a_playlist_shown_a_to_z_have_letters() {
    let root = scratch("lib-letters");
    let mut a = window(&root, rock());
    let _ = a.update(Message::Go(Page::Genre(Some("Rock".into()))));
    assert_eq!(titles(&a), ["Apple", "Banana", "Cherry"]);
    assert_eq!(letters(&a), ["A", "B", "C"]);
    let ids = a.ids(&songs_of(&a, &["Cherry", "Apple"]));
    let pl = a.x.stores.create_playlist("One", &ids).unwrap().id;
    let _ = a.update(Message::Go(Page::Playlist(PlRef::User(pl))));
    assert!(letters(&a).is_empty());
    let _ = a.update(Message::X(X::SortPlaylist(PlaylistSort::Title)));
    assert_eq!(letters(&a), ["A", "C"]);
    let _ = a.view();
    let _ = a.update(Message::ToggleSortDir);
    assert!(letters(&a).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_song_of_several_artists_asks_which_one_to_go_to() {
    let root = scratch("lib-artists");
    let r = renderer();
    let mut songs = rock();
    // The tags spell one of them differently: still the same page.
    songs.push(song("jazz", "Duet", &["bob", "Ann"], "Third", 1, 2003));
    let mut a = window(&root, songs);
    let (duet, apple) = (at(&a, "Duet"), at(&a, "Apple"));
    let row = |a: &App, i: usize| a.page_songs().iter().position(|&s| s == i).unwrap();
    let context = |a: &mut App, i: usize| {
        let n = row(a, i);
        let _ = a.update(Message::Row(RowEvent::Context(n, Point::new(300.0, 200.0))));
    };
    context(&mut a, apple);
    let go = items(&a).into_iter().find(|i| i.label == s::go_to_artist());
    assert!(go.is_some_and(|i| i.action.is_some() && i.submenu.is_none()));
    context(&mut a, duet);
    let go = items(&a).into_iter().find(|i| i.label == s::go_to_artist());
    let names: Vec<&str> = (go.unwrap().submenu.iter().flatten())
        .filter_map(|e| match e {
            Entry::Item(i) => Some(i.label.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(names, ["Bob", "Ann"]);
    choose(&mut a, "Ann");
    assert_eq!(a.page, Page::Artist(Some("Ann".into())));

    // The names under the playing song's title: a click asks too.
    let playing = a.descriptors(&[duet]);
    a.ps.track = Some(playing[0].clone());
    a.ps.queue = Arc::from(playing);
    a.ps.queue_index = 0;
    let dash = texts(&r, &a).into_iter().find(|(t, _)| t == " \u{2014} ");
    let dash = dash.expect("the album follows the names").1;
    press_at(&mut a, &r, Point::new(dash.x - 8.0, dash.y + 6.0));
    let asked = items(&a).iter().any(|i| i.label == "Bob");
    assert!(asked, "a click on the names in the player bar asks");
    choose(&mut a, "Bob");
    assert_eq!(a.page, Page::Artist(Some("Bob".into())));

    // "Edit artist" opens the editor of all its songs under that name.
    let _ = a.update(Message::Menu(
        MenuKind::Page,
        iced::Rectangle::new(Point::new(900.0, 20.0), Size::new(36.0, 36.0)),
    ));
    choose(&mut a, s::edit_artist());
    assert!(matches!(
        a.x.dialog,
        Some(Dialog::Bulk {
            scope: BulkScope::Artist,
            count: 2,
            ..
        })
    ));
    assert!(shows(&a, &r, s::edit_artist()));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn do_not_recommend_this_artist_turns_into_recommend_again() {
    let root = scratch("lib-exclude");
    let mut a = window(&root, rock());
    let apple = at(&a, "Apple");
    let label = |a: &mut App| {
        let _ = a.update(Message::Row(RowEvent::Context(0, Point::new(300.0, 200.0))));
        let of = [s::no_rec_artist(), s::include_artist()];
        let found = items(a)
            .into_iter()
            .find(|i| of.contains(&i.label.as_str()));
        found.map(|i| i.label.clone()).unwrap()
    };
    assert_eq!(label(&mut a), s::no_rec_artist());
    // Kept in other letters by another device: the same artist.
    a.x.stores
        .set_artists_excluded(&["ANN".into()], true)
        .unwrap();
    assert_eq!(label(&mut a), s::include_artist());
    let _ = a.update(Message::X(X::ExcludeArtist(apple)));
    assert_eq!(told(&a), Some(s::artist_included()));
    assert_eq!(label(&mut a), s::no_rec_artist());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn artists_and_genres_run_z_to_a_and_the_backup_carries_it() {
    let root = scratch("lib-names");
    let r = renderer();
    let mut a = window(&root, rock());
    // Until chosen, a backup keeps what a phone's backup brought.
    assert_eq!(a.backup_settings().group_sort_orders, None);
    let _ = a.update(Message::Go(Page::Artists));
    let first = |a: &App| match a.list.sections.items[a.list.sections.rows[0]] {
        Item::Row(_, i) => a.lib.catalog.artists[i].name.clone(),
        _ => None,
    };
    assert_eq!(first(&a).as_deref(), Some("Ann"));
    let pill = texts(&r, &a).into_iter().find(|(t, _)| t == s::name());
    press_at(&mut a, &r, pill.expect("the sort pill").1.center());
    assert_ne!(first(&a).as_deref(), Some("Ann"));
    let kept = a.backup_settings();
    let orders = kept.group_sort_orders.unwrap();
    assert_eq!(orders.encode(), "DESCENDING,ASCENDING,ASCENDING");
    let mut other = window(&scratch("lib-names-2"), rock());
    other.apply_backup_settings(&kept);
    let _ = other.update(Message::Go(Page::Artists));
    assert_eq!(first(&other), first(&a));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_folder_plays_all_below_it_and_a_date_leaves_folders_a_to_z() {
    let root = scratch("lib-folders");
    let mut songs = vec![
        song("top", "Loose", &["Ann"], "One", 1, 2001),
        song("top/b", "Old", &["Ann"], "Two", 1, 2002),
        song("top/a", "Deep", &["Ann"], "Three", 1, 2003),
        song("top/b", "New", &["Ann"], "Two", 2, 2002),
    ];
    for (i, t) in songs.iter_mut().enumerate() {
        t.mtime_ms = 1000 + i as i64;
        t.added_ms = t.mtime_ms;
    }
    let mut a = window(&root, songs);
    let _ = a.update(Message::Go(Page::Folders));
    let names = |a: &App| -> Vec<String> {
        a.list
            .folders
            .iter()
            .map(|n| n.name().to_string())
            .collect()
    };
    assert_eq!(names(&a), ["a", "b"]);
    // The folder has a track of its own: Play still takes all four.
    assert_eq!(
        a.folder_songs(None)[..],
        songs_of(&a, &["Loose", "Deep", "Old", "New"])[..]
    );
    let _ = a.update(Message::X(X::SortFolders(lj_library::FolderSort::Modified)));
    assert!(a.settings.folder_desc, "the newest first");
    assert_eq!(names(&a), ["a", "b"], "the folders stay");
    let b = a.list.folders[1].key.clone();
    assert_eq!(
        a.folder_songs(Some(&b))[..],
        songs_of(&a, &["New", "Old"])[..]
    );
    let _ = a.update(Message::Go(Page::Folder(b)));
    assert_eq!(titles(&a), ["New", "Old"]);
    let _ = a.update(Message::X(X::SortFolders(lj_library::FolderSort::Name)));
    let _ = a.update(Message::ToggleSortDir);
    let _ = a.update(Message::Go(Page::Folders));
    assert_eq!(names(&a), ["b", "a"]);
    // Tree | List on the page itself.
    let keys = |a: &App| -> Vec<String> { a.list.folders.iter().map(|n| n.key.clone()).collect() };
    let tree = keys(&a);
    let _ = a.update(Message::X(X::FolderView(true)));
    let list = keys(&a);
    assert_eq!(list.len(), 3, "the folder above has a song too: {list:?}");
    let _ = a.update(Message::X(X::FolderView(false)));
    assert_eq!(keys(&a), tree);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn files_that_are_gone_are_told_of_and_taken_off_a_playlist() {
    let root = scratch("lib-gone");
    let r = renderer();
    let mut a = window(&root, rock());
    let all = ["Apple", "Banana", "Cherry"].map(|t| id(&a, t));
    let pl = a.x.stores.create_playlist("Mix", &all).unwrap();
    let _ = a.update(Message::Go(Page::Playlist(PlRef::User(pl.id.clone()))));
    assert!(a.x.pl_gone.is_empty());
    // Hidden, and gone; nothing is gone before a scan of this session said so.
    let rest = |a: &App, out: &[&str]| -> Vec<Track> {
        (a.lib.core.iter())
            .filter(|t| !out.contains(&t.title.as_str()))
            .cloned()
            .collect()
    };
    let left = rest(&a, &["Apple", "Banana"]);
    a.x.stores.hide(&all[..1]).unwrap();
    show(&mut a, left.clone());
    assert!(a.x.pl_gone.is_empty());
    a.x.scanned_once = true;
    a.x.scan_reach = Arc::new(lj_core::ScanReach::everywhere());
    show(&mut a, left.clone());
    assert_eq!(a.x.pl_gone, all[1..2]);
    assert!(shows(&a, &r, &s::playlist_missing(1)));
    // A folder that is away vouches for nothing.
    a.x.scan_reach = Arc::new(lj_core::ScanReach::nowhere());
    show(&mut a, left.clone());
    assert!(!shows(&a, &r, &s::playlist_missing(1)));
    a.x.scan_reach = Arc::new(lj_core::ScanReach::everywhere());
    show(&mut a, left);

    let ids = |a: &App| a.x.stores.playlist(&pl.id).unwrap().track_ids.clone();
    // Looked for again and found: nothing is taken off.
    let _ = a.update(Message::X(X::GoneChecked(pl.id.clone(), Vec::new())));
    assert_eq!(ids(&a), all);
    assert!(a.x.pl_gone.is_empty());
    let _ = a.update(Message::X(X::GoneChecked(
        pl.id.clone(),
        vec![all[1].clone()],
    )));
    assert_eq!(ids(&a), [all[0].clone(), all[2].clone()]);
    assert_eq!(told(&a), Some(s::removed_from_playlist("Mix").as_str()));
    // While duplicates are merged the Undo waits, and stays.
    a.x.stores.held = true;
    a.dups.busy = true;
    for _ in 0..2 {
        let _ = a.update(Message::X(X::SnackAction));
        let words = format!("{}\n{}", s::removed_from_playlist("Mix"), s::lists_busy());
        assert_eq!(told(&a), Some(words.as_str()));
    }
    a.x.stores.held = false;
    a.dups.busy = false;
    let _ = a.update(Message::X(X::SnackAction));
    assert_eq!(ids(&a), all);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn playlists_have_a_menu_and_are_dragged_into_a_new_order() {
    let root = scratch("lib-pl-rows");
    let r = renderer();
    let mut a = window(&root, rock());
    let apple = [id(&a, "Apple")];
    // A new one goes first.
    for name in ["Three", "Two", "One"] {
        a.x.stores.create_playlist(name, &apple).unwrap();
    }
    let _ = a.update(Message::Go(Page::Playlists));
    let names = |a: &App| -> Vec<String> {
        (a.x.stores.playlist_list.iter())
            .map(|p| p.name.clone())
            .collect()
    };
    assert_eq!(names(&a), ["One", "Two", "Three"]);
    // The rows start under "New playlist".
    let new = texts(&r, &a)
        .into_iter()
        .find(|(t, _)| t == s::new_playlist());
    let new = new.unwrap().1.center();
    let row = |n: usize| Point::new(new.x + 60.0, new.y + size::GROUP_ROW * (n + 1) as f32);
    for m in super::page_shots::drag(&r, &a, row(0), row(2)) {
        let _ = a.update(m);
    }
    assert_eq!(a.page, Page::Playlists, "a drag does not open the playlist");
    assert_eq!(names(&a), ["Two", "Three", "One"]);

    let _ = a.update(Message::X(X::PlaylistMenu(0, row(0))));
    let up = items(&a).into_iter().find(|i| i.label == s::move_up());
    assert!(
        up.is_some_and(|i| i.action.is_none()),
        "the first has no way up"
    );
    choose(&mut a, s::move_down());
    assert_eq!(names(&a), ["Three", "Two", "One"]);
    let _ = a.update(Message::X(X::PlaylistMenu(1, row(1))));
    choose(&mut a, s::add_all_favorites());
    assert!(a.x.stores.is_favorite(&apple[0]));
    let _ = a.update(Message::X(X::PlaylistMenu(1, row(1))));
    let all = items(&a)
        .into_iter()
        .find(|i| i.label == s::add_all_favorites());
    assert!(all.is_some_and(|i| i.action.is_none()), "all are favorites");
    choose(&mut a, s::delete());
    assert_eq!(names(&a), ["Three", "One"]);

    a.menu = None;
    press_at(&mut a, &r, row(1));
    let one = a.x.stores.playlist_list[1].id.clone();
    assert_eq!(a.page, Page::Playlist(PlRef::User(one)));
    let _ = std::fs::remove_dir_all(&root);
}

/// `count` playlists of one song each, "List 000" first.
fn many_playlists(a: &mut App, root: &Path, count: usize) {
    let apple = id(a, "Apple");
    let lines: Vec<String> = (0..count)
        .map(|n| {
            let songs = vec![apple.clone()];
            let list = lj_library::Playlist::new(format!("p{n}"), format!("List {n:03}"), songs);
            lj_library::playlist::PlaylistSerializer::serialize(&list)
        })
        .collect();
    std::fs::write(root.join("data").join(PLAYLISTS), lines.join("\n")).unwrap();
    a.x.stores = Stores::open(&root.join("data"));
}

fn lists_drawn(a: &App, r: &iced::Renderer) -> Vec<String> {
    (texts(r, a).into_iter().map(|(t, _)| t))
        .filter(|t| t.starts_with("List "))
        .collect()
}

#[test]
fn only_the_playlists_near_the_window_are_built() {
    let root = scratch("lib-pl-many");
    let r = renderer();
    let mut a = window(&root, rock());
    many_playlists(&mut a, &root, 500);
    let _ = a.update(Message::Go(Page::Playlists));
    let drawn = lists_drawn(&a, &r);
    assert_eq!(drawn[0], "List 000");
    assert!((10..60).contains(&drawn.len()), "{} rows", drawn.len());
    // Scrolled down, the rows there; the last one is reached.
    a.list.scroll = 200.0 * size::GROUP_ROW;
    let drawn = lists_drawn(&a, &r);
    assert!((10..60).contains(&drawn.len()), "{} rows", drawn.len());
    assert!(drawn.contains(&"List 200".to_string()), "{drawn:?}");
    a.list.scroll = 500.0 * size::GROUP_ROW;
    assert!(lists_drawn(&a, &r).contains(&"List 499".to_string()));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_playlists_row_is_counted_once_until_the_lists_or_the_library_change() {
    let root = scratch("lib-pl-counts");
    let r = renderer();
    let mut a = window(&root, rock());
    many_playlists(&mut a, &root, 500);
    let _ = a.update(Message::Go(Page::Playlists));
    let made = |a: &App| a.x.playlist_summaries.borrow().made;
    let rows = lists_drawn(&a, &r).len();
    assert_eq!(made(&a), rows);
    let _ = lists_drawn(&a, &r);
    assert_eq!(made(&a), rows, "counted again for a redraw");
    let cherry = at(&a, "Cherry");
    let _ = a.update(Message::X(X::AddTo("p0".into(), Arc::from([cherry]))));
    let two = |a: &App| {
        texts(&r, a)
            .iter()
            .any(|(t, _)| t.starts_with(&format!("{} \u{2022}", s::tracks(2))))
    };
    assert!(two(&a), "the new count");
    let without: Vec<Track> = (a.lib.core.iter())
        .filter(|t| t.title != "Cherry")
        .cloned()
        .collect();
    show(&mut a, without);
    assert!(!two(&a), "a song gone from the library");
    let _ = std::fs::remove_dir_all(&root);
}

/// The automatic playlists hold every song: a change of a playlist does not make them anew.
#[test]
fn the_automatic_playlists_are_made_when_what_they_show_changed() {
    let root = scratch("lib-autos");
    let mut a = window(&root, rock());
    many_playlists(&mut a, &root, 3);
    let _ = a.update(Message::Go(Page::Playlists));
    let kind = AutoPlaylistKind::RecentlyAdded;
    let made = |a: &App| a.auto(kind).expect("every song").tracks.as_ptr();
    let first = made(&a);
    let _ = a.update(Message::X(X::MovePlaylist("p0".into(), 2)));
    let _ = a.update(Message::Go(Page::Playlist(PlRef::User("p1".into()))));
    let _ = a.update(Message::Go(Page::Playlists));
    assert_eq!(made(&a), first);
    let apple = at(&a, "Apple");
    let _ = a.update(Message::X(X::Favorite(Arc::from([apple]))));
    let _ = a.update(Message::Go(Page::Playlist(PlRef::Auto(kind))));
    assert!(a.auto(AutoPlaylistKind::Favorites).is_some());
    let _ = std::fs::remove_dir_all(&root);
}

/// The key of a file opened from outside the library is asked for at every redraw.
#[test]
fn a_file_opened_from_outside_is_looked_at_once() {
    let root = scratch("lib-outside-key");
    let mut a = window(&root, rock());
    let file = root.join("opened.mp3");
    std::fs::write(&file, b"sound").unwrap();
    let mut track = a.descriptors(&[0])[0].clone();
    track.id = lj_player::TrackId("opened".into());
    track.audio_uri = Some(file.to_string_lossy().into_owned());
    a.ps.track = Some(track.clone());
    a.on_player_change();
    let key = a.playing_key();
    assert!(key.is_some());
    std::fs::remove_file(&file).unwrap();
    assert_eq!(a.playing_key(), key);
    // Played anew: looked at again.
    a.ps.track = None;
    a.on_player_change();
    a.ps.track = Some(track);
    a.on_player_change();
    assert_eq!(a.playing_key(), None);
    let _ = std::fs::remove_dir_all(&root);
}

/// "Add to playlist" with more playlists than the window is high: the menu stays inside the
/// window, and the last playlist is reached with the wheel.
#[test]
fn every_playlist_of_a_long_menu_is_reached() {
    use iced::mouse::{Button, Event as Mouse, ScrollDelta};
    let root = scratch("lib-pl-menu");
    let r = renderer();
    let mut a = window(&root, rock());
    many_playlists(&mut a, &root, 200);
    let height = a.size.height;
    for (at, corner) in [(100.0, "top"), (height - 20.0, "bottom")] {
        a.menu = None;
        let at = Point::new(a.size.width - 30.0, at);
        let _ = a.update(Message::Row(RowEvent::Context(0, at)));
        let n = items_at(&a, s::add_to_playlist());
        let _ = a.update(Message::Submenu(n));
        let entry = |name: &str| {
            texts(&r, &a)
                .into_iter()
                .find(|(t, _)| t == name)
                .unwrap()
                .1
        };
        let first = entry(s::new_playlist());
        assert!((0.0..height).contains(&first.y), "{corner}: {first:?}");
        let over = first.center();
        let mut messages = Vec::new();
        for y in [height - 30.0, height - 50.0] {
            let last = Point::new(over.x, y);
            let mut events = vec![(Mouse::CursorMoved { position: over }, over)];
            let delta = ScrollDelta::Lines {
                x: 0.0,
                y: -10_000.0,
            };
            events.push((Mouse::WheelScrolled { delta }, over));
            events.push((Mouse::CursorMoved { position: last }, last));
            events.push((Mouse::ButtonPressed(Button::Left), last));
            events.push((Mouse::ButtonReleased(Button::Left), last));
            messages.extend(super::sound_shots::hear(&r, &a, &events));
        }
        assert!(
            messages.iter().any(|m| matches!(
                m,
                Message::Act(Act::X(X::AddTo(id, _))) if id == "p199"
            )),
            "{corner}: {messages:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// The place in the open menu of the entry called `label`.
fn items_at(a: &App, label: &str) -> usize {
    let entries = &a.menu.as_ref().expect("a menu").entries;
    (entries.iter())
        .position(|e| matches!(e, Entry::Item(i) if i.label == label))
        .expect("the entry")
}

#[test]
fn a_folder_row_has_the_folders_menu() {
    let root = scratch("lib-folder-row");
    let songs = vec![
        song("top/b", "Old", &["Ann"], "Two", 1, 2002),
        song("top/a/deep", "Deep", &["Ann"], "Three", 1, 2003),
    ];
    let mut a = window(&root, songs);
    let _ = a.update(Message::Go(Page::Folders));
    let open = |a: &mut App, n: usize| {
        let _ = a.update(Message::Row(RowEvent::Context(n, Point::new(300.0, 300.0))));
        let of = |label: &str| {
            let found = items(a).into_iter().find(|i| i.label == label);
            found.and_then(|i| i.action.clone())
        };
        (of(s::play()), of(s::show_as_album()))
    };
    // "a" only holds a folder: it plays, but is no album.
    let (play, album) = open(&mut a, 0);
    assert!(play.is_some() && album.is_none());
    let (_, album) = open(&mut a, 1);
    assert!(album.is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn long_lyrics_leave_the_editors_buttons_in_view() {
    use crate::app::tagform::{Field, TagForm};
    use iced::widget::text_editor::{Action, Edit};
    let root = scratch("lib-lyrics");
    let r = renderer();
    let mut a = window(&root, rock());
    let song = Arc::new(a.lib.core[at(&a, "Apple")].clone());
    let tags = lj_tags::TagSnapshot::new(lj_tags::TagFormat::Flac, "FLAC");
    let form = TagForm::new(PathBuf::new(), id(&a, "Apple"), &tags);
    a.x.dialog = Some(Dialog::Tags {
        song,
        form: Some(Box::new(form)),
        error: None,
        saving: false,
        discard: false,
    });
    let _ = a.view();
    let words = Arc::new("La la\n".repeat(200));
    let _ = a.update(Message::X(X::LyricsBox(Action::Edit(Edit::Paste(words)))));
    let Some(Dialog::Tags { form: Some(f), .. }) = &a.x.dialog else {
        panic!("the editor stays open");
    };
    assert!(f.get(Field::Lyrics).lines().count() >= 200 && f.can_save());
    let save = texts(&r, &a).into_iter().find(|(t, _)| t == s::save());
    let save = save.expect("the Save button").1;
    assert!(save.y + save.height < a.size.height);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn several_hearts_and_a_smart_choice_are_taken_back_by_undo() {
    let root = scratch("lib-undo");
    let mut a = window(&root, rock());
    let (apple, other) = (id(&a, "Apple"), id(&a, "Banana"));
    let _ = a.update(Message::X(X::Favorite(songs_of(&a, &["Apple"]))));
    let all: Arc<[usize]> = (0..a.lib.core.len()).collect();
    let _ = a.update(Message::X(X::Favorite(Arc::clone(&all))));
    let said = format!(
        "{} \u{b7} {}",
        s::favorites_added(all.len() - 1),
        s::favorites_already(1)
    );
    assert_eq!(told(&a), Some(said.as_str()));
    let _ = a.update(Message::X(X::SnackAction));
    assert_eq!(a.x.stores.favorite_list, std::slice::from_ref(&apple));

    // A heart given after the change is not lost to its Undo: that is refused, and says so.
    let _ = a.update(Message::X(X::Favorite(songs_of(&a, &["Apple", "Banana"]))));
    let undo = a.x.snack.take();
    let _ = a.update(Message::X(X::Favorite(songs_of(&a, &["Apple"]))));
    a.x.snack = undo;
    let _ = a.update(Message::X(X::SnackAction));
    assert_eq!(told(&a), Some(s::manage_failed()));
    assert_eq!(a.x.stores.favorite_list, [other]);

    let song = at(&a, "Apple");
    let _ = a.update(Message::X(X::ExcludeTrack(song)));
    assert!(a.x.stores.track_excluded(&apple));
    let _ = a.update(Message::X(X::SnackAction));
    assert!(!a.x.stores.track_excluded(&apple));
    let _ = a.update(Message::X(X::ExcludeArtist(song)));
    assert!(a.x.stores.artist_excluded("Ann"));
    let _ = a.update(Message::X(X::SnackAction));
    assert!(!a.x.stores.artist_excluded("Ann"));
    let _ = std::fs::remove_dir_all(&root);
}

/// `n` small MP3 files in `root`, titled "Song 00"…, and the window that lists them.
fn on_disk(root: &Path, n: usize) -> App {
    let dir = root.join("music");
    std::fs::create_dir_all(&dir).unwrap();
    let songs = (0..n).map(|i| {
        let title = format!("Song {i:02}");
        let mut t = song("", &title, &["Ann"], "One", i as u32 + 1, 2001);
        t.path = dir.join(format!("{i:02}.mp3"));
        t.id = TrackId(t.path.to_string_lossy().into_owned());
        let mut bytes = b"ID3\x03\x00\x00\0\0\0".to_vec();
        bytes.push(10 + 1 + title.len() as u8);
        bytes.extend_from_slice(b"TIT2\0\0\0");
        bytes.push(1 + title.len() as u8);
        bytes.extend_from_slice(b"\0\0\0");
        bytes.extend_from_slice(title.as_bytes());
        for _ in 0..4 {
            bytes.extend_from_slice(&[0xff, 0xfb, 0x90, 0x64]);
            bytes.resize(bytes.len() + 413, 0);
        }
        std::fs::write(&t.path, bytes).unwrap();
        t
    });
    window(root, songs.collect())
}

/// Opens the editor of every song and gives them a genre.
fn all_to_jazz(a: &mut App) {
    use crate::app::tagform::Field;
    let all: Arc<[usize]> = (0..a.lib.core.len()).collect();
    let read = a.update(Message::X(X::EditTags(all)));
    for m in finish(read) {
        let _ = a.update(m);
    }
    let _ = a.update(Message::X(X::Input(Field::Genre, "Jazz".into())));
}

fn is_jazz(a: &App, i: usize) -> bool {
    let tags = crate::app::tagform::read(&a.lib.core[i].path);
    tags.is_ok_and(|t| t.genre.as_deref() == Some("Jazz"))
}

#[test]
fn a_bulk_edit_names_each_file_it_did_not_change_and_why() {
    let root = scratch("lib-bulk");
    let r = renderer();
    let mut a = on_disk(&root, 4);
    let path = |a: &App, i: usize| a.lib.core[i].path.clone();
    std::fs::write(path(&a, 2), b"no music at all").unwrap();
    all_to_jazz(&mut a);
    // One that cannot be edited is named before anything is saved.
    let line = s::bulk_file_reason("Song 02", s::tag_unsupported());
    assert!(shows(&a, &r, &line), "{:?}", texts(&r, &a));
    std::fs::remove_file(path(&a, 1)).unwrap();
    let save = a.update(Message::X(X::Submit));
    assert!(shows(&a, &r, &s::bulk_saving(0, 3)) && shows(&a, &r, s::bulk_stop()));
    let messages = finish(save);
    let last = messages.iter().rev().find_map(|m| match m {
        Message::X(X::BulkProgress(_, n)) => Some(*n),
        _ => None,
    });
    assert_eq!(last, Some(3));
    for m in messages {
        let _ = a.update(m);
    }
    assert!(is_jazz(&a, 0) && is_jazz(&a, 3));
    assert!(shows(&a, &r, &s::bulk_result(2, 3)));
    assert!(shows(&a, &r, &s::bulk_not_changed(1)));
    assert!(shows(
        &a,
        &r,
        &s::bulk_file_reason("Song 01", s::tag_missing())
    ));
    // Nothing is left to discard: Done (or Esc) closes it at once.
    let done = texts(&r, &a).into_iter().find(|(t, _)| t == s::done());
    press_at(&mut a, &r, done.expect("Done").1.center());
    assert!(a.x.dialog.is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn stop_ends_a_bulk_edit_between_two_files() {
    let root = scratch("lib-bulk-stop");
    let mut a = on_disk(&root, 60);
    all_to_jazz(&mut a);
    let save = a.update(Message::X(X::Submit));
    let _ = a.update(Message::X(X::BulkStop));
    for m in finish(save) {
        let _ = a.update(m);
    }
    let left: Vec<(String, String)> = match &a.x.dialog {
        Some(Dialog::Bulk { form: Some(f), .. }) => f.result.clone().unwrap().not_changed,
        // The files were all saved before the press.
        _ => Vec::new(),
    };
    assert!(left.iter().all(|(_, why)| why == s::tag_stopped()));
    for i in 0..60 {
        let stopped = left.iter().any(|(id, _)| *id == a.lib.core[i].id.0);
        assert_ne!(is_jazz(&a, i), stopped, "song {i}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn information_shows_the_lyrics_and_keeps_its_buttons_in_view() {
    let root = scratch("lib-info");
    let r = renderer();
    let mut a = on_disk(&root, 1);
    let words = "La la la\n".repeat(300);
    std::fs::write(a.lib.core[0].path.with_extension("lrc"), &words).unwrap();
    let read = a.update(Message::X(X::Info(0)));
    for m in finish(read) {
        let _ = a.update(m);
    }
    let Some(Dialog::Info(info)) = &a.x.dialog else {
        panic!("Information is open");
    };
    let (name, text) = info.rows.last().unwrap();
    assert_eq!((*name, text.lines().count()), (s::info_lyrics(), 300));
    let close = texts(&r, &a).into_iter().find(|(t, _)| t == s::close());
    let close = close.expect("the Close button").1;
    assert!(close.height > 0.0 && close.y + close.height < a.size.height);
    let _ = std::fs::remove_dir_all(&root);
}
