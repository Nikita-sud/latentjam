// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! "Delete from device" in the real window over a library of small files in a temp folder: the
//! menus' item, the phone's question with the desktop's Trash words, the delete itself into a
//! fake Trash (a folder of the test's own: the system's Trash is never touched here), the
//! snackbar, a refusal outside the library's folders and a file the Trash will not take.
//! Nothing plays; the clock is pinned.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use iced::advanced::layout::{Layout, Limits};
use iced::advanced::renderer::Headless;
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{clipboard, Shell};
use iced::{mouse, Pixels, Point, Rectangle, Size};
use lj_core::{AppDirs, Track, TrackId};
use lj_player::{Player, PlayerConfig, PlayerCore};

use super::delete::{ask_title, ask_words, Ask};
use super::extra::{Dialog, X};
use super::library::Lib;
use super::*;
use crate::strings as s;
use crate::ui::menu::Entry;
use crate::Deps;

pub(super) fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-delete-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    crate::test_wait::gone_after_test(&dir);
    for sub in ["data", "cache", "music", "trash", "elsewhere"] {
        std::fs::create_dir_all(dir.join(sub)).expect("a scratch folder");
    }
    dir
}

/// The program's parts as `main` joins them, over a silent output and no analysis models.
fn deps(root: &Path) -> Deps {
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
    let smart = Arc::new(lj_smart_service::SmartService::start(
        lj_smart_service::ServiceConfig::new(dirs.data.clone()),
    ));
    let player = Arc::new(Player::start(core));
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

/// More tracks than For You leaves out as queued next, each a small file of its own (not
/// music: nothing reads them) under `music/`; the last one lies outside the library's folder.
pub(super) fn tracks(root: &Path) -> Vec<Track> {
    let n = lj_foryou::inputs::FOR_YOU_QUEUED_EXCLUSION + 8;
    (0..n)
        .map(|i| {
            let path = if i + 1 == n {
                root.join("elsewhere/outside.mp3")
            } else {
                root.join(format!("music/t{i:02}.mp3"))
            };
            std::fs::write(&path, format!("file {i}")).expect("a track's file");
            // An .lrc beside the first: the phone has no rule for it, and it stays.
            if i == 0 {
                std::fs::write(path.with_extension("lrc"), "[00:00.00]x").expect("lyrics");
            }
            Track {
                id: TrackId(path.to_string_lossy().into_owned()),
                path,
                title: format!("Song {i}"),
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
                file_size: 6,
                mtime_ms: 0,
                added_ms: 0,
            }
        })
        .collect()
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

pub(super) fn renderer() -> iced::Renderer {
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

fn click(r: &iced::Renderer, app: &App, at: Point) -> Vec<Message> {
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

/// Runs a Task the window gave to its end: the messages it produces.
pub(super) fn finish(task: iced::Task<Message>) -> Vec<Message> {
    use iced::futures::StreamExt as _;
    let Some(stream) = iced_runtime::task::into_stream(task) else {
        return Vec::new();
    };
    iced::futures::executor::block_on(
        stream
            .filter_map(|action| async move {
                match action {
                    iced_runtime::Action::Output(m) => Some(m),
                    _ => None,
                }
            })
            .collect(),
    )
}

pub(super) fn shows(r: &iced::Renderer, app: &App, words: &str) -> bool {
    texts(r, app).iter().any(|(t, _)| t == words)
}

/// Clicks the last text `words` shown (a dialog's button is drawn over the page).
pub(super) fn press(r: &iced::Renderer, app: &App, words: &str) -> Vec<Message> {
    let shown = texts(r, app);
    let at = shown
        .iter()
        .rev()
        .find(|(t, _)| t == words)
        .map(|(_, b)| b.center())
        .unwrap_or_else(|| panic!("{words:?} is not on the page: {shown:?}"));
    click(r, app, at)
}

/// The fake Trash: moves a file into `root/trash` and notes it; the files named in `refuse`
/// it will not take (as a Trash on a full or read-only disk).
fn fake_trash(root: &Path, refuse: &[PathBuf]) -> (super::delete::Trash, Arc<Mutex<Vec<PathBuf>>>) {
    let taken = Arc::new(Mutex::new(Vec::new()));
    let noted = Arc::clone(&taken);
    let bin = root.join("trash");
    let refuse = refuse.to_vec();
    let trash: super::delete::Trash = Arc::new(move |p: &Path| {
        if refuse.iter().any(|r| r == p) {
            return Err(std::io::Error::other("this Trash is full"));
        }
        std::fs::rename(p, bin.join(p.file_name().expect("a file name")))?;
        noted.lock().unwrap().push(p.to_path_buf());
        Ok(())
    });
    (trash, taken)
}

/// The window over the library (its folder `music/`), on the Tracks page.
pub(super) fn window(
    root: &Path,
    tracks: &[Track],
    refuse: &[PathBuf],
) -> (App, Arc<Mutex<Vec<PathBuf>>>) {
    let (mut a, _) = App::boot(deps(root));
    a.set_clock(crate::app::clock::Clock::pinned(
        1_797_424_200_000,
        lj_platform::LocalZone::utc_fallback(),
    ));
    a.library
        .add_folder(root.join("music"))
        .expect("the library's folder");
    let (trash, taken) = fake_trash(root, refuse);
    a.x.delete.trash = trash;
    let lib = Lib::build(Arc::from(tracks.to_vec()));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    a.size = Size::new(1280.0, 900.0);
    let _ = a.update(Message::Go(Page::Tracks));
    (a, taken)
}

/// The song number of the track at `path`.
pub(super) fn song(a: &App, path: &Path) -> usize {
    (0..a.lib.core.len())
        .find(|&i| a.lib.core[i].path == path)
        .expect("the track is in the library")
}

/// The asked delete: the dialog's Delete pressed and its thread run; the messages after it.
fn confirm(r: &iced::Renderer, a: &mut App) -> Vec<Message> {
    let mut after = Vec::new();
    for m in press(r, a, s::delete()) {
        assert!(matches!(m, Message::X(X::ConfirmDelete)), "{m:?}");
        after.extend(finish(a.update(m)));
    }
    after
}

fn delete_item(entries: &[Entry<Act>]) -> Option<Act> {
    entries.iter().find_map(|e| match e {
        Entry::Item(i) if i.label == s::delete_from_device() => Some(i.action.clone()),
        _ => None,
    })?
}

#[test]
fn one_track_is_asked_about_then_goes_to_the_trash_and_leaves_the_library() {
    let root = scratch("one");
    let tracks = tracks(&root);
    let r = renderer();
    let (mut a, taken) = window(&root, &tracks, &[]);
    let first = &tracks[0].path;
    let n = song(&a, first);

    // The track's menu has the item, enabled, with its key.
    let list: Arc<[usize]> = (0..a.lib.core.len()).collect();
    let pos = list.iter().position(|&i| i == n).unwrap();
    let act = delete_item(&a.track_menu(list, pos)).expect("Delete from device is on");
    let _ = a.update(Message::Act(act));
    let Some(Dialog::Delete(ask)) = &a.x.dialog else {
        panic!("the question first")
    };
    let ask: Ask = (**ask).clone();
    assert_eq!(ask.targets.len(), 1);
    // The phone's title; the desktop's words: the Trash, not "cannot be undone".
    assert!(shows(&r, &a, s::delete_track_title()));
    let words = ask_words(&ask);
    assert!(
        words.contains("Song 0") && words.contains("Trash"),
        "{words}"
    );
    assert!(shows(&r, &a, &words));
    assert!(
        std::fs::metadata(first).is_ok(),
        "nothing goes before the answer"
    );

    let after = confirm(&r, &mut a);
    assert_eq!(*taken.lock().unwrap(), vec![first.clone()]);
    assert!(!first.exists());
    assert_eq!(
        std::fs::read(root.join("trash/t00.mp3")).unwrap(),
        b"file 0"
    );
    // The lyrics beside it stay: the phone has no rule for them.
    assert!(first.with_extension("lrc").exists());
    for m in after {
        let _ = a.update(m);
    }
    assert!(a.x.dialog.is_none());
    assert_eq!(
        a.x.snack.as_ref().map(|s| s.text.as_str()),
        Some(s::track_deleted())
    );
    // The library is read again from the folder: the file is gone from it.
    assert!(a.scanning.is_some(), "a scan follows");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cancel_leaves_every_file() {
    let root = scratch("cancel");
    let tracks = tracks(&root);
    let r = renderer();
    let (mut a, taken) = window(&root, &tracks, &[]);
    let songs: Arc<[usize]> = [song(&a, &tracks[1].path), song(&a, &tracks[2].path)].into();
    let _ = a.update(Message::X(X::Delete(songs)));
    let Some(Dialog::Delete(ask)) = &a.x.dialog else {
        panic!("the question first")
    };
    let title = ask_title(ask);
    assert!(shows(&r, &a, &title), "{title}");
    for m in press(&r, &a, s::cancel()) {
        let _ = a.update(m);
    }
    assert!(a.x.dialog.is_none());
    assert!(taken.lock().unwrap().is_empty());
    assert!(tracks[1].path.exists() && tracks[2].path.exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn shift_del_asks_about_the_selection_and_a_file_the_trash_refuses_stays() {
    let root = scratch("bulk");
    let tracks = tracks(&root);
    let r = renderer();
    let refused = tracks[3].path.clone();
    let (mut a, taken) = window(&root, &tracks, std::slice::from_ref(&refused));
    // Three rows selected, the second of them the one the Trash refuses.
    let rows: Vec<usize> = [2, 3, 4]
        .iter()
        .map(|&i| {
            let n = song(&a, &tracks[i].path);
            a.page_songs().iter().position(|&s| s == n).unwrap()
        })
        .collect();
    for &row in &rows {
        a.list.sel.click(
            row,
            crate::ui::selection::Mods {
                toggle: true,
                range: false,
            },
        );
    }
    let _ = a.key_delete_from_device();
    let Some(Dialog::Delete(ask)) = &a.x.dialog else {
        panic!("the question first")
    };
    assert_eq!(ask.targets.len(), 3);
    let words = ask_words(ask);
    assert!(words.contains('3') && words.contains("Trash"), "{words}");
    assert!(shows(&r, &a, &words));

    let after = confirm(&r, &mut a);
    assert_eq!(
        *taken.lock().unwrap(),
        vec![tracks[2].path.clone(), tracks[4].path.clone()]
    );
    assert!(refused.exists(), "a file the Trash did not take stays");
    for m in after {
        let _ = a.update(m);
    }
    let summary = crate::i18n::fmt(
        crate::i18n::tmpl::track_delete_summary(),
        &[&2usize, &0usize, &1usize, &0usize],
    );
    assert_eq!(a.x.snack.as_ref().map(|s| s.text.clone()), Some(summary));
    assert!(a.list.sel.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_file_outside_the_librarys_folders_is_refused_and_nothing_is_changed() {
    let root = scratch("outside");
    let tracks = tracks(&root);
    let r = renderer();
    let (mut a, taken) = window(&root, &tracks, &[]);
    let outside = tracks.last().unwrap().path.clone();
    let _ = a.update(Message::X(X::Delete([song(&a, &outside)].into())));
    let after = confirm(&r, &mut a);
    assert!(
        taken.lock().unwrap().is_empty(),
        "the Trash is not even asked"
    );
    assert!(outside.exists());
    let scanning = a.scanning.is_some();
    for m in after {
        let _ = a.update(m);
    }
    assert_eq!(a.scanning.is_some(), scanning, "no scan: nothing went");
    let failed = if cfg!(windows) {
        s::delete_failed_bin()
    } else {
        s::delete_failed_trash()
    };
    assert_eq!(a.x.snack.as_ref().map(|s| s.text.as_str()), Some(failed));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_file_another_track_plays_through_a_link_stays_and_the_snackbar_says_why() {
    let root = scratch("linked");
    let mut tracks = tracks(&root);
    // One more track: a link in the library's folder to the first track's file.
    let link = root.join("music/link.mp3");
    std::os::unix::fs::symlink(&tracks[0].path, &link).expect("a link");
    let mut linked = tracks[0].clone();
    linked.id = TrackId(link.to_string_lossy().into_owned());
    linked.path = link.clone();
    linked.title = "Linked".into();
    tracks.push(linked);
    let r = renderer();
    let (mut a, taken) = window(&root, &tracks, &[]);
    let real = tracks[0].path.clone();
    let _ = a.update(Message::X(X::Delete([song(&a, &real)].into())));
    let after = confirm(&r, &mut a);
    assert!(taken.lock().unwrap().is_empty(), "the Trash is not asked");
    assert_eq!(
        std::fs::read(&link).unwrap(),
        b"file 0",
        "the link still plays"
    );
    for m in after {
        let _ = a.update(m);
    }
    let note = crate::i18n::fmt(crate::i18n::tmpl::delete_kept_same(), &[&1usize]);
    assert_eq!(a.x.snack.as_ref().map(|s| s.text.clone()), Some(note));

    // The link itself goes, and only the link.
    let _ = a.update(Message::X(X::Delete([song(&a, &link)].into())));
    let after = confirm(&r, &mut a);
    assert_eq!(*taken.lock().unwrap(), vec![link.clone()]);
    assert_eq!(std::fs::read(&real).unwrap(), b"file 0", "the file stays");
    for m in after {
        let _ = a.update(m);
    }
    assert_eq!(
        a.x.snack.as_ref().map(|s| s.text.as_str()),
        Some(s::track_deleted())
    );
    let _ = std::fs::remove_dir_all(&root);
}
