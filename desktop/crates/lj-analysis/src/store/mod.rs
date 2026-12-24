// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The phone's vector stores, byte for byte (`IndexStore.kt`, `FileIndexStore.kt`,
//! `SegmentedIndexStore.kt`, `VersionedIndexStore.kt`), so a backup moves between phone and desktop
//! in either direction:
//!
//! * [`FileStore`]: one `LJIX` file (big endian; format 1–3 floats, 4 halves), written to a temp
//!   file, synced and renamed over the old one;
//! * [`SegmentedStore`]: the audio index as runs of segments committed by a manifest (and, on the
//!   desktop, the text tables once they outgrow one file: [`SegmentedStore::floats`]);
//! * [`VersionedStore`]: one snapshot per model version beside the legacy single file.
//!
//! A save reads the rows in place through a [`RowSource`], so a table is never copied whole to be
//! written (at 300,000 tracks the text table alone is 460 MB).
//!
//! A load answers `Ok(None)` for "no usable snapshot" (none, another version, damage) and
//! [`RestoreFailure`] when the file could not be read now (an I/O error): the caller must then
//! neither start over nor save over it.

mod file;
mod segmented;
mod versioned;

#[cfg(test)]
mod tests;

pub use file::{
    FileStore, FILE_MAGIC, MAX_DIMENSION, MAX_ENTRIES, MAX_SNAPSHOT_BYTES, MAX_STRING_BYTES,
};
pub(crate) use segmented::parse_hex_u64 as segmented_parse_hex;
pub use segmented::{NameLister, SegmentFactory, SegmentedStore, SEGMENT_BYTES, SEGMENT_ROWS};
pub use versioned::{file_name_for, StoreFactory, VersionedStore};

/// How loads may spread their reading over threads (process-wide).
#[derive(Clone, Copy, Debug)]
pub struct ParallelReads {
    /// Threads reading stores at once in the process, a thread that asked for its load included;
    /// 1 (the default) reads everything on that thread. However many loads run together, no more
    /// than `threads - 1` helpers run beside the threads that asked.
    pub threads: usize,
    /// Run first on every reading thread started (the app lowers the thread's priority).
    pub on_start: Option<fn()>,
}

static PARALLEL_READS: RwLock<ParallelReads> = RwLock::new(ParallelReads {
    threads: 1,
    on_start: None,
});

/// The helpers running now ([`ParallelReads::threads`]).
static HELPERS: AtomicUsize = AtomicUsize::new(0);

/// Sets how every later load reads: each segment is still read and checked twice exactly as
/// alone, and its rows are delivered in segment order, so what a load delivers and answers does
/// not depend on the count.
pub fn set_parallel_reads(reads: ParallelReads) {
    let mut r = PARALLEL_READS
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    *r = ParallelReads {
        threads: reads.threads.max(1),
        ..reads
    };
}

/// The threads loads read on now.
pub fn parallel_reads() -> ParallelReads {
    *PARALLEL_READS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Runs `job` on a helper thread of `scope` when the process may start one more
/// ([`set_parallel_reads`]) and the system gives it; `None`, with `job` dropped unrun, otherwise:
/// the caller then does the work itself.
pub fn spawn_helper<'scope, T: Send + 'scope>(
    scope: &'scope Scope<'scope, '_>,
    job: impl FnOnce() -> T + Send + 'scope,
) -> Option<ScopedJoinHandle<'scope, T>> {
    Helpers::process_wide().spawn(scope, job)
}

/// The helper threads a load may use: the settings, and the count of those running.
#[derive(Clone, Copy)]
pub(crate) struct Helpers {
    pub(crate) reads: ParallelReads,
    pub(crate) running: &'static AtomicUsize,
}

impl Helpers {
    pub(crate) fn process_wide() -> Helpers {
        Helpers {
            reads: parallel_reads(),
            running: &HELPERS,
        }
    }

    pub(crate) fn spawn<'scope, T: Send + 'scope>(
        self,
        scope: &'scope Scope<'scope, '_>,
        job: impl FnOnce() -> T + Send + 'scope,
    ) -> Option<ScopedJoinHandle<'scope, T>> {
        /// One helper's place, given back when it ends (or never started).
        struct Place(&'static AtomicUsize);
        impl Drop for Place {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::Relaxed);
            }
        }
        let most = self.reads.threads.saturating_sub(1);
        self.running
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < most).then_some(n + 1)
            })
            .ok()?;
        let place = Place(self.running);
        let on_start = self.reads.on_start;
        std::thread::Builder::new()
            .spawn_scoped(scope, move || {
                let _place = place;
                if let Some(f) = on_start {
                    f();
                }
                job()
            })
            .ok()
    }
}

use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{PoisonError, RwLock};
use std::thread::{Scope, ScopedJoinHandle};

/// One stored vector.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredRow {
    /// The track id (an opaque string; the phone's MediaStore id, the desktop's track key).
    pub id: String,
    /// The vector, as read (a half file's rows widened to floats).
    pub vector: Vec<f32>,
    /// The identity the vector was made under (a `#d1:` digest token or a raw identity string).
    pub identity: Option<String>,
}

/// One row as a save reads it: lent by the table where it can be.
#[derive(Debug, Clone)]
pub struct RowRef<'a> {
    /// The track id.
    pub id: &'a str,
    /// The vector.
    pub vector: Cow<'a, [f32]>,
    /// The identity the vector was made under.
    pub identity: Option<Cow<'a, str>>,
}

/// The rows a save writes, read in place by position. A store may read a row more than once (it
/// sizes a file before writing it, and digests a segment before deciding to write it), so the rows
/// must not change while the save runs.
pub trait RowSource {
    /// How many rows.
    fn len(&self) -> usize;

    /// Row `index` (`0..len()`).
    fn row(&self, index: usize) -> RowRef<'_>;

    /// Whether there are none.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Row `index`'s id: [`Self::row`]'s, read without its vector where the source can.
    fn id(&self, index: usize) -> &str {
        self.row(index).id
    }

    /// Row `index`'s identity: [`Self::row`]'s, read without its vector where the source can.
    fn identity(&self, index: usize) -> Option<Cow<'_, str>> {
        self.row(index).identity
    }

    /// Row `index`'s width: the length of [`Self::row`]'s vector.
    fn width(&self, index: usize) -> usize {
        self.row(index).vector.len()
    }

    /// Row `index`'s components as the halves a half table holds, when the source holds them:
    /// [`Self::row`]'s vector is then these halves widened ([`crate::half::to_float`]).
    fn halves(&self, _index: usize) -> Option<&[u16]> {
        None
    }
}

impl RowSource for Vec<StoredRow> {
    fn len(&self) -> usize {
        Vec::len(self)
    }

    fn row(&self, index: usize) -> RowRef<'_> {
        let r = &self[index];
        RowRef {
            id: &r.id,
            vector: Cow::Borrowed(&r.vector),
            identity: r.identity.as_deref().map(Cow::Borrowed),
        }
    }
}

/// Some rows of another source, by position (a segment's rows, without copying them).
pub(crate) struct Picked<'a> {
    pub(crate) source: &'a dyn RowSource,
    pub(crate) indices: &'a [usize],
}

impl RowSource for Picked<'_> {
    fn len(&self) -> usize {
        self.indices.len()
    }

    fn row(&self, index: usize) -> RowRef<'_> {
        self.source.row(self.indices[index])
    }

    fn id(&self, index: usize) -> &str {
        self.source.id(self.indices[index])
    }

    fn identity(&self, index: usize) -> Option<Cow<'_, str>> {
        self.source.identity(self.indices[index])
    }

    fn width(&self, index: usize) -> usize {
        self.source.width(self.indices[index])
    }

    fn halves(&self, index: usize) -> Option<&[u16]> {
        self.source.halves(self.indices[index])
    }
}

/// A snapshot: rows in their order, and the remembered failures (track id, failure identity).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    /// The rows; ids are unique.
    pub rows: Vec<StoredRow>,
    /// Ids that failed for track-local reasons, with the identity they failed under.
    pub failed: Vec<(String, String)>,
}

impl Snapshot {
    /// The row of `id`.
    pub fn row(&self, id: &str) -> Option<&StoredRow> {
        self.rows.iter().find(|r| r.id == id)
    }
}

/// A stored snapshot that could not be read now for a reason other than its content.
#[derive(Debug)]
pub struct RestoreFailure(pub String);

impl fmt::Display for RestoreFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the stored index could not be read now: {}", self.0)
    }
}

impl std::error::Error for RestoreFailure {}

/// Why a save was refused or failed. A refusal leaves the previous file untouched.
#[derive(Debug)]
pub enum SaveError {
    /// The snapshot cannot be stored (too large, non-finite, inconsistent): the phone's
    /// `IllegalArgumentException`.
    Invalid(String),
    /// Writing failed.
    Io(std::io::Error),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SaveError::Invalid(m) => write!(f, "{m}"),
            SaveError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for SaveError {}

impl From<std::io::Error> for SaveError {
    fn from(e: std::io::Error) -> Self {
        SaveError::Io(e)
    }
}

/// What a row-streaming load hands each row to.
pub type RowSink<'a> = dyn FnMut(String, Vec<f32>, Option<String>) + 'a;

/// The result of a load: the failures, or `None` for no usable snapshot.
pub type LoadResult = Result<Option<Vec<(String, String)>>, RestoreFailure>;

/// Persistence of one vector table (`IndexStore.kt`). Not thread-safe; the caller serializes.
pub trait IndexStore {
    /// Streams the snapshot for `version` one row at a time and returns its failures; `Ok(None)`
    /// when there is no usable snapshot, in which case rows already delivered must be discarded.
    fn load_rows(&mut self, version: &str, row: &mut RowSink<'_>) -> LoadResult;

    /// From `true` to `false`, every load reads the one file the first of them opened, so a
    /// writer replacing or removing it meanwhile cannot change what the later ones read.
    /// A store that does not keep files open ignores it.
    fn hold_open(&mut self, _hold: bool) {}

    /// How many `dim`-wide rows a load of `version` is likely to deliver, as the stored files'
    /// heads say, to size a table once. Only a hint (0: unknown), never more than the files
    /// have room for.
    fn stored_rows(&mut self, _version: &str, _dim: usize) -> usize {
        0
    }

    /// The whole snapshot for `version`. Rows keep their first occurrence; failures of ids that
    /// have a row are dropped.
    fn load_snapshot(&mut self, version: &str) -> Result<Option<Snapshot>, RestoreFailure> {
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        let failed = self.load_rows(version, &mut |id, vector, identity| {
            if seen.insert(id.clone()) {
                rows.push(StoredRow {
                    id,
                    vector,
                    identity,
                });
            }
        })?;
        Ok(failed.map(|failed| Snapshot {
            failed: failed
                .into_iter()
                .filter(|(id, _)| !seen.contains(id))
                .collect(),
            rows,
        }))
    }

    /// Atomically replaces the snapshot for `version`.
    fn save_snapshot(&mut self, version: &str, snapshot: &Snapshot) -> Result<(), SaveError>;

    /// [`Self::save_snapshot`] of rows read in place. The stores of this crate write them without
    /// a copy; this default (for other stores) gathers them into a snapshot first.
    fn save_rows(
        &mut self,
        version: &str,
        rows: &dyn RowSource,
        failed: &[(String, String)],
    ) -> Result<(), SaveError> {
        let snapshot = Snapshot {
            rows: (0..rows.len())
                .map(|i| {
                    let r = rows.row(i);
                    StoredRow {
                        id: r.id.to_string(),
                        vector: r.vector.into_owned(),
                        identity: r.identity.map(Cow::into_owned),
                    }
                })
                .collect(),
            failed: failed.to_vec(),
        };
        self.save_snapshot(version, &snapshot)
    }

    /// Deletes any snapshot.
    fn clear(&mut self) -> std::io::Result<()>;

    /// Deletes this store's file after its rows moved elsewhere.
    fn retire(&mut self) -> std::io::Result<()> {
        self.clear()
    }
}

/// Makes a rename or delete in `dir` durable where the platform allows it (best effort: Windows
/// cannot open a directory for syncing, and the file itself was synced before its rename).
pub(crate) fn sync_directory(dir: Option<&Path>) {
    if let Some(dir) = dir {
        if let Ok(handle) = std::fs::File::open(dir) {
            let _ = lj_core::atomic_file::sync(&handle);
        }
    }
}

/// The checks every store makes before writing anything (shared by the file and segmented stores).
pub(crate) fn check_unique_and_disjoint(
    rows: &dyn RowSource,
    failures: &[(String, String)],
) -> Result<(), SaveError> {
    let mut ids = HashSet::with_capacity(rows.len());
    for i in 0..rows.len() {
        let id = rows.id(i);
        if !ids.insert(id) {
            return Err(SaveError::Invalid(format!("Duplicate track id {id}")));
        }
    }
    let mut failed = HashSet::with_capacity(failures.len());
    for (id, _) in failures {
        if ids.contains(id.as_str()) {
            return Err(SaveError::Invalid(
                "A track cannot have both a vector and a failed identity".into(),
            ));
        }
        if !failed.insert(id.as_str()) {
            return Err(SaveError::Invalid(format!("Duplicate failed id {id}")));
        }
    }
    Ok(())
}
