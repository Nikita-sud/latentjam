// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Map's words (MapTab.kt's `headline` and `MapIndexingHelp`): the sentence over the map for
//! each lens, and what the page says while the analysis has not reached the whole library.

use lj_app_analysis::{State, Status};

use super::lens::MapLens;
use super::page::{unplayed_headline_region, MapModel};
use crate::strings as s;

fn percent(part: i32, whole: i32) -> i32 {
    if whole <= 0 {
        0
    } else {
        (part as f32 * 100.0 / whole as f32).round() as i32
    }
}

/// `headline`: what the lens shows, in one sentence.
pub fn headline(lens: MapLens, model: &MapModel) -> String {
    let l = &model.listening;
    let count = |n: i32| s::tracks(n.max(0) as usize);
    match lens {
        MapLens::Worlds => {
            // `track_count` counts the tracks a region claimed; unclaimed tracks are drawn too,
            // so when the two differ both are said.
            let drawn = model.dots.len();
            let claimed = l.track_count.max(0) as usize;
            let regions = s::regions(l.regions.len());
            if drawn > claimed {
                s::map_headline_worlds_partial(claimed, &s::tracks(drawn), &regions)
            } else {
                format!("{} \u{b7} {regions}", s::tracks(claimed))
            }
        }
        MapLens::Plays => s::map_headline_plays(
            &count(l.tracks_for_half_of_plays),
            percent(l.tracks_for_half_of_plays, l.track_count),
        ),
        MapLens::NeverPlayed => {
            let total = count(l.track_count);
            match unplayed_headline_region(l, model.names()) {
                None => s::map_headline_unplayed_total(l.never_played, &total),
                Some(r) => s::map_headline_never_played(
                    l.never_played,
                    &total,
                    model.name(r.region),
                    percent(r.never_played, r.track_count),
                ),
            }
        }
        MapLens::Skips => {
            let region = l.skippiest_region.unwrap_or(-1);
            let rate = l
                .regions
                .iter()
                .find(|r| r.region == region)
                .map_or(0.0, |r| r.skip_rate);
            s::map_headline_skips(model.name(region), (rate * 100.0).round() as i32)
        }
    }
}

pub fn lens_label(lens: MapLens) -> &'static str {
    match lens {
        MapLens::Worlds => s::map_lens_worlds(),
        MapLens::Plays => s::map_lens_plays(),
        MapLens::NeverPlayed => s::map_lens_never_played(),
        MapLens::Skips => s::map_lens_skips(),
    }
}

/// `MapIndexingHelp`, read from the desktop analysis' status.
#[derive(Clone, Debug, PartialEq)]
pub enum IndexingHelp {
    /// The analysis is running: how far it has got, and the time left once it is known.
    Progress {
        done: usize,
        total: usize,
        eta_minutes: Option<u32>,
    },
    /// The listener paused it: nothing moves until Continue.
    Paused { done: usize, total: usize },
    /// Nothing will happen by itself (the reason, for the page), and whether trying again can help.
    Stopped(&'static str, bool),
    /// Starting up, or between phases: the plain "still reading" message.
    Waiting,
}

/// `mapIndexingHelp`.
pub fn indexing_help(status: &Status) -> IndexingHelp {
    let total = status.total;
    let done = status.done.min(total);
    match &status.state {
        State::Running | State::Finishing if total > 0 => IndexingHelp::Progress {
            done,
            total,
            eta_minutes: status.eta_minutes,
        },
        State::Paused if total > 0 => IndexingHelp::Paused { done, total },
        State::Stopped(why) => {
            IndexingHelp::Stopped(s::analysis_stop_reason(*why), why.can_retry())
        }
        State::NoModels => IndexingHelp::Stopped(s::analysis_no_models(), false),
        _ => IndexingHelp::Waiting,
    }
}
