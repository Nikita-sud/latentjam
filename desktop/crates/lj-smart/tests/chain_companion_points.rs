// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `CompanionPointsTest.kt`: marked playlists as points (`ChainTuning.companionPoints`); nothing
//! is guaranteed, everything is scored.

mod chain_support;

use chain_support::{artist, build, group, snapshot_of, soft, unit};
use lj_smart::chain::snapshot_space::ChainSnapshot;
use lj_smart::chain::{
    ChainSpace, ChainTuning, CompanionMembership, CompanionPoints, JourneySequencer,
};

fn points(together: f32, comeback: f32) -> Option<CompanionPoints> {
    Some(CompanionPoints { together, comeback })
}

/// The seed (row 0) and its marked playlist (1-4, one artist) that sounds only a little like it;
/// twenty closer tracks by twenty artists (5-24); fillers that keep the library mean near zero.
fn far_playlist() -> ChainSnapshot {
    let mut t = vec![(unit(&[(0, 1.0)]), "Seed".to_string())];
    for i in 1..=4 {
        t.push((unit(&[(0, 0.45), (100 + i, 0.9)]), "Marked".into()));
    }
    for k in 5..=24 {
        t.push((unit(&[(0, 1.0), (200 + k, 0.45)]), format!("Close {k}")));
    }
    for k in 25..=44 {
        t.push((unit(&[(0, -1.0), (400 + k, 0.5)]), format!("Filler {k}")));
    }
    snapshot_of(&t)
}

/// The seed; two tracks (1, 2) a little like it and opposite to each other; close tracks 5-12;
/// fillers.
fn opposites() -> ChainSnapshot {
    let mut t = vec![(unit(&[(0, 1.0)]), "Seed".to_string())];
    t.push((unit(&[(0, 0.45), (101, 0.9)]), "Up".into()));
    t.push((unit(&[(0, 0.45), (101, -0.9)]), "Down".into()));
    for k in 3..=4 {
        t.push((unit(&[(0, -1.0), (300 + k, 0.5)]), format!("Spare {k}")));
    }
    for k in 5..=12 {
        t.push((unit(&[(0, 1.0), (200 + k, 0.45)]), format!("Close {k}")));
    }
    for k in 13..=30 {
        t.push((unit(&[(0, -1.0), (400 + k, 0.5)]), format!("Filler {k}")));
    }
    snapshot_of(&t)
}

/// The seed and five tracks by its artist A (1-5) close to it; five at `other_closeness`
/// (6-10), by B or by five artists; fillers, and `unrelated` tracks each on an axis of its own.
fn two_artists(
    unrelated: usize,
    other_closeness: f32,
    others_by_one_artist: bool,
) -> ChainSnapshot {
    let far = (1.0 - other_closeness * other_closeness).sqrt();
    let mut t = vec![(unit(&[(0, 1.0)]), "A".to_string())];
    for i in 1..=5 {
        t.push((unit(&[(0, 1.0), (10 + i, 0.25)]), "A".into()));
    }
    for j in 1..=5 {
        let name = if others_by_one_artist {
            "B".to_string()
        } else {
            format!("B{j}")
        };
        t.push((unit(&[(0, other_closeness), (1, 0.3), (30 + j, far)]), name));
    }
    for k in 1..=12 {
        t.push((unit(&[(0, -1.0), (60 + k, 0.5)]), format!("Filler {k}")));
    }
    for k in 1..=unrelated {
        t.push((unit(&[(600 + k, 1.0)]), format!("Unrelated {k}")));
    }
    snapshot_of(&t)
}

fn neighbours(s: &ChainSnapshot, rows: &[usize]) -> usize {
    rows.windows(2)
        .filter(|w| artist(s, w[0]) == artist(s, w[1]))
        .count()
}

fn longest_run(s: &ChainSnapshot, rows: &[usize]) -> usize {
    let mut names = vec![artist(s, 0)];
    names.extend(rows.iter().map(|&r| artist(s, r)));
    let (mut best, mut run) = (1, 1);
    for i in 1..names.len() {
        run = if names[i] == names[i - 1] { run + 1 } else { 1 };
        best = best.max(run);
    }
    best
}

fn in_playlist(row: usize) -> bool {
    (1..=4).contains(&row)
}

#[test]
fn points_change_nothing_without_marked_playlists() {
    let s = far_playlist();
    let plain = build(&s, &[], soft(), "0", 10);
    let with_points = build(
        &s,
        &[],
        ChainTuning {
            companion_points: points(1.0, 1.0),
            ..soft()
        },
        "0",
        10,
    );
    assert_eq!(plain, with_points);
}

#[test]
fn a_marked_playlist_gets_no_guaranteed_turn() {
    let s = far_playlist();
    let marked = vec![group(0..=4)];
    let quota = build(&s, &marked, ChainTuning::default(), "0", 6).rows;
    assert!(in_playlist(quota[2]), "quota turn: {quota:?}");
    let scored = build(
        &s,
        &marked,
        ChainTuning {
            companion_points: points(0.0, 0.0),
            ..soft()
        },
        "0",
        6,
    )
    .rows;
    assert!(
        !scored.iter().any(|&r| in_playlist(r)),
        "no points, no turn: {scored:?}"
    );
}

#[test]
fn a_marked_playlist_that_sounds_further_away_comes_back_with_every_pick_it_misses() {
    let s = far_playlist();
    let marked = vec![group(0..=4)];
    let picks = |comeback: f32| {
        build(
            &s,
            &marked,
            ChainTuning {
                companion_points: points(0.0, comeback),
                ..soft()
            },
            "0",
            8,
        )
        .rows
    };
    assert!(!picks(0.0).iter().any(|&r| in_playlist(r)));
    let back = picks(1.0);
    let first = back.iter().position(|&r| in_playlist(r));
    assert!(
        first.is_some_and(|f| (1..=7).contains(&f)),
        "it misses a pick or more, then plays: {back:?}"
    );
}

#[test]
fn a_run_inside_a_small_marked_playlist_pays_almost_no_artist_penalty() {
    let s = two_artists(200, 0.5, true);
    let picks = |penalty: f32, marked: &[Vec<String>]| {
        build(
            &s,
            marked,
            ChainTuning {
                artist_run_penalty: penalty,
                companion_points: points(0.0, 0.0),
                ..soft()
            },
            "0",
            8,
        )
        .rows
    };
    let free = picks(0.0, &[]);
    let paid = picks(1.0, &[]);
    assert!(
        longest_run(&s, &paid) < longest_run(&s, &free),
        "the fixture's run must pay: {paid:?}"
    );
    let marked = picks(1.0, &[group(0..=5)]);
    assert!(
        longest_run(&s, &marked) > longest_run(&s, &paid),
        "marked {marked:?}, unmarked {paid:?}"
    );
}

#[test]
fn a_run_inside_a_playlist_of_the_whole_library_still_pays_most_of_the_penalty() {
    let s = two_artists(0, 0.5, true);
    let everything = vec![group(0..=s.size() - 1)];
    let picks = |penalty: f32, marked: &[Vec<String>]| {
        build(
            &s,
            marked,
            ChainTuning {
                artist_run_penalty: penalty,
                companion_points: points(0.0, 0.0),
                ..soft()
            },
            "0",
            8,
        )
        .rows
    };
    assert!(longest_run(&s, &picks(1.0, &everything)) < longest_run(&s, &picks(0.0, &[])));
}

#[test]
fn the_order_keeps_one_artists_tracks_of_a_marked_playlist_together() {
    let s = two_artists(200, 0.8, false);
    let rows = [6, 1, 2, 3, 4, 5, 7, 8, 9, 10];
    let spaced = JourneySequencer::order(&s, &rows, None, 2.0, None, 0.0);
    let plain = JourneySequencer::order(&s, &rows, None, 0.0, None, 0.0);
    assert!(neighbours(&s, &spaced) < neighbours(&s, &plain));
    let ids: Vec<String> = (0..s.size()).map(|i| i.to_string()).collect();
    let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let playlist = CompanionMembership::build(&id_refs, &[group(1..=5)]);
    let marked = JourneySequencer::order(&s, &rows, None, 2.0, Some(&playlist), 0.0);
    assert!(
        neighbours(&s, &marked) > neighbours(&s, &spaced),
        "marked {marked:?}, unmarked {spaced:?}"
    );
}

#[test]
fn the_order_brings_two_tracks_of_a_marked_playlist_next_to_each_other() {
    let s = opposites();
    let rows = [5, 1, 6, 7, 8, 2, 9, 10];
    let ids: Vec<String> = (0..s.size()).map(|i| i.to_string()).collect();
    let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let playlist = CompanionMembership::build(&id_refs, &[group(1..=2)]);
    let adjacent = |order: &[usize]| {
        order
            .windows(2)
            .any(|w| (w[0] == 1 && w[1] == 2) || (w[0] == 2 && w[1] == 1))
    };
    assert!(
        !adjacent(&JourneySequencer::order(&s, &rows, None, 0.0, None, 0.0)),
        "the fixture must keep them apart"
    );
    assert!(adjacent(&JourneySequencer::order(
        &s,
        &rows,
        None,
        0.0,
        Some(&playlist),
        5.0
    )));
}
