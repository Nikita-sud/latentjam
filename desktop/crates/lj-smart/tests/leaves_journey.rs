// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `JourneySequencerTest.kt`, case for case, over the chain snapshot.

use std::collections::BTreeSet;
use std::f64::consts::PI;

use lj_smart::chain::snapshot_space::ChainSnapshot;
use lj_smart::chain::{ChainSpace, CompanionMembership, JourneySequencer};
use lj_smart::snapshot::{BuildOptions, SmartTrack};
use lj_smart::text::metadata::TrackMeta;

struct Row {
    id: String,
    audio: Vec<f32>,
    descriptor: Option<Vec<f32>>,
    meta: TrackMeta,
}

/// `track(row, vector)`: `TrackMeta("Song $row", "Artist $row", null, null, null)`.
fn track(row: usize, vector: Vec<f32>) -> Row {
    let title = format!("Song {row}");
    let artist = format!("Artist {row}");
    Row {
        id: row.to_string(),
        audio: vector,
        descriptor: None,
        meta: TrackMeta::basic(Some(&title), Some(&artist), None, None, None),
    }
}

fn build(rows: Vec<Row>) -> Option<ChainSnapshot> {
    let tracks: Vec<SmartTrack<'_>> = rows
        .iter()
        .map(|r| SmartTrack {
            descriptor: r.descriptor.as_deref(),
            ..SmartTrack::new(&r.id, &r.audio)
        })
        .collect();
    let meta = rows.iter().map(|r| r.meta.clone()).collect();
    ChainSnapshot::build::<()>(&tracks, meta, BuildOptions::default())
}

fn circle(n: usize, partial_descriptors: bool) -> ChainSnapshot {
    build(
        (0..n)
            .map(|row| {
                // `2 * PI * row / n` in Double.
                let angle = 2.0 * PI * row as f64 / n as f64;
                let mut v = vec![0f32; 960];
                v[0] = angle.cos() as f32;
                v[1] = angle.sin() as f32;
                let mut t = track(row, v);
                if partial_descriptors && row % 2 == 0 {
                    t.descriptor = Some(vec![angle.cos() as f32, angle.sin() as f32]);
                }
                t
            })
            .collect(),
    )
    .expect("a usable circle")
}

fn distance(space: &ChainSnapshot, rows: &[usize]) -> f32 {
    rows.windows(2)
        .map(|w| {
            let d = 1.0 - space.centered_cosine(w[0], w[1]);
            (d * d) as f64
        })
        .sum::<f64>() as f32
}

fn set(rows: &[usize]) -> BTreeSet<usize> {
    rows.iter().copied().collect()
}

#[test]
fn bridges_an_alternating_route_without_changing_its_songs_or_destination() {
    let space = circle(8, false);
    let original = vec![0, 4, 2, 6, 1, 5, 3, 7];
    let ordered = JourneySequencer::order_plain(&space, &original);

    assert_eq!(set(&original), set(&ordered));
    assert_eq!(original.len(), ordered.len());
    assert_eq!(original.first(), ordered.first());
    assert_eq!(original.last(), ordered.last());
    assert!(distance(&space, &ordered) < distance(&space, &original) / 2.0);
    assert!(ordered
        .windows(2)
        .all(|w| space.centered_cosine(w[0], w[1]) > 0.0));
    assert_eq!(vec![0, 4, 2, 6, 1, 5, 3, 7], original);
}

#[test]
fn long_plans_keep_every_window_and_its_boundary_tracks_intact() {
    let space = circle(29, false);
    let original: Vec<usize> = (0..29).map(|i| i * 11 % 29).collect();
    let ordered = JourneySequencer::order_plain(&space, &original);

    for (before, after) in original.chunks(12).zip(ordered.chunks(12)) {
        assert_eq!(set(before), set(after));
        assert_eq!(before.len(), after.len());
        assert_eq!(before.first(), after.first());
        assert_eq!(before.last(), after.last());
        assert!(distance(&space, after) <= distance(&space, before) + 1e-5);
    }
    assert_eq!(ordered, JourneySequencer::order_plain(&space, &original));
}

#[test]
fn short_or_indistinguishable_plans_retain_the_original_ranking() {
    let space = circle(8, false);
    for n in 0..=3 {
        let rows: Vec<usize> = (0..n).collect();
        assert_eq!(rows, JourneySequencer::order_plain(&space, &rows));
    }
    let tied = build(
        (0..8)
            .map(|row| {
                let mut v = vec![0f32; 960];
                v[row] = 1.0;
                track(row, v)
            })
            .collect(),
    )
    .expect("usable rows");
    let rows = vec![7, 2, 5, 3, 0, 6, 4, 1];
    assert_eq!(rows, JourneySequencer::order_plain(&tied, &rows));
}

#[test]
fn partial_semantic_coverage_still_produces_a_deterministic_complete_route() {
    let space = circle(8, true);
    let rows = vec![0, 4, 2, 6, 1, 5, 3, 7];
    let ordered = JourneySequencer::order_plain(&space, &rows);
    let mut sorted_rows = rows.clone();
    sorted_rows.sort();
    let mut sorted_ordered = ordered.clone();
    sorted_ordered.sort();
    assert_eq!(sorted_rows, sorted_ordered);
    assert_eq!(rows.first(), ordered.first());
    assert_eq!(rows.last(), ordered.last());
    assert_eq!(ordered, JourneySequencer::order_plain(&space, &rows));
}

#[test]
fn a_continued_plan_may_move_its_first_pick_toward_the_track_before_it() {
    let space = circle(24, false);
    let rows = vec![
        12, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 20, 14, 15, 16, 17, 18, 19,
    ];
    let plain = JourneySequencer::order_plain(&space, &rows);
    assert_eq!(12, plain[0]);
    let continued = JourneySequencer::order(&space, &rows, Some(0), 0.0, None, 0.0);

    assert_eq!(set(&rows), set(&continued));
    assert!(space.centered_cosine(0, continued[0]) > space.centered_cosine(0, 12));
    let with_start = |r: &[usize]| {
        let mut v = vec![0];
        v.extend_from_slice(&r[..12]);
        v
    };
    assert!(distance(&space, &with_start(&continued)) < distance(&space, &with_start(&plain)));
    // Only the first window changes: its destination and every later window stay as they were.
    assert_eq!(plain[11], continued[11]);
    assert_eq!(plain[12..], continued[12..]);
}

// Beyond the Kotlin file: the artist and playlist terms, which the Kotlin tests reach only through
// the engine.

#[test]
fn a_same_artist_neighbour_costs_more_and_a_shared_playlist_less() {
    // Rows 0..8 around a circle; rows 2 and 3 by one artist sit side by side in the plain order.
    let mut tracks: Vec<Row> = (0..8)
        .map(|row| {
            let angle = 2.0 * PI * row as f64 / 8.0;
            let mut v = vec![0f32; 960];
            v[0] = angle.cos() as f32;
            v[1] = angle.sin() as f32;
            track(row, v)
        })
        .collect();
    tracks[2].meta = tracks[2].meta.copy(|f| f.artist = Some("Shared".into()));
    tracks[3].meta = tracks[3].meta.copy(|f| f.artist = Some("Shared".into()));
    let space = build(tracks).expect("usable rows");
    let rows = vec![0, 1, 2, 3, 4, 5, 6, 7];
    assert_eq!(rows, JourneySequencer::order_plain(&space, &rows));
    let apart = JourneySequencer::order(&space, &rows, None, 2.0, None, 0.0);
    let at = |r: &[usize], x: usize| r.iter().position(|&y| y == x).expect("present");
    assert_ne!(at(&apart, 2).abs_diff(at(&apart, 3)), 1, "{apart:?}");
    assert_eq!(set(&apart), set(&rows));
    assert_eq!(apart[0], 0);
    assert_eq!(apart[7], 7);

    // A marked playlist holding both pulls them back together.
    let ids: Vec<&str> = (0..space.size())
        .map(|r| space.id(r).expect("row"))
        .collect();
    let companions = CompanionMembership::build(&ids, &[vec!["2", "3"]]);
    let together = JourneySequencer::order(&space, &rows, None, 2.0, Some(&companions), 1.0);
    assert_eq!(
        at(&together, 2).abs_diff(at(&together, 3)),
        1,
        "{together:?}"
    );
}
