// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest/.../library/LibraryCatalogFolderOrderTest.kt

mod common;

use std::cmp::Ordering;

use common::*;
use lj_library::catalog::in_folder_order;
use lj_library::natural_order::compare_natural;
use lj_library::{LibraryCatalog, Track, TrackDescriptor};

fn track(
    id: &str,
    file: Option<&str>,
    title: Option<&str>,
    disc: Option<i32>,
    number: Option<i32>,
) -> Track {
    TrackDescriptor {
        title: Some(title.unwrap_or(id).to_string()),
        file_name: file.map(str::to_string),
        disc_number: disc,
        track_number: number,
        folder_path: s("Music/Album"),
        ..d(id)
    }
    .arc()
}

#[test]
fn an_album_folder_plays_by_disc_then_track_number_not_by_title() {
    let tracks = vec![
        track("b", None, Some("Alpha"), Some(2), Some(1)),
        track("c", None, Some("Zulu"), Some(1), Some(2)),
        track("a", None, Some("Mike"), Some(1), Some(1)),
    ];
    assert_eq!(strings(&["a", "c", "b"]), ids(&in_folder_order(&tracks)));
}

#[test]
fn untagged_files_list_as_a_file_explorer_does_with_numbers_by_value() {
    let tracks = vec![
        track("ten", Some("10 Outro.mp3"), Some("Outro"), None, None),
        track("two", Some("2 Intro.mp3"), Some("Intro"), None, None),
        track("one", Some("01 Prelude.mp3"), Some("Prelude"), None, None),
    ];
    assert_eq!(
        strings(&["one", "two", "ten"]),
        ids(&in_folder_order(&tracks))
    );
}

#[test]
fn numbered_tracks_come_before_unnumbered_ones_and_a_missing_disc_counts_as_one() {
    let tracks = vec![
        track("loose", Some("00 bonus.mp3"), None, None, None),
        track("d2", None, None, Some(2), Some(1)),
        track("noDisc", None, None, None, Some(2)),
        track("d1", None, None, Some(1), Some(1)),
    ];
    assert_eq!(
        strings(&["d1", "noDisc", "d2", "loose"]),
        ids(&in_folder_order(&tracks))
    );
}

#[test]
fn the_flat_folder_list_uses_the_same_order() {
    let catalog = LibraryCatalog::build(
        &[
            track("10", Some("Track 10.flac"), Some("A"), None, None),
            track("9", Some("Track 9.flac"), Some("B"), None, None),
        ],
        None,
    );
    assert_eq!(1, catalog.folders.len());
    assert_eq!(strings(&["9", "10"]), ids(&catalog.folders[0].tracks));
}

#[test]
fn natural_comparison_counts_digit_runs_by_value_and_ignores_case() {
    assert_eq!(Ordering::Less, compare_natural("2 Intro", "10 Outro"));
    assert_ne!(Ordering::Equal, compare_natural("track02", "Track2"));
    assert_eq!(Ordering::Equal, compare_natural("same", "same"));
    assert_eq!(Ordering::Less, compare_natural("abc", "ABD"));
    assert_eq!(Ordering::Less, compare_natural("disc 1 - 9", "disc 1 - 10"));
    assert_eq!(Ordering::Less, compare_natural("song", "song 2"));
}
