// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// A restore that merges keeps what the device's files hold beyond what this build reads: the
// listening log's unreadable lines and a later format's fields, and both of two playlists that
// share an id.

mod common;

use std::fs;

use common::*;
use lj_backup::RestoreMode;
use lj_history::files::names;
use lj_library::playlist::{PlaylistSerializer, PLAYLISTS_FILE_NAME};

const GARBAGE: &str = "garbage|line";
const NEWER: &str = "v7|62|5000|60000|120000|1|0|534d415254|60000|USER_PICK||||1|tail";

#[test]
fn a_merge_restore_keeps_unread_listens_newer_fields_and_both_playlists_of_one_id() {
    let a = titled("a", "A");
    let b = titled("b", "B");
    let mut source = device(vec![a.clone(), b.clone()]);
    source.record(event("a", 9_000));
    source.replace_playlists(&[playlist("mix", "Mix", &["a"], &["a"])]);

    let mut destination = device(vec![a, b]);
    let recorded = event("b", 7_000).serialize();
    fs::write(
        destination.path().join(names::LISTENING_HISTORY),
        format!("{GARBAGE}\n{NEWER}\n{recorded}\n"),
    )
    .unwrap();
    let first = playlist("dup", "Road", &["a"], &["a"]);
    let mut second = playlist("dup", "Night", &["b"], &["b"]);
    second.custom_artwork_ref = Some("night.jpg".to_owned());
    fs::write(
        destination.path().join(PLAYLISTS_FILE_NAME),
        [&first, &second]
            .map(PlaylistSerializer::serialize)
            .join("\n"),
    )
    .unwrap();

    destination.import(&source.export(), RestoreMode::Merge);

    let log = fs::read_to_string(destination.path().join(names::LISTENING_HISTORY)).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(GARBAGE, lines[0], "{log}");
    assert!(lines.contains(&NEWER), "{log}");
    assert!(lines.contains(&recorded.as_str()), "{log}");
    assert_eq!(4, lines.len(), "{log}");

    let playlists = destination.all_playlists();
    let names: Vec<(&str, &str)> = playlists
        .iter()
        .map(|p| (p.id.as_str(), p.name.as_str()))
        .collect();
    assert_eq!(
        vec![("dup", "Road"), ("dup-2", "Night"), ("mix", "Mix")],
        names
    );
    assert_eq!(
        Some("night.jpg"),
        playlists[1].custom_artwork_ref.as_deref()
    );
}

#[test]
fn a_playlist_a_merge_adds_takes_no_id_of_a_line_this_build_cannot_read() {
    let a = titled("a", "A");
    let mut source = device(vec![a.clone()]);
    source.replace_playlists(&[playlist("mix", "Mix", &["a"], &["a"])]);

    // A later build's playlist "mix" (its id the second field, in hex), which this build keeps
    // as it is.
    let later = "v9\u{1f}6d6978\u{1f}4c61746572\u{1f}more";
    let mut destination = device(vec![a]);
    fs::write(destination.path().join(PLAYLISTS_FILE_NAME), later).unwrap();

    destination.import(&source.export(), RestoreMode::Merge);

    let text = fs::read_to_string(destination.path().join(PLAYLISTS_FILE_NAME)).unwrap();
    assert!(text.lines().any(|line| line == later), "{text}");
    let playlists = destination.all_playlists();
    assert_eq!(1, playlists.len(), "{playlists:?}");
    assert_eq!("Mix", playlists[0].name);
    assert_ne!(
        "mix", playlists[0].id,
        "two lines of the file would name one id"
    );
    assert_eq!(vec!["a".to_owned()], playlists[0].track_ids);
}

#[test]
fn a_replace_gives_a_playlist_no_id_of_a_line_this_build_cannot_read() {
    let a = titled("a", "A");
    let mut source = device(vec![a.clone()]);
    source.replace_playlists(&[playlist("mix", "Mix", &["a"], &["a"])]);
    let backup = source.export();

    // A later build's playlist "mix" (its id the second field, in hex), kept as it is.
    let later = "v9\u{1f}6d6978\u{1f}4c61746572\u{1f}more";
    let mut d = device(vec![a]);
    fs::write(d.path().join(PLAYLISTS_FILE_NAME), later).unwrap();
    d.import(&backup, RestoreMode::Replace);

    let text = fs::read_to_string(d.path().join(PLAYLISTS_FILE_NAME)).unwrap();
    assert_eq!(1, text.lines().filter(|l| *l == later).count(), "{text}");
    let playlists = d.all_playlists();
    assert_eq!(1, playlists.len(), "{playlists:?}");
    assert_eq!("Mix", playlists[0].name);
    assert_ne!(
        "mix", playlists[0].id,
        "two lines of the file would name one id"
    );
    assert_eq!(vec!["a".to_owned()], playlists[0].track_ids);

    // The same replace again changes nothing.
    let before = d.files();
    d.import(&backup, RestoreMode::Replace);
    assert_eq!(
        before.get(PLAYLISTS_FILE_NAME),
        d.files().get(PLAYLISTS_FILE_NAME)
    );
}
