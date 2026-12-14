// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `LibraryListeningStatsTest.kt`.

use lj_history::library_stats::summarize;
use lj_history::linked::LinkedMap;
use lj_history::types::{TrackId, TrackStats};

fn id(s: &str) -> TrackId {
    TrackId::new(s)
}

fn stats(plays: i32, skips: i32) -> TrackStats {
    TrackStats::new(plays, 0, skips, 0, 0)
}

fn regions(pairs: Vec<(TrackId, i32)>) -> LinkedMap<TrackId, i32> {
    pairs.into_iter().collect()
}

fn played(pairs: Vec<(TrackId, TrackStats)>) -> LinkedMap<TrackId, TrackStats> {
    pairs.into_iter().collect()
}

fn ids(prefix: &str, n: i32, region: i32) -> Vec<(TrackId, i32)> {
    (0..n)
        .map(|i| (id(&format!("{prefix}{i}")), region))
        .collect()
}

#[test]
fn summarize_counts_never_played_tracks_across_the_whole_library() {
    let region_of = regions((0..10).map(|i| (id(&format!("t{i}")), i % 2)).collect());
    let played = played(vec![(id("t0"), stats(3, 0)), (id("t1"), stats(1, 0))]);
    let summary = summarize(&region_of, &played);
    assert_eq!(10, summary.track_count);
    assert_eq!(8, summary.never_played);
    assert_eq!(3, summary.max_plays);
}

// The concentration headline: how few tracks carry half the listening.
#[test]
fn tracks_for_half_of_plays_counts_down_from_the_most_played() {
    let region_of = regions(ids("t", 4, 0));
    let played = played(vec![
        (id("t0"), stats(10, 0)),
        (id("t1"), stats(6, 0)),
        (id("t2"), stats(3, 0)),
        (id("t3"), stats(1, 0)),
    ]);
    // Total 20; the top track alone is 10, which reaches half.
    assert_eq!(1, summarize(&region_of, &played).tracks_for_half_of_plays);
}

// Darkest region is a RATE, not a count: a big region always holds more unplayed tracks than a
// small one, which would make the headline say "your biggest region" every time.
#[test]
fn darkest_region_uses_the_never_played_rate_and_ignores_tiny_regions() {
    let mut pairs = ids("big", 20, 0);
    pairs.extend(ids("dark", 10, 1));
    pairs.extend(ids("tiny", 3, 2));
    let region_of = regions(pairs);
    let mut p: Vec<(TrackId, TrackStats)> = (0..14)
        .map(|i| (id(&format!("big{i}")), stats(1, 0))) // 30% unplayed
        .collect();
    p.extend((0..2).map(|i| (id(&format!("dark{i}")), stats(1, 0)))); // 80% unplayed
                                                                      // region 2: 100% but too small
    let played = played(p);
    assert_eq!(Some(1), summarize(&region_of, &played).darkest_region);
}

#[test]
fn skippiest_region_is_null_when_no_region_has_enough_played_tracks() {
    let region_of = regions(ids("t", 6, 0));
    let played = played(vec![(id("t0"), stats(1, 1))]);
    assert_eq!(None, summarize(&region_of, &played).skippiest_region);
}

#[test]
fn darkest_region_is_null_when_no_region_has_enough_tracks() {
    let region_of = regions(ids("t", 6, 0));
    assert_eq!(
        None,
        summarize(&region_of, &LinkedMap::new()).darkest_region
    );
}

// --- Additional coverage: the brief's own tests only exercise one shape of each rule. ---

#[test]
fn summarize_handles_an_empty_library() {
    let summary = summarize(&LinkedMap::new(), &LinkedMap::new());
    assert_eq!(0, summary.track_count);
    assert_eq!(0, summary.never_played);
    assert_eq!(0, summary.tracks_for_half_of_plays);
    assert_eq!(0, summary.max_plays);
    assert!(summary.regions.is_empty());
    assert_eq!(None, summary.darkest_region);
    assert_eq!(None, summary.skippiest_region);
}

#[test]
fn a_track_started_often_and_always_skipped_carries_none_of_the_plays() {
    // The opener of a playlist the listener skips through (issue 20): ten starts, never heard out.
    let region_of = regions(
        ["opener", "b", "c", "d"]
            .iter()
            .map(|s| (id(s), 0))
            .collect(),
    );
    let heard = |times: i32| stats(times, 0);
    let summary = summarize(
        &region_of,
        &played(vec![
            (
                id("opener"),
                TrackStats {
                    listens: 0,
                    ..stats(10, 10)
                },
            ),
            (id("b"), heard(3)),
            (id("c"), heard(2)),
            (id("d"), heard(2)),
        ]),
    );
    // Half of the seven plays come from b and c, and b is the most played track.
    assert_eq!(2, summary.tracks_for_half_of_plays);
    assert_eq!(3, summary.max_plays);
    // It was started, so it is not "never played", and its skips still weigh on the region.
    assert_eq!(0, summary.never_played);
    assert_eq!(1, summary.regions.len());
    assert_eq!(17, summary.regions[0].plays);
}

#[test]
fn tracks_for_half_of_plays_is_zero_when_nothing_has_ever_been_played() {
    let region_of = regions(ids("w", 5, 0));
    let summary = summarize(&region_of, &LinkedMap::new());
    assert_eq!(0, summary.tracks_for_half_of_plays);
    assert_eq!(5, summary.never_played);
}

#[test]
fn tracks_for_half_of_plays_is_one_for_a_single_played_track() {
    let region_of = regions(vec![(id("solo"), 0)]);
    let played = played(vec![(id("solo"), stats(5, 1))]);
    assert_eq!(1, summarize(&region_of, &played).tracks_for_half_of_plays);
}

#[test]
fn tracks_for_half_of_plays_needs_more_than_one_track_when_the_top_play_count_falls_short_of_half()
{
    let region_of = regions(ids("u", 4, 0));
    let played = played(vec![
        (id("u0"), stats(3, 0)),
        (id("u1"), stats(3, 0)),
        (id("u2"), stats(2, 0)),
        (id("u3"), stats(2, 0)),
    ]);
    // Total 10; the single biggest track (3) is short of half (5), a second track is needed.
    assert_eq!(2, summarize(&region_of, &played).tracks_for_half_of_plays);
}

#[test]
fn tracks_for_half_of_plays_reaches_half_exactly_at_the_boundary() {
    let region_of = regions(ids("v", 2, 0));
    let played = played(vec![(id("v0"), stats(4, 0)), (id("v1"), stats(4, 0))]);
    // Total 8; the top track alone (4) equals half exactly, which must count as reaching it.
    assert_eq!(1, summarize(&region_of, &played).tracks_for_half_of_plays);
}

#[test]
fn regions_are_listed_in_ascending_order_regardless_of_map_iteration_order() {
    let region0 = ids("r0-", 8, 0);
    let region1 = ids("r1-", 8, 1);
    let region2 = ids("r2-", 8, 2);
    let forward = regions([region0.clone(), region1.clone(), region2.clone()].concat());
    let backward = regions([region2, region1, region0].concat());

    let forward_regions: Vec<i32> = summarize(&forward, &LinkedMap::new())
        .regions
        .iter()
        .map(|r| r.region)
        .collect();
    let backward_regions: Vec<i32> = summarize(&backward, &LinkedMap::new())
        .regions
        .iter()
        .map(|r| r.region)
        .collect();
    assert_eq!(vec![0, 1, 2], forward_regions);
    assert_eq!(vec![0, 1, 2], backward_regions);
}

#[test]
fn darkest_region_breaks_an_exact_tie_toward_the_lower_region_id_regardless_of_insertion_order() {
    let region0 = ids("dark0-", 8, 0);
    let region1 = ids("dark1-", 8, 1);
    let region0_first = regions([region0.clone(), region1.clone()].concat());
    let region1_first = regions([region1, region0].concat());
    let mut p: Vec<(TrackId, TrackStats)> = (0..6)
        .map(|i| (id(&format!("dark0-{i}")), stats(1, 0))) // region 0: 2/8 = 25% unplayed
        .collect();
    // region 1: 2/8 = 25% unplayed, exact tie
    p.extend((0..6).map(|i| (id(&format!("dark1-{i}")), stats(1, 0))));
    let played = played(p);
    assert_eq!(Some(0), summarize(&region0_first, &played).darkest_region);
    assert_eq!(Some(0), summarize(&region1_first, &played).darkest_region);
}

#[test]
fn skippiest_region_breaks_an_exact_tie_toward_the_lower_region_id_regardless_of_insertion_order() {
    let region0 = ids("skip0-", 10, 0);
    let region1 = ids("skip1-", 10, 1);
    let region0_first = regions([region0.clone(), region1.clone()].concat());
    let region1_first = regions([region1, region0].concat());
    let skip_if = |i: i32| if i < 5 { 1 } else { 0 };
    let mut p: Vec<(TrackId, TrackStats)> = (0..10)
        .map(|i| (id(&format!("skip0-{i}")), stats(1, skip_if(i)))) // region 0: 50% skip rate
        .collect();
    // region 1: 50%, exact tie
    p.extend((0..10).map(|i| (id(&format!("skip1-{i}")), stats(1, skip_if(i)))));
    let played = played(p);
    assert_eq!(Some(0), summarize(&region0_first, &played).skippiest_region);
    assert_eq!(Some(0), summarize(&region1_first, &played).skippiest_region);
}

#[test]
fn darkest_region_boundary_includes_a_region_with_exactly_eight_tracks() {
    let region0 = ids("b0-", 8, 0); // exactly the minimum size
    let region1 = ids("b1-", 7, 1); // one below the minimum
    let region_of = regions([region0, region1].concat());
    // region 0: 2/8 = 25% unplayed, qualifies
    // region 1 is entirely unplayed (7/7 = 100%) and would win if not filtered for size.
    let played = played(
        (0..6)
            .map(|i| (id(&format!("b0-{i}")), stats(1, 0)))
            .collect(),
    );
    assert_eq!(Some(0), summarize(&region_of, &played).darkest_region);
}

#[test]
fn skippiest_region_boundary_includes_a_region_with_exactly_ten_played_tracks() {
    let region0 = ids("c0-", 10, 0); // exactly the minimum played count
    let region1 = ids("c1-", 9, 1); // one below the minimum
    let region_of = regions([region0, region1].concat());
    // region 0: 50% skip rate, qualifies
    let mut p: Vec<(TrackId, TrackStats)> = (0..10)
        .map(|i| (id(&format!("c0-{i}")), stats(1, if i < 5 { 1 } else { 0 })))
        .collect();
    // region 1: 100% skip rate, but only 9 played
    p.extend((0..9).map(|i| (id(&format!("c1-{i}")), stats(1, 1))));
    let played = played(p);
    assert_eq!(Some(0), summarize(&region_of, &played).skippiest_region);
}

// skipRate must pool skips over plays, not average per-track ratios: the headline it feeds
// ("X% of starts") is an event-level claim, and an unweighted mean would let a single
// one-play track swing a region as hard as a track with real play evidence.
#[test]
fn skip_rate_pools_skips_over_plays_instead_of_averaging_per_track_ratios() {
    let region_of = regions(vec![(id("rare"), 0), (id("common"), 0)]);
    let played = played(vec![
        (id("rare"), stats(1, 1)),    // ratio 1.0, one play
        (id("common"), stats(99, 0)), // ratio 0.0, ninety-nine plays
    ]);
    let summary = summarize(&region_of, &played);
    assert_eq!(1, summary.regions.len());
    // Pooled: 1 skip over 100 plays = 0.01. The unweighted mean of the two ratios (0.5)
    // would be the wrong, non-pooled definition.
    assert_eq!(0.01f32, summary.regions[0].skip_rate);
}

// A caller that hands summarize a `regionOf` with a missing middle id (e.g. one that filtered
// out every track of a region before calling in) gets a COMPACTED list back, not a dense one:
// region id 2 lands at `regions[1]`, not `regions[2]`. Any caller that then reads `regions[i]`
// positionally as "region i's stats" -- as the Map page does -- must keep `regionOf` dense
// (every id 0 until n present) itself; summarize does not restore the gap.
#[test]
fn summarize_compacts_a_region_of_that_is_missing_a_middle_region_id() {
    let region_of = regions(vec![(id("a0"), 0), (id("a1"), 0), (id("c0"), 2)]);
    let summary = summarize(&region_of, &LinkedMap::new());
    // Region 1 never appears, so the list has two entries, not three -- and the second one
    // (index 1) is region id 2, not the still-missing id 1.
    assert_eq!(2, summary.regions.len());
    assert_eq!(
        vec![0, 2],
        summary.regions.iter().map(|r| r.region).collect::<Vec<_>>()
    );
    assert_eq!(2, summary.regions[1].region);
}

#[test]
fn summarize_ignores_stats_for_tracks_that_are_no_longer_in_the_library() {
    let region_of = regions(vec![(id("kept0"), 0), (id("kept1"), 0)]);
    let played = played(vec![
        (id("kept0"), stats(2, 0)),
        (id("ghost"), stats(100, 100)),
    ]);
    let summary = summarize(&region_of, &played);
    assert_eq!(2, summary.track_count);
    assert_eq!(2, summary.max_plays);
}
