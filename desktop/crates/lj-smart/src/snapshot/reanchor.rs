// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `Reanchor` (Reanchor.kt): the fused audio+descriptor cosine the chain's neighbourhood test reads,
//! and the tail re-anchor's pure pieces (switched off in the app: [`ENABLED`] is false).

use super::kt::norm;

/// `Reanchor.ENABLED`.
pub const ENABLED: bool = false;
/// `Reanchor.MIN_IDX`.
pub const MIN_IDX: usize = 8;
/// `Reanchor.NICHE_COS`: the neighbourhood's fused cosine.
pub const NICHE_COS: f32 = 0.40;
/// `Reanchor.NICHE_MIN`.
pub const NICHE_MIN: usize = 3;
/// `Reanchor.SEED_KEEP`.
pub const SEED_KEEP: f32 = 0.4;

/// `ChainConfig.SEM_SOUND_GATE_HIGH` (SmartChain.kt:104): the audio cosine from which a semantic
/// match counts in full. Belongs to the chain; here because [`is_close_continuation`] reads it.
pub const SEM_SOUND_GATE_HIGH: f32 = 0.2;

/// `Reanchor.fusedCos(audioCos, descCos)`: the mean of the two, or the audio cosine alone.
pub fn fused_cos(audio_cos: f32, desc_cos: Option<f32>) -> f32 {
    match desc_cos {
        None => audio_cos,
        Some(desc) => 0.5 * (audio_cos + desc),
    }
}

/// `Reanchor.isCloseContinuation(audioCos, descCos, descriptorWeight, threshold)`: false below
/// [`SEM_SOUND_GATE_HIGH`]; else whether the fused cosine (the descriptor weighted
/// `descriptor_weight`; 0.5 is [`fused_cos`]) reaches `threshold` (the app passes [`NICHE_COS`]
/// and 0.5).
pub fn is_close_continuation(
    audio_cos: f32,
    desc_cos: Option<f32>,
    descriptor_weight: f32,
    threshold: f32,
) -> bool {
    if audio_cos < SEM_SOUND_GATE_HIGH {
        return false;
    }
    let fused = match desc_cos {
        Some(desc) if descriptor_weight != 0.5 => {
            (1.0 - descriptor_weight) * audio_cos + descriptor_weight * desc
        }
        _ => fused_cos(audio_cos, desc_cos),
    };
    fused >= threshold
}

/// `Reanchor.reanchorExhausted(onNiche)`.
pub fn reanchor_exhausted(on_niche: usize) -> bool {
    on_niche < NICHE_MIN
}

/// `Reanchor.reanchorBlend(seed, centroid, keep)`: `keep·seed + (1 − keep)·centroid`, L2-normalised
/// (left as it is when its norm is not above 1e-12). Pairs beyond the shorter input are zeros.
pub fn reanchor_blend(seed: &[f32], centroid: &[f32], keep: f32) -> Vec<f32> {
    let other = 1.0 - keep;
    let mut out: Vec<f32> = seed
        .iter()
        .enumerate()
        .map(|(j, &s)| keep * s + other * centroid.get(j).copied().unwrap_or(0.0))
        .collect();
    let length = norm(&out);
    if length > 1e-12 {
        let inv = 1.0 / length;
        for x in out.iter_mut() {
            *x *= inv;
        }
    }
    out
}
