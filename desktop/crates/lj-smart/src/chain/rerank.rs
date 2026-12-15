// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `Rerank.kt`: a learned correction to the chain's score, a weighted sum of what the chain knows
//! about a candidate at a hop. The same features go into the pick trace (`SmartTraceHook`), in
//! this order.
//!
//! In production (`SmartEngineConfig.judgedCorrection = false`, the queue theme replaced it)
//! the correction is never added: [`JUDGED_WEIGHTS`] and [`term`] are dead there, and
//! [`features`] runs only when a pick trace is attached (`SmartChain.kt` computes them for
//! `rerankWeights != null || trace != null`; the app attaches no trace, the golden export
//! does). [`SOUND_FLOOR`] and [`COMPANION_POINTS`] are live (the judged scoring's sound floor and
//! marked-playlist points).

use super::space::ChainSpace;
use super::tuning::CompanionPoints;

/// Audio cosine to the previous pick.
pub const AUDIO_PREVIOUS: usize = 0;
/// Audio cosine to the gravity reference (the seed, the walk's intent, or the re-anchored seed).
pub const AUDIO_REFERENCE: usize = 1;
/// Audio cosine to the original pick.
pub const AUDIO_SEED: usize = 2;
/// Artist-descriptor cosine to the previous pick (0 when absent).
pub const STYLE_PREVIOUS: usize = 3;
/// Artist-descriptor cosine to the reference row (0 when absent).
pub const STYLE_REFERENCE: usize = 4;
/// Artist-descriptor cosine to the original pick (0 when absent).
pub const STYLE_SEED: usize = 5;
/// Text cosine to the previous pick (0 when absent).
pub const TEXT_PREVIOUS: usize = 6;
/// Text cosine to the original pick (0 when absent).
pub const TEXT_SEED: usize = 7;
/// The scorer's bounded vote, as it enters the score.
pub const SCORER: usize = 8;
/// 1 when the candidate's artist is the previous pick's.
pub const SAME_ARTIST: usize = 9;
/// 1 when the candidate and the original pick both carry a descriptor.
pub const STYLE_KNOWN: usize = 10;
/// 1 when the candidate is in the continuation mode's neighbourhood of the reference.
pub const IN_NEIGHBOURHOOD: usize = 11;
/// `FEATURES`.
pub const FEATURES: usize = 12;

/// `JUDGED_WEIGHTS`: the correction fitted to local judges' top-3 rankings (c093, 2026-10-28),
/// in [`FEATURES`] order. DEAD in production: `judgedCorrection` is off.
// The Kotlin literals, digit for digit; each rounds to the same float.
#[allow(clippy::excessive_precision)]
pub const JUDGED_WEIGHTS: [f32; FEATURES] = [
    -1.746999, -4.787909, 3.597523, -0.352905, -4.021822, 1.214467, -1.847727, 1.849149, 0.000000,
    2.347830, 2.086977, -0.094448,
];

/// `SOUND_FLOOR`: the sound floor the judged scoring was accepted with (`ChainTuning.soundFloor`).
pub const SOUND_FLOOR: f32 = 0.2;

/// `COMPANION_POINTS`: marked playlists in the judged scoring (`ChainTuning.companionPoints`).
pub const COMPANION_POINTS: CompanionPoints = CompanionPoints {
    together: 1.0,
    comeback: 1.0,
};

/// `Rerank.features(...)`: writes the [`FEATURES`] features of `row` into `out`.
#[allow(clippy::too_many_arguments)]
pub fn features(
    space: &dyn ChainSpace,
    out: &mut [f32],
    row: usize,
    previous_row: usize,
    reference_row: usize,
    seed_row: usize,
    audio_previous: f32,
    audio_reference: f32,
    scorer_term: f32,
    same_artist: bool,
    in_neighbourhood: bool,
) {
    let Some(out) = out.get_mut(..FEATURES) else {
        return;
    };
    out[AUDIO_PREVIOUS] = audio_previous;
    out[AUDIO_REFERENCE] = audio_reference;
    out[AUDIO_SEED] = space.centered_cosine(seed_row, row);
    out[STYLE_PREVIOUS] = space.descriptor_cosine(previous_row, row).unwrap_or(0.0);
    out[STYLE_REFERENCE] = space.descriptor_cosine(reference_row, row).unwrap_or(0.0);
    let style_seed = space.descriptor_cosine(seed_row, row);
    out[STYLE_SEED] = style_seed.unwrap_or(0.0);
    out[TEXT_PREVIOUS] = space.text_cosine(previous_row, row).unwrap_or(0.0);
    out[TEXT_SEED] = space.text_cosine(seed_row, row).unwrap_or(0.0);
    out[SCORER] = scorer_term;
    out[SAME_ARTIST] = if same_artist { 1.0 } else { 0.0 };
    out[STYLE_KNOWN] = if style_seed.is_some() { 1.0 } else { 0.0 };
    out[IN_NEIGHBOURHOOD] = if in_neighbourhood { 1.0 } else { 0.0 };
}

/// `Rerank.term(weights, features)`: the correction in score units. DEAD in production.
pub fn term(weights: &[f32], features: &[f32]) -> f32 {
    // A shorter array would throw in Kotlin; nothing in production passes one.
    if weights.len() < FEATURES || features.len() < FEATURES {
        return 0.0;
    }
    let mut sum = 0f32;
    for k in 0..FEATURES {
        sum += weights[k] * features[k];
    }
    sum
}
