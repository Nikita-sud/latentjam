// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What the menus do with a song's file besides deleting it: "Show in folder". No file manager
//! is asked here; the clock is pinned and nothing plays.

#![cfg(unix)]

use std::path::PathBuf;
use std::sync::Arc;

use lj_player::TrackDescriptor;

use super::delete_tests::{finish, scratch, song, tracks, window};
use super::extra::{FileTrouble, X};
use super::*;
use crate::strings as s;
use crate::ui::menu::Entry;

/// What the menu's item `label` does; `None` when it is off or not there.
fn act_of(entries: &[Entry<Act>], label: &str) -> Option<Act> {
    entries.iter().find_map(|e| match e {
        Entry::Item(i) if i.label == label => i.action.clone(),
        _ => None,
    })
}

fn shown_by(entries: &[Entry<Act>]) -> Option<PathBuf> {
    match act_of(entries, s::show_in_folder())? {
        Act::X(X::ShowInFolder(path)) => Some(path),
        other => panic!("{other:?}"),
    }
}

#[test]
fn every_menu_of_a_track_shows_its_own_file() {
    let root = scratch("show");
    let tracks = tracks(&root);
    let (mut a, _) = window(&root, &tracks, &[]);
    let n = song(&a, &tracks[3].path);
    let menu = a.track_menu(Arc::from([n]), 0);
    assert_eq!(shown_by(&menu), Some(tracks[3].path.clone()));

    // The queue: a song of the library, and a file opened from outside.
    let outside = root.join("elsewhere/a file, \"two\".mp3");
    let mut opened = TrackDescriptor::titled("ext:1", "Opened");
    opened.audio_uri = Some(outside.to_string_lossy().into_owned());
    a.ps.queue = vec![TrackDescriptor::from(&tracks[4]), opened.clone()].into();
    a.ps.queue_index = 1;
    a.ps.track = Some(opened);
    assert_eq!(shown_by(&a.queue_menu(0)), Some(tracks[4].path.clone()));
    assert_eq!(shown_by(&a.queue_menu(1)), Some(outside.clone()));
    assert_eq!(shown_by(&a.player_menu()), Some(outside.clone()));
    a.ps.track = None;
    assert_eq!(shown_by(&a.player_menu()), None);

    // Nothing is there: told, with the place.
    let task = a.update(Message::X(X::ShowInFolder(outside.clone())));
    let told = finish(task);
    assert!(
        matches!(&told[..], [Message::X(X::FileNotShown(FileTrouble::Missing(p)))] if *p == outside),
        "{told:?}"
    );
    for m in told {
        let _ = a.update(m);
    }
    let words = a.x.snack.as_ref().map(|s| s.text.clone()).unwrap();
    assert!(words.contains(&*outside.to_string_lossy()), "{words}");
    let _ = std::fs::remove_dir_all(&root);
}
