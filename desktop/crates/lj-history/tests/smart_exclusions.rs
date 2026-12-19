// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `SmartExclusionsTest.kt`.

use std::io;

use lj_history::files::{LinesStore, MemoryLinesStore};
use lj_history::linked::LinkedSet;
use lj_history::smart_exclusions::{SmartExclusionState, SmartExclusions};
use lj_history::types::{TrackDescriptor, TrackId};

fn track_set(ids: &[&str]) -> LinkedSet<TrackId> {
    ids.iter().map(TrackId::new).collect()
}

fn artist_set(artists: &[&str]) -> LinkedSet<String> {
    artists.iter().map(|a| a.to_string()).collect()
}

fn track(id: &str, artist: &str) -> TrackDescriptor {
    TrackDescriptor::new(id).with_artist(artist)
}

/// Reads nothing and refuses every write.
struct FailingStore;

impl LinesStore for FailingStore {
    fn read(&mut self) -> io::Result<Vec<String>> {
        Ok(Vec::new())
    }

    fn write(&mut self, _lines: &[String]) -> io::Result<()> {
        Err(io::Error::other("disk full"))
    }
}

#[test]
fn exclusions_round_trip_arbitrary_unicode() {
    let store = MemoryLinesStore::default();
    let first = SmartExclusions::new(store.clone());
    first.exclude_track(&TrackId::new("folder/трек:1")).unwrap();
    first.exclude_artist("КИНО").unwrap();

    let restored = SmartExclusions::new(store).load().unwrap();

    assert_eq!(track_set(&["folder/трек:1"]), restored.track_ids);
    assert_eq!(artist_set(&["КИНО"]), restored.artists);
}

#[test]
fn matcher_asks_the_artist_test_once_and_keeps_track_exclusions() {
    let mut asked: Vec<Vec<String>> = Vec::new();
    let state = SmartExclusionState {
        track_ids: track_set(&["t1"]),
        artists: artist_set(&["Queen"]),
    };
    {
        let hides = state.matcher(|names| {
            asked.push(names.iter().cloned().collect());
            Box::new(|track: &TrackDescriptor| {
                track.artist.as_deref() == Some("Queen & David Bowie")
            })
        });
        assert!(hides(&track("t1", "Anyone")));
        assert!(hides(&track("t2", "Queen & David Bowie")));
        assert!(!hides(&track("t3", "ABBA")));
    }
    assert_eq!(vec![vec!["Queen".to_owned()]], asked);
}

#[test]
fn no_excluded_artists_never_asks_the_artist_test() {
    let state = SmartExclusionState {
        track_ids: track_set(&["t1"]),
        artists: LinkedSet::new(),
    };
    let hides = state.matcher(|_| panic!("not asked"));
    assert!(!hides(&track("t2", "Queen")));
}

#[test]
fn failed_write_does_not_publish_optimistic_state() {
    let exclusions = SmartExclusions::new(FailingStore);
    exclusions.load().unwrap();

    assert!(exclusions.exclude_track(&TrackId::new("1")).is_err());
    assert_eq!(SmartExclusionState::default(), exclusions.state());
}

#[test]
fn artist_matching_is_trimmed_case_insensitive_and_deduplicated() {
    let exclusions = SmartExclusions::new(MemoryLinesStore::default());
    exclusions.exclude_artist("  КИНО  ").unwrap();
    exclusions.exclude_artist("кино").unwrap();

    let state = exclusions.state();
    assert_eq!(artist_set(&["КИНО"]), state.artists);
    assert!(state.excludes(&track("song", " кино ")));

    exclusions.include_artist("  кино ").unwrap();
    assert!(!exclusions.state().excludes_artist(Some("КИНО")));
}

#[test]
fn track_and_artist_exclusions_share_one_recommendation_predicate() {
    let state = SmartExclusionState {
        track_ids: track_set(&["blocked-track"]),
        artists: artist_set(&["Blocked Artist"]),
    };

    assert!(state.excludes(&track("blocked-track", "Allowed Artist")));
    assert!(state.excludes(&track("other", "blocked artist")));
    assert!(!state.excludes(&track("allowed", "Allowed Artist")));
}

#[test]
fn a_merge_or_a_replace_keeps_one_row_for_an_artist_written_in_two_cases() {
    let exclusions = SmartExclusions::new(MemoryLinesStore::default());
    exclusions.exclude_artist("Queen").unwrap();

    exclusions
        .merge(&SmartExclusionState {
            track_ids: LinkedSet::new(),
            artists: artist_set(&["queen", "ABBA"]),
        })
        .unwrap();
    // The device's own spelling stays; the backup's adds nothing for that artist.
    assert_eq!(artist_set(&["Queen", "ABBA"]), exclusions.state().artists);

    exclusions
        .replace(&SmartExclusionState {
            track_ids: LinkedSet::new(),
            artists: artist_set(&["Muse", "MUSE ", "muse"]),
        })
        .unwrap();
    assert_eq!(artist_set(&["Muse"]), exclusions.state().artists);
}

#[test]
fn a_track_line_with_no_id_excludes_no_track() {
    // "20" is a lone space, "7431" is "t1".
    let store = MemoryLinesStore::new(
        ["T", "T:", "T:20", "T:7431"]
            .iter()
            .map(|l| l.to_string())
            .collect(),
    );
    assert_eq!(
        track_set(&["t1"]),
        SmartExclusions::new(store).load().unwrap().track_ids
    );
}

#[test]
fn lines_this_build_cannot_read_survive_every_write_but_a_clear() {
    // "7431" is "t1", "51" is "Q"; "X:" is a later build's tag, "T:zz" is bad hex.
    let later = ["X:6c61746572", "T:zz", "T:"].map(str::to_string);
    let mut lines = vec!["T:7431".to_string(), String::new()];
    lines.extend(later.iter().cloned());
    let store = MemoryLinesStore::new(lines);
    let exclusions = SmartExclusions::new(store.clone());
    exclusions.exclude_artist("Q").unwrap();
    assert_eq!(
        ["T:7431", "A:51", "X:6c61746572", "T:zz", "T:"]
            .map(str::to_string)
            .to_vec(),
        store.snapshot(),
        "kept after the exclusions, in their order"
    );
    exclusions.include_track(&TrackId::new("t1")).unwrap();
    exclusions
        .replace(&SmartExclusionState {
            track_ids: track_set(&["t2"]),
            artists: LinkedSet::new(),
        })
        .unwrap();
    exclusions
        .merge(&SmartExclusionState {
            track_ids: track_set(&["t3"]),
            artists: LinkedSet::new(),
        })
        .unwrap();
    assert_eq!(
        ["T:7432", "T:7433", "X:6c61746572", "T:zz", "T:"]
            .map(str::to_string)
            .to_vec(),
        store.snapshot()
    );
    // A new reader keeps them too, and reads the same exclusions.
    let again = SmartExclusions::new(store.clone());
    assert_eq!(track_set(&["t2", "t3"]), again.load().unwrap().track_ids);
    again.exclude_track(&TrackId::new("t1")).unwrap();
    assert_eq!(&later[..], &store.snapshot()[3..]);
    // Clearing empties the list on purpose: they go too.
    again.clear().unwrap();
    assert!(store.snapshot().is_empty());
    assert_eq!(SmartExclusionState::default(), again.load().unwrap());
}

#[test]
fn a_file_of_only_unreadable_lines_is_cleared_and_a_clear_of_nothing_writes_nothing() {
    let store = MemoryLinesStore::new(vec!["X:00".to_string()]);
    let exclusions = SmartExclusions::new(store.clone());
    assert_eq!(SmartExclusionState::default(), exclusions.load().unwrap());
    exclusions.clear().unwrap();
    assert!(store.snapshot().is_empty());
    assert!(SmartExclusions::new(FailingStore).clear().is_ok());
}
