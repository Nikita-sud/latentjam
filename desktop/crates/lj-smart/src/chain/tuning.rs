// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `ChainTuning.kt`: the chain's tunable terms (defaulting to the shipped constants), the marked
//! playlists' points and the duration damping.

use std::fmt;
use std::rc::Rc;

use super::chain_config::{CHAIN_HYGIENE, COMPANION_BONUS, COMPANION_QUOTA_MARGIN};
use super::theme_pool::ThemePool;

/// The research hook `themeDump`: (reference row, row-major features).
pub type ThemeDump = Rc<dyn Fn(usize, &[f32])>;

/// `data class ChainTuning`.
///
/// `Q` stands for `QueueClasses` and `P` for `PersonalTerm`, which are ported elsewhere; the
/// full port fixes them to its types (they default to `()` here, never constructed). The
/// research and test hooks (`themeDump`, `personalAffinity`, `coreBonus`) are shared closures.
pub struct ChainTuning<Q = (), P = ()> {
    /// `continueAfterExhaustion`: refill from the whole library and leave the neighbourhood only
    /// when no eligible close tracks remain. Off by default.
    pub continue_after_exhaustion: bool,
    /// `neighbourhoodBonus`: infinity admits only neighbourhood tracks while any remain; a finite
    /// value adds this many score units to them instead. EXPERIMENTAL.
    pub neighbourhood_bonus: f32,
    /// `semanticWeight`: the chain's semantic terms against its sound terms. EXPERIMENTAL.
    pub semantic_weight: f32,
    /// `neighbourhoodDescriptorWeight`: the descriptor's share in the neighbourhood test.
    pub neighbourhood_descriptor_weight: f32,
    /// `ringStep`: 0 keeps the move to the latest pick at once. EXPERIMENTAL.
    pub ring_step: f32,
    /// `ringFloor`: the widest ring, as a fused cosine to the reference.
    pub ring_floor: f32,
    /// `ringSeedPull`: seed gravity inside a widened ring, as a share of the usual.
    pub ring_seed_pull: f32,
    /// `styleGate`: negative infinity is off. EXPERIMENTAL.
    pub style_gate: f32,
    /// `soundFloor`: negative infinity is off. EXPERIMENTAL.
    pub sound_floor: f32,
    /// `artistRunPenalty`: k tracks in a row by one artist cost the next k times this many
    /// spreads; `JourneySequencer` takes the same value. 0 is off.
    pub artist_run_penalty: f32,
    /// `artistQueueCap`: whether an artist stops after `CHAIN_ARTIST_QUEUE_CAP` songs.
    pub artist_queue_cap: bool,
    /// `queueClasses`: kinds of track that jar after a seed outside them; `None` is off.
    pub queue_classes: Option<Q>,
    /// `hygiene`: see `ChainConfig.CHAIN_HYGIENE`; 0 is off.
    pub hygiene: f32,
    /// `theme`: a learned queue theme as a candidate channel; `None` is off.
    pub theme: Option<ThemePool>,
    /// `themeDump`: research only, every theme the walk computes (reference row, features).
    pub theme_dump: Option<ThemeDump>,
    /// `rerankWeights`: a learned correction, one weight per `Rerank` feature; `None` is off.
    pub rerank_weights: Option<Vec<f32>>,
    /// `companionBonus`: see `ChainConfig.COMPANION_BONUS`.
    pub companion_bonus: f32,
    /// `companionPoints`: marked playlists as points only; `None` keeps the quota mechanism.
    pub companion_points: Option<CompanionPoints>,
    /// `quotaMargin`: how far a marked group's champion may trail the best and still take its
    /// quota turn; infinity is the unconditional quota.
    pub quota_margin: f32,
    /// `durationSanity`: whether extreme track durations are damped.
    pub duration_sanity: bool,
    /// `personalAffinity`: EXPERIMENTAL offline personal term.
    pub personal_affinity: Option<Rc<dyn Fn(usize) -> f32>>,
    /// `personalWeight`.
    pub personal_weight: f32,
    /// `coreBonus`: tests only.
    pub core_bonus: Option<Rc<dyn Fn(usize) -> f32>>,
    /// `personal`: the listener's personal term; `None` keeps recency as a multiplier.
    pub personal: Option<P>,
    /// `engineB`: theme on a fixed scale, artist-free semantic text when the snapshot has it.
    pub engine_b: bool,
}

impl<Q, P> Default for ChainTuning<Q, P> {
    /// Every Kotlin default (the shipped constants).
    fn default() -> Self {
        ChainTuning {
            continue_after_exhaustion: false,
            neighbourhood_bonus: f32::INFINITY,
            semantic_weight: 1.0,
            neighbourhood_descriptor_weight: 0.5,
            ring_step: 0.0,
            ring_floor: 0.20,
            ring_seed_pull: 1.0,
            style_gate: f32::NEG_INFINITY,
            sound_floor: f32::NEG_INFINITY,
            artist_run_penalty: 0.0,
            artist_queue_cap: true,
            queue_classes: None,
            hygiene: CHAIN_HYGIENE,
            theme: None,
            theme_dump: None,
            rerank_weights: None,
            companion_bonus: COMPANION_BONUS,
            companion_points: None,
            quota_margin: COMPANION_QUOTA_MARGIN,
            duration_sanity: true,
            personal_affinity: None,
            personal_weight: 0.0,
            core_bonus: None,
            personal: None,
            engine_b: false,
        }
    }
}

impl<Q: Clone, P: Clone> Clone for ChainTuning<Q, P> {
    fn clone(&self) -> Self {
        ChainTuning {
            continue_after_exhaustion: self.continue_after_exhaustion,
            neighbourhood_bonus: self.neighbourhood_bonus,
            semantic_weight: self.semantic_weight,
            neighbourhood_descriptor_weight: self.neighbourhood_descriptor_weight,
            ring_step: self.ring_step,
            ring_floor: self.ring_floor,
            ring_seed_pull: self.ring_seed_pull,
            style_gate: self.style_gate,
            sound_floor: self.sound_floor,
            artist_run_penalty: self.artist_run_penalty,
            artist_queue_cap: self.artist_queue_cap,
            queue_classes: self.queue_classes.clone(),
            hygiene: self.hygiene,
            theme: self.theme.clone(),
            theme_dump: self.theme_dump.clone(),
            rerank_weights: self.rerank_weights.clone(),
            companion_bonus: self.companion_bonus,
            companion_points: self.companion_points,
            quota_margin: self.quota_margin,
            duration_sanity: self.duration_sanity,
            personal_affinity: self.personal_affinity.clone(),
            personal_weight: self.personal_weight,
            core_bonus: self.core_bonus.clone(),
            personal: self.personal.clone(),
            engine_b: self.engine_b,
        }
    }
}

impl<Q: fmt::Debug, P: fmt::Debug> fmt::Debug for ChainTuning<Q, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let hook = |h: bool| if h { "Some(<fn>)" } else { "None" };
        f.debug_struct("ChainTuning")
            .field("continue_after_exhaustion", &self.continue_after_exhaustion)
            .field("neighbourhood_bonus", &self.neighbourhood_bonus)
            .field("semantic_weight", &self.semantic_weight)
            .field(
                "neighbourhood_descriptor_weight",
                &self.neighbourhood_descriptor_weight,
            )
            .field("ring_step", &self.ring_step)
            .field("ring_floor", &self.ring_floor)
            .field("ring_seed_pull", &self.ring_seed_pull)
            .field("style_gate", &self.style_gate)
            .field("sound_floor", &self.sound_floor)
            .field("artist_run_penalty", &self.artist_run_penalty)
            .field("artist_queue_cap", &self.artist_queue_cap)
            .field("queue_classes", &self.queue_classes)
            .field("hygiene", &self.hygiene)
            .field("theme", &self.theme)
            .field("theme_dump", &hook(self.theme_dump.is_some()))
            .field("rerank_weights", &self.rerank_weights)
            .field("companion_bonus", &self.companion_bonus)
            .field("companion_points", &self.companion_points)
            .field("quota_margin", &self.quota_margin)
            .field("duration_sanity", &self.duration_sanity)
            .field("personal_affinity", &hook(self.personal_affinity.is_some()))
            .field("personal_weight", &self.personal_weight)
            .field("core_bonus", &hook(self.core_bonus.is_some()))
            .field("personal", &self.personal)
            .field("engine_b", &self.engine_b)
            .finish()
    }
}

/// `data class CompanionPoints`: marked playlists as points in a hop's score, in spreads, each
/// times the playlist's specificity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompanionPoints {
    /// For a candidate that shares a marked playlist with the previous pick.
    pub together: f32,
    /// For a candidate in a marked playlist of the walk's reference, per pick since that playlist
    /// last played.
    pub comeback: f32,
}

impl CompanionPoints {
    /// `COMEBACK_CAP`: the comeback part of the points is at most this many spreads.
    pub const COMEBACK_CAP: f32 = 1.0;
}

/// `durationSanityMultiplier(durationMs)`: damping for second-long jingles and multi-movement
/// suites; unknown (null or not positive) stays 1.
pub fn duration_sanity_multiplier(duration_ms: Option<i64>) -> f32 {
    let Some(d) = duration_ms.filter(|&d| d > 0) else {
        return 1.0;
    };
    if d < 60_000 {
        0.75
    } else if d < 90_000 {
        0.9
    } else if d > 12 * 60_000 {
        0.7
    } else if d > 8 * 60_000 {
        0.85
    } else {
        1.0
    }
}
