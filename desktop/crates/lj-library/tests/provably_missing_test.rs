// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest/.../library/ProvablyMissingTest.kt and LibraryScanTest.kt

mod common;

use std::collections::HashSet;
use std::io;

use common::*;
use lj_library::music_library::{
    any_still_on_device, not_shown_ids, provably_missing, LibrarySource, MusicLibrary,
};
use lj_library::{TrackDescriptor, TrackId};

fn present(values: &[&str]) -> HashSet<TrackId> {
    track_ids(values).into_iter().collect()
}

#[test]
fn an_id_no_source_holds_is_missing_and_one_a_source_holds_is_not() {
    let missing = provably_missing(&track_ids(&["1", "2", "3"]), &present(&["2"]), &|_| true);
    assert_eq!(track_ids(&["1", "3"]), missing);
}

#[test]
fn an_empty_answer_proves_nothing_however_many_ids_are_asked_about() {
    assert!(provably_missing(&track_ids(&["1", "2"]), &present(&[]), &|_| true).is_empty());
}

#[test]
fn an_id_whose_source_did_not_answer_is_never_reported() {
    let missing = provably_missing(
        &track_ids(&["ios-media:7", "Imports/a.flac", "Imports/gone.flac"]),
        &present(&["Imports/a.flac"]),
        &|id| !id.0.starts_with("ios-media:"),
    );
    assert_eq!(track_ids(&["Imports/gone.flac"]), missing);
}

struct Empty;

impl MusicLibrary for Empty {
    fn tracks(&mut self) -> io::Result<Vec<TrackDescriptor>> {
        Ok(Vec::new())
    }
    fn hide(&mut self, _: &[TrackId]) -> io::Result<()> {
        Ok(())
    }
    fn unhide(&mut self, _: &[TrackId]) -> io::Result<()> {
        Ok(())
    }
    fn hidden_tracks(&mut self) -> io::Result<Vec<TrackDescriptor>> {
        Ok(Vec::new())
    }
    fn has_hidden_tracks(&mut self) -> io::Result<bool> {
        Ok(false)
    }
    fn unhide_all(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn sources(&mut self) -> io::Result<Vec<LibrarySource>> {
        Ok(Vec::new())
    }
    fn set_source_enabled(&mut self, _: &str, _: bool) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn the_default_library_vouches_for_nothing() {
    assert!(Empty
        .missing_track_ids(&track_ids(&["1", "2"]))
        .unwrap()
        .is_empty());
}

#[test]
fn hidden_tracks_whose_files_are_all_gone_are_no_hidden_tracks_to_show() {
    assert!(!any_still_on_device(
        &track_ids(&["1", "2"]),
        &present(&["3", "4"])
    ));
    assert!(any_still_on_device(
        &track_ids(&["1", "2"]),
        &present(&["2", "3"])
    ));
    assert!(!any_still_on_device(&[], &present(&["3"])));
    assert!(any_still_on_device(&track_ids(&["1"]), &present(&[])));
}

#[test]
fn a_gone_track_named_twice_is_still_gone() {
    assert!(!any_still_on_device(
        &track_ids(&["1", "1"]),
        &present(&["3"])
    ));
    assert!(!any_still_on_device(
        &track_ids(&["1", "2", "1"]),
        &present(&["3"])
    ));
    assert!(any_still_on_device(
        &track_ids(&["1", "3", "1"]),
        &present(&["3"])
    ));
}

// LibraryScanTest.kt

#[test]
fn what_a_scan_found_and_does_not_list_is_not_shown() {
    let known = vec![d("a"), d("hidden"), d("b"), d("in-a-folder-switched-off")];
    let shown = vec![d("a"), d("b")];
    assert_eq!(
        present(&["hidden", "in-a-folder-switched-off"]),
        not_shown_ids(&known, &shown)
    );
    assert!(not_shown_ids(&known, &known).is_empty());
    let all: HashSet<TrackId> = known.iter().map(|t| t.id.clone()).collect();
    assert_eq!(all, not_shown_ids(&known, &[]));
    let mut with_deleted = shown.clone();
    with_deleted.push(d("deleted"));
    assert!(not_shown_ids(&shown, &with_deleted).is_empty());
}
