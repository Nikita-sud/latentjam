// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of the row parts of `MapStreamedRowsTest.kt` (`core/smart/src/commonTest/.../smart`).
//! The Kotlin reads rows from a `DefaultSimilarityEngine`; here the engine is the two indexes
//! behind [`rows_from_indexes`], held in a mutex the test can change between chunks. The layout
//! halves of those tests (`LibraryLayout.compute` over the rows) belong to the map's own port.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
use crate::kt::library_vector_fusion::build;

const AUDIO_DIM: usize = 24;
const TEXT_DIM: usize = 16;

/// An index the test may change while rows are read.
#[derive(Clone, Default)]
struct Index(Arc<Mutex<HashMap<String, Vec<f32>>>>);

impl VectorIndex for Index {
    fn vector(&self, id: &str) -> Option<Vec<f32>> {
        self.0.lock().unwrap().get(id).cloned()
    }
}

struct Engine {
    ids: Vec<String>,
    audio: Index,
    text: Index,
    reads: Arc<AtomicUsize>,
}

/// More than one chunk; the first track has no audio and the last no metadata, so both
/// single-modality hybrid rows are exercised.
fn hybrid_engine(without_audio: usize) -> Engine {
    let count = CHUNK_ROWS + 44;
    let ids: Vec<String> = (0..count).map(|i| format!("t{i}")).collect();
    let mut state: i64 = 0x5EED;
    let mut next = || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (((state as u64 >> 33) as i32) % 2000) as f32 / 1000.0 - 1.0
    };
    let audio = Index::default();
    for id in &ids[without_audio..] {
        let v: Vec<f32> = (0..AUDIO_DIM).map(|_| next()).collect();
        audio.0.lock().unwrap().insert(id.clone(), v);
    }
    let text = Index::default();
    for (i, id) in ids[..count - 1].iter().enumerate() {
        let v: Vec<f32> = (0..TEXT_DIM)
            .map(|d| ((i * 31 + d * 7919) % 1000) as f32 / 1000.0)
            .collect();
        text.0.lock().unwrap().insert(id.clone(), v);
    }
    Engine {
        ids,
        audio,
        text,
        reads: Arc::new(AtomicUsize::new(0)),
    }
}

impl Engine {
    fn space(&self) -> LibraryVectorSpace {
        build(
            &self.ids,
            &self.audio,
            Some(&self.text as &dyn VectorIndex),
            AUDIO_DIM,
            TEXT_DIM,
        )
        .unwrap()
    }

    fn rows(&self) -> LibraryVectorRows<'static> {
        let reads = Arc::clone(&self.reads);
        let audio = self.audio.clone();
        let counted = move |id: &str| {
            reads.fetch_add(1, Ordering::SeqCst);
            audio.vector(id)
        };
        rows_from_indexes(
            &self.ids,
            Arc::new(counted),
            Some(Arc::new(self.text.clone())),
            AUDIO_DIM,
            TEXT_DIM,
        )
        .unwrap()
    }
}

#[test]
fn streamed_rows_and_layout_equal_the_held_matrix() {
    let engine = hybrid_engine(1);
    let space = engine.space();
    assert_eq!(LibraryVectorSource::AudioAndMetadata, space.source());
    let mut rows = engine.rows();
    assert_eq!(space.track_ids(), rows.track_ids());
    assert_eq!(space.dim(), rows.dim());
    assert_eq!(space.fingerprint(), rows.fingerprint());
    let held = space.peek_rows();
    let dim = rows.dim();
    let mut row = vec![0.0f32; dim];
    for i in 0..rows.size() {
        rows.read(i, &mut row);
        let expected = &held[i * dim..(i + 1) * dim];
        assert!(
            row.iter()
                .zip(expected)
                .all(|(a, b)| a.to_bits() == b.to_bits()),
            "Row {i} ({}) differs from the held matrix",
            rows.track_ids()[i]
        );
    }
    assert!(rows.is_current());
}

#[test]
fn a_population_change_during_the_read_discards_the_layout() {
    let engine = hybrid_engine(1);
    let mut rows = engine.rows();
    let mut row = vec![0.0f32; rows.dim()];
    rows.read(0, &mut row);
    assert!(rows.is_current());
    // A track disappears between chunks: its row would read as zeros.
    engine.audio.0.lock().unwrap().remove(&engine.ids[1]);
    engine.text.0.lock().unwrap().remove(&engine.ids[1]);
    assert!(!rows.is_current());
    assert!(!rows.keeps_population());
}

#[test]
fn vectors_analysed_during_the_read_still_give_a_layout() {
    // The last stretch of an analysis: the space is already hybrid and audio keeps arriving for
    // tracks that have metadata, one more after every chunk read.
    let pending = 8;
    let engine = hybrid_engine(pending);
    let planned = engine.rows();
    assert_eq!(LibraryVectorSource::AudioAndMetadata, planned.source());
    let dim = planned.dim();
    let fingerprint = planned.fingerprint();
    let analysed = Arc::new(AtomicUsize::new(0));
    let (ids, audio) = (engine.ids.clone(), engine.audio.clone());
    let seen = Arc::clone(&analysed);
    let mut scratch = vec![0.0f32; dim];
    let planned_ids = planned.shared_track_ids();
    let planned = Arc::new(Mutex::new(planned));
    let (reader, verifier, population) = (
        Arc::clone(&planned),
        Arc::clone(&planned),
        Arc::clone(&planned),
    );
    let mut rows = LibraryVectorRows::with_population(
        planned_ids,
        dim,
        LibraryVectorSource::AudioAndMetadata,
        fingerprint,
        move |start, count, out| {
            let mut planned = reader.lock().unwrap();
            for slot in 0..count {
                planned.read(start + slot, &mut scratch);
                out[slot * dim..(slot + 1) * dim].copy_from_slice(&scratch);
            }
            let done = seen.load(Ordering::SeqCst);
            if done < pending {
                let v: Vec<f32> = (0..AUDIO_DIM)
                    .map(|d| {
                        if d == (done + 1) % AUDIO_DIM {
                            1.0
                        } else {
                            0.1
                        }
                    })
                    .collect();
                audio.0.lock().unwrap().insert(ids[done].clone(), v);
                seen.store(done + 1, Ordering::SeqCst);
            }
        },
        move || verifier.lock().unwrap().is_current(),
        move || population.lock().unwrap().keeps_population(),
    );
    let mut row = vec![0.0f32; dim];
    for i in 0..rows.size() {
        rows.read(i, &mut row);
        assert!(row.iter().all(|v| v.is_finite()));
    }
    assert!(
        analysed.load(Ordering::SeqCst) > 1,
        "The index must have moved during the read"
    );
    assert!(
        !rows.is_current(),
        "The layout is filed under a fingerprint the next visit no longer matches"
    );
    assert!(rows.keeps_population());

    // Once the index is still, the next visit's rows are current and read exactly as held.
    let mut settled = engine.rows();
    assert_ne!(settled.fingerprint(), fingerprint);
    let space = engine.space();
    for i in 0..settled.size() {
        settled.read(i, &mut row);
        assert_eq!(&space.peek_rows()[i * dim..(i + 1) * dim], &row[..]);
    }
    assert!(settled.is_current());
}

#[test]
fn the_engine_lock_is_free_between_chunks() {
    // Rows are read one chunk at a time: the index is asked for exactly the chunk's rows, and a
    // coverage taken mid-read (another engine call) does not disturb the read.
    let engine = hybrid_engine(1);
    let mut rows = engine.rows();
    let before = engine.reads.load(Ordering::SeqCst);
    let mut row = vec![0.0f32; rows.dim()];
    for i in 0..rows.size() {
        rows.read(i, &mut row);
        if i == CHUNK_ROWS - 1 {
            assert_eq!(CHUNK_ROWS, engine.reads.load(Ordering::SeqCst) - before);
            assert!(coverage(
                &engine.ids,
                &engine.audio,
                Some(&engine.text as &dyn VectorIndex),
                AUDIO_DIM,
                TEXT_DIM
            )
            .is_some());
        }
    }
    assert!(rows.is_current());
}

#[test]
fn the_default_rows_serve_a_built_space() {
    let engine = hybrid_engine(1);
    let space = engine.space();
    let held = space.peek_rows().to_vec();
    let mut rows = LibraryVectorRows::of(space);
    let dim = rows.dim();
    let mut row = vec![0.0f32; dim];
    let last = rows.size() - 1;
    rows.read(last, &mut row);
    assert_eq!(&held[last * dim..(last + 1) * dim], &row[..]);
    assert!(rows.is_current());
}

#[test]
fn a_row_outside_the_population_is_refused() {
    let engine = hybrid_engine(1);
    let mut rows = LibraryVectorRows::of(engine.space());
    let size = rows.size();
    let mut row = vec![0.0f32; rows.dim()];
    let refused =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rows.read(size, &mut row)));
    assert!(refused.is_err());
}
