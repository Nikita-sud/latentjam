// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `EngineTypes.kt`: the engine's error vocabulary, its lifecycle and the results of a nearest
//! track query and an indexing run. A Kotlin `Throwable` cause travels as its message.

use std::collections::BTreeMap;
use std::fmt;

/// `sealed interface EngineError`: the only failure reasons the engine and its backends surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    /// `ModelUnavailable`: the similarity model is not loaded.
    ModelUnavailable,
    /// `NotIndexed`: the vector index holds no tracks.
    NotIndexed,
    /// `AudioUnavailable`: one track's audio is temporarily unavailable (retryable).
    AudioUnavailable {
        /// For local logs only.
        technical_detail: Option<String>,
        /// The failure came from decoding this file's own data.
        track_local: bool,
    },
    /// `InvalidAudio`: the unchanged track is deterministically unusable by the audio model.
    InvalidAudio {
        /// For local logs only.
        technical_detail: Option<String>,
    },
    /// `BackendFailure`: a platform backend failed while loading or running.
    BackendFailure {
        /// What went wrong.
        message: String,
        /// The underlying failure's description, when there was one.
        cause: Option<String>,
    },
}

/// `ANALYSIS_TIMED_OUT` (TrackDeadline.kt): how a timed-out analysis's detail begins.
pub const ANALYSIS_TIMED_OUT: &str = "Analysis timed out after";

impl EngineError {
    /// `EngineError.isAnalysisTimeout()` (TrackDeadline.kt): a track's analysis ran out of its budget.
    pub fn is_analysis_timeout(&self) -> bool {
        matches!(
            self,
            EngineError::AudioUnavailable { technical_detail, .. }
                if technical_detail.as_deref().unwrap_or("").starts_with(ANALYSIS_TIMED_OUT)
        )
    }
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EngineError::ModelUnavailable => write!(f, "ModelUnavailable"),
            EngineError::NotIndexed => write!(f, "NotIndexed"),
            EngineError::AudioUnavailable {
                technical_detail,
                track_local,
            } => write!(
                f,
                "AudioUnavailable(technicalDetail={}, trackLocal={track_local})",
                technical_detail.as_deref().unwrap_or("null")
            ),
            EngineError::InvalidAudio { technical_detail } => write!(
                f,
                "InvalidAudio(technicalDetail={})",
                technical_detail.as_deref().unwrap_or("null")
            ),
            EngineError::BackendFailure { message, cause } => write!(
                f,
                "BackendFailure(message={message}, cause={})",
                cause.as_deref().unwrap_or("null")
            ),
        }
    }
}

/// `SmartEngineException`: an [`EngineError`] carried as an error value.
impl std::error::Error for EngineError {}

/// `sealed interface EngineState`: the engine's observable lifecycle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineState {
    /// `Uninitialized`: nothing restored.
    Uninitialized,
    /// `Initializing`: restoring indexes and loading the chain models.
    Initializing,
    /// `Ready(indexedCount)`: queries are possible.
    Ready {
        /// Tracks in the vector index.
        indexed_count: i32,
    },
    /// `Failed(error)`: initialization failed and may be retried.
    Failed(EngineError),
}

/// `sealed interface NextTrackResult`.
#[derive(Debug, Clone, PartialEq)]
pub enum NextTrackResult {
    /// `Match(trackId, similarity)`: the seed's nearest neighbour, cosine in `[-1, 1]`.
    Match {
        /// The recommended track.
        track_id: String,
        /// Cosine between the seed and the match.
        similarity: f32,
    },
    /// `NoCandidates`: every indexed track was excluded.
    NoCandidates,
    /// `Failure(error)`.
    Failure(EngineError),
}

/// `data class IndexReport`: one indexing run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IndexReport {
    /// Tracks embedded and stored.
    pub indexed: i32,
    /// Tracks that could not be indexed.
    pub failed: i32,
    /// Tracks already in the index.
    pub skipped: i32,
    /// Per-track failure reasons for the failed tracks (a sorted map: no order reaches a result).
    pub errors: BTreeMap<String, EngineError>,
    /// The backend stopped the chunk before its end.
    pub stalled: bool,
}
