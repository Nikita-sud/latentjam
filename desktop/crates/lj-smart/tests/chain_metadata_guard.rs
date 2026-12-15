// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `SmartChainMetadataGuardTest.kt`: unknown artists, repeated recordings and missing titles in
//! the chain's metadata guards.

use std::collections::HashSet;

use lj_smart::chain::snapshot_space::ChainSnapshot;
use lj_smart::chain::{ChainResult, ChainTuning, SmartChain};
use lj_smart::snapshot::{BuildOptions, SmartTrack, AUDIO_DIM};
use lj_smart::text::metadata::TrackMeta;

struct Row {
    id: String,
    audio: Vec<f32>,
    meta: TrackMeta,
}

/// `track(row, title, artist)`: audio axis `row`, `TrackMeta(title, artist, null, "Rock", null)`.
fn track(row: usize, title: Option<&str>, artist: Option<&str>) -> Row {
    let mut audio = vec![0f32; AUDIO_DIM];
    audio[row] = 1.0;
    Row {
        id: row.to_string(),
        audio,
        meta: TrackMeta::basic(title, artist, None, Some("Rock"), None),
    }
}

fn snapshot(rows: &[Row]) -> ChainSnapshot {
    let tracks: Vec<SmartTrack<'_>> = rows
        .iter()
        .map(|r| SmartTrack::new(&r.id, &r.audio))
        .collect();
    let meta = rows.iter().map(|r| r.meta.clone()).collect();
    ChainSnapshot::build::<()>(&tracks, meta, BuildOptions::default()).expect("usable rows")
}

fn chain(s: &ChainSnapshot, seed: &str, length: i32, groups: &[Vec<String>]) -> ChainResult {
    SmartChain::new(s, None, 0.0, groups, ChainTuning::default()).build(
        seed,
        length,
        &[],
        None,
        None,
    )
}

fn build(rows: &[Row]) -> ChainResult {
    chain(&snapshot(rows), &rows[0].id, 12, &[])
}

#[test]
fn unknown_artists_share_neither_a_spacing_window_nor_an_artist_cap() {
    let rows: Vec<Row> = (0..=12)
        .map(|r| track(r, Some(&format!("Track {r}")), None))
        .collect();
    assert_eq!(build(&rows).rows.len(), 12);
}

#[test]
fn a_focused_three_artist_collection_fills_a_queue_without_repeating_recordings() {
    let rows: Vec<Row> = (0..=26)
        .map(|r| {
            track(
                r,
                Some(&format!("Song {r}")),
                Some(&format!("Artist {}", r % 3)),
            )
        })
        .collect();
    let s = snapshot(&rows);
    let result = chain(&s, "0", 18, &[]);
    assert_eq!(result.rows.len(), 18);
    assert_eq!(result.rows.iter().collect::<HashSet<_>>().len(), 18);
    assert!(!result.rows.contains(&0));
    let artists: Vec<_> = result
        .rows
        .iter()
        .map(|&r| s.meta(r).and_then(|m| m.fields().artist.clone()))
        .collect();
    assert!(artists.windows(2).all(|w| w[0] != w[1]));
}

#[test]
fn a_one_artist_pool_goes_on_to_the_cap_instead_of_stopping_after_its_first_song() {
    let rows: Vec<Row> = (0..=12)
        .map(|r| track(r, Some(&format!("Song {r}")), Some("Band")))
        .collect();
    let result = build(&rows);
    assert_eq!(result.rows.len(), 6);
    assert_eq!(result.rows.iter().collect::<HashSet<_>>().len(), 6);
    assert!(!result.rows.contains(&0));
}

#[test]
fn matching_titles_by_different_or_unknown_artists_stay_distinct_songs() {
    for unknown_artist in [false, true] {
        let rows: Vec<Row> = (0..=12)
            .map(|r| {
                let artist = format!("Artist {r}");
                track(
                    r,
                    Some(&format!("Intro (Version {r})")),
                    (!unknown_artist).then_some(artist.as_str()),
                )
            })
            .collect();
        assert_eq!(build(&rows).rows.len(), 12);
    }
}

#[test]
fn alternate_releases_of_the_seed_do_not_hide_an_eligible_song_beyond_the_retrieval_limit() {
    let mut copies: Vec<Row> = (0..=100)
        .map(|r| {
            track(
                r,
                Some(&format!("Intro (Version {r})")),
                Some("Same Artist"),
            )
        })
        .collect();
    for (r, c) in copies.iter_mut().enumerate() {
        c.audio = vec![0f32; AUDIO_DIM];
        c.audio[0] = 1.0;
        c.audio[r + 1] = 0.01;
    }
    let group: Vec<String> = copies.iter().map(|c| c.id.clone()).collect();
    let other = track(500, Some("Other Song"), Some("Other Artist"));
    let mut rows = copies;
    rows.push(other);
    let s = snapshot(&rows);
    let other_row = s.row_of("500").expect("row");
    let result = chain(&s, "0", 12, &[group]);
    assert_eq!(result.pool, vec![other_row]);
    assert_eq!(result.rows, vec![other_row]);
    rows.pop();
    assert!(build(&rows).rows.is_empty(), "real repeats stay out");
}

#[test]
fn productive_retrieval_keeps_its_original_pool_even_with_a_rejected_repeat() {
    let rows = [
        track(0, Some("Intro"), Some("Artist")),
        track(1, Some("Intro (Remaster)"), Some("Artist")),
        track(2, Some("Other"), Some("Other Artist")),
    ];
    let result = build(&rows);
    assert_eq!(
        result.pool.iter().copied().collect::<HashSet<_>>(),
        HashSet::from([1, 2])
    );
    assert_eq!(result.rows, vec![2]);
}

#[test]
fn missing_titles_do_not_make_every_untitled_candidate_look_duplicated() {
    let rows: Vec<Row> = (0..4)
        .map(|r| {
            let mut t = track(
                r,
                if r % 2 == 0 { None } else { Some("   ") },
                Some(&format!("artist{r}")),
            );
            t.meta = TrackMeta::basic(
                if r % 2 == 0 { None } else { Some("   ") },
                Some(&format!("artist{r}")),
                None,
                None,
                None,
            );
            t
        })
        .collect();
    let s = snapshot(&rows);
    assert_eq!(chain(&s, "0", 3, &[]).rows.len(), 3);
}
