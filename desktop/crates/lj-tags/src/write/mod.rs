// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: library/tags/write (commonMain), plus the platform files of androidMain/iosMain as
// `std_files`

//! The durable writer: saves an edit into a file so that at every instant it is either its
//! original or the verified edit, with a journal that lets [`TagRecovery`] finish any save a crash
//! interrupted.
//!
//! Kotlin lets exceptions unwind and catches `Exception` (never `Error`) at the points that decide
//! an outcome; here every fallible step is an `io::Result`, and those same points match on it. A
//! panic (the crash tests' power loss) passes through, as Kotlin's `Error` does.

mod durable_writer;
mod journal;
mod patch_backup;
mod std_files;
mod tag_recovery;
mod write_files;

pub use durable_writer::{DurableWriter, WriteResult};
pub use journal::{Journal, JournalRecord, JournalState};
pub use patch_backup::{HeldBytes, PatchBackup, Whose};
pub use std_files::{sync_directory, FileRecoveryDirectory, FileTargetFile, RenameReplacer};
pub use tag_recovery::{KeptCopy, Outcome, TagRecovery, TrackCondition};
pub use write_files::{
    is_storage_full, read, storage_full, AppendingSink, AtomicReplacer, FileOps, RecoveryDirectory,
    ReplaceWay, TargetFile,
};
