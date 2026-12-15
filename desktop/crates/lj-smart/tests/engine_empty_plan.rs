// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `EmptyPlanLogTest.kt`: an audio plan that comes out empty is answered by the metadata queue
//! under the audio label, and the phone says so in a second `queue=` line.

use lj_analysis::store::{IndexStore, LoadResult, RowSink, SaveError, Snapshot};
use lj_smart::chain::engine_config::SmartEngineConfig;
use lj_smart::chain::engine_types::EngineError;
use lj_smart::engine::{
    EmbeddingBackend, EngineStores, QueueLabel, SmartEngine, EMPTY_AUDIO_PLAN_LINE,
};
use lj_smart::TrackDescriptor;

const MODEL: &str = "empty-plan-test";
const DIM: usize = 960;

/// `FakeIndexStore` with one snapshot (rows without an identity).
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

/// `FakeEmbeddingBackend`: never asked here (every track has its row).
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

#[test]
fn an_empty_audio_plan_says_in_the_log_that_the_metadata_queue_was_given_instead() {
    // Every candidate is another copy of the seed's song, so the audio plan has nothing to pick.
    let library: Vec<TrackDescriptor> = (0..64)
        .map(|i| TrackDescriptor {
            id: format!("copy-{i}"),
            title: Some("Same Song".into()),
            artist: Some("Same Artist".into()),
            genre: Some("Rock".into()),
            audio_uri: Some(format!("test://copy-{i}")),
            ..TrackDescriptor::default()
        })
        .collect();
    let rows = library
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let mut v = vec![0.0f32; DIM];
            v[i % DIM] = 1.0;
            v[(i * 31 + 17) % DIM] += 0.3;
            (t.id.clone(), v)
        })
        .collect();
    let config = SmartEngineConfig {
        embedding_dim: DIM as i32,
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
    // As the Kotlin test: restored, not synchronised with a library.
    engine.initialize();

    let plan = engine.smart_queue(&library[0], &library[1..], 12, &[], &[]);
    // The line written before the plan stays as it was; a second one names the queue given.
    assert_eq!(plan.label, QueueLabel::AudioGeometry);
    assert!(plan.audio_plan_empty);
    assert_eq!(plan.second_log_line(), Some(EMPTY_AUDIO_PLAN_LINE));
    assert_eq!(
        EMPTY_AUDIO_PLAN_LINE,
        "SMART: queue=metadata, the audio plan came out empty"
    );
    assert!(plan.ids.is_empty(), "{:?}", plan.ids);
}
