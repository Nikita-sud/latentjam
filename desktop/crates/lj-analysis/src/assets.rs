// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The shipped model assets (`androidApp/src/main/assets/ml`), as the app finds them and the tests
//! look for them.

use std::path::{Path, PathBuf};

/// The audio encoder.
pub const AUDIO_MODEL: &str = "mnv4_audio.onnx";
/// The text encoder.
pub const TEXT_MODEL: &str = "text_encoder.onnx";
/// The text encoder's WordPiece vocabulary.
pub const TEXT_VOCAB: &str = "text_vocab.txt";
/// The semantic head over sound vectors.
pub const SEMANTIC_HEAD: &str = "universal_semantic_head.onnx";
/// The artist knowledge pack.
pub const ARTIST_KNOWLEDGE: &str = "artist_knowledge.bin";
/// The music entity index.
pub const MUSIC_ENTITIES: &str = "music_entities_250k.bin";
/// The audio encoder's version (must equal [`crate::audio::AUDIO_MODEL_VERSION`]).
pub const EMBEDDING_VERSION: &str = "embedding_version.txt";
/// The text encoder's version (must equal [`crate::text::TEXT_INDEX_VERSION`]).
pub const TEXT_ENCODER_VERSION: &str = "text_encoder_version.txt";
/// The semantic head's version and the encoder it was trained on.
pub const SEMANTIC_VERSION: &str = "semantic_version.txt";

/// The folder holding the model files for tests and tools: env `LJ_INFER_MODELS`, else the
/// repository's Android assets (as lj-infer's tests find them).
pub fn models_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("LJ_INFER_MODELS") {
        return PathBuf::from(p);
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../androidApp/src/main/assets/ml")
}
