// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest write/JournalTest.kt
//
// `Journal.encode` and `Journal.decode` are not public in the Rust crate (only `Journal`,
// `JournalRecord` and `JournalState` are re-exported). Where Kotlin calls them, the line is
// encoded by appending the record to a scratch store and reading the journal file back, and
// decoded by putting the line in a journal file and reading it with `Journal::latest`.

#[path = "write_e_support/mod.rs"]
mod support;

use lj_tags::checksums::Crc32;
use lj_tags::write::{
    is_storage_full, read, FileOps, Journal, JournalRecord, JournalState, RecoveryDirectory,
};
use support::{catch_power_loss, FaultFiles};

fn record(state: JournalState) -> JournalRecord {
    JournalRecord {
        staged_crc: 5,
        original_crc: 6,
        atomic: true,
        ..JournalRecord::new(
            "w1",
            "content://media/external/audio/media/7\tweird\nname%",
            state,
            100,
            120,
        )
    }
}

/// Kotlin's `Journal.encode(record)`: the line one append writes.
fn encode(record: &JournalRecord) -> Vec<u8> {
    let files = FaultFiles::new();
    Journal::new(&files.directory).append(record).unwrap();
    let file = files
        .directory
        .open(&record.journal_name())
        .unwrap()
        .unwrap();
    FileOps::read_all(&*file).unwrap().unwrap()
}

/// Kotlin's `Journal.decode(line)` for write id `w1`: the line alone in a journal, read back.
fn decode(line: &[u8]) -> Option<JournalRecord> {
    let files = FaultFiles::new();
    let file = files.directory.create("w1.journal").unwrap();
    file.write_at(0, line).unwrap();
    drop(file);
    Journal::new(&files.directory).latest("w1").unwrap()
}

/// `"$line\t${crc.toString(16)}\n"`.
fn checked(line: &str) -> Vec<u8> {
    format!("{line}\t{:x}\n", Crc32::of(line.as_bytes())).into_bytes()
}

#[test]
fn the_latest_record_wins_and_survives_a_reopen() {
    let files = FaultFiles::new();
    let journal = Journal::new(&files.directory);
    journal
        .append(&record(JournalState::ReplacePrepared))
        .unwrap();
    journal.append(&record(JournalState::Replacing)).unwrap();
    assert_eq!(
        Some(record(JournalState::Replacing)),
        Journal::new(&files.directory).latest("w1").unwrap()
    );
    assert_eq!(
        vec![record(JournalState::Replacing)],
        Journal::new(&files.directory).open().unwrap()
    );
}

#[test]
fn a_record_keeps_where_the_file_was_and_one_without_it_is_written_as_before() {
    let files = FaultFiles::new();
    let located = JournalRecord {
        path: Some("/storage/emulated/0/Music/a\tb%.flac".to_string()),
        ..record(JournalState::PatchPrepared)
    };
    Journal::new(&files.directory).append(&located).unwrap();
    assert_eq!(
        Some(located),
        Journal::new(&files.directory).latest("w1").unwrap()
    );
    // Without a path the line is the version-1 one, which every earlier build reads.
    assert!(encode(&record(JournalState::PatchPrepared)).starts_with(b"v1\t"));
}

#[test]
fn a_version_one_line_still_reads() {
    let line =
        "v1\tw1\tcontent://media/external/audio/media/7\tPATCH_PREPARED\t100\t120\t-1\t-1\tfalse";
    let decoded = decode(&checked(line));
    assert_eq!(
        Some(JournalRecord::new(
            "w1",
            "content://media/external/audio/media/7",
            JournalState::PatchPrepared,
            100,
            120
        )),
        decoded
    );
    assert_eq!(None, decoded.and_then(|d| d.path));
}

#[test]
fn a_line_from_a_later_version_is_read_for_what_this_one_knows() {
    // A later build may add fields; dropping its record would let the sweep delete its backup.
    let line = "v3\tw1\tcontent://media/external/audio/media/7\tREPLACING\t100\t120\t5\t6\ttrue\t/Music/a.flac\tsomething new";
    assert_eq!(
        Some(JournalRecord {
            staged_crc: 5,
            original_crc: 6,
            atomic: true,
            path: Some("/Music/a.flac".to_string()),
            ..JournalRecord::new(
                "w1",
                "content://media/external/audio/media/7",
                JournalState::Replacing,
                100,
                120
            )
        }),
        decode(&checked(line))
    );
    let short = "v3\tw1\tk\tREPLACING\t100\t120\t5\t6\ttrue";
    assert_eq!(
        None,
        decode(&checked(short)),
        "a later version has at least version 2's fields"
    );
}

#[test]
fn finished_writes_are_not_open() {
    let files = FaultFiles::new();
    let journal = Journal::new(&files.directory);
    journal
        .append(&record(JournalState::PatchPrepared))
        .unwrap();
    journal.append(&record(JournalState::Done)).unwrap();
    assert!(journal.open().unwrap().is_empty());
}

#[test]
fn a_torn_record_is_ignored_and_does_not_swallow_the_next_one() {
    let files = FaultFiles::new();
    let journal = Journal::new(&files.directory);
    journal
        .append(&record(JournalState::PatchPrepared))
        .unwrap();
    // A record torn after 10 bytes by a power loss.
    let file = files.directory.open("w1.journal").unwrap().unwrap();
    file.write_at(file.len(), b"v1\tw1\tcont").unwrap();
    file.force().unwrap();
    drop(file);
    assert_eq!(
        Some(JournalState::PatchPrepared),
        journal.latest("w1").unwrap().map(|r| r.state)
    );
    journal.append(&record(JournalState::RolledBack)).unwrap();
    assert_eq!(
        Some(JournalState::RolledBack),
        Journal::new(&files.directory)
            .latest("w1")
            .unwrap()
            .map(|r| r.state)
    );
}

#[test]
fn a_record_missing_only_its_newline_reads_the_same_before_and_after_the_next_append() {
    let files = FaultFiles::new();
    let journal = Journal::new(&files.directory);
    journal
        .append(&record(JournalState::PatchPrepared))
        .unwrap();
    // Power lost with every byte of the next record on storage but its line end.
    let line = encode(&record(JournalState::RollingBack));
    let file = files.directory.open("w1.journal").unwrap().unwrap();
    file.write_at(file.len(), &line[..line.len() - 1]).unwrap();
    file.force().unwrap();
    drop(file);
    assert_eq!(
        Some(JournalState::RollingBack),
        journal.latest("w1").unwrap().map(|r| r.state)
    );
    // The next append ends that line first; the reading must not change under it.
    journal.append(&record(JournalState::Abandoned)).unwrap();
    assert_eq!(
        Some(JournalState::Abandoned),
        Journal::new(&files.directory)
            .latest("w1")
            .unwrap()
            .map(|r| r.state)
    );
}

#[test]
fn a_corrupted_line_is_ignored() {
    let files = FaultFiles::new();
    let journal = Journal::new(&files.directory);
    journal
        .append(&record(JournalState::PatchPrepared))
        .unwrap();
    let file = files.directory.open("w1.journal").unwrap().unwrap();
    let mut bytes = read(&*file, 0, file.len() as i64).unwrap().unwrap();
    bytes[5] = bytes[5].wrapping_add(1);
    file.write_at(0, &bytes).unwrap();
    drop(file);
    assert_eq!(None, journal.latest("w1").unwrap());
}

/// The mutating operations a first append performs: create, write, force, then the directory sync.
fn first_append_operations() -> i32 {
    let files = FaultFiles::new();
    Journal::new(&files.directory)
        .append(&record(JournalState::PatchPrepared))
        .unwrap();
    files.operations()
}

#[test]
fn a_complete_append_survives_power_loss() {
    let files = FaultFiles::new();
    Journal::new(&files.directory)
        .append(&record(JournalState::PatchPrepared))
        .unwrap();
    files.power_loss(0);
    assert_eq!(
        Some(JournalState::PatchPrepared),
        Journal::new(&files.directory)
            .latest("w1")
            .unwrap()
            .map(|r| r.state)
    );
}

#[test]
fn a_second_record_survives_power_loss_once_append_returns() {
    let files = FaultFiles::new();
    let journal = Journal::new(&files.directory);
    journal
        .append(&record(JournalState::PatchPrepared))
        .unwrap();
    journal.append(&record(JournalState::Replacing)).unwrap();
    files.power_loss(0);
    assert_eq!(
        Some(JournalState::Replacing),
        Journal::new(&files.directory)
            .latest("w1")
            .unwrap()
            .map(|r| r.state)
    );
}

#[test]
fn a_crash_at_the_directory_sync_loses_the_new_journal() {
    let operations = first_append_operations();
    assert_eq!(4, operations);
    let files = FaultFiles::new();
    files.set_crash_at(operations); // the directory sync itself
    let appended = catch_power_loss(|| {
        Journal::new(&files.directory).append(&record(JournalState::PatchPrepared))
    });
    assert!(appended.is_none(), "PowerLoss: {appended:?}");
    files.power_loss(0);
    assert!(Journal::new(&files.directory).open().unwrap().is_empty());
    assert!(!files.store_names().contains("w1.journal"));
}

#[test]
fn a_crash_at_the_force_loses_the_record() {
    let files = FaultFiles::new();
    files.set_crash_at(first_append_operations() - 1); // the force, before the directory is synced
    let appended = catch_power_loss(|| {
        Journal::new(&files.directory).append(&record(JournalState::PatchPrepared))
    });
    assert!(appended.is_none(), "PowerLoss: {appended:?}");
    files.power_loss(0);
    assert_eq!(None, Journal::new(&files.directory).latest("w1").unwrap());
}

#[test]
fn a_retried_first_append_still_syncs_its_directory_entry() {
    let files = FaultFiles::with_capacity(0);
    let error = Journal::new(&files.directory)
        .append(&record(JournalState::PatchPrepared))
        .unwrap_err();
    assert!(is_storage_full(&error), "{error:?}");
    files.set_store_capacity(i64::MAX);
    Journal::new(&files.directory)
        .append(&record(JournalState::PatchPrepared))
        .unwrap();
    files.power_loss(0);
    assert_eq!(
        Some(JournalState::PatchPrepared),
        Journal::new(&files.directory)
            .latest("w1")
            .unwrap()
            .map(|r| r.state)
    );
}

#[test]
fn forget_deletes_the_writes_journal() {
    let files = FaultFiles::new();
    let journal = Journal::new(&files.directory);
    journal.append(&record(JournalState::Done)).unwrap();
    journal.forget("w1").unwrap();
    assert!(!files.store_names().contains("w1.journal"));
}
