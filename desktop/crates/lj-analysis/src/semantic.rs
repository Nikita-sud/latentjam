// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The semantic head over stored sound vectors (`OnnxEmbeddingBackend.classify`,
//! EmbeddingBackend.android.kt) and the energy score SMART reads from it
//! (`DefaultSimilarityEngine.ensureEnergies`, DefaultSimilarityEngine.kt:904-935): `e = out[6] −
//! out[5]` per track, in batches of 128.

use std::sync::Arc;

use lj_infer::{Model, Options, Session, TensorView};

use crate::audio::EMBEDDING_DIM;
use crate::Error;

/// Outputs per row (`TrackSemantics.OUTPUT_SIZE`).
pub const OUTPUT_SIZE: usize = 27;
/// Rows per head run (`SEMANTIC_BATCH_SIZE`).
pub const BATCH_SIZE: usize = 128;
/// The output read as "high energy" (`ENERGY_HIGH_INDEX`).
pub const ENERGY_HIGH_INDEX: usize = 6;
/// The output read as "low energy" (`ENERGY_LOW_INDEX`).
pub const ENERGY_LOW_INDEX: usize = 5;
/// The energy store's version stem (`ENERGY_VERSION`).
pub const ENERGY_VERSION: &str = "semantic-energy-v1";

const INPUT_NAME: &str = "embedding";

/// `energyVersion(encoder)`: the energy store version for the audio encoder's version.
pub fn energy_version(encoder: &str) -> String {
    format!("{ENERGY_VERSION}-{encoder}")
}

/// The `encoder=` line of `semantic_version.txt`: the audio encoder the head was trained on.
pub fn trained_encoder(version_file: &str) -> Option<&str> {
    version_file
        .lines()
        .find_map(|l| l.trim().strip_prefix("encoder="))
        .map(str::trim)
}

/// `e = out[6] − out[5]`, or `None` when the row is too short or the difference not finite.
pub fn energy(out: &[f32]) -> Option<f32> {
    if out.len() <= ENERGY_HIGH_INDEX {
        return None;
    }
    let e = out[ENERGY_HIGH_INDEX] - out[ENERGY_LOW_INDEX];
    e.is_finite().then_some(e)
}

/// The head, shared by every thread.
pub struct SemanticHead {
    model: Arc<Model>,
}

impl SemanticHead {
    /// From `universal_semantic_head.onnx`'s bytes.
    pub fn new(bytes: &[u8]) -> Result<SemanticHead, Error> {
        let model =
            Model::from_bytes(bytes).map_err(|e| Error::Model(format!("semantic head: {e}")))?;
        Ok(SemanticHead {
            model: Arc::new(model),
        })
    }

    /// A session for one thread.
    pub fn session(&self) -> SemanticSession<'_> {
        SemanticSession {
            session: Session::new(&self.model, Options::default()),
        }
    }
}

/// One thread's head.
pub struct SemanticSession<'a> {
    session: Session<'a>,
}

impl SemanticSession<'_> {
    /// The head's 27 outputs for each of `rows` (960-d, finite), run as one batch.
    pub fn classify(&mut self, rows: &[Vec<f32>]) -> Result<Vec<Vec<f32>>, Error> {
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        if rows
            .iter()
            .any(|r| r.len() != EMBEDDING_DIM || !r.iter().all(|c| c.is_finite()))
        {
            return Err(Error::Model(
                "Semantic head received an invalid embedding batch".into(),
            ));
        }
        let flat: Vec<f32> = rows.iter().flatten().copied().collect();
        let shape = [rows.len(), EMBEDDING_DIM];
        let out = self
            .session
            .run(&[(INPUT_NAME, TensorView::f32(&shape, &flat))])
            .map_err(|e| Error::Model(format!("Semantic classification failed: {e}")))?;
        let (_, t) = out
            .into_iter()
            .next()
            .ok_or_else(|| Error::Model("the semantic head gave no output".into()))?;
        let data = t.as_f32().unwrap_or(&[]);
        if t.shape != [rows.len(), OUTPUT_SIZE] || data.len() != rows.len() * OUTPUT_SIZE {
            return Err(Error::Model(
                "Semantic head produced an unexpected output shape".into(),
            ));
        }
        Ok(data
            .as_chunks::<OUTPUT_SIZE>()
            .0
            .iter()
            .map(|row| row.to_vec())
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn energy_is_high_minus_low() {
        let mut out = vec![0f32; OUTPUT_SIZE];
        out[6] = 0.75;
        out[5] = 0.25;
        assert_eq!(energy(&out), Some(0.5));
        assert_eq!(energy(&out[..6]), None);
        out[6] = f32::INFINITY;
        assert_eq!(energy(&out), None);
        assert_eq!(
            energy_version("mnv4-960-clean-a0-fma-v1-p50q4aq"),
            "semantic-energy-v1-mnv4-960-clean-a0-fma-v1-p50q4aq"
        );
    }

    #[test]
    fn the_head_names_its_encoder() {
        let file = "semantic-27-clean-a0-nosyn-lr-v1\nlabels=27\nsha256=c9\nencoder=mnv4-960-clean-a0-fma-v1-p50q4aq\n";
        assert_eq!(
            trained_encoder(file),
            Some("mnv4-960-clean-a0-fma-v1-p50q4aq")
        );
        assert_eq!(trained_encoder("labels=27\n"), None);
    }
}
