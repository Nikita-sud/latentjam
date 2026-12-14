// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest/.../library/DateSortingTest.kt (issue #31: the date orders of the Tracks and
// Folders tabs).

mod common;

use std::time::Instant;

use common::*;
use lj_library::catalog::in_folder_order;
use lj_library::song_sorting::{sections, sort};
use lj_library::{FolderSort, FolderTree, SongSort, SongSortDirection, Track, TrackDescriptor};

const ASC: SongSortDirection = SongSortDirection::Ascending;
const DESC: SongSortDirection = SongSortDirection::Descending;

struct Spec<'a> {
    id: &'a str,
    title: Option<&'a str>,
    added: Option<i64>,
    modified: Option<i64>,
    folder: Option<&'a str>,
    number: Option<i32>,
}

fn spec<'a>(id: &'a str, title: Option<&'a str>) -> Spec<'a> {
    Spec {
        id,
        title,
        added: None,
        modified: None,
        folder: Some("Download"),
        number: None,
    }
}

fn build(spec: Spec) -> Track {
    TrackDescriptor {
        title: spec.title.map(str::to_string),
        added_at_ms: spec.added,
        modified_at_ms: spec.modified,
        folder_path: spec.folder.map(str::to_string),
        file_name: Some(format!("{}.mp3", spec.id)),
        track_number: spec.number,
        ..d(spec.id)
    }
    .arc()
}

fn tracks() -> Vec<Track> {
    vec![
        build(Spec {
            added: Some(300),
            modified: Some(10),
            ..spec("a", Some("Beta"))
        }),
        build(Spec {
            added: Some(100),
            modified: Some(30),
            ..spec("b", Some("Alpha"))
        }),
        build(Spec {
            modified: Some(20),
            ..spec("c", Some("Gamma"))
        }),
        build(Spec {
            added: Some(300),
            ..spec("d", Some("Delta"))
        }),
        build(spec("e", Some("Alpha"))),
        build(Spec {
            added: Some(200),
            modified: Some(20),
            ..spec("f", None)
        }),
    ]
}

#[test]
fn date_added_runs_newest_or_oldest_first_with_unknown_dates_last() {
    let tracks = tracks();
    assert_eq!(
        ids(&sort(&tracks, SongSort::Recent, DESC)),
        strings(&["a", "d", "f", "b", "e", "c"])
    );
    assert_eq!(
        ids(&sort(&tracks, SongSort::Recent, ASC)),
        strings(&["b", "f", "a", "d", "e", "c"])
    );
}

#[test]
fn date_modified_runs_newest_or_oldest_first_with_unknown_dates_last() {
    let tracks = tracks();
    assert_eq!(
        ids(&sort(&tracks, SongSort::Modified, DESC)),
        strings(&["b", "c", "f", "a", "e", "d"])
    );
    assert_eq!(
        ids(&sort(&tracks, SongSort::Modified, ASC)),
        strings(&["a", "c", "f", "b", "e", "d"])
    );
    assert_eq!(DESC, SongSort::Modified.default_direction());
}

#[test]
fn a_date_order_is_one_section_without_letters() {
    let sections = sections(&tracks(), SongSort::Modified, DESC);
    assert_eq!(1, sections.len());
    assert_eq!("", sections[0].bucket);
}

#[test]
fn a_folders_tracks_follow_the_chosen_date_and_folder_order_on_ties() {
    let folder = vec![
        build(Spec {
            modified: Some(5),
            number: Some(2),
            ..spec("1", Some("One"))
        }),
        build(Spec {
            modified: Some(9),
            number: Some(1),
            ..spec("2", Some("Two"))
        }),
        build(Spec {
            number: Some(3),
            ..spec("3", Some("Three"))
        }),
        build(Spec {
            modified: Some(5),
            number: Some(1),
            ..spec("4", Some("Four"))
        }),
    ];
    let only = |tree: &FolderTree| {
        assert_eq!(1, tree.root.folders.len());
        tree.root.folders[0].tracks.clone()
    };
    let newest = FolderTree::build_with(&folder, &*FolderSort::Modified.track_order(DESC));
    assert_eq!(ids(&only(&newest)), strings(&["2", "4", "1", "3"]));
    let oldest = FolderTree::build_with(&folder, &*FolderSort::Modified.track_order(ASC));
    assert_eq!(ids(&only(&oldest)), strings(&["4", "1", "2", "3"]));
    assert_eq!(
        ids(&only(&FolderTree::build(&folder))),
        strings(&["2", "4", "1", "3"])
    );
    assert_eq!(
        in_folder_order(&folder),
        only(&FolderTree::build_with(
            &folder,
            &*FolderSort::Name.track_order(DESC)
        ))
    );
}

#[test]
fn play_order_keeps_folders_by_path_and_orders_each_folders_tracks_by_date() {
    let library = vec![
        build(Spec {
            added: Some(1),
            folder: Some("B"),
            ..spec("x1", Some("X1"))
        }),
        build(Spec {
            added: Some(3),
            folder: Some("B"),
            ..spec("x2", Some("X2"))
        }),
        build(Spec {
            added: Some(9),
            folder: Some("A"),
            ..spec("y1", Some("Y1"))
        }),
        build(Spec {
            added: Some(2),
            folder: Some("A"),
            ..spec("y2", Some("Y2"))
        }),
    ];
    let order = FolderSort::Recent.track_order(DESC);
    assert_eq!(
        ids(&FolderTree::in_play_order(&library, ASC, &*order)),
        strings(&["y1", "y2", "x2", "x1"])
    );
    assert_eq!(
        ids(&FolderTree::build_with(&library, &*order)
            .root
            .all_tracks(ASC)),
        strings(&["y1", "y2", "x2", "x1"])
    );
}

#[test]
fn ten_thousand_tracks_sort_by_date_quickly() {
    let library: Vec<Track> = (0..10_000i64)
        .map(|i| {
            let title = format!("Song {}", (i * 7919) % 10_000);
            let folder = format!("F{}", i % 40);
            build(Spec {
                added: (i % 17 != 0).then(|| 1_700_000_000_000 + (i * 104_729) % 9_000_000),
                modified: (i % 13 != 0).then(|| 1_700_000_000_000 + (i * 15_485_863) % 9_000_000),
                folder: Some(&folder),
                ..spec(&format!("t{i}"), Some(&title))
            })
        })
        .collect();
    let start = Instant::now();
    for _ in 0..3 {
        sort(&library, SongSort::Modified, DESC);
        sort(&library, SongSort::Recent, ASC);
        FolderTree::build_with(&library, &*FolderSort::Modified.track_order(DESC));
    }
    let elapsed = start.elapsed();
    let sorted = sort(&library, SongSort::Modified, DESC);
    let dated: Vec<&Track> = sorted
        .iter()
        .take_while(|t| t.modified_at_ms.is_some())
        .collect();
    assert_eq!(
        library
            .iter()
            .filter(|t| t.modified_at_ms.is_some())
            .count(),
        dated.len()
    );
    assert!(dated
        .windows(2)
        .all(|w| w[0].modified_at_ms.unwrap() >= w[1].modified_at_ms.unwrap()));
    assert!(elapsed.as_millis() < 15_000, "took {elapsed:?}");
}
