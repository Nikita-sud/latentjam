// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Restores onto a device that lacks a file the backup names while it holds another copy of the
//! song: what belongs to the song goes to the copy that is left, what was said of the absent file
//! alone (hidden, kept out of SMART) does not.

mod common;

use std::collections::BTreeSet;
use std::fs;

use common::*;
use lj_backup::merges::{self, DUPLICATE_MERGES_FILE};
use lj_backup::{codec, RestoreMode};
use lj_library::TrackDescriptor;

const MODES: [RestoreMode; 2] = [RestoreMode::Merge, RestoreMode::Replace];

fn kept() -> TrackDescriptor {
    track("kept", "Song", "Band", "Album", 200_000)
}

fn copy() -> TrackDescriptor {
    track("copy", "Song", "Band", "Album", 200_900)
}

fn other() -> TrackDescriptor {
    track("other", "Else", "Band", "Album", 100_000)
}

/// `track` as another device names it.
fn under(id: &str, track: TrackDescriptor) -> TrackDescriptor {
    TrackDescriptor {
        id: track_id(id),
        ..track
    }
}

fn set(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

fn excluded(device: &Device) -> BTreeSet<String> {
    let state = device.exclusions().load().unwrap();
    state
        .track_ids
        .iter()
        .map(|id| id.as_str().to_owned())
        .collect()
}

fn exclude(device: &Device, id: &str) {
    device.exclusions().exclude_track(&hid(id)).unwrap();
}

/// What the duplicate finder leaves of `copy` merged into `kept`: hidden, and remembered.
fn merge_copies(device: &Device) {
    device.hide("copy");
    remember_merge(device);
}

fn remember_merge(device: &Device) {
    let merged = [("copy".to_string(), "kept".to_string())];
    fs::write(
        device.path().join(DUPLICATE_MERGES_FILE),
        merges::remember(None, &merged),
    )
    .unwrap();
}

#[test]
fn a_restore_does_not_hide_the_kept_copy_in_place_of_a_hidden_one_that_is_gone() {
    let mut source = device(vec![kept(), copy(), other()]);
    source.set_hearts(&["kept"]);
    merge_copies(&source);
    source.hide("other");
    let backup = source.export();
    for mode in MODES {
        // The same device after the copy's file was deleted, and another that got the kept file.
        for id in ["kept", "901"] {
            let mut here = device(vec![under(id, kept()), other()]);
            here.import(&backup, mode);
            assert_eq!(set(&["other"]), here.hidden_ids(), "{mode:?} {id}");
            assert_eq!(vec![id], here.hearts(), "{mode:?} {id}");
        }
        // Both files there, under other ids: the hidden one is hidden, and only it.
        let mut both = device(vec![under("901", kept()), under("902", copy()), other()]);
        both.import(&backup, mode);
        assert_eq!(set(&["902", "other"]), both.hidden_ids(), "{mode:?}");
    }
}

#[test]
fn a_merged_pair_nothing_else_names_is_not_hidden_by_a_restore_either() {
    let mut source = device(vec![kept(), copy(), other()]);
    source.set_hearts(&["other"]);
    merge_copies(&source);
    let backup = source.export();
    // A backup from before the kept track was described beside its hidden copy.
    let mut older = codec::decode(&backup).unwrap();
    older.tracks.retain(|t| &*t.original_id != "kept");
    for mode in MODES {
        let mut another = device(vec![under("901", kept()), other()]);
        another.import(&backup, mode);
        assert_eq!(set(&[]), another.hidden_ids(), "{mode:?}");

        let mut same = device(vec![kept(), other()]);
        remember_merge(&same);
        same.restore(&older, mode, Default::default()).unwrap();
        assert_eq!(set(&[]), same.hidden_ids(), "{mode:?}");
    }
}

#[test]
fn a_restore_does_not_exclude_the_kept_copy_in_place_of_an_excluded_one_that_is_gone() {
    let mut source = device(vec![kept(), copy(), other()]);
    source.set_hearts(&["kept"]);
    exclude(&source, "copy");
    exclude(&source, "other");
    let backup = source.export();
    for mode in MODES {
        let mut here = device(vec![kept(), other()]);
        here.import(&backup, mode);
        assert_eq!(set(&["other"]), excluded(&here), "{mode:?}");
        // Both files there, under other ids: the excluded one stays excluded.
        let mut both = device(vec![under("901", kept()), under("902", copy()), other()]);
        both.import(&backup, mode);
        assert_eq!(set(&["902", "other"]), excluded(&both), "{mode:?}");
    }
}

#[test]
fn a_kept_copy_that_is_itself_out_of_smart_stays_out_beside_its_hidden_one() {
    let mut source = device(vec![kept(), copy(), other()]);
    merge_copies(&source);
    exclude(&source, "kept");
    let backup = source.export();
    for mode in MODES {
        let mut here = device(vec![under("901", kept()), other()]);
        here.import(&backup, mode);
        assert_eq!(set(&["901"]), excluded(&here), "{mode:?}");
        assert_eq!(set(&[]), here.hidden_ids(), "{mode:?}");
    }
}

#[test]
fn a_song_of_which_one_copy_is_left_stands_in_a_restored_playlist_once() {
    let mut before = device(vec![copy(), kept(), other()]);
    before.replace_playlists(&[
        playlist(
            "both",
            "both",
            &["copy", "other", "kept"],
            &["kept", "copy", "other"],
        ),
        // The listener's own repeats stay, whichever copy stands first.
        playlist(
            "twice",
            "twice",
            &["copy", "kept", "other", "kept"],
            &["copy", "kept", "other", "kept"],
        ),
        playlist(
            "again",
            "again",
            &["copy", "other", "copy"],
            &["copy", "other", "copy"],
        ),
    ]);
    let backup = before.export();
    let rows = |device: &Device, id: &str| {
        let all = device.all_playlists();
        let p = all.iter().find(|p| p.id == id).unwrap();
        (p.track_ids.clone(), p.added_track_ids.clone())
    };
    for mode in MODES {
        let mut here = device(vec![kept(), other()]);
        // What a merge that deleted the copy left of the first playlist.
        here.replace_playlists(&[playlist(
            "both",
            "both",
            &["kept", "other"],
            &["kept", "other"],
        )]);
        for _ in 0..2 {
            here.import(&backup, mode);
        }
        let once = ids(&["kept", "other"]);
        assert_eq!((once.clone(), once), rows(&here, "both"), "{mode:?}");
        let twice = ids(&["kept", "other", "kept"]);
        assert_eq!(twice, rows(&here, "twice").0, "{mode:?}");
        assert_eq!(twice, rows(&here, "again").0, "{mode:?}");
        // Both files there: every row is its own.
        let mut both = device(vec![copy(), kept(), other()]);
        both.import(&backup, mode);
        assert_eq!(
            ids(&["copy", "kept", "other", "kept"]),
            rows(&both, "twice").0,
            "{mode:?}"
        );
    }
}
