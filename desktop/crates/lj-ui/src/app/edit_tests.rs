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
    let read_again = |a: &mut App, tracks: &[Track]| {
        let lib = Arc::new(Lib::build(Arc::from(tracks.to_vec())));
        let task = a.update(Message::LibraryReady(a.scan_generation, lib));
        take_lyrics(a, task)
    };
    std::fs::write(&lrc, "[00:01.00]new words").unwrap();
    // Another song's file is another one.
    tracks[1].mtime_ms += 1;
    assert_eq!(read_again(&mut a, &tracks), 0);
    tracks[0].mtime_ms += 1;
    assert_eq!(read_again(&mut a, &tracks), 1);
    assert_eq!(words(&a), Some("new words"));
    tracks[0].file_size += 1;
    assert_eq!(read_again(&mut a, &tracks), 1);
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
    a.window = Some(window::Id::unique());
    let _ = a.update(Message::Resized(Size::new(1100.0, 720.0)));
    let _ = a.update(Message::Moved(Point::new(50.0, 60.0)));
    let there = place::Place {
        width: 1100.0,
        height: 720.0,
        at: Some((50.0, 60.0)),
    };
    assert_eq!(saved(), Some(there));

    // Minimised, as Windows says it.
    let _ = a.update(Message::Moved(Point::new(-32_000.0, -32_000.0)));
    let _ = a.update(Message::Resized(Size::ZERO));
    assert_eq!(a.size, Size::new(1100.0, 720.0));
    assert_eq!(saved(), Some(there));

    // Moved, then in full screen: the place from before it.
    let _ = a.update(Message::Moved(Point::new(70.0, 80.0)));
    a.fullscreen = true;
    let _ = a.update(Message::Moved(Point::ORIGIN));
    let _ = a.update(Message::Resized(Size::new(2560.0, 1440.0)));
    let moved = place::Place {
        at: Some((70.0, 80.0)),
        ..there
    };
    assert_eq!(saved(), Some(moved));
    let _ = std::fs::remove_dir_all(&root);
}
