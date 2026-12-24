// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Starts from every page of the real window, played for real into a silent output: what the
//! history says each listen came from. Synthetic files in a temp folder only.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lj_core::{AppDirs, Track};
use lj_player::{Player, PlayerConfig, PlayerCore, PlayerState};

use super::extra::{FolderPlay, PlRef, X};
use super::library::Lib;
use super::*;
use crate::Deps;

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("lj-source-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    crate::test_wait::gone_after_test(&root);
    for sub in ["data", "cache", "music/One/Two"] {
        std::fs::create_dir_all(root.join(sub)).unwrap();
    }
    root
}

/// Silent MPEG frames, a minute of them.
fn mp3() -> Vec<u8> {
    let mut out = Vec::new();
    for _ in 0..60 * 44_100 / 1152 {
        out.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
        out.extend_from_slice(&[0; 413]);
    }
    out
}

/// Two songs in `One`, one in `One/Two`; the last without an artist, an album or a genre.
fn tracks(root: &Path) -> Vec<Track> {
    ["One/a.mp3", "One/b.mp3", "One/Two/c.mp3"]
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            let path = root.join("music").join(name);
            std::fs::write(&path, mp3()).unwrap();
            let tagged = i < 2;
            Track {
                id: lj_core::track_key(&path),
                path,
                title: format!("Song {i}"),
                artists: tagged.then(|| "Ann".to_string()).into_iter().collect(),
                credit: None,
                album: tagged.then(|| "First".to_string()),
                album_artist: None,
                track_number: Some(i as u32 + 1),
                disc_number: None,
                year: None,
                original_year: None,
                genre: tagged.then(|| "Jazz".to_string()),
                duration_ms: 60_000,
                file_size: 0,
                mtime_ms: 0,
                added_ms: 0,
            }
        })
        .collect()
}

fn app(root: &Path) -> App {
    let dirs = AppDirs {
        data: root.join("data"),
        cache: root.join("cache"),
    };
    let core = PlayerCore::new(
        PlayerConfig {
            data_dir: Some(dirs.data.clone()),
            ..PlayerConfig::default()
        },
        Arc::new(lj_audio::AppDecoders),
        Box::new(lj_audio::NullOutput::new(None)),
    );
    let mut config = lj_app_analysis::Config::for_app(dirs.data.clone());
    config.models_dir = Some(root.join("models"));
    let (mut app, _) = App::boot(Deps {
        tag_reader: Arc::new(lj_audio::OwnTagReader),
        player: Arc::new(Player::start(core)),
        analysis: Arc::new(lj_app_analysis::Analysis::start(config)),
        smart: Arc::new(lj_smart_service::SmartService::start(
            lj_smart_service::ServiceConfig::new(dirs.data.clone()),
        )),
        outside: Default::default(),
        writing: Default::default(),
        dirs,
    });
    let lib = Lib::build(Arc::from(tracks(root)));
    let _ = app.update(Message::LibraryReady(app.scan_generation, Arc::new(lib)));
    app
}

/// Does `start`, waits until what it started sounds, and gives the window the player's state.
fn heard(app: &mut App, what: &str, start: impl FnOnce(&mut App)) -> PlayerState {
    let before = app.deps.player.state().user_starts;
    start(app);
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        let s = app.deps.player.state();
        assert!(s.last_error.is_none(), "{what}: {:?}", s.last_error);
        if s.user_starts > before && s.playing && s.position_ms > 100 {
            let _ = app.update(Message::Player(Box::new(s.clone())));
            return s;
        }
        assert!(Instant::now() < until, "{what}: nothing plays");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The parents of the listens in the log, in their order, each with where it was picked.
fn parents(root: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(root.join("data/listening_history.log")).unwrap();
    text.lines()
        .map(|line| {
            let event = lj_history::types::ListenEvent::parse(line).expect("a listen");
            let origin = event.origin.expect("its origin");
            assert_eq!(
                origin.pick_surface,
                Some(lj_player::PickSurface::Collection),
                "{line}"
            );
            (origin.parent_id).map_or_else(|| "-".to_string(), |p| p.to_string())
        })
        .collect()
}

#[test]
fn a_start_from_every_page_tells_the_history_its_collection() {
    let root = scratch("parents");
    let mut a = app(&root);
    let ids: Vec<String> = a.lib.core.iter().map(|t| t.id.0.clone()).collect();
    let list = (a.x.stores.create_playlist("Evening", &ids)).unwrap().id;
    let album = a.lib.album_key(0).unwrap();
    let mut want: Vec<String> = Vec::new();
    let row = |a: &mut App| {
        let _ = a.update(Message::Row(RowEvent::Double(0)));
    };
    let (ann, jazz) = (Some("Ann".to_string()), Some("Jazz".to_string()));
    for (page, parent) in [
        (Page::Tracks, "-".to_string()),
        (Page::Album(album.clone()), format!("album:{album}")),
        (Page::Artist(ann), "artist:Ann".into()),
        (Page::Artist(None), "artist:".into()),
        (Page::Genre(jazz), "genre:Jazz".into()),
        (
            Page::Playlist(PlRef::User(list.clone())),
            format!("playlist:{list}"),
        ),
        (
            Page::Playlist(PlRef::Auto(
                lj_library::auto_playlists::AutoPlaylistKind::RecentlyAdded,
            )),
            "auto:RECENTLY_ADDED".into(),
        ),
    ] {
        let _ = a.update(Message::Go(page.clone()));
        heard(&mut a, &format!("{page:?}"), row);
        want.push(parent);
    }

    // Play, Shuffle and SMART of an album are its own as well.
    let _ = a.update(Message::Go(Page::Album(album.clone())));
    let songs = a.page_songs();
    for act in [
        Act::Play(songs.clone(), 0),
        Act::Shuffle(songs.clone()),
        Act::SmartFrom(songs.clone(), 0),
    ] {
        heard(&mut a, &format!("{act:?}"), |a| {
            let _ = a.update(Message::Act(act.clone()));
        });
        want.push(format!("album:{album}"));
    }

    let _ = a.update(Message::Act(Act::Mode(lj_player::ShuffleMode::Off)));

    // A row in a folder: the folder's own tracks. The folder's Play: all below it.
    fn holding_two(node: &lj_library::folder_tree::FolderNode) -> Option<String> {
        if node.tracks.len() == 2 {
            return Some(node.key.clone());
        }
        node.folders.iter().find_map(|f| holding_two(f))
    }
    let tree = lj_library::folder_tree::FolderTree::build(&a.lib.tracks);
    let key = holding_two(&tree.root).expect("the folder One");
    let _ = a.update(Message::Go(Page::Folder(key.clone())));
    assert_eq!(
        a.x.folder.as_ref().map(|f| f.key.clone()),
        Some(key.clone())
    );
    let s = heard(&mut a, "a folder's row", |a| {
        let first = a.list.sections.folders;
        let _ = a.update(Message::Row(RowEvent::Double(first)));
    });
    assert_eq!(s.queue.len(), 2);
    want.push(format!("foldertracks:{key}"));
    let s = heard(&mut a, "a folder's Play", |a| {
        let _ = a.update(Message::X(X::PlayFolder(FolderPlay::Play, None)));
    });
    assert_eq!(s.queue.len(), 3);
    want.push(format!("foldertree:{key}"));
    // A row of the flat list: the folder's own songs only.
    a.settings.folders_as_list = true;
    let _ = a.update(Message::Go(Page::Folders));
    let s = heard(&mut a, "a folder row's Play", |a| {
        let _ = a.update(Message::X(X::PlayFolder(
            FolderPlay::Play,
            Some(key.clone()),
        )));
    });
    assert_eq!(s.queue.len(), 2);
    want.push(format!("foldertracks:{key}"));

    a.deps.player.shutdown();
    assert_eq!(parents(&root), want);
    let _ = std::fs::remove_dir_all(&root);
}

/// "Playing from" after a restart, and where a click on it goes (`openQueueSource`): the page the
/// queue was started on, found by its identity; the queue when it is no longer there.
#[test]
fn playing_from_comes_back_after_a_restart_and_opens_its_source() {
    let root = scratch("open");
    let mut a = app(&root);
    let ids: Vec<String> = a.lib.core.iter().map(|t| t.id.0.clone()).collect();
    let list = (a.x.stores.create_playlist("Evening", &ids)).unwrap().id;
    let page = Page::Playlist(PlRef::User(list.clone()));
    let _ = a.update(Message::Go(page.clone()));
    heard(&mut a, "the playlist", |a| {
        let _ = a.update(Message::Row(RowEvent::Double(0)));
    });
    a.deps.player.shutdown();
    a.settle_lists();
    drop(a);

    let mut a = app(&root);
    a.ps = a.deps.player.state();
    assert_eq!(a.playing_from(), "Evening");
    a.x.stores.rename_playlist(&list, "Night").unwrap();
    assert_eq!(
        a.playing_from(),
        "Night",
        "a renamed playlist, as it is called now"
    );
    let _ = a.update(Message::Go(Page::Tracks));
    a.big = true;
    let _ = a.update(Message::OpenSource);
    assert_eq!((&a.page, a.big), (&page, false));
    a.x.stores.delete_playlist(&list, false).unwrap();
    assert_eq!(a.playing_from(), "Evening");
    let _ = a.update(Message::Go(Page::Tracks));
    let _ = a.update(Message::OpenSource);
    assert_eq!((&a.page, a.panel), (&Page::Tracks, Some(Panel::Queue)));

    // A search by its words, found again.
    let _ = a.update(Message::SearchInput("Song".into()));
    let source = a.page_source();
    a.ps.source = source.map(Arc::new);
    assert_eq!(a.playing_from(), "Song");
    let _ = a.update(Message::Go(Page::Tracks));
    let _ = a.update(Message::OpenSource);
    assert_eq!((&a.page, a.search.as_str()), (&Page::Search, "Song"));

    // Named by an earlier version, or by another spelling.
    for (saved, page) in [
        (
            "album:album:v2:5:first:artist:4:ann ",
            Page::Album(a.lib.album_key(0).unwrap()),
        ),
        ("artist:ann ", Page::Artist(Some("Ann".into()))),
        ("genre: Jazz", Page::Genre(Some("Jazz".into()))),
    ] {
        let source = lj_player::QueueSource {
            reference: Some(saved.into()),
            ..lj_player::QueueSource::of(lj_player::QueueSourceKind::LibraryGroup)
        };
        a.ps.source = Some(Arc::new(source));
        let _ = a.update(Message::Go(Page::Statistics));
        let _ = a.update(Message::OpenSource);
        assert_eq!(a.page, page, "{saved}");
    }

    // Every library group is found again by what it was named.
    let folder = lj_library::folder_tree::FolderTree::build(&a.lib.tracks);
    let mut pages = vec![
        Page::Tracks,
        Page::Map,
        Page::ForYou,
        Page::Album(a.lib.album_key(0).unwrap()),
        Page::Folder(
            folder
                .root
                .folders
                .first()
                .map_or_else(|| folder.root.key.clone(), |f| f.key.clone()),
        ),
        Page::Playlist(PlRef::Auto(
            lj_library::auto_playlists::AutoPlaylistKind::MostPlayed,
        )),
    ];
    pages.extend((0..a.lib.catalog.artists.len()).map(|i| Page::Artist(a.lib.artist_tag(i))));
    pages.extend((0..a.lib.catalog.genres.len()).map(|i| Page::Genre(a.lib.genre_tag(i))));
    for page in pages {
        let _ = a.update(Message::Go(page.clone()));
        let source = match &page {
            Page::Folder(_) => a.folder_source(None),
            _ => a.page_source(),
        };
        a.ps.source = source.map(Arc::new);
        assert!(!a.playing_from().is_empty(), "{page:?}");
        let _ = a.update(Message::Go(Page::Statistics));
        let _ = a.update(Message::OpenSource);
        assert_eq!(a.page, page);
    }
    a.deps.player.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}

/// The window tells the player what each scan found: a file it saw gone leaves the queue.
#[test]
fn a_finished_scan_takes_gone_files_out_of_the_queue() {
    let root = scratch("rescan");
    let mut a = app(&root);
    let _ = a.update(Message::Go(Page::Tracks));
    let s = heard(&mut a, "the tracks", |a| {
        let _ = a.update(Message::Row(RowEvent::Double(0)));
    });
    assert_eq!(s.queue.len(), 3);
    let found: Arc<[Track]> = a.lib.core.iter().take(2).cloned().collect();
    let _ = a.update(Message::ScanFinished(
        a.scan_generation,
        found,
        Arc::default(),
        Arc::new(lj_core::ScanReach::everywhere()),
    ));
    let until = Instant::now() + Duration::from_secs(30);
    while a.deps.player.state().queue.len() != 2 {
        assert!(
            Instant::now() < until,
            "the queue keeps a file that is gone"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    a.deps.player.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}
