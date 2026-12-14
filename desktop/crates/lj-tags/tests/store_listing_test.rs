// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest write/StoreListingTest.kt
//
// A store listing that fails, or flickers, must never read as "no interrupted saves".

#[path = "write_e_support/mod.rs"]
mod support;

use std::cell::Cell;
use std::io;

use lj_tags::write::{DurableWriter, Outcome, RecoveryDirectory, TagRecovery, WriteResult};
use support::crash_harness::recover_all;
use support::wrappers::{HookedDirectory, HookedFile};
use support::write_fixtures::{in_place, Case};
use support::{FaultFiles, TRACK};

/// A save cut off mid-patch: its record is open, and its saved bytes are the only way back.
fn interrupted() -> (FaultFiles, Case) {
    let case = in_place().remove(0);
    let files = FaultFiles::new();
    files.put(TRACK, &case.original);
    let dying =
        HookedFile::new(files.track(TRACK)).on_force(|_| Err(io::Error::other("process died")));
    let result = DurableWriter::new(&files.directory, || "w1".to_string(), None).write(
        TRACK,
        &dying,
        &case.edits,
        None,
        None,
    );
    assert!(
        matches!(result, WriteResult::RecoveryPending(_)),
        "{result:?}"
    );
    assert_ne!(
        case.original,
        files.track_bytes(TRACK),
        "the patch is in the file"
    );
    (files, case)
}

/// `delegate`, except that its first `bad` listings read as `listing` gives them.
fn flaky<'a>(
    delegate: &'a dyn RecoveryDirectory,
    bad: i32,
    listing: impl Fn() -> io::Result<Vec<String>> + 'a,
) -> HookedDirectory<'a> {
    let bad = Cell::new(bad);
    HookedDirectory::new(delegate).on_names(move |d| {
        let left = bad.get();
        bad.set(left.wrapping_sub(1));
        if left > 0 {
            listing()
        } else {
            d.names()
        }
    })
}

#[test]
fn a_sweep_lists_the_store_once_so_a_listing_that_flickers_empty_deletes_nothing() {
    let (files, case) = interrupted();
    let before = files.store_names();
    let directory = flaky(&files.directory, 1, || Ok(Vec::new()));
    TagRecovery::new(&directory, None).sweep();
    assert_eq!(before, files.store_names());
    assert_eq!(vec![Outcome::RolledBack], recover_all(&files, false));
    assert_eq!(case.original, files.track_bytes(TRACK));
}

#[test]
fn a_sweep_whose_listing_fails_deletes_nothing() {
    let (files, case) = interrupted();
    let before = files.store_names();
    let directory = flaky(&files.directory, 1, || Err(io::Error::other("EMFILE")));
    TagRecovery::new(&directory, None).sweep();
    assert_eq!(before, files.store_names());
    assert_eq!(vec![Outcome::RolledBack], recover_all(&files, false));
    assert_eq!(case.original, files.track_bytes(TRACK));
}

#[test]
fn a_save_whose_store_cannot_be_listed_fails_and_leaves_the_interrupted_file_alone() {
    let (files, case) = interrupted();
    let half = files.track_bytes(TRACK);
    let before = files.store_names();
    let directory = flaky(&files.directory, i32::MAX, || Err(io::Error::other("EIO")));
    let result = DurableWriter::new(&directory, || "w2".to_string(), None).write(
        TRACK,
        &files.track(TRACK),
        &case.edits,
        None,
        None,
    );
    assert!(matches!(result, WriteResult::Failed { .. }), "{result:?}");
    assert_eq!(half, files.track_bytes(TRACK));
    assert_eq!(before, files.store_names());
    assert_eq!(vec![Outcome::RolledBack], recover_all(&files, false));
    assert_eq!(case.original, files.track_bytes(TRACK));
}
