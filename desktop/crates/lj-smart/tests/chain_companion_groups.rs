// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `CompanionGroupsTest.kt` (`CompanionGroupsTest`, `NestedCompanionGroupsTest`,
//! `DurationSanityTest`): marked playlists as a nudge and a quota, never a fence.

use lj_smart::chain::snapshot_space::ChainSnapshot;
use lj_smart::chain::tuning::duration_sanity_multiplier;
use lj_smart::chain::{ChainResult, ChainTuning, CompanionMembership, SmartChain};
use lj_smart::snapshot::{BuildOptions, SmartTrack, AUDIO_DIM};
use lj_smart::text::metadata::{TrackMeta, TrackMetaFields};

struct Row {
    id: String,
    audio: Vec<f32>,
    meta: TrackMeta,
}

/// `track(row, seedComponent, noiseDim)`: `seedComponent` on axis 0, the rest of a unit vector
/// on `noise_dim`; `TrackMeta("title row", "artist row")` with an optional duration.
fn track(row: usize, seed_component: f32, noise_dim: usize, duration_ms: Option<i64>) -> Row {
    let mut audio = vec![0f32; AUDIO_DIM];
    audio[0] = seed_component;
    audio[noise_dim] = (1.0 - seed_component * seed_component).sqrt();
    Row {
        id: row.to_string(),
        audio,
        meta: TrackMeta::new(TrackMetaFields {
            title: Some(format!("title{row}")),
            artist: Some(format!("artist{row}")),
            duration_ms,
            ..TrackMetaFields::default()
        }),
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

fn walk(s: &ChainSnapshot, groups: &[Vec<String>], length: i32) -> ChainResult {
    SmartChain::new(s, None, 0.0, groups, ChainTuning::default()).build(
        "0",
        length,
        &[],
        None,
        None,
    )
}

fn ids(values: impl IntoIterator<Item = usize>) -> Vec<String> {
    values.into_iter().map(|i| i.to_string()).collect()
}

/// Row 0 the seed; rows 1 and 2 at the same cosine to it; rows 3-9 far, row 3 far and grouped.
fn library() -> Vec<Row> {
    let mut rows = vec![
        track(0, 1.0, 1, None),
        track(1, 0.9, 100, None),
        track(2, 0.9, 200, None),
        track(3, 0.2, 300, None),
    ];
    rows.extend((4..10).map(|r| track(r, 0.1, 300 + r, None)));
    rows
}

fn first_pick(groups: &[Vec<String>]) -> String {
    let s = snapshot(&library());
    let row = walk(&s, groups, 1).rows[0];
    s.id(row).expect("id").to_string()
}

/// The seed, 119 tracks around it at `base - row / 1000`, and row 120 the farthest.
fn crowded(base: f32) -> Vec<Row> {
    let mut rows = vec![track(0, 1.0, 1, None)];
    rows.extend((1..120).map(|r| track(r, base - r as f32 * 0.001, 100 + r, None)));
    rows.push(track(120, 0.05, 400, None));
    rows
}

#[test]
fn no_groups_keeps_the_shipped_order() {
    assert_eq!(first_pick(&[]), "1");
}

#[test]
fn a_marked_companion_wins_an_acoustic_tie() {
    assert_eq!(first_pick(&[ids([0, 2])]), "2");
}

#[test]
fn the_bonus_never_outweighs_real_acoustic_distance() {
    assert_eq!(first_pick(&[ids([0, 3])]), "1");
}

#[test]
fn the_smallest_shared_group_outweighs_a_marked_super_playlist() {
    let everything = ids([0, 1, 3, 4, 5, 6, 7, 8]);
    assert_eq!(first_pick(&[everything, ids([0, 2])]), "2");
}

#[test]
fn a_group_after_the_sixty_fourth_is_still_honoured() {
    let mut groups: Vec<Vec<String>> = (0..64usize)
        .map(|mask| {
            let mut g = vec![0, 1, 3];
            g.extend(
                (0..6)
                    .filter(|bit| mask & (1 << bit) != 0)
                    .map(|bit| 4 + bit),
            );
            ids(g)
        })
        .collect();
    groups.push(ids([0, 2]));
    assert_eq!(first_pick(&groups), "2");
}

#[test]
fn a_remote_companion_still_enters_the_candidate_pool() {
    let rows = crowded(0.9);
    let s = snapshot(&rows);
    let companion = vec![ids([0, 120])];
    let without = walk(&s, &[], 1);
    let with = walk(&s, &companion, 1);
    assert!(!without.pool.contains(&120));
    assert!(with.pool.contains(&120));
    assert!(walk(&s, &companion, 6).rows.contains(&120));
    assert!(!walk(&s, &[], 6).rows.contains(&120));
}

#[test]
fn quota_rotates_between_an_overlapping_super_group_and_a_tight_group() {
    let rows = crowded(0.95);
    let s = snapshot(&rows);
    let mut super_group = ids([0]);
    super_group.extend(ids(100..120));
    let tight = ids([0, 120]);
    let picked = |groups: &[Vec<String>]| -> Vec<String> {
        walk(&s, groups, 6)
            .rows
            .iter()
            .map(|&r| s.id(r).expect("id").to_string())
            .collect()
    };
    let order = picked(&[super_group.clone(), super_group.clone(), tight.clone()]);
    let reordered = picked(&[tight, super_group.clone()]);
    assert!(super_group.contains(&order[2]));
    assert_eq!(order[5], "120");
    assert_eq!(order, reordered, "playlist drag order is not SMART policy");
}

fn membership(rows: usize, groups: &[Vec<String>]) -> CompanionMembership {
    CompanionMembership::build(&ids(0..rows), groups)
}

#[test]
fn a_fully_nested_super_group_loses_its_quota_turns_to_the_specific_group() {
    let c = membership(100, &[ids(0..=79), ids(0..=9)]);
    let kept = c.quota_groups_of(0);
    assert_eq!(kept.len(), 1);
    assert_eq!(c.rows_of(kept[0]).len(), 10);
    assert_eq!(c.quota_groups_of(50).len(), 1);
}

#[test]
fn near_containment_is_enough_and_a_couple_of_stray_tracks_change_nothing() {
    let mut small = ids(0..=18);
    small.push("90".into());
    let c = membership(100, &[ids(0..=79), small]);
    let kept = c.quota_groups_of(0);
    assert_eq!(kept.len(), 1);
    assert_eq!(c.rows_of(kept[0]).len(), 20);
}

#[test]
fn overlapping_groups_both_keep_their_turns() {
    let c = membership(100, &[ids(0..=59), ids(50..=69)]);
    assert_eq!(c.quota_groups_of(55).len(), 2);
}

#[test]
fn a_nesting_chain_resolves_to_the_most_specific_group() {
    let c = membership(100, &[ids(0..=89), ids(0..=29), ids(0..=4)]);
    let at_zero = c.quota_groups_of(0);
    assert_eq!(at_zero.len(), 1);
    assert_eq!(c.rows_of(at_zero[0]).len(), 5);
    let at_twenty = c.quota_groups_of(20);
    assert_eq!(at_twenty.len(), 1);
    assert_eq!(c.rows_of(at_twenty[0]).len(), 30);
}

#[test]
fn quota_turns_of_a_nested_seed_never_elect_a_container_only_member() {
    let mut rows = vec![track(0, 1.0, 1, None)];
    rows.extend((1..40).map(|r| track(r, 0.9 - r as f32 * 0.001, 100 + r, None)));
    rows.push(track(40, 0.05, 400, None));
    let s = snapshot(&rows);
    let tight = ids([0, 40]);
    let mut container = ids(0..40);
    container.push("40".into());
    let picked = walk(&s, &[container, tight], 6).rows;
    assert!(picked[..3].contains(&40), "{picked:?}");
}

#[test]
fn extreme_durations_damp_and_unknown_stays_neutral() {
    assert_eq!(duration_sanity_multiplier(None), 1.0);
    assert_eq!(duration_sanity_multiplier(Some(0)), 1.0);
    assert_eq!(duration_sanity_multiplier(Some(3 * 60_000)), 1.0);
    assert_eq!(duration_sanity_multiplier(Some(45_000)), 0.75);
    assert_eq!(duration_sanity_multiplier(Some(75_000)), 0.9);
    assert_eq!(duration_sanity_multiplier(Some(9 * 60_000)), 0.85);
    assert_eq!(duration_sanity_multiplier(Some(20 * 60_000)), 0.7);
}

#[test]
fn an_acoustic_tie_goes_to_the_track_of_normal_length() {
    let rows = [
        track(0, 1.0, 1, Some(200_000)),
        track(1, 0.8, 2, Some(19 * 60_000)),
        track(2, 0.8, 3, Some(210_000)),
        track(3, 0.5, 4, Some(180_000)),
    ];
    let s = snapshot(&rows);
    assert_eq!(walk(&s, &[], 1).rows[0], 2);
}
