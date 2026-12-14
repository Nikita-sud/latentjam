// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Map page's listening facts (port of `LibraryListeningStats.kt`).

use crate::kotlin;
use crate::linked::LinkedMap;
use crate::types::{TrackId, TrackStats};

const MIN_REGION_FOR_DARKEST: i32 = 8;
const MIN_PLAYED_FOR_SKIPPIEST: i32 = 10;

/// Listening aggregates for one region of the Map (`RegionListening`).
#[derive(Clone, Debug, PartialEq)]
pub struct RegionListening {
    pub region: i32,
    pub track_count: i32,
    pub never_played: i32,
    pub plays: i32,
    /// Pooled share of starts that ended in a skip: total skips over total starts.
    pub skip_rate: f32,
}

/// `LibraryListening`.
#[derive(Clone, Debug, PartialEq)]
pub struct LibraryListening {
    pub track_count: i32,
    pub never_played: i32,
    /// How many of the most listened tracks carry half of all listens (not-skipped starts).
    pub tracks_for_half_of_plays: i32,
    pub regions: Vec<RegionListening>,
    pub darkest_region: Option<i32>,
    pub skippiest_region: Option<i32>,
    pub max_plays: i32,
}

/// `LibraryListeningStats.summarize`.
pub fn summarize(
    region_of: &LinkedMap<TrackId, i32>,
    stats: &LinkedMap<TrackId, TrackStats>,
) -> LibraryListening {
    let plays_of = |id: &TrackId| stats.get(id).map(|s| s.plays).unwrap_or(0);
    let listens_of = |id: &TrackId| stats.get(id).map(|s| s.listens).unwrap_or(0);
    let track_count = region_of.len() as i32;
    let never_played = region_of.keys().filter(|id| plays_of(id) == 0).count() as i32;
    let max_plays = region_of.keys().map(listens_of).max().unwrap_or(0);

    let mut descending: Vec<i32> = region_of.keys().map(listens_of).collect();
    descending.sort_unstable_by(|a, b| b.cmp(a));
    let total = descending.iter().fold(0i32, |sum, p| sum.wrapping_add(*p));
    let mut running = 0i32;
    let mut half = 0i32;
    for plays in &descending {
        if running.wrapping_mul(2) >= total {
            break;
        }
        running = running.wrapping_add(*plays);
        half += 1;
    }

    // groupBy keeps first-seen order of regions; they are then sorted by region (stable).
    let mut groups: LinkedMap<i32, Vec<&TrackId>> = LinkedMap::new();
    for (id, region) in region_of.iter() {
        groups.get_or_insert_with(*region, Vec::new).push(id);
    }
    let mut grouped: Vec<(&i32, &Vec<&TrackId>)> = groups.iter().collect();
    grouped.sort_by_key(|(region, _)| **region);
    let regions: Vec<RegionListening> = grouped
        .into_iter()
        .map(|(region, members)| {
            let played: Vec<&&TrackId> = members.iter().filter(|id| plays_of(id) > 0).collect();
            let total_plays = members
                .iter()
                .fold(0i32, |sum, id| sum.wrapping_add(plays_of(id)));
            let total_skips = played.iter().fold(0i32, |sum, id| {
                sum.wrapping_add(stats.get(**id).map(|s| s.skips).unwrap_or(0))
            });
            RegionListening {
                region: *region,
                track_count: members.len() as i32,
                never_played: (members.len() - played.len()) as i32,
                plays: total_plays,
                skip_rate: if total_plays == 0 {
                    0.0
                } else {
                    total_skips as f32 / total_plays as f32
                },
            }
        })
        .collect();

    LibraryListening {
        track_count,
        never_played,
        tracks_for_half_of_plays: half,
        darkest_region: first_max_by(
            regions
                .iter()
                .filter(|r| r.track_count >= MIN_REGION_FOR_DARKEST),
            |r| r.never_played as f32 / r.track_count as f32,
        )
        .map(|r| r.region),
        skippiest_region: first_max_by(
            regions
                .iter()
                .filter(|r| r.track_count - r.never_played >= MIN_PLAYED_FOR_SKIPPIEST),
            |r| r.skip_rate,
        )
        .map(|r| r.region),
        regions,
        max_plays,
    }
}

/// Kotlin's `maxByOrNull` over a `Float` key: the first element with the greatest key.
fn first_max_by<T>(items: impl Iterator<Item = T>, key: impl Fn(&T) -> f32) -> Option<T> {
    let mut best: Option<(T, f32)> = None;
    for item in items {
        let k = key(&item);
        match &best {
            Some((_, best_key))
                if kotlin::java_float_compare(k, *best_key) != std::cmp::Ordering::Greater => {}
            _ => best = Some((item, k)),
        }
    }
    best.map(|(item, _)| item)
}
