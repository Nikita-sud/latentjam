// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Changing covers in the real window, at the pinned clock, over a data folder and music files
//! made here in a temporary folder: the Edit tags cover row (Replace, Keep current, Remove, the
//! save), "Edit album", and a playlist's own cover. The system's file chooser is never opened:
//! the test hands the window the file the chooser would have given. The window plays into
//! nothing (no sound device is opened).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::advanced::layout::{Layout, Limits};
use iced::advanced::renderer::Headless;
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{clipboard, Shell};
use iced::futures::StreamExt as _;
use iced::{mouse, Pixels, Rectangle, Size, Task};
use lj_core::{AppDirs, Track, TrackId};
use lj_player::{Player, PlayerConfig, PlayerCore};

use super::cover_edit::Ce;
use super::extra::{Dialog, PlRef, X};
use super::library::Lib;
use super::tagform::CoverChoice;
use super::{Act, App, Message, Page};
use crate::strings as s;
use crate::ui::menu::Entry;
use crate::Deps;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-cover-shots-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    crate::test_wait::gone_after_test(&dir);
    for d in ["data", "cache", "music"] {
        std::fs::create_dir_all(dir.join(d)).expect("scratch folder");
    }
    dir
}

/// The program's parts as `main` joins them, over a silent output and no analysis models.
fn deps(root: &Path) -> Deps {
    let dirs = AppDirs {
        data: root.join("data"),
        cache: root.join("cache"),
    };
    let mut core = PlayerCore::new(
        PlayerConfig {
            data_dir: Some(dirs.data.clone()),
            ..PlayerConfig::default()
        },
        Arc::new(lj_audio::AppDecoders),
        Box::new(lj_audio::NullOutput::new(None)),
    );
    let smart = Arc::new(lj_smart_service::SmartService::start(
        lj_smart_service::ServiceConfig::new(dirs.data.clone()),
    ));
    core.set_smart_planner(smart.planner());
    let player = Arc::new(Player::start(core));
    smart.connect(player.sender());
    let mut config = lj_app_analysis::Config::for_app(dirs.data.clone());
    config.models_dir = Some(root.join("models"));
    let analysis = Arc::new(lj_app_analysis::Analysis::start(config));
    Deps {
        dirs,
        tag_reader: Arc::new(lj_audio::OwnTagReader),
        player,
        analysis,
        smart,
        outside: Default::default(),
        writing: Default::default(),
    }
}

/// A FLAC file: STREAMINFO, a Vorbis comment and padding, then frame bytes.
fn flac(title: &str, album: &str) -> Vec<u8> {
    let mut out = b"fLaC".to_vec();
    out.extend_from_slice(&[0, 0, 0, 34]);
    let mut info = vec![0x10, 0x00, 0x10, 0x00, 0, 0, 0, 0, 0, 0];
    let packed: u64 = (44_100u64 << 44) | (1u64 << 41) | (15u64 << 36) | 44_100;
    info.extend_from_slice(&packed.to_be_bytes());
    info.extend_from_slice(&[0; 16]);
    out.extend(info);
    let comments = [format!("TITLE={title}"), format!("ALBUM={album}")];
    let mut vc = 4u32.to_le_bytes().to_vec();
    vc.extend_from_slice(b"test");
    vc.extend_from_slice(&(comments.len() as u32).to_le_bytes());
    for c in &comments {
        vc.extend_from_slice(&(c.len() as u32).to_le_bytes());
        vc.extend_from_slice(c.as_bytes());
    }
    out.push(4);
    out.extend_from_slice(&(vc.len() as u32).to_be_bytes()[1..]);
    out.extend(vc);
    out.push(0x80 | 1);
    out.extend_from_slice(&(4096u32).to_be_bytes()[1..]);
    out.extend(std::iter::repeat_n(0u8, 4096));
    // A frame header, its checksum last.
    out.extend_from_slice(&[0xFF, 0xF8, 0x69, 0x18, 0, 0xFF, 0x4C]);
    out.extend((0..20_000).map(|k| (k % 253) as u8));
    out
}

/// A picture as a listener would pick it: a JPEG photo larger than the tags keep.
fn photo(path: &Path) {
    let mut img = image::RgbImage::new(1600, 900);
    for (x, y, p) in img.enumerate_pixels_mut() {
        *p = image::Rgb([(x % 256) as u8, (y % 256) as u8, 140]);
    }
    img.save_with_format(path, image::ImageFormat::Jpeg)
        .expect("the picture");
}

/// Two real files of one album first, then more made-up tracks than For You leaves out as queued
/// next, so no page runs short of them.
fn tracks(music: &Path) -> Vec<Track> {
    let mut out = Vec::new();
    for (i, name) in ["one", "two"].iter().enumerate() {
        let path = music.join(format!("{name}.flac"));
        std::fs::write(&path, flac(name, "Covers")).unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        out.push(Track {
            id: TrackId(path.to_string_lossy().into_owned()),
            path,
            title: name.to_string(),
            artists: vec!["Painter".into()],
            credit: None,
            album: Some("Covers".into()),
            album_artist: None,
            track_number: Some(i as u32 + 1),
            disc_number: None,
            year: Some(2021),
            original_year: None,
            genre: None,
            duration_ms: 200_000,
            file_size: meta.len(),
            mtime_ms: 0,
            added_ms: 0,
        });
    }
    let count = lj_foryou::inputs::FOR_YOU_QUEUED_EXCLUSION + 8;
    out.extend((0..count).map(|i| Track {
        id: TrackId(format!("s{i:02}")),
        path: music.join(format!("missing-{i:02}.flac")),
        title: format!("Filler {}", i + 1),
        artists: vec![format!("Artist {}", i % 5)],
        credit: None,
        album: Some(format!("Album {}", i / 4 + 1)),
        album_artist: None,
        track_number: Some(i as u32 % 4 + 1),
        disc_number: None,
        year: Some(2021),
        original_year: None,
        genre: None,
        duration_ms: 200_000,
        file_size: 1,
        mtime_ms: 0,
        added_ms: 0,
    }));
    out
}

struct Texts(Vec<(String, Rectangle)>);

impl Operation for Texts {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn text(&mut self, _id: Option<&iced::advanced::widget::Id>, bounds: Rectangle, text: &str) {
        self.0.push((text.to_string(), bounds));
    }
}

fn renderer() -> iced::Renderer {
    iced::advanced::graphics::text::font_system()
        .write()
        .expect("font system")
        .load_font(std::borrow::Cow::Borrowed(crate::ROBOTO));
    iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
        crate::theme::REGULAR,
        Pixels(14.0),
        Some("tiny-skia"),
    ))
    .expect("the software renderer")
}

fn texts(r: &iced::Renderer, app: &App) -> Vec<(String, Rectangle)> {
    let mut root = app.view();
    let mut tree = Tree::new(&root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, r, &Limits::new(Size::ZERO, app.size));
    let mut found = Texts(Vec::new());
    root.as_widget_mut()
        .operate(&mut tree, Layout::new(&node), r, &mut found);
    found.0
}

fn shows(r: &iced::Renderer, app: &App, words: &str) -> bool {
    texts(r, app).iter().any(|(t, _)| t == words)
}

/// The messages a click on the text `words` gives (the last such text: a dialog's, over the
/// page).
fn click_on(r: &iced::Renderer, app: &App, words: &str) -> Vec<Message> {
    let shown = texts(r, app);
    let b = shown
        .iter()
        .rev()
        .find(|(t, _)| t == words)
        .map(|(_, b)| *b)
        .unwrap_or_else(|| panic!("{words:?} is not on screen: {shown:?}"));
    let at = b.center();
    let mut root = app.view();
    let mut tree = Tree::new(&root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, r, &Limits::new(Size::ZERO, app.size));
    let viewport = Rectangle::with_size(app.size);
    let mut messages = Vec::new();
    for event in [
        iced::Event::Mouse(mouse::Event::CursorMoved { position: at }),
        iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
    ] {
        let mut shell = Shell::new(&mut messages);
        root.as_widget_mut().update(
            &mut tree,
            &event,
            Layout::new(&node),
            mouse::Cursor::Available(at),
            r,
            &mut clipboard::Null,
            &mut shell,
            &viewport,
        );
    }
    messages
}

/// The messages a task gives (only tasks that work on a thread of their own are run here).
fn run(task: Task<Message>) -> Vec<Message> {
    let Some(stream) = iced_runtime::task::into_stream(task) else {
        return Vec::new();
    };
    iced::futures::executor::block_on(
        stream
            .filter_map(|a| async move {
                match a {
                    iced_runtime::Action::Output(m) => Some(m),
                    _ => None,
                }
            })
            .collect(),
    )
}

fn boot(root: &Path) -> (App, Vec<Track>) {
    let (mut a, _) = App::boot(deps(root));
    a.set_clock(super::clock::Clock::pinned(
        1_797_424_200_000,
        lj_platform::LocalZone::from_posix_rule("CET-1CEST,M3.5.0,M10.5.0/3").expect("a rule"),
    ));
    let t = tracks(&root.join("music"));
    let lib = Lib::build(Arc::from(t.clone()));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    a.size = Size::new(1280.0, 1600.0);
    (a, t)
}

fn menu_action<'a>(menu: &'a [Entry<Act>], label: &str) -> Option<&'a Act> {
    menu.iter()
        .find_map(|e| match e {
            Entry::Item(i) if i.label == label => Some(i.action.as_ref()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no {label:?} in the menu"))
}

fn cover_of(path: &Path) -> Option<Vec<u8>> {
    let src = lj_tags::FileSource::open(path).unwrap();
    lj_tags::read_cover(&src, lj_tags::MAX_COVER_BYTES)
        .unwrap()
        .map(|c| c.bytes)
}

#[test]
fn the_tag_editor_replaces_keeps_and_removes_the_cover_and_saves_it_into_the_file() {
    let root = scratch("tags");
    let r = renderer();
    let (mut a, t) = boot(&root);
    let picked = root.join("photo.jpg");
    photo(&picked);
    let before = std::fs::read(&t[0].path).unwrap();

    // Edit tags on the first track: the cover row, with nothing to remove yet.
    for m in run(a.update(Message::X(X::EditTags(Arc::from([0usize]))))) {
        let _ = a.update(m);
    }
    assert!(shows(&r, &a, s::info_cover()) && shows(&r, &a, s::cover_replace()));
    assert!(!shows(&r, &a, s::cover_keep()), "nothing chosen yet");
    let clicked = click_on(&r, &a, s::cover_replace());
    assert!(
        matches!(clicked.as_slice(), [Message::X(X::Cover(Ce::Pick))]),
        "{clicked:?}"
    );
    // The chooser's task is dropped unrun: it would open the system's dialog.
    drop(a.update(Message::X(X::Cover(Ce::Pick))));
    let g = a.dialog_generation();
    assert!(matches!(&a.x.dialog, Some(Dialog::Tags { form: Some(f), .. }) if f.cover.picking));
    for m in run(a.update(Message::X(X::Cover(Ce::Chosen(g, Some(picked.clone())))))) {
        let _ = a.update(m);
    }
    assert!(shows(&r, &a, s::cover_new()) && shows(&r, &a, s::cover_keep()));
    let Some(Dialog::Tags { form: Some(f), .. }) = &a.x.dialog else {
        panic!("the editor closed");
    };
    let CoverChoice::Replace(c) = &f.cover.choice else {
        panic!("no picked cover");
    };
    // The phone's rule: a photo becomes a JPEG at most 1000 a side, with a preview.
    assert_eq!(c.mime, "image/jpeg");
    let (w, h) = image::load_from_memory(&c.bytes)
        .unwrap()
        .into_rgb8()
        .dimensions();
    assert_eq!((w, h), (1000, 563));
    assert!(c.preview.is_some());
    let stored = c.bytes.clone();

    // Keep current: back to the file's cover (none), and nothing to save.
    let _ = a.update(click_on(&r, &a, s::cover_keep()).remove(0));
    assert!(shows(&r, &a, s::info_cover()));
    // A picture that is not a JPEG or PNG: the phone's words, and the choice stays.
    let junk = root.join("not-a-picture.png");
    std::fs::write(&junk, b"plain words").unwrap();
    for m in run(a.update(Message::X(X::Cover(Ce::Chosen(g, Some(junk)))))) {
        let _ = a.update(m);
    }
    assert!(shows(&r, &a, s::tag_bad_image()));
    assert_eq!(std::fs::read(&t[0].path).unwrap(), before);

    // Replace again and save: the file holds the picture, and its audio is as it was.
    for m in run(a.update(Message::X(X::Cover(Ce::Chosen(g, Some(picked.clone())))))) {
        let _ = a.update(m);
    }
    let save = click_on(&r, &a, s::save());
    assert!(
        matches!(save.as_slice(), [Message::X(X::Submit)]),
        "{save:?}"
    );
    for m in run(a.update(save.into_iter().next().unwrap())) {
        // The saved message only: its rescan and snackbar are not run.
        drop(a.update(m));
    }
    assert!(
        a.x.dialog.is_none(),
        "a save that wrote the file closes the editor"
    );
    assert_eq!(cover_of(&t[0].path), Some(stored));
    let after = std::fs::read(&t[0].path).unwrap();
    assert!(
        after.ends_with(&before[before.len() - 20_004..]),
        "audio kept"
    );
    // The file changed size or time: the thumbnails' key (path, size, time) is a new one.
    let meta = std::fs::metadata(&t[0].path).unwrap();
    let mtime = meta
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    assert_ne!(
        crate::covers::FileKey::of(&t[0].path, meta.len(), mtime),
        a.lib.songs[0].key
    );

    // Opened again: Remove is offered, and removing saves a file without a cover.
    for m in run(a.update(Message::X(X::EditTags(Arc::from([0usize]))))) {
        let _ = a.update(m);
    }
    let _ = a.update(click_on(&r, &a, s::remove()).remove(0));
    assert!(shows(&r, &a, s::cover_removed()));
    for m in run(a.update(click_on(&r, &a, s::save()).remove(0))) {
        drop(a.update(m));
    }
    assert_eq!(cover_of(&t[0].path), None);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn edit_album_opens_the_bulk_editor_over_the_album_with_its_fields_first_and_a_cover() {
    let root = scratch("album");
    let r = renderer();
    let (mut a, t) = boot(&root);
    let picked = root.join("photo.jpg");
    photo(&picked);
    let songs: Arc<[usize]> = Arc::from([0usize, 1]);
    let menu = a.album_menu(songs.clone());
    let Some(Act::X(X::EditAlbum(on))) = menu_action(&menu, s::edit_album()) else {
        panic!("Edit album is not enabled");
    };
    assert_eq!(&on[..], &songs[..]);
    for m in run(a.update(Message::X(X::EditAlbum(songs)))) {
        let _ = a.update(m);
    }
    assert!(matches!(
        &a.x.dialog,
        Some(Dialog::Bulk {
            scope: super::extra::BulkScope::Album,
            ..
        })
    ));
    let shown = texts(&r, &a);
    assert!(shown.iter().any(|(w, _)| w == s::edit_album()));
    let y = |words: &str| shown.iter().find(|(w, _)| w == words).map(|(_, b)| b.y);
    assert!(y(s::info_album()) < y(s::info_artist()), "the album leads");
    // The album shares "Covers": prefilled.
    let Some(Dialog::Bulk { form: Some(f), .. }) = &a.x.dialog else {
        panic!("no form");
    };
    let album = f
        .fields
        .iter()
        .find(|x| x.0 == super::tagform::Field::Album);
    assert_eq!(album.unwrap().1.value, "Covers");
    // A new cover for the whole album, saved into both files.
    drop(a.update(Message::X(X::Cover(Ce::Pick))));
    let g = a.dialog_generation();
    for m in run(a.update(Message::X(X::Cover(Ce::Chosen(g, Some(picked)))))) {
        let _ = a.update(m);
    }
    for m in run(a.update(click_on(&r, &a, s::save()).remove(0))) {
        drop(a.update(m));
    }
    assert!(a.x.dialog.is_none());
    let one = cover_of(&t[0].path).expect("a cover");
    assert_eq!(cover_of(&t[1].path), Some(one));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_playlist_takes_a_cover_of_its_own_and_gives_it_back() {
    let root = scratch("playlist");
    let r = renderer();
    let (mut a, t) = boot(&root);
    let picked = root.join("photo.jpg");
    photo(&picked);
    let pl =
        a.x.stores
            .create_playlist("Mine", &[t[0].id.0.clone()])
            .unwrap();
    let _ = a.update(Message::Go(Page::Playlist(PlRef::User(pl.id.clone()))));
    let menu = a.page_menu();
    assert!(matches!(
        menu_action(&menu, s::change_cover()),
        Some(Act::X(X::Cover(Ce::PlaylistPick(_))))
    ));
    assert!(
        !menu
            .iter()
            .any(|e| matches!(e, Entry::Item(i) if i.label == s::reset_playlist_cover())),
        "no cover of its own yet"
    );
    drop(a.update(Message::X(X::Cover(Ce::PlaylistPick(pl.id.clone())))));
    // One at a time: while it is picked, the menu item waits.
    assert!(menu_action(&a.page_menu(), s::change_cover()).is_none());
    for m in run(a.update(Message::X(X::Cover(Ce::PlaylistChosen(
        pl.id.clone(),
        Some(picked.clone()),
    ))))) {
        let _ = a.update(m);
    }
    let first =
        a.x.stores
            .playlist(&pl.id)
            .unwrap()
            .custom_artwork_ref
            .clone();
    let path = super::coverpick::playlist_cover_path(&a.deps.dirs.data, first.as_deref())
        .expect("a stored cover");
    // The phone's rule: a JPEG of at most 768 a side, in the data folder.
    let img = image::load_from_memory(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!((img.width(), img.height()), (768, 432));
    assert!(path.starts_with(a.deps.dirs.data.join("playlist-covers")));
    // The page and the list draw (the picture is read by the cover workers).
    assert!(!texts(&r, &a).is_empty());
    let _ = a.update(Message::Go(Page::Playlists));
    assert!(!texts(&r, &a).is_empty());
    let _ = a.update(Message::Go(Page::Playlist(PlRef::User(pl.id.clone()))));
    // A second picture takes its place, and the first is let go of.
    for m in run(a.update(Message::X(X::Cover(Ce::PlaylistChosen(
        pl.id.clone(),
        Some(picked),
    ))))) {
        let _ = a.update(m);
    }
    let second =
        a.x.stores
            .playlist(&pl.id)
            .unwrap()
            .custom_artwork_ref
            .clone();
    assert_ne!(first, second);
    assert!(path.exists(), "not before the new one is saved");
    a.settle_lists();
    assert!(!path.exists(), "the old cover is deleted");
    // Use automatic cover: the tracks' artwork again, and the picture is deleted.
    let Some(reset) = menu_action(&a.page_menu(), s::reset_playlist_cover()).cloned() else {
        panic!("Use automatic cover is not enabled");
    };
    let Act::X(m) = reset else {
        panic!("{reset:?}");
    };
    let _ = a.update(Message::X(m));
    a.settle_lists();
    assert_eq!(
        a.x.stores.playlist(&pl.id).unwrap().custom_artwork_ref,
        None
    );
    assert!(super::coverpick::stored_playlist_covers(&a.deps.dirs.data).is_empty());
    // A picture that is not one: nothing changes.
    let junk = root.join("junk.jpg");
    std::fs::write(&junk, b"words").unwrap();
    for m in run(a.update(Message::X(X::Cover(Ce::PlaylistChosen(
        pl.id.clone(),
        Some(junk),
    ))))) {
        drop(a.update(m));
    }
    assert_eq!(
        a.x.stores.playlist(&pl.id).unwrap().custom_artwork_ref,
        None
    );
    assert!(a.x.snack.is_some(), "the phone's words");
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// An album whose first song has no picture shows its next song's, as on the phone
/// (LibraryCatalog.kt:112).
#[test]
fn a_group_shows_the_first_picture_its_songs_have() {
    use crate::covers::Done;
    let root = scratch("group-picture");
    let (mut a, _) = boot(&root);
    let albums = &a.lib.catalog.albums;
    let album = albums.iter().find(|al| al.tracks.len() > 1);
    let songs = album.expect("an album of several songs").tracks.clone();
    let song = |a: &App, n: usize| a.lib.index_of(&songs[n]);
    assert_eq!(a.first_pictured(&songs), song(&a, 0));
    let key = a.lib.songs[song(&a, 0).unwrap()].key;
    let _ = a.update(Message::Covers(vec![Done::None { key }]));
    assert_eq!(a.first_pictured(&songs), song(&a, 1));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The words of a song whose file was away are read again once it plays.
#[test]
fn words_that_could_not_be_read_are_read_again_as_the_song_plays() {
    let root = scratch("words-away");
    let (mut a, t) = boot(&root);
    let id = t[0].id.0.clone();
    let mut state = lj_player::PlayerState {
        track: Some(lj_player::TrackDescriptor::from(&t[0])),
        ..Default::default()
    };
    let _ = a.update(Message::Player(Box::new(state.clone())));
    let _ = a.update(Message::LyricsUnread(id));
    assert!(a.lyrics_unread && matches!(a.lyrics, Some((_, None))));
    // Still at rest: not asked again and again.
    let _ = a.update(Message::Player(Box::new(state.clone())));
    assert!(a.lyrics_unread);
    state.playing = true;
    let _ = a.update(Message::Player(Box::new(state)));
    assert!(!a.lyrics_unread, "asked for again");
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The automatic picture is the first song's that has one, as on the phone
/// (PlaylistsTab.kt:375, :444): songs the cover workers found to have none are passed over, the
/// first one not known yet is the one asked for, and the walk stops after `PICTURE_WALK` songs.
#[test]
fn a_playlist_without_a_cover_of_its_own_wears_the_first_song_that_has_one() {
    use super::cover_edit::PICTURE_WALK;
    use crate::covers::Done;
    let root = scratch("first-picture");
    let r = renderer();
    let (mut a, t) = boot(&root);
    let index = |a: &App, id: &str| *a.lib.by_id.get(id).expect("a library song");
    // Two fillers without files, then a real file.
    let ids: Vec<String> = [&t[2], &t[3], &t[0]]
        .iter()
        .map(|x| x.id.0.clone())
        .collect();
    let pl = a.x.stores.create_playlist("Mixed", &ids).unwrap();
    let songs: Vec<usize> = ids.iter().map(|id| index(&a, id)).collect();
    // Nothing is known yet: the first song is the one asked for.
    assert_eq!(a.first_with_picture(songs.iter().copied()), Some(songs[0]));
    // The workers answer that it has none: the next one is asked for, and so on.
    for (n, &song) in songs.iter().enumerate().take(2) {
        let key = a.lib.songs[song].key;
        let _ = a.update(Message::Covers(vec![Done::None { key }]));
        assert_eq!(
            a.first_with_picture(songs.iter().copied()),
            Some(songs[n + 1])
        );
    }
    // The list and the page draw with it.
    let _ = a.update(Message::Go(Page::Playlists));
    assert!(!texts(&r, &a).is_empty());
    let _ = a.update(Message::Go(Page::Playlist(PlRef::User(pl.id.clone()))));
    assert!(!texts(&r, &a).is_empty());
    // Every song known to have none: no picture, the placeholder.
    let last = a.lib.songs[songs[2]].key;
    let _ = a.update(Message::Covers(vec![Done::None { key: last }]));
    assert_eq!(a.first_with_picture(songs.iter().copied()), None);
    // The walk's bound: past PICTURE_WALK songs without a picture, nothing more is asked for.
    let fresh = index(&a, &t[4].id.0);
    let mut long: Vec<usize> = std::iter::repeat_n(songs[0], PICTURE_WALK).collect();
    long.push(fresh);
    assert_eq!(a.first_with_picture(long.iter().copied()), None);
    assert_eq!(a.first_with_picture(long[1..].iter().copied()), Some(fresh));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}
