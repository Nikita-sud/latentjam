// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `LibraryVectorRows.kt` (`core/smart/.../smart/cluster`): the rows of a fused
//! [`LibraryVectorSpace`], read on demand instead of held.
//!
//! Each row is exactly what [`library_vector_fusion`](super::library_vector_fusion) would write
//! into the space's matrix for the same track. Rows are read in chunks of [`CHUNK_ROWS`], so a
//! caller that guards its indexes with a lock holds it for one chunk at a time; since the indexes
//! may change between chunks, a reader checks [`LibraryVectorRows::keeps_population`] after its
//! last read and discards its result on `false` ([`LibraryVectorRows::is_current`] says whether
//! the content moved as well).
//!
//! The Kotlin `suspend` lambdas are plain boxed closures here. Not thread-safe: one reader,
//! sequential use (the closures are `Send`, so the rows can move to a worker thread).

use std::sync::Arc;

use super::library_vector_fusion::{
    coverage, row_writer, LibraryVectorSource, LibraryVectorSpace, VectorIndex, METADATA_WEIGHT,
};

/// `LibraryVectorRows.CHUNK_ROWS`: rows per read (256 × 1,344 floats is a 1.4 MB buffer).
pub const CHUNK_ROWS: usize = 256;

/// `readChunk`: fills `out` (exactly `count * dim` values) with rows `start until start + count`.
pub type ReadChunk<'a> = Box<dyn FnMut(usize, usize, &mut [f32]) + Send + 'a>;

/// Writes row `row` into `out[..dim]`, from several threads at once.
pub type WriteRow<'a> = Box<dyn Fn(usize, &mut [f32]) + Send + Sync + 'a>;

/// The same, borrowed.
pub type SharedRead<'a> = &'a (dyn Fn(usize, &mut [f32]) + Sync);

/// `verify` / `verifyPopulation`.
pub type Verify<'a> = Box<dyn FnMut() -> bool + Send + 'a>;

/// `LibraryVectorRows`.
pub struct LibraryVectorRows<'a> {
    track_ids: Arc<[String]>,
    dim: usize,
    source: LibraryVectorSource,
    fingerprint: i64,
    read_chunk: ReadChunk<'a>,
    /// The same rows one by one, when their source allows it.
    write_row: Option<WriteRow<'a>>,
    verify: Verify<'a>,
    /// `None`: the Kotlin default, `verifyPopulation = verify`.
    verify_population: Option<Verify<'a>>,
    chunk: Vec<f32>,
    chunk_start: usize,
    chunk_count: usize,
}

impl<'a> LibraryVectorRows<'a> {
    /// The Kotlin (internal) constructor with `verifyPopulation = verify`.
    pub fn new(
        track_ids: impl Into<Arc<[String]>>,
        dim: usize,
        source: LibraryVectorSource,
        fingerprint: i64,
        read_chunk: impl FnMut(usize, usize, &mut [f32]) + Send + 'a,
        verify: impl FnMut() -> bool + Send + 'a,
    ) -> LibraryVectorRows<'a> {
        Self::build(
            track_ids.into(),
            dim,
            source,
            fingerprint,
            Box::new(read_chunk),
            Box::new(verify),
            None,
        )
    }

    /// The Kotlin constructor with its own `verifyPopulation`.
    pub fn with_population(
        track_ids: impl Into<Arc<[String]>>,
        dim: usize,
        source: LibraryVectorSource,
        fingerprint: i64,
        read_chunk: impl FnMut(usize, usize, &mut [f32]) + Send + 'a,
        verify: impl FnMut() -> bool + Send + 'a,
        verify_population: impl FnMut() -> bool + Send + 'a,
    ) -> LibraryVectorRows<'a> {
        Self::build(
            track_ids.into(),
            dim,
            source,
            fingerprint,
            Box::new(read_chunk),
            Box::new(verify),
            Some(Box::new(verify_population)),
        )
    }

    fn build(
        track_ids: Arc<[String]>,
        dim: usize,
        source: LibraryVectorSource,
        fingerprint: i64,
        read_chunk: ReadChunk<'a>,
        verify: Verify<'a>,
        verify_population: Option<Verify<'a>>,
    ) -> LibraryVectorRows<'a> {
        LibraryVectorRows {
            track_ids,
            dim,
            source,
            fingerprint,
            read_chunk,
            write_row: None,
            verify,
            verify_population,
            chunk: Vec::new(),
            chunk_start: 0,
            chunk_count: 0,
        }
    }

    /// `trackIds`: the same ids, in the same order, a [`LibraryVectorSpace`] for this coverage
    /// would hold.
    pub fn track_ids(&self) -> &[String] {
        &self.track_ids
    }

    /// The ids as shared (cheap to clone).
    pub fn shared_track_ids(&self) -> Arc<[String]> {
        Arc::clone(&self.track_ids)
    }

    /// `dim`.
    pub fn dim(&self) -> usize {
        self.dim
    }

    /// `source`.
    pub fn source(&self) -> LibraryVectorSource {
        self.source
    }

    /// `fingerprint`: the coverage fingerprint the rows were planned against.
    pub fn fingerprint(&self) -> i64 {
        self.fingerprint
    }

    /// `size`.
    pub fn size(&self) -> usize {
        self.track_ids.len()
    }

    /// `read`: copies row `row` into `out[..dim]`. Sequential reads cost one chunk read per
    /// [`CHUNK_ROWS`] rows.
    ///
    /// # Panics
    /// When `row` is outside `0..size` ("Row {row} outside 0 until {size}") or `out` is shorter
    /// than `dim`.
    pub fn read(&mut self, row: usize, out: &mut [f32]) {
        if row < self.chunk_start || row >= self.chunk_start + self.chunk_count {
            assert!(
                row < self.track_ids.len(),
                "Row {row} outside 0 until {}",
                self.track_ids.len()
            );
            let count = CHUNK_ROWS.min(self.track_ids.len() - row);
            if self.chunk.is_empty() {
                self.chunk = vec![0.0; CHUNK_ROWS.min(self.track_ids.len()) * self.dim];
            }
            (self.read_chunk)(row, count, &mut self.chunk[..count * self.dim]);
            self.chunk_start = row;
            self.chunk_count = count;
        }
        let at = (row - self.chunk_start) * self.dim;
        out[..self.dim].copy_from_slice(&self.chunk[at..at + self.dim]);
    }

    /// [`read`](Self::read) for several threads at once, without the chunk buffer; `None` when
    /// the rows can only be read in turn. A caller that keeps the Kotlin's granularity finishes
    /// [`CHUNK_ROWS`] rows before it starts the next ones.
    pub fn shared(&self) -> Option<SharedRead<'_>> {
        self.write_row.as_deref().map(|write| write as SharedRead)
    }

    /// `isCurrent`: whether every row read so far still matches [`fingerprint`](Self::fingerprint).
    /// Call after the last read.
    pub fn is_current(&mut self) -> bool {
        (self.verify)()
    }

    /// `keepsPopulation`: whether the indexes still select exactly these ids from this source
    /// (vectors may have been added or replaced). Call after the last read.
    pub fn keeps_population(&mut self) -> bool {
        match &mut self.verify_population {
            Some(population) => population(),
            None => (self.verify)(),
        }
    }

    /// `LibraryVectorRows.of`: rows served from a space already built. Takes the space (its
    /// matrix moves into the rows; the Kotlin shares it with a space nobody clusters afterwards).
    ///
    /// # Panics
    /// When the space's rows were already taken.
    pub fn of(space: LibraryVectorSpace) -> LibraryVectorRows<'static> {
        let (track_ids, matrix, dim, source, fingerprint) = space.into_parts();
        LibraryVectorRows::new(
            track_ids,
            dim,
            source,
            fingerprint,
            move |start, count, out| {
                out[..count * dim].copy_from_slice(&matrix[start * dim..(start + count) * dim]);
            },
            || true,
        )
    }
}

impl std::fmt::Debug for LibraryVectorRows<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LibraryVectorRows")
            .field("size", &self.track_ids.len())
            .field("dim", &self.dim)
            .field("source", &self.source)
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

/// A vector index shared by the closures of [`rows_from_indexes`].
pub type SharedIndex<'a> = Arc<dyn VectorIndex + Send + Sync + 'a>;

/// `DefaultSimilarityEngine.libraryMixRows` without the engine: the rows of `requested`'s
/// coverage, each written afresh from the indexes by [`row_writer`] at the default weight;
/// `is_current` re-takes the coverage and compares fingerprints, `keeps_population` compares
/// its source and ids. `None` when nothing is covered. The engine's lock and readiness checks
/// are the caller's (lock inside the index's `vector` if the index can change).
pub fn rows_from_indexes<'a>(
    requested: &[String],
    audio: SharedIndex<'a>,
    metadata: Option<SharedIndex<'a>>,
    audio_dim: usize,
    metadata_dim: usize,
) -> Option<LibraryVectorRows<'a>> {
    let planned = coverage(
        requested,
        &*audio,
        metadata.as_deref().map(|m| m as &dyn VectorIndex),
        audio_dim,
        metadata_dim,
    )?;
    let writer = row_writer(&planned, audio_dim, metadata_dim, METADATA_WEIGHT);
    let track_ids: Arc<[String]> = planned.track_ids().to_vec().into();
    let requested: Arc<[String]> = requested.to_vec().into();
    let (fingerprint, source) = (planned.fingerprint(), planned.source());
    let dim = writer.dim();

    let writer_of = || {
        let (audio, metadata, ids) = (Arc::clone(&audio), metadata.clone(), track_ids.clone());
        move |row: usize, out: &mut [f32]| {
            let metadata = metadata.as_deref().map(|m| m as &dyn VectorIndex);
            writer.write(&ids[row], &*audio, metadata, out, 0);
        }
    };
    let (write_row, one) = (writer_of(), writer_of());
    let read = move |start: usize, count: usize, out: &mut [f32]| {
        for (slot, out) in out.chunks_exact_mut(dim).take(count).enumerate() {
            one(start + slot, out);
        }
    };
    let now = move |audio: &SharedIndex<'a>, metadata: &Option<SharedIndex<'a>>, ids: &[String]| {
        coverage(
            ids,
            &**audio,
            metadata.as_deref().map(|m| m as &dyn VectorIndex),
            audio_dim,
            metadata_dim,
        )
    };
    let (verify_audio, verify_metadata, verify_requested) =
        (Arc::clone(&audio), metadata.clone(), Arc::clone(&requested));
    let verify = move || {
        now(&verify_audio, &verify_metadata, &verify_requested)
            .is_some_and(|c| c.fingerprint() == fingerprint)
    };
    let population_ids = Arc::clone(&track_ids);
    let population = move || {
        now(&audio, &metadata, &requested)
            .is_some_and(|c| c.source() == source && c.track_ids() == &*population_ids)
    };
    let mut rows = LibraryVectorRows::with_population(
        track_ids,
        dim,
        source,
        fingerprint,
        read,
        verify,
        population,
    );
    rows.write_row = Some(Box::new(write_row));
    Some(rows)
}

#[cfg(test)]
#[path = "library_vector_rows_tests.rs"]
mod tests;
