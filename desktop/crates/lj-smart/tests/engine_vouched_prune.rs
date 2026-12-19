// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A track not in the library loses its SMART rows only when the scan vouches it is gone: one in
//! a folder that was away for the scan keeps them.

use lj_analysis::store::{IndexStore, LoadResult, RowSink, SaveError, Snapshot};
use lj_smart::chain::engine_config::SmartEngineConfig;
use lj_smart::chain::engine_types::EngineError;
use std::collections::HashSet;

use lj_smart::engine::{EmbeddingBackend, EngineStores, SmartEngine};
use lj_smart::TrackDescriptor;

const MODEL: &str = "vouched-prune-test";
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

fn engine(ids: &[&str]) -> SmartEngine {
    let rows = ids
        .iter()
        .enumerate()
        .map(|(i, id)| {
            let mut v = vec![0.0f32; DIM];
            v[i] = 1.0;
            (id.to_string(), v)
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
    engine.initialize();
    engine
}

// The library is empty here: a listed track whose row has no stored identity is taken as changed
// and loses its row anyway, which is not what these tests are about.

#[test]
fn only_tracks_vouched_gone_lose_their_rows() {
    let mut e = engine(&["away", "deleted", "also-away"]);
    assert_eq!(e.loaded_rows().0, 3);
    let dropped = e.synchronize_library_vouched(&[], &|id| id == "deleted", &HashSet::new());
    assert_eq!(dropped, 1);
    assert_eq!(e.loaded_rows().0, 2);
    // The old call: `false` vouches for nothing, `true` for everything.
    assert_eq!(e.synchronize_library(&[], false, &HashSet::new()), 0);
    assert_eq!(e.synchronize_library(&[], true, &HashSet::new()), 2);
    assert_eq!(e.loaded_rows().0, 0);
}

#[test]
fn a_track_out_of_sight_stays_so_until_vouched_gone() {
    let mut e = engine(&["hidden", "other"]);
    let hidden: HashSet<String> = ["hidden".to_string()].into();
    e.synchronize_library_vouched(&[], &|id| id == "other", &hidden);
    assert!(e.not_shown().contains("hidden"));
    assert_eq!(e.loaded_rows().0, 1);
    // A later scan that does not name it and cannot see it: still out of sight, rows kept.
    e.synchronize_library_vouched(&[], &|_| false, &HashSet::new());
    assert!(e.not_shown().contains("hidden"));
    assert_eq!(e.loaded_rows().0, 1);
    // One that saw where it was and did not find it: gone.
    e.synchronize_library_vouched(&[], &|_| true, &HashSet::new());
    assert!(!e.not_shown().contains("hidden"));
    assert_eq!(e.loaded_rows().0, 0);
}
