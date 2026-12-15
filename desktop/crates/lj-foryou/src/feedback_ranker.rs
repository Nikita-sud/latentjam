// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Conservative personalisation of the worlds row (port of `ForYouFeedbackRanker.kt`,
//! composeApp): completions are positive evidence, a skip a weak negative, a neutral start no
//! vote; freshness and posterior uncertainty keep exploring.

use lj_history::types::TrackStats;
use lj_smart::cluster::LibraryWorld;
use lj_smart::TrackDescriptor;

use crate::Stats;

const PRIOR_POSITIVE: f64 = 2.0;
const PRIOR_NEGATIVE: f64 = 2.0;
const SKIP_EVIDENCE_WEIGHT: f64 = 0.35;
const WORLD_SATISFACTION_WEIGHT: f64 = 0.75;
const WORLD_FRESHNESS_WEIGHT: f64 = 0.15;
const WORLD_EXPLORATION_WEIGHT: f64 = 0.10;
const TRACK_SATISFACTION_WEIGHT: f64 = 0.45;
const TRACK_FRESHNESS_WEIGHT: f64 = 0.35;
const TRACK_EXPLORATION_WEIGHT: f64 = 0.20;
const MIN_TRIM_SIZE: usize = 10;
const SEVEN_DAYS_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const THIRTY_DAYS_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// `PRIOR_DEVIATION`.
fn prior_deviation() -> f64 {
    let e = PRIOR_POSITIVE + PRIOR_NEGATIVE;
    (PRIOR_POSITIVE * PRIOR_NEGATIVE / (e * e * (e + 1.0))).sqrt()
}

struct Feedback {
    satisfaction: f64,
    freshness: f64,
    exploration: f64,
}

/// `rankWorlds`: by trimmed-mean member quality, ties in the given order. Returns indices into
/// `worlds`.
pub fn rank_worlds(
    worlds: &[&LibraryWorld],
    stats: &Stats,
    now_ms: i64,
    quiet_ms: i64,
    excluded: &std::collections::HashSet<&str>,
) -> Vec<usize> {
    let scores: Vec<f64> = worlds
        .iter()
        .map(|w| {
            let tracks: Vec<&TrackDescriptor> = w
                .tracks
                .iter()
                .filter(|t| !excluded.contains(t.id.as_str()))
                .collect();
            world_score(&tracks, stats, now_ms, quiet_ms)
        })
        .collect();
    let mut order: Vec<usize> = (0..worlds.len()).collect();
    order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]).then(a.cmp(&b)));
    order
}

/// `rankTracks`: by satisfaction, freshness and exploration, ties in the given order.
pub fn rank_tracks<'a>(
    tracks: &[&'a TrackDescriptor],
    stats: &Stats,
    now_ms: i64,
    quiet_ms: i64,
) -> Vec<&'a TrackDescriptor> {
    let scores: Vec<f64> = tracks
        .iter()
        .map(|t| {
            let f = feedback(stats.get(t.id.as_str()), now_ms, quiet_ms);
            TRACK_SATISFACTION_WEIGHT * f.satisfaction
                + TRACK_FRESHNESS_WEIGHT * f.freshness
                + TRACK_EXPLORATION_WEIGHT * f.exploration
        })
        .collect();
    let mut order: Vec<usize> = (0..tracks.len()).collect();
    order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]).then(a.cmp(&b)));
    order.into_iter().map(|i| tracks[i]).collect()
}

/// `worldScore`: robust mean member quality; minus infinity for no members.
pub fn world_score(tracks: &[&TrackDescriptor], stats: &Stats, now_ms: i64, quiet_ms: i64) -> f64 {
    if tracks.is_empty() {
        return f64::NEG_INFINITY;
    }
    let qualities: Vec<f64> = tracks
        .iter()
        .map(|t| {
            let f = feedback(stats.get(t.id.as_str()), now_ms, quiet_ms);
            WORLD_SATISFACTION_WEIGHT * f.satisfaction
                + WORLD_FRESHNESS_WEIGHT * f.freshness
                + WORLD_EXPLORATION_WEIGHT * f.exploration
        })
        .collect();
    trimmed_mean(qualities)
}

/// `satisfaction`: the Bayesian posterior mean with a neutral prior.
pub fn satisfaction(stat: Option<&TrackStats>) -> f64 {
    let positive = PRIOR_POSITIVE + f64::from(stat.map_or(0, |s| s.completions).max(0));
    let negative =
        PRIOR_NEGATIVE + f64::from(stat.map_or(0, |s| s.skips).max(0)) * SKIP_EVIDENCE_WEIGHT;
    positive / (positive + negative)
}

fn feedback(stat: Option<&TrackStats>, now_ms: i64, quiet_ms: i64) -> Feedback {
    assert!(quiet_ms > 0, "quietMs must be positive");
    let positive = PRIOR_POSITIVE + f64::from(stat.map_or(0, |s| s.completions).max(0));
    let negative =
        PRIOR_NEGATIVE + f64::from(stat.map_or(0, |s| s.skips).max(0)) * SKIP_EVIDENCE_WEIGHT;
    let evidence = positive + negative;
    let deviation = (positive * negative / (evidence * evidence * (evidence + 1.0))).sqrt();
    Feedback {
        satisfaction: positive / evidence,
        freshness: freshness(stat, now_ms, quiet_ms),
        exploration: lj_smart::kt::coerce_in_f64(deviation / prior_deviation(), 0.0, 1.0),
    }
}

fn freshness(stat: Option<&TrackStats>, now_ms: i64, quiet_ms: i64) -> f64 {
    match stat {
        None => 1.0,
        Some(s) if s.plays <= 0 => 1.0,
        Some(s) if s.last_played_at_ms <= 0 => 0.8,
        Some(s) if now_ms - s.last_played_at_ms >= quiet_ms => 0.8,
        Some(s) if now_ms - s.last_played_at_ms >= THIRTY_DAYS_MS => 0.55,
        Some(s) if now_ms - s.last_played_at_ms >= SEVEN_DAYS_MS => 0.25,
        Some(_) => 0.0,
    }
}

/// Kotlin's `List<Double>.average()`: the sum in order over the count.
fn average(values: &[f64]) -> f64 {
    let mut sum = 0.0;
    for v in values {
        sum += v;
    }
    sum / values.len() as f64
}

/// `trimmedMean`: ten percent off each end from ten members on.
fn trimmed_mean(mut values: Vec<f64>) -> f64 {
    if values.len() < MIN_TRIM_SIZE {
        return average(&values);
    }
    values.sort_by(f64::total_cmp);
    let trim = (values.len() / 10).max(1);
    average(&values[trim..values.len() - trim])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    const NOW: i64 = 1_000_000_000_000;
    const DAY: i64 = 24 * 60 * 60 * 1000;
    const QUIET: i64 = 90 * DAY;

    fn track(id: &str) -> TrackDescriptor {
        TrackDescriptor {
            title: Some(id.into()),
            artist: Some(id.into()),
            ..TrackDescriptor::new(id)
        }
    }

    fn stats(plays: i32, completions: i32, skips: i32) -> TrackStats {
        TrackStats::new(plays, completions, skips, 0, NOW - DAY)
    }

    // ForYouFeedbackRankerTest.`completed listens beat skips while neutral starts cast no vote`
    #[test]
    fn completed_listens_beat_skips_while_neutral_starts_cast_no_vote() {
        let completed = stats(8, 6, 0);
        let skipped = stats(8, 0, 6);
        let neutral = stats(100, 0, 0);
        assert!(satisfaction(Some(&completed)) > satisfaction(Some(&skipped)));
        assert_eq!(satisfaction(None), satisfaction(Some(&neutral)));
    }

    // `raw plays and cluster size cannot dominate world quality`
    #[test]
    fn raw_plays_and_cluster_size_cannot_dominate_world_quality() {
        let large: Vec<_> = (1..=40).map(|i| track(&format!("neutral-{i}"))).collect();
        let focused: Vec<_> = (1..=4).map(|i| track(&format!("completed-{i}"))).collect();
        let mut s: Stats = HashMap::new();
        for t in &large {
            s.insert(t.id.as_str().into(), stats(100, 0, 0));
        }
        for t in &focused {
            s.insert(t.id.as_str().into(), stats(3, 3, 0));
        }
        let large_w = LibraryWorld::new("Large neutral", large);
        let focused_w = LibraryWorld::new("Focused completed", focused);
        let ranked = rank_worlds(&[&large_w, &focused_w], &s, NOW, QUIET, &HashSet::new());
        assert_eq!(ranked, vec![1, 0]);
    }

    // `no-history ordering is deterministic and preserves centrality and world order`
    #[test]
    fn no_history_ordering_is_deterministic_and_preserves_centrality_and_world_order() {
        let first: Vec<_> = (1..=12).map(|i| track(&format!("first-{i}"))).collect();
        let second: Vec<_> = (1..=4).map(|i| track(&format!("second-{i}"))).collect();
        let worlds = [
            LibraryWorld::new("First", first.clone()),
            LibraryWorld::new("Second", second),
        ];
        let refs: Vec<&LibraryWorld> = worlds.iter().collect();
        let empty = HashMap::new();
        assert_eq!(
            rank_worlds(&refs, &empty, NOW, QUIET, &HashSet::new()),
            vec![0, 1]
        );
        assert_eq!(
            rank_worlds(&refs, &empty, NOW + DAY, QUIET, &HashSet::new()),
            vec![0, 1]
        );
        let first_refs: Vec<&TrackDescriptor> = first.iter().collect();
        let ranked: Vec<&str> = rank_tracks(&first_refs, &empty, NOW, QUIET)
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        let want: Vec<&str> = first.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ranked, want);
    }
}
