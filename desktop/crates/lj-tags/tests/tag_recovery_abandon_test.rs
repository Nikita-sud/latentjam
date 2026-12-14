// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest write/TagRecoveryAbandonTest.kt

#[path = "write_e_support/mod.rs"]
mod support;

use lj_tags::write::{Journal, JournalRecord, JournalState, RecoveryDirectory, TagRecovery};
use support::{names, FaultFiles};

#[test]
fn an_abandoned_save_leaves_no_open_record_and_no_files() {
    let files = FaultFiles::new();
    let record = JournalRecord::new("w1", "gone.mp3", JournalState::PatchPrepared, 10, 10);
    files
        .directory
        .create(&record.patch_name())
        .unwrap()
        .write_at(0, &[0; 4])
        .unwrap();
    Journal::new(&files.directory).append(&record).unwrap();
    let other = JournalRecord {
        write_id: "w2".to_string(),
        target: "kept.mp3".to_string(),
        ..record.clone()
    };
    Journal::new(&files.directory).append(&other).unwrap();
    let recovery = TagRecovery::new(&files.directory, None);

    recovery.abandon(&record);

    assert_eq!(vec![other.clone()], recovery.pending().unwrap());
    assert_eq!(names(&[&other.journal_name()]), files.store_names());
}
