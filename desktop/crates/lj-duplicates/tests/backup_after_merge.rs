// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A backup made before a duplicate merge, restored after it: the four LocalBackupTest tests
//! (LocalBackupTest.kt:72, 93, 125, 146) that lj-backup could not run while the desktop had no
//! merge. They run here, through the real merge and lj-backup's public restore, on a synthetic
//! library in a temporary data folder.

#[path = "../../lj-backup/tests/common/mod.rs"]
mod common;

use std::collections::HashSet;

use common::*;
use lj_backup::{RestoreMode, Sections};
use lj_duplicates::merge::{merge_duplicate_group, MergeJournal};
use lj_duplicates::records;
use lj_library::TrackDescriptor;

/// The finder's hide-merge of `copy` into `kept`: its rows, heart and listens move, it is
/// hidden, and that is remembered (`Fixture.mergeCopies`).
fn merge_copies(device: &Device, copy: &TrackDescriptor, kept: &TrackDescriptor) {
    let mut journal = MergeJournal::default();
    merge_duplicate_group(
        &[kept.clone(), copy.clone()],
        &kept.id.0,
        &device.playlists(),
        &device.favorites(),
        &device.history(),
        &mut journal,
        &mut |t| {
            device.hide(&t.id.0);
            Ok(())
        },
    )
    .unwrap();
    records::remember_merges(device.path(), &[(copy.id.0.clone(), kept.id.0.clone())]).unwrap();
}

fn song(id: &str, album: &str) -> TrackDescriptor {
    track(id, "Song", "Band", album, 200_000)
}

#[test]
fn a_backup_from_before_a_merge_brings_the_copys_listen_back_once_under_the_survivor() {
    let copy = song("copy", "Album");
    let kept = song("kept", "Album Remastered");
    let mut device = device(vec![copy.clone(), kept.clone()]);
    device.record(event("copy", 1_000));
    let before = device.export();
    device
        .history()
        .move_listens(&HashSet::from([hid("copy")]), &hid("kept"))
        .unwrap();
    device.hide("copy");
    records::remember_merges(device.path(), &[("copy".into(), "kept".into())]).unwrap();
    assert_eq!(device.events(), vec![event("kept", 1_000)]);

    for _ in 0..2 {
        device.import(&before, RestoreMode::Merge);
        assert_eq!(device.events(), vec![event("kept", 1_000)]);
    }
    let stats = device.history().stats().unwrap();
    assert_eq!(stats.get(&hid("kept")).unwrap().plays, 1);
    assert!(stats.get(&hid("copy")).is_none());
}

#[test]
fn a_backup_from_before_a_merge_brings_the_copys_heart_and_rows_to_the_survivor() {
    let copy = song("copy", "Album");
    let kept = song("kept", "Album Remastered");
    let other = track("other", "Else", "Band", "Album", 100_000);
    let mut device = device(vec![copy.clone(), kept.clone(), other]);
    device.set_hearts(&["copy", "other"]);
    device.replace_playlists(&[
        playlist(
            "both",
            "Both",
            &["copy", "other", "kept"],
            &["kept", "copy", "other"],
        ),
        playlist("one", "One", &["other", "copy"], &["other", "copy"]),
    ]);
    let before = device.export();
    merge_copies(&device, &copy, &kept);
    let merged = device.all_playlists();
    let rows = |id: &str, lists: &[lj_library::Playlist]| {
        let p = lists.iter().find(|p| p.id == id).unwrap();
        (p.track_ids.clone(), p.added_track_ids.clone())
    };
    assert_eq!(rows("both", &merged).0, ids(&["kept", "other"]));
    assert_eq!(rows("one", &merged).0, ids(&["other", "kept"]));

    for mode in [RestoreMode::Merge, RestoreMode::Merge, RestoreMode::Replace] {
        // The hidden list stays as the merge left it: the copy is still no track of its own.
        let sections = Sections {
            hidden_tracks: false,
            ..Sections::default()
        };
        device.import_sections(&before, mode, sections).unwrap();
        let hearts: HashSet<String> = device.hearts().into_iter().collect();
        assert_eq!(
            hearts,
            HashSet::from(["kept".into(), "other".into()]),
            "{mode:?}"
        );
        let restored = device.all_playlists();
        let (both, both_added) = rows("both", &restored);
        let both_set: HashSet<&String> = both.iter().collect();
        assert_eq!(
            both_set,
            ["kept".to_owned(), "other".to_owned()].iter().collect(),
            "{mode:?}"
        );
        assert_eq!(both.len(), 2, "{mode:?}");
        assert_eq!(both_added.len(), 2, "{mode:?}");
        assert_eq!(
            rows("one", &restored),
            (ids(&["other", "kept"]), ids(&["other", "kept"])),
            "{mode:?}"
        );
    }
}

#[test]
fn a_replace_restore_maps_a_merged_copy_that_stays_hidden_and_leaves_one_it_shows_again() {
    let copy = song("copy", "Album");
    let kept = song("kept", "Album Remastered");
    let mut device = device(vec![copy.clone(), kept.clone()]);
    device.record(event("copy", 1_000));
    device.record(event("kept", 5_000));
    let before = device.export();
    merge_copies(&device, &copy, &kept);

    // The log alone replaced by the older file: the copy stays hidden, so its listen is the survivor's.
    let history_only = Sections {
        listening_history: true,
        ..no_sections()
    };
    device
        .import_sections(&before, RestoreMode::Replace, history_only)
        .unwrap();
    assert_eq!(
        device.events(),
        vec![event("kept", 1_000), event("kept", 5_000)]
    );

    // Everything replaced: the file's hidden list is from before the merge, so the copy is shown
    // again, a track of its own with the listen the file gives it.
    device.import(&before, RestoreMode::Replace);
    assert!(device.hidden_ids().is_empty());
    assert_eq!(
        device.events(),
        vec![event("copy", 1_000), event("kept", 5_000)]
    );
}

#[test]
fn a_merge_is_forgotten_when_its_copy_is_shown_again() {
    let copy = song("copy", "Album");
    let kept = song("kept", "Album Remastered");
    let gone = track("gone", "Else", "Band", "Album", 100_000);
    let device = device(vec![copy.clone(), kept.clone(), gone.clone()]);
    device.hide("copy");
    records::remember_merges(
        device.path(),
        &[
            ("copy".into(), "kept".into()),
            ("gone".into(), "kept".into()),
        ],
    )
    .unwrap();
    let proven_gone = |ids: &[String]| -> HashSet<String> {
        ids.iter().filter(|id| *id == "gone").cloned().collect()
    };
    let shown = |tracks: &[&TrackDescriptor]| {
        records::forget_shown_in(
            device.path(),
            &mut tracks.iter().map(|t| t.id.0.as_str()),
            &device.hidden_ids(),
            &proven_gone,
        )
        .unwrap();
    };
    let survivor_of = |id: &str| records::merges(device.path()).survivor(id);
    // The library as it shows: what is visible and not hidden.
    let library = |device: &Device| -> Vec<TrackDescriptor> {
        let hidden = device.hidden_ids();
        [&copy, &kept]
            .into_iter()
            .filter(|t| !hidden.contains(&t.id.0))
            .cloned()
            .collect()
    };

    // A library read before the merge still lists both: the copy is hidden now, the other one's
    // file is gone.
    shown(&[&copy, &kept, &gone]);
    assert_eq!(survivor_of("copy"), "kept");
    assert_eq!(survivor_of("gone"), "kept");
    let now = library(&device);
    shown(&now.iter().collect::<Vec<_>>());
    assert_eq!(survivor_of("copy"), "kept");

    // The listener un-hides the copy: it is a track of its own again.
    device.hidden().unhide(&["copy".to_owned()]).unwrap();
    let now = library(&device);
    shown(&now.iter().collect::<Vec<_>>());
    assert_eq!(survivor_of("copy"), "copy");
    assert_eq!(survivor_of("gone"), "kept");
}
