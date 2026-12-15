// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What each lens paints (MapLenses.kt): every dot is neutral, the accent, or a step on a cool
//! (plays) or warm (skips) ramp, with a radius that carries the same meaning; which lenses the
//! listening history supports; and which key the legend shows.

use lj_history::library_stats::LibraryListening;

use super::page::MapDot;

/// `MapLens`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum MapLens {
    #[default]
    Worlds,
    Plays,
    NeverPlayed,
    Skips,
}

impl MapLens {
    pub const ALL: [MapLens; 4] = [
        MapLens::Worlds,
        MapLens::Plays,
        MapLens::NeverPlayed,
        MapLens::Skips,
    ];
}

/// `MapInk`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MapInk {
    Neutral,
    Accent,
    Ramp(u8),
    WarmRamp(u8),
}

/// `MapLegend`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapLegend {
    RegionSelection,
    PlayRamp,
    NeverPlayedKey,
    SkipRamp,
}

pub const RAMP_STEPS: u8 = 6;
/// Fewer starts than this and the comparative lenses would rank noise.
pub const MIN_EVENTS_FOR_STATS: i64 = 50;
const BASE_RADIUS: f32 = 2.2;
const UNCLAIMED_RADIUS: f32 = 1.8;

fn step(fraction: f32) -> u8 {
    ((fraction * RAMP_STEPS as f32) as i32).clamp(0, RAMP_STEPS as i32 - 1) as u8
}

/// `MapLenses.ink`: a track no region claimed is neutral on every lens (no headline counts it).
pub fn ink(lens: MapLens, dot: &MapDot, selected: i32, max_plays: i32) -> MapInk {
    if !dot.claimed() {
        return MapInk::Neutral;
    }
    match lens {
        MapLens::Worlds if dot.region == selected => MapInk::Accent,
        MapLens::Worlds => MapInk::Neutral,
        MapLens::Plays if dot.listens <= 0 => MapInk::Neutral,
        MapLens::Plays => {
            let fraction = (dot.listens as f32 / max_plays.max(1) as f32).clamp(0.0, 1.0);
            MapInk::Ramp(step(fraction.powf(0.4)))
        }
        MapLens::NeverPlayed if dot.plays <= 0 => MapInk::Accent,
        MapLens::NeverPlayed => MapInk::Neutral,
        MapLens::Skips if dot.plays <= 0 => MapInk::Neutral,
        MapLens::Skips => MapInk::WarmRamp(step(dot.skip_rate.clamp(0.0, 1.0))),
    }
}

/// `MapLenses.radius` (density-independent pixels).
pub fn radius(lens: MapLens, dot: &MapDot, selected: i32) -> f32 {
    if !dot.claimed() {
        UNCLAIMED_RADIUS
    } else if lens == MapLens::NeverPlayed {
        if dot.plays <= 0 {
            3.0
        } else {
            1.6
        }
    } else if lens == MapLens::Worlds {
        if dot.region == selected {
            2.8
        } else {
            1.8
        }
    } else {
        BASE_RADIUS
    }
}

/// `MapLenses.legend`.
pub fn legend(lens: MapLens) -> MapLegend {
    match lens {
        MapLens::Worlds => MapLegend::RegionSelection,
        MapLens::Plays => MapLegend::PlayRamp,
        MapLens::NeverPlayed => MapLegend::NeverPlayedKey,
        MapLens::Skips => MapLegend::SkipRamp,
    }
}

/// `MapLenses.availableLenses`.
pub fn available_lenses(listening: &LibraryListening, min_events: i64) -> Vec<MapLens> {
    let plays: i64 = listening.regions.iter().map(|r| r.plays as i64).sum();
    let mut lenses = vec![MapLens::Worlds];
    if plays >= min_events && listening.max_plays > 0 {
        lenses.push(MapLens::Plays);
    }
    if plays > 0 && listening.never_played > 0 {
        lenses.push(MapLens::NeverPlayed);
    }
    if plays >= min_events && listening.skippiest_region.is_some() {
        lenses.push(MapLens::Skips);
    }
    lenses
}

/// The alpha of ramp step `step`: a floor that stays apart from neutral, rising to full.
pub fn ramp_alpha(step: u8) -> f32 {
    const RAMP_FLOOR_ALPHA: f32 = 0.40;
    RAMP_FLOOR_ALPHA + (1.0 - RAMP_FLOOR_ALPHA) * step as f32 / (RAMP_STEPS - 1) as f32
}
