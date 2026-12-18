// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `TransitionFitTest.aNeighbourFitsAndAnOppositeDoesNot`: the engine places a seam against the
//! library's own sounds (the player sizes its crossfade with it).

use lj_analysis::store::{IndexStore, LoadResult, RowSink, SaveError, Snapshot};
use lj_smart::chain::engine_config::SmartEngineConfig;
use lj_smart::chain::engine_types::EngineError;
use lj_smart::engine::{EmbeddingBackend, EngineStores, SmartEngine};
use lj_smart::snapshot::AUDIO_DIM;
use lj_smart::TrackDescriptor;

const MODEL: &str = "fit-test";

/// Stored rows without identities, as `FakeIndexStore` gives them.
struct Rows(Vec<(String, Vec<f32>)>);

impl IndexStore for Rows {
    fn load_rows(&mut self, version: &str, row: &mut RowSink<'_>) -> LoadResult {
        if version != MODEL {
            return Ok(None);
        }
        for (id, v) in &self.0 {
            row(id.clone(), v.clone(), None);
        }
        Ok(Some(Vec::new()))
    }

    fn save_snapshot(&mut self, _version: &str, _snapshot: &Snapshot) -> Result<(), SaveError> {
        Ok(())
    }

    fn clear(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct NoAudio;

impl EmbeddingBackend for NoAudio {
    fn load_model(&mut self) -> Result<(), EngineError> {
        Ok(())
    }

    fn embed(&mut self, _track: &TrackDescriptor) -> Result<Vec<f32>, EngineError> {
        Err(EngineError::BackendFailure {
            message: "test: no audio encoder".into(),
            cause: None,
        })
    }
}

/// A track at `angle` radians on a circle, so the cosine falls as the angle grows.
fn at(angle: f64) -> Vec<f32> {
    let mut v = vec![0.0f32; AUDIO_DIM];
    v[0] = angle.cos() as f32;
    v[1] = angle.sin() as f32;
    v
}

#[test]
fn a_neighbour_fits_and_an_opposite_does_not() {
    let rows = (0..40)
        .map(|i| (format!("t{i}"), at(i as f64 * std::f64::consts::PI / 40.0)))
        .collect();
    let config = SmartEngineConfig {
        embedding_dim: AUDIO_DIM as i32,
        model_version: MODEL.into(),
        ..SmartEngineConfig::default()
    };
    let stores = EngineStores {
        audio: Box::new(Rows(rows)),
        text: None,
        energy: None,
        sem_text: None,
    };
    let mut engine = SmartEngine::new(config, stores, Box::new(NoAudio), None, None);
    engine.initialize();
    let neighbour = engine.transition_fit("t0", "t1").expect("a fit");
    let opposite = engine.transition_fit("t0", "t39").expect("a fit");
    assert!(neighbour.closeness > 0.9, "neighbour {neighbour:?}");
    assert!(opposite.closeness < 0.1, "opposite {opposite:?}");
    // No energies were stored: the gap is unknown rather than zero.
    assert_eq!(neighbour.energy_gap, None);
    // A track that is not analysed has no fit.
    assert_eq!(engine.transition_fit("t0", "missing"), None);
    // The same pair reads the same each time (the sample is fixed).
    assert_eq!(engine.transition_fit("t0", "t1"), Some(neighbour));
}
