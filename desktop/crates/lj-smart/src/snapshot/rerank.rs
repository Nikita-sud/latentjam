// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `Rerank` (Rerank.kt): the judged scoring's constants, the candidate features the chain traces
//! (and the learned correction reads) and the correction itself. The features read only the snapshot.

use super::build::SmartSnapshot;

/// `Rerank.AUDIO_PREVIOUS`: audio cosine to the previous pick.
pub const AUDIO_PREVIOUS: usize = 0;
/// `Rerank.AUDIO_REFERENCE`: audio cosine to the gravity reference.
pub const AUDIO_REFERENCE: usize = 1;
/// `Rerank.AUDIO_SEED`: audio cosine to the original pick.
pub const AUDIO_SEED: usize = 2;
/// `Rerank.STYLE_PREVIOUS`: descriptor cosine to the previous pick (0 when absent).
pub const STYLE_PREVIOUS: usize = 3;
/// `Rerank.STYLE_REFERENCE`.
pub const STYLE_REFERENCE: usize = 4;
/// `Rerank.STYLE_SEED`.
pub const STYLE_SEED: usize = 5;
/// `Rerank.TEXT_PREVIOUS`: text cosine to the previous pick (0 when absent).
pub const TEXT_PREVIOUS: usize = 6;
/// `Rerank.TEXT_SEED`.
pub const TEXT_SEED: usize = 7;
/// `Rerank.SCORER`: the scorer's bounded vote.
pub const SCORER: usize = 8;
/// `Rerank.SAME_ARTIST`.
pub const SAME_ARTIST: usize = 9;
/// `Rerank.STYLE_KNOWN`: 1 when the candidate and the original pick both carry a descriptor.
pub const STYLE_KNOWN: usize = 10;
/// `Rerank.IN_NEIGHBOURHOOD`.
pub const IN_NEIGHBOURHOOD: usize = 11;
/// `Rerank.FEATURES`.
pub const FEATURES: usize = 12;

/// `Rerank.JUDGED_WEIGHTS`, in [`FEATURES`] order (used only when the judged correction is on; the
/// app ships it off).
#[allow(clippy::excessive_precision)]
pub const JUDGED_WEIGHTS: [f32; FEATURES] = [
    -1.746999, -4.787909, 3.597523, -0.352905, -4.021822, 1.214467, -1.847727, 1.849149, 0.000000,
    2.347830, 2.086977, -0.094448,
];

/// `Rerank.SOUND_FLOOR`: the sound floor of the judged scoring (`ChainTuning.soundFloor`).
pub const SOUND_FLOOR: f32 = 0.2;

/// `Rerank.COMPANION_POINTS.together` (`CompanionPoints.together`): for a candidate that shares a
/// marked playlist with the previous pick.
pub const COMPANION_TOGETHER: f32 = 1.0;
/// `Rerank.COMPANION_POINTS.comeback` (`CompanionPoints.comeback`): per pick since a marked playlist
/// of the walk's reference last played.
pub const COMPANION_COMEBACK: f32 = 1.0;

/// `Rerank.features(...)`: the candidate's [`FEATURES`] into `out` (does nothing when `out` is shorter).
#[allow(clippy::too_many_arguments)]
pub fn features(
    snapshot: &SmartSnapshot,
    out: &mut [f32],
    row: Option<usize>,
    previous_row: Option<usize>,
    reference_row: Option<usize>,
    seed_row: Option<usize>,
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
    out[AUDIO_SEED] = snapshot.centered_cosine(seed_row, row);
    out[STYLE_PREVIOUS] = snapshot.descriptor_cosine(previous_row, row).unwrap_or(0.0);
    out[STYLE_REFERENCE] = snapshot
        .descriptor_cosine(reference_row, row)
        .unwrap_or(0.0);
    let style_seed = snapshot.descriptor_cosine(seed_row, row);
    out[STYLE_SEED] = style_seed.unwrap_or(0.0);
    out[TEXT_PREVIOUS] = snapshot.text_cosine(previous_row, row).unwrap_or(0.0);
    out[TEXT_SEED] = snapshot.text_cosine(seed_row, row).unwrap_or(0.0);
    out[SCORER] = scorer_term;
    out[SAME_ARTIST] = if same_artist { 1.0 } else { 0.0 };
    out[STYLE_KNOWN] = if style_seed.is_some() { 1.0 } else { 0.0 };
    out[IN_NEIGHBOURHOOD] = if in_neighbourhood { 1.0 } else { 0.0 };
}

/// `Rerank.term(weights, features)`: `Σ weights[k] · features[k]`, `k` ascending (0 when either is
/// shorter than [`FEATURES`]).
pub fn term(weights: &[f32], features: &[f32]) -> f32 {
    if weights.len() < FEATURES || features.len() < FEATURES {
        return 0.0;
    }
    let mut sum = 0f32;
    for k in 0..FEATURES {
        sum += weights[k] * features[k];
    }
    sum
}
