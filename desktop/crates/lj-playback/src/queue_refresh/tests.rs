// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tests ported from `QueueRefreshTest.kt`.

use std::collections::HashMap;

use super::*;

fn track(id: &str, title: &str) -> TrackDescriptor {
    TrackDescriptor::titled(id, title)
}

fn tid(id: &str) -> TrackId {
    TrackId(id.into())
}

fn with_art(id: &str, artwork: Option<&str>) -> TrackDescriptor {
    TrackDescriptor {
        artwork_uri: artwork.map(str::to_string),
        ..TrackDescriptor::new(tid(id))
    }
}

fn strings(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

const ALBUM_ART: &str = "content://media/external/audio/albumart/12?v=1";

#[test]
fn refreshed_tracks_replace_queued_descriptors_in_place() {
    let queue = vec![
        track("a", "A"),
        track("b", "B"),
        track("a", "A"),
        track("c", "C"),
    ];
    let updates = HashMap::from([(tid("a"), track("a", "A2")), (tid("x"), track("x", "X"))]);
    let refreshed = refreshed_tracks(&queue, &updates);
    assert_eq!(
        Some(vec!["A2", "B", "A2", "C"]),
        refreshed
            .as_ref()
            .map(|q| q.iter().map(|t| t.title.as_deref().unwrap()).collect())
    );
}

#[test]
fn a_refresh_that_changes_nothing_says_so() {
    let queue = vec![track("a", "A")];
    assert_eq!(
        None,
        refreshed_tracks(&queue, &HashMap::from([(tid("a"), track("a", "A"))]))
    );
    assert_eq!(None, refreshed_tracks(&queue, &HashMap::new()));
}

#[test]
fn only_the_song_whose_own_cover_was_saved_gets_a_new_cover() {
    // The queue holds a whole album; the save changed one song's file, and only that song is
    // refreshed.
    let queue = strings(&["a", "b", "c"]);
    let previous: HashMap<TrackId, Option<String>> = queue
        .iter()
        .map(|id| (tid(id), Some(ALBUM_ART.to_string())))
        .collect();
    let updates = HashMap::from([(tid("b"), with_art("b", Some("file:///covers/0a1b2c3d.jpg")))]);
    assert_eq!(
        vec![(1, true)],
        refreshed_items(&queue, &previous, &updates, &HashMap::new())
    );
}

#[test]
fn a_refresh_that_keeps_the_cover_leaves_the_items_artwork_alone() {
    let queue = strings(&["a", "b", "a"]);
    let previous = HashMap::from([
        (tid("a"), Some(ALBUM_ART.to_string())),
        (tid("b"), Some(ALBUM_ART.to_string())),
    ]);
    let updates = HashMap::from([(
        tid("a"),
        TrackDescriptor {
            title: Some("New".into()),
            ..with_art("a", Some(ALBUM_ART))
        },
    )]);
    assert_eq!(
        vec![(0, false), (2, false)],
        refreshed_items(&queue, &previous, &updates, &HashMap::new())
    );
}

#[test]
fn a_removed_cover_and_a_track_not_held_before_both_change_the_cover() {
    let queue = strings(&["a", "b"]);
    let previous = HashMap::from([(tid("a"), Some(ALBUM_ART.to_string()))]);
    let updates = HashMap::from([
        (tid("a"), with_art("a", None)),
        (tid("b"), with_art("b", Some(ALBUM_ART))),
    ]);
    assert_eq!(
        vec![(0, true), (1, true)],
        refreshed_items(&queue, &previous, &updates, &HashMap::new())
    );
}

#[test]
fn a_track_the_refresh_leaves_as_it_was_is_not_refreshed_in_the_queue() {
    // A library pass hands every track over; only one was retagged.
    let a = TrackDescriptor {
        title: Some("A".into()),
        ..with_art("a", Some(ALBUM_ART))
    };
    let b = TrackDescriptor {
        title: Some("B".into()),
        ..with_art("b", Some(ALBUM_ART))
    };
    let queue = strings(&["a", "b", "a"]);
    let held = HashMap::from([(tid("a"), Some(a.clone())), (tid("b"), Some(b.clone()))]);
    let held_art: HashMap<TrackId, Option<String>> = held
        .iter()
        .map(|(k, v)| (k.clone(), v.as_ref().unwrap().artwork_uri.clone()))
        .collect();
    let updates = HashMap::from([
        (tid("a"), a),
        (
            tid("b"),
            TrackDescriptor {
                title: Some("B (2021)".into()),
                ..b
            },
        ),
    ]);

    assert_eq!(
        vec![(1, false)],
        refreshed_items(&queue, &held_art, &updates, &held)
    );
    // Nothing known of what was held: every named row is refreshed, as before.
    assert_eq!(
        3,
        refreshed_items(&queue, &held_art, &updates, &HashMap::new()).len()
    );
}
