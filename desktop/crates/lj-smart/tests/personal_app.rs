// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Ports of `PersonalModelCacheTest.kt`, `PersonalTrackAlbumTest.kt` and the chain-free cases of
//! `NestedCompanionGroupsTest` (`CompanionGroupsTest.kt`), plus tests of the pure app-side pieces
//! the Kotlin tests reach only through the whole chooser: `smartHistoryFor`, the playlist policy,
//! the chooser's personal inputs and `RecencyRerank`.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use lj_history::history::{ListeningHistory, MemoryHistoryStore};
use lj_history::types::{ListenEvent, TrackId};
use lj_smart::personal::app::{
    chooser_personal_inputs, library_hash, played_fraction, smart_user_playlists, ArtistKeysOf,
    SongVersionKeyFn,
};
use lj_smart::personal::{
    personal_track, smart_companion_memberships, smart_history_for, smart_history_from_recent,
    smart_personal_playlists, BuildFailure, CacheError, CompanionMembership, PersonalModel,
    PersonalModelCache, RecencyMode, RecencyRerank, SmartHistoryEvent, SmartPlaylist,
    TrackDescriptor,
};

const DAY: i64 = 86_400_000;
const MINUTE: i64 = 60_000;

/// A stand-in for the text module's `songVersionKey`: the cache tests do not depend on it.
fn version_key() -> SongVersionKeyFn {
    Box::new(|t: &TrackDescriptor, artist: &str| {
        format!("{artist}|{}", t.title.as_deref().unwrap_or_default())
    })
}

fn descriptor(id: &str) -> TrackDescriptor {
    TrackDescriptor {
        artist: Some("Artist".into()),
        title: Some(id.into()),
        duration_ms: Some(200_000),
        ..TrackDescriptor::new(id)
    }
}

fn history() -> ListeningHistory<MemoryHistoryStore> {
    ListeningHistory::new(MemoryHistoryStore::new(Vec::new()))
}

fn listen(history: &ListeningHistory<MemoryHistoryStore>, at: i64) {
    history
        .record(ListenEvent::new(
            "a",
            at,
            200_000,
            Some(200_000),
            true,
            false,
        ))
        .expect("record");
}

fn cache(artist_keys_of: ArtistKeysOf) -> PersonalModelCache {
    PersonalModelCache::new(
        artist_keys_of,
        version_key(),
        Box::new(|ms: i64| ms.div_euclid(DAY)),
        Box::new(|| 1_000_000_000_000),
    )
}

// ---- PersonalModelCacheTest ----

#[test]
fn a_build_that_does_not_fit_plans_without_the_personal_term_and_waits_for_more_history() {
    let history = history();
    let library = vec![descriptor("a"), descriptor("b")];
    for i in 0..8 {
        listen(&history, i * 1_000_000);
    }
    let fits = Arc::new(AtomicBool::new(false));
    let builds = Arc::new(AtomicUsize::new(0));
    let (f, b) = (Arc::clone(&fits), Arc::clone(&builds));
    let mut cache = cache(Box::new(move |_t: &TrackDescriptor| {
        b.fetch_add(1, Ordering::SeqCst);
        if !f.load(Ordering::SeqCst) {
            return Err(BuildFailure::OutOfMemory);
        }
        Ok(vec!["artist".to_string()])
    }));

    assert!(
        cache.model(&history, &library, false).unwrap().is_none(),
        "a heap too small: CORE, not a dead app"
    );
    let tried = builds.load(Ordering::SeqCst);
    listen(&history, 9_000_000);
    assert!(
        cache.model(&history, &library, false).unwrap().is_none(),
        "an eighth more history is not tried again"
    );
    assert_eq!(tried, builds.load(Ordering::SeqCst));

    fits.store(true, Ordering::SeqCst);
    listen(&history, 10_000_000);
    assert!(
        cache.model(&history, &library, false).unwrap().is_some(),
        "a quarter more history is tried again"
    );
}

#[test]
fn a_cleared_history_is_tried_again_after_a_failure() {
    let history = history();
    let library = vec![descriptor("a"), descriptor("b")];
    for i in 0..8 {
        listen(&history, i * 1_000_000);
    }
    let fits = Arc::new(AtomicBool::new(false));
    let f = Arc::clone(&fits);
    let mut cache = cache(Box::new(move |_t: &TrackDescriptor| {
        if !f.load(Ordering::SeqCst) {
            return Err(BuildFailure::OutOfMemory);
        }
        Ok(vec!["artist".to_string()])
    }));
    assert!(cache.model(&history, &library, false).unwrap().is_none());

    fits.store(true, Ordering::SeqCst);
    history.clear().expect("clear");
    listen(&history, 1);
    assert!(
        cache.model(&history, &library, false).unwrap().is_some(),
        "a smaller history is not the one that failed"
    );
}

#[test]
fn an_error_that_is_not_memory_is_not_hidden() {
    let history = history();
    listen(&history, 1);
    let mut cache = cache(Box::new(|_t: &TrackDescriptor| {
        Err(BuildFailure::Bug("a bug".into()))
    }));
    match cache.model(&history, &[descriptor("a")], false) {
        Err(CacheError::Bug(message)) => assert_eq!("a bug", message),
        other => panic!("expected the bug to be passed on, got {other:?}"),
    }
}

#[test]
fn a_display_failure_does_not_stop_smarts_own_build() {
    let history = history();
    let library = vec![descriptor("a"), descriptor("b")];
    for i in 0..8 {
        listen(&history, i * 1_000_000);
    }
    let fits = Arc::new(AtomicBool::new(false));
    let f = Arc::clone(&fits);
    let mut cache = cache(Box::new(move |_t: &TrackDescriptor| {
        if !f.load(Ordering::SeqCst) {
            return Err(BuildFailure::OutOfMemory);
        }
        Ok(vec!["artist".to_string()])
    }));
    assert!(cache.model(&history, &library, true).unwrap().is_none());
    assert!(
        cache.model(&history, &library, true).unwrap().is_none(),
        "the Statistics page waits for more history"
    );
    fits.store(true, Ordering::SeqCst);
    assert!(
        cache.model(&history, &library, false).unwrap().is_some(),
        "SMART's own press is not held by the page's failure"
    );
}

#[test]
fn the_cache_reuses_its_model_until_the_history_moves_and_ages_to_the_newest_listen() {
    let history = history();
    let library = vec![descriptor("a"), descriptor("b")];
    listen(&history, 5);
    let builds = Arc::new(AtomicUsize::new(0));
    let b = Arc::clone(&builds);
    let mut cache = cache(Box::new(move |_t: &TrackDescriptor| {
        b.fetch_add(1, Ordering::SeqCst);
        Ok(vec!["artist".to_string()])
    }));
    let first = cache.model(&history, &library, false).unwrap().unwrap();
    let again = cache.model(&history, &library, false).unwrap().unwrap();
    assert!(Arc::ptr_eq(&first, &again));
    assert_eq!(2, builds.load(Ordering::SeqCst), "one build: two tracks");
    listen(&history, 6);
    let moved = cache.model(&history, &library, false).unwrap().unwrap();
    assert!(!Arc::ptr_eq(&first, &moved));
    // Another library is another stamp.
    let other = cache
        .model(&history, &library[..1], false)
        .unwrap()
        .unwrap();
    assert!(!Arc::ptr_eq(&moved, &other));
}

#[test]
fn the_library_hash_is_the_kotlin_long_fold_over_string_hashes() {
    // "a".hashCode() = 97, "b".hashCode() = 98: (0 * 31 + 97) * 31 + 98.
    assert_eq!(
        97 * 31 + 98,
        library_hash(&[descriptor("a"), descriptor("b")])
    );
    assert_eq!(0, library_hash(&[]));
}

// ---- PersonalTrackAlbumTest ----

#[test]
fn the_personal_evidence_keys_a_song_by_the_album_the_scanner_reported() {
    let scanned = TrackDescriptor {
        title: Some("Chapter 3".into()),
        artist: Some("A Reader".into()),
        album: Some("Audiobooks".into()),
        album_artist: Some("A Reader".into()),
        track_number: Some(3),
        disc_number: Some(1),
        duration_ms: Some(1_800_000),
        ..TrackDescriptor::new("7")
    };
    let shown = TrackDescriptor {
        album: None,
        scanner_album: scanned.album.clone(),
        ..scanned.clone()
    };
    assert!(shown.album.is_none());
    let key = version_key();
    let from_scan = personal_track(&scanned, vec!["a reader".into()], &*key);
    let from_shown = personal_track(&shown, vec!["a reader".into()], &*key);
    assert_eq!(Some("audiobooks|a reader"), from_shown.album.as_deref());
    assert_eq!(from_scan, from_shown);
    assert_eq!(
        Some("audiobooks|a reader"),
        personal_track(&scanned, Vec::new(), &*key).album.as_deref()
    );
    let no_album = TrackDescriptor {
        album: None,
        ..scanned.clone()
    };
    assert!(personal_track(&no_album, Vec::new(), &*key).album.is_none());
}

// ---- NestedCompanionGroupsTest ----

fn membership(rows: usize, groups: Vec<Vec<TrackId>>) -> CompanionMembership {
    let row_ids: Vec<TrackId> = (0..rows).map(|i| TrackId::new(i.to_string())).collect();
    CompanionMembership::build(&row_ids, &groups)
}

fn ids(values: std::ops::RangeInclusive<i32>) -> Vec<TrackId> {
    values.map(|i| TrackId::new(i.to_string())).collect()
}

fn single(groups: Vec<i32>) -> usize {
    assert_eq!(1, groups.len(), "{groups:?}");
    groups[0] as usize
}

#[test]
fn a_fully_nested_super_group_loses_its_quota_turns_to_the_specific_group() {
    let companions = membership(100, vec![ids(0..=79), ids(0..=9)]);
    let kept = single(companions.quota_groups_of(0));
    assert_eq!(10, companions.rows_of(kept).len());
    assert_eq!(1, companions.quota_groups_of(50).len());
}

#[test]
fn near_containment_is_enough_a_couple_of_stray_tracks_change_nothing() {
    let mut small = ids(0..=18);
    small.push(TrackId::new("90"));
    let companions = membership(100, vec![ids(0..=79), small]);
    let kept = single(companions.quota_groups_of(0));
    assert_eq!(20, companions.rows_of(kept).len());
}

#[test]
fn genuinely_overlapping_groups_both_keep_their_turns() {
    let companions = membership(100, vec![ids(0..=59), ids(50..=69)]);
    assert_eq!(2, companions.quota_groups_of(55).len());
}

#[test]
fn a_nesting_chain_resolves_to_the_most_specific_group() {
    let companions = membership(100, vec![ids(0..=89), ids(0..=29), ids(0..=4)]);
    assert_eq!(
        5,
        companions
            .rows_of(single(companions.quota_groups_of(0)))
            .len()
    );
    assert_eq!(
        30,
        companions
            .rows_of(single(companions.quota_groups_of(20)))
            .len()
    );
}

#[test]
fn groups_are_canonical_whatever_the_playlist_order() {
    let a = membership(10, vec![ids(3..=5), ids(0..=1), ids(0..=2), ids(7..=7)]);
    let b = membership(10, vec![ids(0..=2), ids(7..=7), ids(3..=5), ids(0..=1)]);
    assert_eq!(a, b);
    assert_eq!(3, a.group_count(), "a one-row group relates nothing");
    assert_eq!(&[0, 1], a.rows_of(0));
    assert_eq!(&[0, 1, 2], a.rows_of(1));
    assert_eq!(&[3, 4, 5], a.rows_of(2));
    assert!(a.shares_group(0, 2) && !a.shares_group(0, 3));
    assert!(a.contains(1, 2) && !a.contains(0, 2));
    // Specificity: 1 - 2/10 for the smallest shared group, floored at 0.25.
    assert_eq!(1.0 - 2.0 / 10.0, a.weight(0, 1));
    assert_eq!(0.0, a.weight(0, 9));
    let big = membership(4, vec![ids(0..=3)]);
    assert_eq!(0.25, big.specificity(0));
    assert_eq!(0.0, membership(0, Vec::new()).weight(0, 1));
    assert!(
        a.groups_of(99).is_empty(),
        "rows outside the snapshot are in no group"
    );
}

// ---- RecencyRerank ----

fn event(id: &str, at: i64) -> SmartHistoryEvent {
    SmartHistoryEvent {
        track_id: TrackId::new(id),
        started_at_ms: at,
        played_fraction: 1.0,
        completed: true,
        skipped: false,
    }
}

#[test]
fn recency_steps_back_to_neutral() {
    let now = 1_000 * DAY;
    let events = vec![
        event("session", now - 30 * MINUTE),
        event("day", now - 30 * MINUTE - 1),
        event("week", now - DAY),
        event("month", now - 7 * DAY),
        event("quarter", now - 30 * DAY),
        event("old", now - 90 * DAY),
        // An older start of a recent track does not age it.
        event("session", now - 200 * DAY),
        event("seed", now),
    ];
    let r = RecencyRerank::new(&events);
    let m = |id: &str| r.multiplier(&TrackId::new(id));
    assert_eq!(0.10, m("seed"));
    assert_eq!(0.10, m("session"));
    assert_eq!(0.25, m("day"));
    assert_eq!(0.55, m("week"));
    assert_eq!(0.80, m("month"));
    assert_eq!(0.92, m("quarter"));
    assert_eq!(1.0, m("old"));
    assert_eq!(1.0, m("never"));
    assert_eq!(1.0, RecencyRerank::new(&[]).multiplier(&TrackId::new("x")));
}

// ---- smartHistoryFor ----

#[test]
fn smart_history_puts_the_current_track_last_at_the_later_of_the_clock_and_the_newest_start() {
    let history = history();
    history
        .record(ListenEvent::new(
            "a",
            1_000,
            50_000,
            Some(200_000),
            false,
            false,
        ))
        .unwrap();
    history
        .record(ListenEvent::new("b", 2_000, 0, None, false, true))
        .unwrap();
    history
        .record(ListenEvent::new("c", 3_000, 0, None, true, false))
        .unwrap();
    history
        .record(ListenEvent::new("d", 4_000, 0, None, false, false))
        .unwrap();
    history
        .record(ListenEvent::new(
            "e",
            5_000,
            400_000,
            Some(200_000),
            true,
            false,
        ))
        .unwrap();
    let events = smart_history_for(&history, &TrackId::new("now"), 0).unwrap();
    let ids: Vec<&str> = events.iter().map(|e| e.track_id.as_str()).collect();
    assert_eq!(vec!["a", "b", "c", "d", "e", "now"], ids);
    let fractions: Vec<f32> = events.iter().map(|e| e.played_fraction).collect();
    assert_eq!(vec![0.25, 0.0, 1.0, 0.5, 1.0, 1.0], fractions);
    assert_eq!(
        5_001, events[5].started_at_ms,
        "the clock is behind the log"
    );
    assert!(events[5].completed && !events[5].skipped);
    let later = smart_history_for(&history, &TrackId::new("now"), 9_000).unwrap();
    assert_eq!(9_000, later[5].started_at_ms);
    let empty = smart_history_from_recent(&[], &TrackId::new("x"), 7);
    assert_eq!(1, empty.len());
    assert_eq!(7, empty[0].started_at_ms);
    assert_eq!(
        0.0,
        played_fraction(&ListenEvent::new("z", 0, 10, Some(0), true, false)) - 1.0,
        "a zero duration falls back to the flags"
    );
}

// ---- The playlist policy and the chooser's inputs ----

fn playlist(ids: &[&str], marked: bool) -> SmartPlaylist {
    SmartPlaylist {
        track_ids: ids.iter().map(|s| s.to_string()).collect(),
        include_in_smart: marked,
    }
}

#[test]
fn unmarked_playlists_feed_the_personal_term_and_marked_ones_keep_together() {
    let playlists = vec![
        playlist(&["b", "a", "b"], false),
        playlist(&["solo", "solo"], false),
        playlist(&["z", "y"], true),
        playlist(&["y", "z", "y"], true),
        playlist(&["b", "a"], true),
        playlist(&["only"], true),
        playlist(&["é", "e", "Z"], true),
    ];
    let names = |lists: Vec<Vec<TrackId>>| -> Vec<Vec<String>> {
        lists
            .iter()
            .map(|p| p.iter().map(|t| t.as_str().to_string()).collect())
            .collect()
    };
    let personal = names(smart_personal_playlists(&playlists));
    assert_eq!(vec![vec!["b", "a", "b"]], personal);
    let groups = names(smart_companion_memberships(&playlists));
    assert_eq!(
        vec![vec!["Z", "e", "é"], vec!["a", "b"], vec!["y", "z"]],
        groups,
        "distinct ids in String order, duplicates and one-track groups dropped, canonical order"
    );
    assert_eq!(5, smart_user_playlists(&playlists).len());
}

#[test]
fn the_chooser_passes_no_personal_inputs_without_learning_or_a_model() {
    let model = Arc::new(PersonalModel::empty());
    let hearts = vec![TrackId::new("h1"), TrackId::new("h2"), TrackId::new("h1")];
    let lists = vec![vec![
        TrackId::new("a"),
        TrackId::new("b"),
        TrackId::new("a"),
    ]];
    assert!(chooser_personal_inputs(
        false,
        Some(Arc::clone(&model)),
        true,
        &hearts,
        &lists,
        true,
        None
    )
    .is_none());
    assert!(chooser_personal_inputs(true, None, true, &hearts, &lists, true, None).is_none());
    let inputs = chooser_personal_inputs(
        true,
        Some(Arc::clone(&model)),
        true,
        &hearts,
        &lists,
        false,
        None,
    )
    .expect("inputs");
    let names = |v: &[TrackId]| v.iter().map(|t| t.as_str().to_string()).collect::<Vec<_>>();
    assert_eq!(vec!["h1", "h2"], names(&inputs.hearts));
    assert_eq!(vec!["a", "b"], names(&inputs.playlists[0]));
    assert_eq!(RecencyMode::Novelty, inputs.recency);
    assert!(!inputs.artist_term);
    let without =
        chooser_personal_inputs(true, Some(model), false, &hearts, &lists, true, None).unwrap();
    assert!(without.hearts.is_empty());
}

// ---- PlaylistPresentationIdentityTest: the SMART membership policy ----

fn names(lists: Vec<Vec<TrackId>>) -> Vec<Vec<String>> {
    lists
        .iter()
        .map(|p| p.iter().map(|t| t.as_str().to_string()).collect())
        .collect()
}

#[test]
fn smart_memberships_ignore_disabled_and_ineffective_playlists() {
    let playlists = vec![
        playlist(&["a", "b"], false),
        playlist(&["a"], true),
        playlist(&["a", "b", "a"], true),
        playlist(&["b", "a"], true),
    ];
    assert_eq!(
        vec![vec!["a", "b"]],
        names(smart_companion_memberships(&playlists))
    );
}

#[test]
fn the_personal_term_reads_only_unmarked_playlists() {
    let playlists = vec![
        playlist(&["a", "b"], true),
        playlist(&["c", "d"], false),
        playlist(&["e"], false),
    ];
    assert_eq!(
        vec![vec!["c", "d"]],
        names(smart_personal_playlists(&playlists))
    );
    assert_eq!(2, smart_user_playlists(&playlists).len());
}

#[test]
fn smart_membership_policy_is_invariant_to_playlist_and_track_reordering() {
    let first = playlist(&["z", "a"], true);
    let second = playlist(&["m", "b"], true);
    let reversed = |p: &SmartPlaylist| SmartPlaylist {
        track_ids: p.track_ids.iter().rev().cloned().collect(),
        include_in_smart: p.include_in_smart,
    };
    assert_eq!(
        smart_companion_memberships(&[first.clone(), second.clone()]),
        smart_companion_memberships(&[reversed(&second), reversed(&first)])
    );
}
