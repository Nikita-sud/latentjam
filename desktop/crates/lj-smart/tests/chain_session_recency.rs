// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `SessionRecencyTest.kt`: tracks of the current listening session stay out of the queue.

use lj_history::types::TrackId;
use lj_smart::chain::snapshot_space::ChainSnapshot;
use lj_smart::chain::{ChainResult, ChainTuning, SmartChain};
use lj_smart::snapshot::{BuildOptions, SmartTrack, AUDIO_DIM, TEXT_DIM};
use lj_smart::text::metadata::TrackMeta;
use lj_smart::SmartHistoryEvent;

/// Rows `0..n`: row `i` on audio axis `i` and text axis `i`, `TrackMeta("title i", "artist i")`.
fn snapshot(n: usize) -> ChainSnapshot {
    let ids: Vec<String> = (0..n).map(|i| i.to_string()).collect();
    let audio: Vec<Vec<f32>> = (0..n)
        .map(|i| {
            let mut v = vec![0f32; AUDIO_DIM];
            v[i] = 1.0;
            v
        })
        .collect();
    let text: Vec<Vec<f32>> = (0..n)
        .map(|i| {
            let mut v = vec![0f32; TEXT_DIM];
            v[i] = 1.0;
            v
        })
        .collect();
    let rows: Vec<SmartTrack<'_>> = (0..n)
        .map(|i| SmartTrack {
            text: Some(&text[i]),
            ..SmartTrack::new(&ids[i], &audio[i])
        })
        .collect();
    let meta = (0..n)
        .map(|i| {
            TrackMeta::basic(
                Some(&format!("title{i}")),
                Some(&format!("artist{i}")),
                None,
                None,
                None,
            )
        })
        .collect();
    ChainSnapshot::build::<()>(&rows, meta, BuildOptions::default()).expect("usable rows")
}

fn event(row: usize, at: i64, played: f32, skipped: bool) -> SmartHistoryEvent {
    SmartHistoryEvent {
        track_id: TrackId::new(row.to_string()),
        started_at_ms: at,
        played_fraction: played,
        completed: played >= 0.8,
        skipped,
    }
}

fn build(s: &ChainSnapshot, length: i32, history: &[SmartHistoryEvent]) -> ChainResult {
    SmartChain::new(s, None, 0.0, &[], ChainTuning::default())
        .build("0", length, history, None, None)
}

#[test]
fn tracks_played_in_the_current_session_stay_out_of_the_queue() {
    let s = snapshot(12);
    let r = build(
        &s,
        4,
        &[
            event(1, 0, 1.0, false),
            event(2, 60_000, 1.0, false),
            event(3, 120_000, 1.0, false),
            event(0, 180_000, 1.0, false),
        ],
    );
    assert!(
        !r.pool.iter().any(|&x| (1..=3).contains(&x)),
        "session rows must not take pool slots: {:?}",
        r.pool
    );
    assert!(!r.rows.iter().any(|&x| (1..=3).contains(&x)));
    assert_eq!(r.rows.len(), 4);
}

#[test]
fn a_gap_longer_than_the_session_window_ends_the_session() {
    let s = snapshot(12);
    let gap = 40 * 60 * 1000;
    let r = build(
        &s,
        4,
        &[
            event(1, 0, 1.0, false),
            event(2, gap, 1.0, false),
            event(3, gap + 60_000, 1.0, false),
            event(0, gap + 120_000, 1.0, false),
        ],
    );
    assert!(
        r.pool.contains(&1),
        "row 1 is on the far side of a 40-minute gap"
    );
    assert!(!r.pool.iter().any(|&x| x == 2 || x == 3));
}

#[test]
fn consecutive_gaps_define_the_session_not_the_distance_from_the_newest_play() {
    let s = snapshot(12);
    let minute = 60 * 1000;
    let r = build(
        &s,
        4,
        &[
            event(1, 0, 1.0, false),
            event(2, 25 * minute, 1.0, false),
            event(3, 50 * minute, 1.0, false),
            event(0, 75 * minute, 1.0, false),
        ],
    );
    assert!(
        !r.pool.iter().any(|&x| (1..=3).contains(&x)),
        "no adjacent gap exceeds the window, so all three are one session"
    );
}

#[test]
fn a_track_skipped_seconds_ago_is_excluded_like_one_played_through() {
    let s = snapshot(12);
    let r = build(
        &s,
        4,
        &[event(1, 0, 0.02, true), event(0, 30_000, 1.0, false)],
    );
    assert!(!r.pool.contains(&1));
}

#[test]
fn no_history_excludes_nothing() {
    let s = snapshot(12);
    let cold = build(&s, 5, &[]);
    assert_eq!(cold.rows.len(), 5);
    assert_eq!(
        cold.pool.len(),
        11,
        "every row but the seed stays a candidate"
    );
}

#[test]
fn a_session_larger_than_the_library_re_admits_the_oldest_plays_first() {
    let s = snapshot(6);
    let r = build(
        &s,
        3,
        &[
            event(1, 0, 1.0, false),
            event(2, 60_000, 1.0, false),
            event(3, 120_000, 1.0, false),
            event(4, 180_000, 1.0, false),
            event(5, 240_000, 1.0, false),
            event(0, 300_000, 1.0, false),
        ],
    );
    assert_eq!(r.rows.len(), 3, "the queue still reaches the asked length");
    assert!(
        [1, 2, 3].iter().all(|x| r.pool.contains(x)),
        "the three oldest plays come back: {:?}",
        r.pool
    );
    assert!(
        !r.pool.iter().any(|&x| x == 4 || x == 5),
        "the two newest plays stay out: {:?}",
        r.pool
    );
}

#[test]
fn re_admission_returns_listened_tracks_before_skipped_ones_even_when_the_skips_are_older() {
    let s = snapshot(6);
    let r = build(
        &s,
        3,
        &[
            event(1, 0, 0.02, true),
            event(2, 60_000, 0.05, true),
            event(3, 120_000, 1.0, false),
            event(4, 180_000, 1.0, false),
            event(0, 240_000, 1.0, false),
        ],
    );
    assert!(
        [3, 4].iter().all(|x| r.pool.contains(x)),
        "the listened tracks come back first: {:?}",
        r.pool
    );
    assert!(
        !r.pool.iter().any(|&x| x == 1 || x == 2),
        "the skipped tracks stay out though older: {:?}",
        r.pool
    );
}
