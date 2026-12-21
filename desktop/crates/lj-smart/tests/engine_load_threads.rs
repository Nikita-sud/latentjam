// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The stored tables read by helper threads restore exactly what one thread restores, whichever
//! of them cannot be read.

use std::sync::atomic::{AtomicUsize, Ordering};

use lj_analysis::store::{
    set_parallel_reads, IndexStore, LoadResult, ParallelReads, RestoreFailure, RowSink, SaveError,
    Snapshot,
};
use lj_smart::chain::engine_config::SmartEngineConfig;
use lj_smart::chain::engine_types::EngineError;
use lj_smart::engine::{EmbeddingBackend, EngineStores, SmartEngine};
use lj_smart::TrackDescriptor;

/// How a store's load ends, after it delivered its rows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    Good,
    Damaged,
    Unreadable,
}

struct Rows {
    rows: Vec<(String, Vec<f32>)>,
    end: End,
}

impl IndexStore for Rows {
    fn load_rows(&mut self, _version: &str, row: &mut RowSink<'_>) -> LoadResult {
        for (i, (id, v)) in self.rows.iter().enumerate() {
            // Every fifth without the identity Engine B's rows must have.
            let identity = (i % 5 != 0).then(|| format!("made-from-{id}"));
            row(id.clone(), v.clone(), identity);
        }
        match self.end {
            End::Good => Ok(Some(Vec::new())),
            End::Damaged => Ok(None),
            End::Unreadable => Err(RestoreFailure("test".into())),
        }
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

fn rows(n: usize, dim: usize, salt: usize) -> Vec<(String, Vec<f32>)> {
    (0..n)
        .map(|i| {
            let v = (0..dim)
                .map(|d| ((i * 31 + d * 7 + salt) % 97) as f32 / 97.0 - 0.4)
                .collect();
            (format!("t{i}"), v)
        })
        .collect()
}

static HELPERS: AtomicUsize = AtomicUsize::new(0);

#[test]
fn helper_threads_restore_what_one_thread_restores() {
    let library: Vec<TrackDescriptor> = (0..90)
        .map(|i| TrackDescriptor {
            id: format!("t{i}"),
            title: Some(format!("Song {i}")),
            artist: Some(format!("Artist {}", i % 11)),
            ..TrackDescriptor::default()
        })
        .collect();
    let restored = |threads: usize, ends: [End; 3]| {
        set_parallel_reads(ParallelReads {
            threads,
            on_start: Some(|| {
                HELPERS.fetch_add(1, Ordering::Relaxed);
            }),
        });
        let store = |n, dim, salt, end| {
            Box::new(Rows {
                rows: rows(n, dim, salt),
                end,
            }) as Box<dyn IndexStore + Send>
        };
        let config = SmartEngineConfig {
            engine_b: true,
            ..SmartEngineConfig::production(2)
        };
        let mut engine = SmartEngine::new(
            config,
            EngineStores {
                audio: store(90, 960, 1, ends[0]),
                text: Some(store(80, 384, 2, ends[1])),
                energy: None,
                sem_text: Some(store(70, 384, 3, ends[2])),
            },
            Box::new(NoAudio),
            None,
            None,
        );
        engine.initialize();
        assert!(engine.is_ready());
        let text: Vec<(String, Vec<u32>)> = engine
            .text_index()
            .entries()
            .map(|(id, v)| (id.to_string(), v.iter().map(|x| x.to_bits()).collect()))
            .collect();
        let plan = engine.smart_queue(&library[3], &library, 20, &[], &[]);
        (engine.loaded_rows(), text, plan)
    };
    use End::{Damaged, Good, Unreadable};
    for ends in [
        [Good, Good, Good],
        [Unreadable, Good, Good],
        [Good, Damaged, Good],
        [Good, Good, Unreadable],
        [Damaged, Unreadable, Damaged],
    ] {
        let one = restored(1, ends);
        assert_eq!(HELPERS.swap(0, Ordering::Relaxed), 0);
        let kept = |end, n| if end == Good { n } else { 0 };
        assert_eq!(
            one.0,
            (
                kept(ends[0], 90),
                kept(ends[1], 80),
                Some(kept(ends[2], 56))
            ),
            "{ends:?}"
        );
        for threads in [2, 3, 8] {
            assert_eq!(restored(threads, ends), one, "{ends:?}, {threads} threads");
            // One or two: the second place may be taken once the first helper ended.
            assert!((1..=2).contains(&HELPERS.swap(0, Ordering::Relaxed)));
        }
    }
}
