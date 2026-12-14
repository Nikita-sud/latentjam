// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest write/DurableWriterGuardsTest.kt
//
// What a save does when its store, its id, its replacer or the file itself misbehaves.
//
// `aWriteIdWithADotIsRejected`: Kotlin's `require` throws IllegalArgumentException; the Rust
// writer answers `Failed` with its ID_TAKEN detail instead (a documented difference), which is
// what is asserted here.

#[path = "write_e_support/mod.rs"]
mod support;

use std::cell::Cell;
use std::collections::BTreeSet;
use std::io;

use lj_tags::tag_io::RandomAccessSource;
use lj_tags::write::{
    AtomicReplacer, DurableWriter, FileOps, Journal, JournalRecord, JournalState, Outcome,
    RecoveryDirectory, TargetFile, WriteResult,
};
use support::crash_harness::recover_all;
use support::wrappers::{HookedDirectory, HookedFile};
use support::write_fixtures::{apply, in_place, plan, rewrites, Case};
use support::{names, FaultFiles, NodeFile, TRACK};

const GROWTH: &[u8] = &[9];

fn set_up(case: &Case) -> FaultFiles {
    let files = FaultFiles::new();
    files.put(TRACK, &case.original);
    files
}

fn w1() -> String {
    "w1".to_string()
}

#[test]
fn a_journal_that_cannot_be_written_or_removed_still_leaves_a_recoverable_store() {
    let case = in_place().remove(0);
    let files = set_up(&case);
    // A journal whose force and delete both fail, as on a store that turned read-only mid-save.
    let faults = HookedDirectory::new(&files.directory)
        .on_create(|d, name| {
            let file = d.create(name)?;
            if !name.ends_with(".journal") {
                return Ok(file);
            }
            Ok(Box::new(HookedFile::boxed(file).on_force(|_| {
                Err(io::Error::other("the journal could not be forced"))
            })))
        })
        .on_delete(|d, name| {
            if name.ends_with(".journal") {
                return Err(io::Error::other("the journal could not be deleted"));
            }
            d.delete(name)
        });
    let writer = DurableWriter::new(&faults, w1, None);
    let result = writer.write(TRACK, &files.track(TRACK), &case.edits, None, None);
    assert!(matches!(result, WriteResult::Failed { .. }), "{result:?}");
    assert_eq!(case.original, files.track_bytes(TRACK));
    // The record could be neither completed nor removed. Its patch file must still be there.
    assert_eq!(vec![Outcome::RolledBack], recover_all(&files, false));
    assert_eq!(case.original, files.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), files.store_names());
}

#[test]
fn a_write_id_with_a_dot_is_rejected() {
    let case = in_place().remove(0);
    let files = set_up(&case);
    let result = DurableWriter::new(&files.directory, || "w.1".to_string(), None).write(
        TRACK,
        &files.track(TRACK),
        &case.edits,
        None,
        None,
    );
    // Kotlin: IllegalArgumentException from require(). Rust: Failed(ID_TAKEN).
    assert_eq!(
        WriteResult::Failed {
            detail: "the recovery store could not give this save a fresh id".to_string(),
            touched: false
        },
        result
    );
    assert_eq!(case.original, files.track_bytes(TRACK));
}

#[test]
fn a_write_id_already_in_the_store_is_refused_and_its_save_left_alone() {
    let case = in_place().remove(0);
    let files = set_up(&case);
    Journal::new(&files.directory)
        .append(&JournalRecord::new(
            "w1",
            "another track",
            JournalState::PatchPrepared,
            10,
            10,
        ))
        .unwrap();
    let journal_bytes = || {
        let file = files.directory.open("w1.journal").unwrap().unwrap();
        FileOps::read_all(&*file).unwrap()
    };
    let journal = journal_bytes();
    let result = DurableWriter::new(&files.directory, w1, None).write(
        TRACK,
        &files.track(TRACK),
        &case.edits,
        None,
        None,
    );
    assert!(matches!(result, WriteResult::Failed { .. }), "{result:?}");
    assert_eq!(journal, journal_bytes());
    assert_eq!(names(&["w1.journal"]), files.store_names());
    assert_eq!(case.original, files.track_bytes(TRACK));
}

struct Refusing;

impl AtomicReplacer for Refusing {
    fn replace(&self, _key: &str, _staged_name: &str) -> io::Result<Box<dyn TargetFile>> {
        Err(io::Error::other("rename refused"))
    }
}

#[test]
fn an_atomic_replace_refused_before_the_rename_keeps_the_original_and_nothing_else() {
    let case = rewrites().remove(0);
    let files = set_up(&case);
    let writer = DurableWriter::new(&files.directory, w1, Some(&Refusing));
    let result = writer.write(TRACK, &files.track(TRACK), &case.edits, None, None);
    assert!(matches!(result, WriteResult::Failed { .. }), "{result:?}");
    assert_eq!(case.original, files.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), files.store_names());
}

/// Another app appends GROWTH to the file at the `grow_at`th read of its length (0 = never), or at
/// the first read when `grow_when` holds. Remembers how many length reads came before the first
/// write.
struct GrowingFile<'a> {
    delegate: NodeFile,
    grow_at: i32,
    grow_when: Box<dyn Fn() -> bool + 'a>,
    length_reads: Cell<i32>,
    grown: Cell<bool>,
    reads_before_first_write: Cell<Option<i32>>,
}

impl<'a> GrowingFile<'a> {
    fn new(delegate: NodeFile, grow_at: i32) -> GrowingFile<'a> {
        GrowingFile::when(delegate, grow_at, || false)
    }

    fn when(
        delegate: NodeFile,
        grow_at: i32,
        grow_when: impl Fn() -> bool + 'a,
    ) -> GrowingFile<'a> {
        GrowingFile {
            delegate,
            grow_at,
            grow_when: Box::new(grow_when),
            length_reads: Cell::new(0),
            grown: Cell::new(false),
            reads_before_first_write: Cell::new(None),
        }
    }
}

impl RandomAccessSource for GrowingFile<'_> {
    fn len(&self) -> u64 {
        self.length_reads.set(self.length_reads.get() + 1);
        if !self.grown.get() && (self.length_reads.get() == self.grow_at || (self.grow_when)()) {
            self.grown.set(true);
            self.delegate.write_at(self.delegate.len(), GROWTH).unwrap();
            self.delegate.force().unwrap();
        }
        self.delegate.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.delegate.read_at(offset, buf)
    }
}

impl TargetFile for GrowingFile<'_> {
    fn write_at(&self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        if self.reads_before_first_write.get().is_none() {
            self.reads_before_first_write
                .set(Some(self.length_reads.get()));
        }
        self.delegate.write_at(offset, bytes)
    }

    fn set_len(&self, length: u64) -> io::Result<()> {
        self.delegate.set_len(length)
    }

    fn force(&self) -> io::Result<()> {
        self.delegate.force()
    }
}

#[test]
fn a_file_that_changes_length_before_it_is_patched_is_not_touched() {
    let case = in_place().remove(0);
    let reads = {
        let files = set_up(&case);
        let dry_run = GrowingFile::new(files.track(TRACK), 0);
        let result = DurableWriter::new(&files.directory, w1, None).write(
            TRACK,
            &dry_run,
            &case.edits,
            None,
            None,
        );
        assert!(matches!(result, WriteResult::Saved { .. }), "{result:?}");
        dry_run
            .reads_before_first_write
            .get()
            .expect("the save wrote")
    };
    let grown = [&case.original[..], GROWTH].concat();
    let grown_edit = apply(
        &grown,
        &plan(&Case {
            name: "grown",
            original: grown.clone(),
            edits: case.edits.clone(),
        }),
    );
    let mut refused = 0;
    // Another app appends a byte at every length read the save makes before it writes.
    for grow_at in 1..=reads {
        let files = set_up(&case);
        let result = DurableWriter::new(&files.directory, w1, None).write(
            TRACK,
            &GrowingFile::new(files.track(TRACK), grow_at),
            &case.edits,
            None,
            None,
        );
        let now = files.track_bytes(TRACK);
        match result {
            WriteResult::Saved { .. } => {
                // The length first, so a failure reads in one line.
                assert_eq!(
                    grown_edit.len(),
                    now.len(),
                    "grown at length read {grow_at} of {reads}: saved, but not over the grown file"
                );
                assert_eq!(grown_edit, now, "grown at length read {grow_at}")
            }
            WriteResult::Failed { .. } => {
                refused += 1;
                assert_eq!(grown, now, "grown at length read {grow_at}");
            }
            other => panic!("grown at length read {grow_at}: {other:?}"),
        }
        assert_eq!(
            BTreeSet::new(),
            files.store_names(),
            "grown at length read {grow_at}"
        );
    }
    assert!(refused > 0);
}

#[test]
fn a_file_that_grows_while_it_is_backed_up_is_not_replaced() {
    let case = rewrites().remove(0);
    let files = set_up(&case);
    let growing = GrowingFile::when(files.track(TRACK), 0, || {
        files.store_names().contains("w1.backup")
    });
    let result = DurableWriter::new(&files.directory, w1, None).write(
        TRACK,
        &growing,
        &case.edits,
        None,
        None,
    );
    assert!(matches!(result, WriteResult::Failed { .. }), "{result:?}");
    assert_eq!(
        [&case.original[..], GROWTH].concat(),
        files.track_bytes(TRACK)
    );
    assert_eq!(BTreeSet::new(), files.store_names());
}
