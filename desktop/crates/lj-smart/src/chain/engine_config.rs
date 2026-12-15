// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `SmartEngineConfig.kt` (the engine's static configuration) and the production binding of it in
//! the app's `AppGraph.kt` with the constants it reads (`AppGraph.kt`, `AppSettings.kt`,
//! `SmartModelVersion.kt`). Kept in the chain module for now; the app-side constants should move
//! to the app's crate and the config beside the engine when they are ported.

/// `AUDIO_MODEL_VERSION` (`SmartModelVersion.kt`): the shipped audio encoder's version.
pub const AUDIO_MODEL_VERSION: &str = "mnv4-960-clean-a0-fma-v1-p50q4aq";

/// `SMART_QUEUE_CLASS_PENALTY` (`AppGraph.kt`): spreads a candidate loses for a kind of track
/// that jars after its seed; 0 is off.
pub const SMART_QUEUE_CLASS_PENALTY: f32 = 1.0;

/// `SMART_ARTIST_SETS` (`AppGraph.kt`): every credited artist counts for the cap and the runs.
pub const SMART_ARTIST_SETS: bool = true;

/// `SMART_THEME_WEIGHTS` (`AppGraph.kt`): the learned queue theme's weights, in `ThemePool`
/// feature order (the family any-overlap weight is 0, not the fit's −0.6242).
pub const SMART_THEME_WEIGHTS: [f32; 8] =
    [0.6910, 0.5599, 1.6095, 0.0, 0.8016, 0.0988, 1.0009, -3.2116];

/// `SMART_THEME_SLOTS` (`AppGraph.kt`): pool rows the queue theme may take.
pub const SMART_THEME_SLOTS: i32 = 25;

/// `SMART_THEME_BONUS` (`AppGraph.kt`): spreads per unit of a candidate's queue-theme z-score.
pub const SMART_THEME_BONUS: f32 = 1.5;

/// `SMART_JUDGED_CORRECTION` (`AppGraph.kt`): whether the chain adds `Rerank.JUDGED_WEIGHTS`.
pub const SMART_JUDGED_CORRECTION: bool = false;

/// `ARTIST_VARIETY_PENALTIES` (`AppSettings.kt`): the artist-variety levels as the run penalty.
pub const ARTIST_VARIETY_PENALTIES: [f32; 5] = [0.0, 0.25, 0.5, 1.0, 2.0];

/// `DEFAULT_ARTIST_VARIETY` (`AppSettings.kt`).
pub const DEFAULT_ARTIST_VARIETY: i32 = 2;

/// `sanitizeArtistVariety(level)` (`AppSettings.kt`): the level within the table.
pub fn sanitize_artist_variety(level: i32) -> i32 {
    level.clamp(0, ARTIST_VARIETY_PENALTIES.len() as i32 - 1)
}

/// `data class SmartEngineConfig`. Floats are `f32` (Kotlin `Float`), the weight lists
/// `List<Float>?`.
#[derive(Debug, Clone, PartialEq)]
pub struct SmartEngineConfig {
    /// `embeddingDim`: the track embeddings' width (960 for the shipped encoder).
    pub embedding_dim: i32,
    /// `modelLocator`: a platform hint for where the model lives; never interpreted here.
    pub model_locator: Option<String>,
    /// `modelVersion`: keys persisted index snapshots.
    pub model_version: String,
    /// `typicalityWeight`: EXPERIMENT FLAG, off at 0.
    pub typicality_weight: f32,
    /// `continueAfterExhaustion`: the continuation mode.
    pub continue_after_exhaustion: bool,
    /// `judgedScoring`: with the continuation mode, the judged scoring (sound floor, run penalty,
    /// marked playlists as points).
    pub judged_scoring: bool,
    /// `artistRunPenalty`: how strongly a judged-scoring queue avoids runs of one artist.
    pub artist_run_penalty: f32,
    /// `queueClassPenalty`: spreads lost for a kind of track that jars after its seed.
    pub queue_class_penalty: f32,
    /// `judgedCorrection`: whether the learned correction is added.
    pub judged_correction: bool,
    /// `correctionWeights`: weights used in place of `Rerank.JUDGED_WEIGHTS`; `None` keeps them.
    pub correction_weights: Option<Vec<f32>>,
    /// `artistSets`: the chain's artist identity from the artist list.
    pub artist_sets: bool,
    /// `themeWeights`: the learned queue theme's weights; `None` is off.
    pub theme_weights: Option<Vec<f32>>,
    /// `themeSlots`.
    pub theme_slots: i32,
    /// `themeBonus`.
    pub theme_bonus: f32,
    /// `backgroundHub`: keep the hub penalty for the audio rows it was computed for.
    pub background_hub: bool,
    /// `engineB`: fixed theme unit, no theme energy double-count, artist-free semantic text.
    pub engine_b: bool,
}

impl Default for SmartEngineConfig {
    /// Every Kotlin default.
    fn default() -> Self {
        SmartEngineConfig {
            embedding_dim: 960,
            model_locator: None,
            model_version: "unversioned".into(),
            typicality_weight: 0.0,
            continue_after_exhaustion: false,
            judged_scoring: false,
            artist_run_penalty: 0.0,
            queue_class_penalty: 0.0,
            judged_correction: true,
            correction_weights: None,
            artist_sets: false,
            theme_weights: None,
            theme_slots: 25,
            theme_bonus: 0.0,
            background_hub: false,
            engine_b: false,
        }
    }
}

impl SmartEngineConfig {
    /// The app's binding (`AppGraph.kt`, the `single { SmartEngineConfig(...) }` in the SMART
    /// module) for the saved artist-variety level, which is sanitized as the app does.
    pub fn production(artist_variety_level: i32) -> SmartEngineConfig {
        SmartEngineConfig {
            embedding_dim: 960,
            model_locator: Some("ml/mnv4_audio.onnx".into()),
            model_version: AUDIO_MODEL_VERSION.into(),
            typicality_weight: 0.0,
            continue_after_exhaustion: true,
            judged_scoring: true,
            artist_run_penalty: ARTIST_VARIETY_PENALTIES
                [sanitize_artist_variety(artist_variety_level) as usize],
            queue_class_penalty: SMART_QUEUE_CLASS_PENALTY,
            judged_correction: SMART_JUDGED_CORRECTION,
            correction_weights: None,
            artist_sets: SMART_ARTIST_SETS,
            theme_weights: Some(SMART_THEME_WEIGHTS.to_vec()),
            theme_slots: SMART_THEME_SLOTS,
            theme_bonus: SMART_THEME_BONUS,
            background_hub: true,
            engine_b: true,
        }
    }
}
