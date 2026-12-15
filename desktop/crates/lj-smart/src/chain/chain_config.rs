// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `object ChainConfig` at the top of `SmartChain.kt`: every tuned constant of the chain.
//! Ported here because `ChainTuning`'s defaults name them; the rest of `SmartChain.kt` is not
//! ported in this module.

/// `SCORER_SQUASH`: bounds the scorer's vote so it can shape ordering but never veto the pick.
pub const SCORER_SQUASH: f32 = 1.5;
/// `SCORER_TEMP`.
pub const SCORER_TEMP: f32 = 2.0;

/// `COSINE_BLEND_WEIGHT`: local coherence toward the previous pick.
pub const COSINE_BLEND_WEIGHT: f32 = 3.0;

/// `COMPANION_BONUS`: additive nudge toward candidates sharing a listener-marked group with the
/// current anchor (0.17 → 0.50 on 2026-08-14).
pub const COMPANION_BONUS: f32 = 0.50;

/// `COMPANION_POOL_SLOTS`: how many of the seed's marked-group members may be injected into the
/// candidate pool.
pub const COMPANION_POOL_SLOTS: i32 = 16;

/// `COMPANION_SPECIFICITY_FLOOR`: the floor of a group's specificity `1 - groupSize/librarySize`.
pub const COMPANION_SPECIFICITY_FLOOR: f32 = 0.25;

/// `COMPANION_NESTING_CONTAINMENT`: a marked group this much inside a larger one makes the larger
/// redundant for quota purposes.
pub const COMPANION_NESTING_CONTAINMENT: f32 = 0.9;

/// `COMPANION_QUOTA_STRIDE`: every this-many hops is guaranteed to the seed's marked groups.
pub const COMPANION_QUOTA_STRIDE: i32 = 3;

/// `COMPANION_QUOTA_MARGIN`: positive infinity, the unconditional quota.
pub const COMPANION_QUOTA_MARGIN: f32 = f32::INFINITY;

/// `CHAIN_SEED_GRAVITY`: pull toward the seed for the whole walk.
pub const CHAIN_SEED_GRAVITY: f32 = 4.0;

/// `SEM_CHAIN_SEED_GRAVITY`: the semantic analogue of [`CHAIN_SEED_GRAVITY`].
pub const SEM_CHAIN_SEED_GRAVITY: f32 = 3.0;
/// `SEM_CHAIN_PREV_BLEND`: the semantic analogue of [`COSINE_BLEND_WEIGHT`].
pub const SEM_CHAIN_PREV_BLEND: f32 = 0.5;

/// `SEM_SOUND_GATE_LOW`: no semantic bonus at or below this audio cosine.
pub const SEM_SOUND_GATE_LOW: f32 = -0.05;
/// `SEM_SOUND_GATE_HIGH`: all of the semantic bonus from this audio cosine.
pub const SEM_SOUND_GATE_HIGH: f32 = 0.2;

/// `HUB_CHAIN_DAMP`.
pub const HUB_CHAIN_DAMP: f32 = 0.6;

/// `HUB_PENALTY_BETA`: the CSLS weight on the audio channels' hub penalty (0.25 since 0.9.4).
pub const HUB_PENALTY_BETA: f32 = 0.25;

/// `CHAIN_HYGIENE`: spreads a candidate gives up for jarring after its seed; 0 is off.
pub const CHAIN_HYGIENE: f32 = 2.0;
/// `HYGIENE_SHORT_MS`.
pub const HYGIENE_SHORT_MS: i64 = 60_000;
/// `HYGIENE_LONG_MS`.
pub const HYGIENE_LONG_MS: i64 = 600_000;

/// `CHAIN_ARTIST_SPACING`.
pub const CHAIN_ARTIST_SPACING: i32 = 2;
/// `CHAIN_ARTIST_REPEAT_PENALTY`.
pub const CHAIN_ARTIST_REPEAT_PENALTY: f32 = 1.5;
/// `CHAIN_ARTIST_QUEUE_CAP`: an artist stops after this many songs in one queue.
pub const CHAIN_ARTIST_QUEUE_CAP: i32 = 6;

/// `ENERGY_DEADBAND`.
pub const ENERGY_DEADBAND: f32 = 0.2;
/// `ENERGY_FLOOR`.
pub const ENERGY_FLOOR: f32 = 0.7;

/// `ENGINE_B_THEME_UNIT`: Engine B's core points per unit of theme z.
pub const ENGINE_B_THEME_UNIT: f32 = 2.4;

/// `MULTIPLIER_MIN`.
pub const MULTIPLIER_MIN: f32 = 0.05;
/// `MULTIPLIER_MAX`.
pub const MULTIPLIER_MAX: f32 = 2.0;
