// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window around an edit of the playing song's file, the editor of several files closed while
//! it reads them, and where the window was when the program ends. The clock is pinned and nothing
//! plays.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::{window, Point, Size, Task};
use lj_core::Track;
use lj_player::TrackDescriptor;

use super::delete_tests::{finish, scratch, tracks, window as window_over};
use super::extra::{Dialog, X};
use super::library::Lib;
use super::tagform::Saved;
use super::{App, Message, Panel};
use crate::place;

/// A window with the first song playing, its words `old words` in the `.lrc` beside it, read and
/// shown.
fn playing(root: &Path) -> (App, Vec<Track>, PathBuf) {
    let tracks = tracks(root);
    let song = &tracks[0].path;
    std::fs::write(song, super::tag_e2e::mp3("Song 0", "Artist", "Album")).unwrap();
    let lrc = song.with_extension("lrc");
    std::fs::write(&lrc, "[00:01.00]old words").unwrap();
    let (mut a, _) = window_over(root, &tracks, &[]);
    a.ps.track = Some(TrackDescriptor::from(&tracks[0]));
    a.panel = Some(Panel::Lyrics);
    let read = a.load_lyrics();
    assert_eq!(take_lyrics(&mut a, read), 1);
    assert_eq!(words(&a), Some("old words"));
    (a, tracks, lrc)
}

fn words(a: &App) -> Option<&str> {
    let (_, lyrics) = a.lyrics.as_ref()?;
    Some(lyrics.as_ref()?.lines.first()?.text.as_str())
}

/// Runs `task` to its end and gives the window the lyrics it read; how many times it read some.
fn take_lyrics(a: &mut App, task: Task<Message>) -> usize {
    let mut n = 0;
    for m in finish(task) {
        if matches!(m, Message::Lyrics(..)) {
            n += 1;
            let _ = a.update(m);
        }
    }
    n
}

#[test]
fn a_save_shows_the_playing_songs_new_words_where_the_old_ones_were() {
    let root = scratch("edit-lyrics");
    let (mut a, _, lrc) = playing(&root);
    // The listener scrolled the list by hand.
    let _ = a.update(Message::LyricsHand(false));
    std::fs::write(&lrc, "[00:01.00]new words").unwrap();
    // The save of an editor closed since.
    let save = a.x.dialog_for + 1;
    let task = a.update(Message::X(X::Saved(save, vec![Saved::Done])));
    assert_eq!(words(&a), Some("old words"), "until the new ones are read");
    assert_eq!(take_lyrics(&mut a, task), 1);
    assert_eq!(words(&a), Some("new words"));
    let now = a.clock.steady_ms();
    assert!(a.lyrics_follow.held(now), "the list stays where it was put");

    let task = a.update(Message::X(X::Saved(save, vec![Saved::Nothing])));
    assert_eq!(take_lyrics(&mut a, task), 0, "nothing was written");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn words_edited_outside_the_program_show_once_the_library_is_read_again() {
    let root = scratch("edit-lyrics-outside");
    let (mut a, mut tracks, lrc) = playing(&root);
    let read_again = |a: &mut App, g: u64, tracks: &[Track]| {
        let lib = Arc::new(Lib::build(Arc::from(tracks.to_vec())));
        let task = a.update(Message::LibraryReady(g, lib));
        let kept = words(a).map(String::from);
        (kept, take_lyrics(a, task))
    };
    let now = a.scan_generation;
    let old = Some("old words".to_string());
    // The listener scrolled the list by hand; the same words read again leave it there.
    let _ = a.update(Message::LyricsHand(false));
    assert_eq!(read_again(&mut a, now, &tracks), (old.clone(), 1));
    assert_eq!(words(&a), Some("old words"));
    let at = a.clock.steady_ms();
    assert!(a.lyrics_follow.held(at), "the list stays where it was put");

    // Only the `.lrc` is another one: the song's own file is as it was.
    std::fs::write(&lrc, "[00:01.00]new words").unwrap();
    assert_eq!(read_again(&mut a, now, &tracks), (old, 1));
    assert_eq!(words(&a), Some("new words"));

    // Taken away, and put there again.
    std::fs::remove_file(&lrc).unwrap();
    assert_eq!(read_again(&mut a, now, &tracks).1, 1);
    assert_eq!(words(&a), None);
    std::fs::write(&lrc, "[00:01.00]added words").unwrap();
    assert_eq!(read_again(&mut a, now, &tracks), (None, 1));
    assert_eq!(words(&a), Some("added words"));

    // A library from before the scan under way: only an edit of the song itself.
    a.scan_generation += 1;
    assert_eq!(read_again(&mut a, now, &tracks).1, 0);
    tracks[0].mtime_ms += 1;
    assert_eq!(read_again(&mut a, now, &tracks).1, 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn words_asked_for_before_an_edit_do_not_come_after_the_new_ones() {
    let root = scratch("edit-lyrics-order");
    let (mut a, tracks, lrc) = playing(&root);
    let before = a.load_lyrics();
    std::fs::write(&lrc, "[00:01.00]new words").unwrap();
    let after = a.load_lyrics();
    assert_eq!(take_lyrics(&mut a, after), 1);
    assert_eq!(take_lyrics(&mut a, before), 0, "the last one asked counts");
    assert_eq!(words(&a), Some("new words"));
    // Another song's words go at once.
    a.ps.track = Some(TrackDescriptor::from(&tracks[1]));
    drop(a.load_lyrics());
    assert!(a.lyrics.is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_editor_of_several_files_stops_reading_however_it_is_closed() {
    let root = scratch("edit-bulk-closed");
    let tracks = tracks(&root);
    let (mut a, _) = window_over(&root, &tracks, &[]);
    let open = |a: &mut App| {
        drop(a.update(Message::X(X::EditTags(Arc::from([0usize, 1, 2])))));
        let Some(Dialog::Bulk { reading, .. }) = &a.x.dialog else {
            panic!("the editor is open");
        };
        Arc::downgrade(reading)
    };
    let first = open(&mut a);
    assert_eq!(first.strong_count(), 1);
    let _ = a.update(Message::X(X::Cancel));
    assert_eq!(first.strong_count(), 0, "cancelled");
    let second = open(&mut a);
    let third = open(&mut a);
    assert_eq!((second.strong_count(), third.strong_count()), (0, 1));
    let _ = a.update(Message::X(X::Info(0)));
    assert_eq!(third.strong_count(), 0, "another dialog in its place");
    let _ = std::fs::remove_dir_all(&root);
}

/// Runs `task` and all that comes of it with a window that says it is in `mode` and, where that is
/// asked, whether it is `maximised`. Without `at_rest` the program ends before the place is
/// written half a second later.
fn run(a: &mut App, task: Task<Message>, mode: window::Mode, maximised: bool, at_rest: bool) {
    use iced::futures::{executor::block_on, StreamExt as _};
    use iced_runtime::{window::Action as Ask, Action};
    let mut tasks = vec![task];
    while let Some(task) = tasks.pop() {
        let Some(mut stream) = iced_runtime::task::into_stream(task) else {
            continue;
        };
        while let Some(action) = block_on(stream.next()) {
            match action {
                Action::Window(Ask::GetMode(_, answer)) => {
                    let _ = answer.send(mode);
                }
                Action::Window(Ask::GetMaximized(_, answer)) => {
                    let _ = answer.send(maximised);
                }
                Action::Output(Message::SavePlace(_)) if !at_rest => {}
                Action::Output(m) => tasks.push(a.update(m)),
                _ => {}
            }
        }
    }
}

/// How many times `task` asks the window for its mode; it gets no answer.
fn questions(task: Task<Message>) -> usize {
    use iced::futures::{executor::block_on, StreamExt as _};
    use iced_runtime::{window::Action as Ask, Action};
    let Some(mut stream) = iced_runtime::task::into_stream(task) else {
        return 0;
    };
    let mut n = 0;
    while let Some(action) = block_on(stream.next()) {
        n += usize::from(matches!(action, Action::Window(Ask::GetMode(..))));
    }
    n
}

#[test]
fn a_window_moved_just_before_the_end_opens_there_again() {
    if std::env::var_os("LATENTJAM_WINDOW").is_some() {
        return;
    }
    let root = scratch("edit-place");
    let (mut a, _) = window_over(&root, &[], &[]);
    let data = root.join("data");
    let saved = || {
        crate::finish_writing(&data);
        place::load(&data, crate::ui::layout::MIN_WINDOW)
    };
    let tell = |a: &mut App, m: Message, mode: window::Mode| {
        let task = a.update(m);
        run(a, task, mode, false, false);
    };
    let windowed = window::Mode::Windowed;
    a.window = Some(window::Id::unique());
    tell(&mut a, Message::Resized(Size::new(1100.0, 720.0)), windowed);
    tell(&mut a, Message::Moved(Point::new(50.0, 60.0)), windowed);
    let there = place::Place {
        width: 1100.0,
        height: 720.0,
        at: Some((50.0, 60.0)),
        dpi: None,
    };
    assert_eq!(saved(), Some(there));

    // Minimised, as Windows says it.
    let far = Point::new(-32_000.0, -32_000.0);
    tell(&mut a, Message::Moved(far), windowed);
    tell(&mut a, Message::Resized(Size::ZERO), windowed);
    assert_eq!(a.size, Size::new(1100.0, 720.0));
    assert_eq!(saved(), Some(there));

    // Moved, then in full screen, by whatever button: the place from before it.
    tell(&mut a, Message::Moved(Point::new(70.0, 80.0)), windowed);
    let full = window::Mode::Fullscreen;
    tell(&mut a, Message::Moved(Point::ORIGIN), full);
    tell(&mut a, Message::Resized(Size::new(2560.0, 1440.0)), full);
    let moved = place::Place {
        at: Some((70.0, 80.0)),
        ..there
    };
    assert_eq!(saved(), Some(moved));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_maximised_window_keeps_its_ordinary_place() {
    if std::env::var_os("LATENTJAM_WINDOW").is_some() {
        return;
    }
    let root = scratch("edit-place-maximised");
    let (mut a, _) = window_over(&root, &[], &[]);
    let data = root.join("data");
    let saved = || place::load(&data, crate::ui::layout::MIN_WINDOW);
    a.window = Some(window::Id::unique());
    let task = a.update(Message::Resized(Size::new(1100.0, 720.0)));
    run(&mut a, task, window::Mode::Windowed, false, true);
    let there = place::Place {
        width: 1100.0,
        height: 720.0,
        at: None,
        dpi: None,
    };
    assert_eq!(saved(), Some(there), "written once it is at rest");

    // Resized first and called maximised after: what was noted between is not written.
    drop(a.update(Message::Resized(Size::new(2560.0, 1400.0))));
    drop(a.update(Message::WindowNow(None, place::Now::Own(None))));
    let g = a.place_gen;
    drop(a.update(Message::WindowNow(Some(g), place::Now::Maximised)));
    crate::finish_writing(&data);
    assert_eq!(saved(), Some(there));

    // macOS has no maximised windows: a zoomed one is of that size.
    if !cfg!(target_os = "macos") {
        let task = a.update(Message::Resized(Size::new(2560.0, 1410.0)));
        run(&mut a, task, window::Mode::Windowed, true, true);
        crate::finish_writing(&data);
        assert_eq!(saved(), Some(there));
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_window_resized_fast_is_asked_one_question_at_a_time() {
    let root = scratch("edit-place-fast");
    let (mut a, _) = window_over(&root, &[], &[]);
    a.window = Some(window::Id::unique());
    let size = |a: &mut App, w: f32| a.update(Message::Resized(Size::new(w, 720.0)));
    let first = size(&mut a, 1000.0);
    let more = [size(&mut a, 1001.0), size(&mut a, 1002.0)];
    assert_eq!(questions(first), 1);
    assert_eq!(more.map(questions), [0, 0]);
    // It moved since it was asked: asked again, once.
    let again = a.update(Message::WindowNow(None, place::Now::Away));
    assert_eq!(questions(again), 1);
    let done = a.update(Message::WindowNow(None, place::Now::Away));
    assert_eq!(questions(done), 0);
    let _ = std::fs::remove_dir_all(&root);
}

/// The name the empty field shows is the one the playlist gets, in the window's language.
#[test]
fn a_playlist_without_a_name_is_called_as_its_field_says() {
    use crate::i18n::{set, Lang};
    let root = scratch("edit-untitled");
    let (mut a, _) = window_over(&root, &[], &[]);
    set(Lang::De);
    a.x.dialog = Some(Dialog::Name {
        rename: None,
        songs: Vec::new(),
        value: "  ".into(),
        failed: false,
    });
    let _ = a.update(Message::X(X::Submit));
    let shown = crate::strings::untitled_playlist();
    set(Lang::En);
    assert_ne!(shown, crate::strings::untitled_playlist());
    assert_eq!(a.x.stores.playlist_list[0].name, shown);
    let _ = std::fs::remove_dir_all(&root);
}
