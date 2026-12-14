// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest write/FaultFilesTest.kt

#[path = "write_e_support/mod.rs"]
mod support;

use std::collections::BTreeSet;

use lj_tags::write::{is_storage_full, read, RecoveryDirectory, TargetFile};
use support::{catch_power_loss, FaultFiles};

fn store_read(files: &FaultFiles, name: &str, offset: i64, count: i64) -> Option<Vec<u8>> {
    let file = files.directory.open(name).unwrap()?;
    read(&*file, offset, count).unwrap()
}

#[test]
fn unforced_writes_are_lost_and_forced_ones_stay() {
    let files = FaultFiles::new();
    files.put("t", &[1, 2, 3]);
    let t = files.track("t");
    t.write_at(0, &[9]).unwrap();
    t.force().unwrap();
    t.write_at(1, &[8]).unwrap();
    files.power_loss(0);
    assert_eq!(vec![9u8, 2, 3], files.track_bytes("t"));
}

#[test]
fn a_torn_write_keeps_exactly_its_first_bytes() {
    let files = FaultFiles::new();
    files.put("t", &[0; 4]);
    files.track("t").write_at(0, &[1, 2, 3, 4]).unwrap();
    files.power_loss(2);
    assert_eq!(vec![1u8, 2, 0, 0], files.track_bytes("t"));
}

#[test]
fn unsynced_directory_entries_vanish() {
    let files = FaultFiles::new();
    {
        let a = files.directory.create("a").unwrap();
        a.write_at(0, &[1]).unwrap();
        a.force().unwrap();
    }
    files.power_loss(0);
    assert!(files.directory.open("a").unwrap().is_none());
    {
        let b = files.directory.create("b").unwrap();
        b.write_at(0, &[1]).unwrap();
        b.force().unwrap();
    }
    files.directory.sync().unwrap();
    files.directory.delete("b").unwrap();
    files.power_loss(0);
    assert_eq!(Some(vec![1u8]), store_read(&files, "b", 0, 1));
}

#[test]
fn the_nth_operation_loses_power() {
    let files = FaultFiles::new();
    files.put("t", &[0; 2]);
    files.set_crash_at(2);
    let file = files.track("t");
    file.write_at(0, &[1]).unwrap();
    assert!(catch_power_loss(|| file.force()).is_none(), "PowerLoss");
    assert_eq!(2, files.operations());
}

#[test]
fn the_store_refuses_to_grow_past_its_capacity() {
    let files = FaultFiles::with_capacity(3);
    let file = files.directory.create("a").unwrap();
    file.write_at(0, &[1, 2, 3]).unwrap();
    let error = file.write_at(3, &[4]).unwrap_err();
    assert!(is_storage_full(&error), "{error:?}");
}

#[test]
fn keeping_every_pending_byte_lands_a_trailing_length_change() {
    let files = FaultFiles::new();
    files.put("t", &[1, 2, 3, 4]);
    let t = files.track("t");
    t.write_at(0, &[9]).unwrap();
    t.set_len(2).unwrap();
    files.power_loss(files.pending_bytes());
    assert_eq!(vec![9u8, 2], files.track_bytes("t"));
}

#[test]
fn a_length_change_after_a_torn_write_does_not_land() {
    let files = FaultFiles::new();
    files.put("t", &[1, 2, 3, 4]);
    let t = files.track("t");
    t.write_at(0, &[8, 9]).unwrap();
    t.set_len(2).unwrap();
    files.power_loss(1);
    assert_eq!(vec![8u8, 2, 3, 4], files.track_bytes("t"));
}

#[test]
fn a_bare_length_change_can_land() {
    let files = FaultFiles::new();
    files.put("t", &[1, 2, 3, 4]);
    files.track("t").set_len(2).unwrap();
    files.power_loss(files.pending_bytes());
    assert_eq!(vec![1u8, 2], files.track_bytes("t"));
}

#[test]
fn a_subset_keeps_a_later_write_without_the_earlier_one() {
    let files = FaultFiles::new();
    files.put("t", &[0; 4]);
    let t = files.track("t");
    t.write_at(0, &[1]).unwrap();
    t.write_at(2, &[7]).unwrap();
    files.power_loss_select(|name, index| name == "t" && index == 1);
    assert_eq!(vec![0u8, 0, 7, 0], files.track_bytes("t"));
}

#[test]
fn a_landed_extension_without_its_data_reads_as_zeros() {
    let files = FaultFiles::new();
    files.put("t", &[1, 2]);
    let t = files.track("t");
    t.set_len(4).unwrap();
    t.write_at(2, &[7, 8]).unwrap();
    files.power_loss_select(|_, index| index == 0);
    assert_eq!(vec![1u8, 2, 0, 0], files.track_bytes("t"));
}

#[test]
fn a_subset_selects_per_store_file_too() {
    let files = FaultFiles::new();
    for (name, byte) in [("a", 1u8), ("b", 2u8)] {
        let f = files.directory.create(name).unwrap();
        f.write_at(0, &[byte]).unwrap();
        f.force().unwrap();
    }
    files.directory.sync().unwrap();
    files
        .directory
        .open("a")
        .unwrap()
        .unwrap()
        .write_at(0, &[5])
        .unwrap();
    files
        .directory
        .open("b")
        .unwrap()
        .unwrap()
        .write_at(0, &[6])
        .unwrap();
    files.power_loss_select(|name, _| name == "b");
    assert_eq!(Some(vec![1u8]), store_read(&files, "a", 0, 1));
    assert_eq!(Some(vec![6u8]), store_read(&files, "b", 0, 1));
}

fn scenario(seed: i64) -> Vec<u8> {
    let files = FaultFiles::new();
    files.put("t", &[0; 8]);
    let t = files.track("t");
    t.write_at(0, &[1, 2, 3]).unwrap();
    t.write_at(4, &[4, 5]).unwrap();
    t.set_len(12).unwrap();
    t.write_at(8, &[6, 7, 8, 9]).unwrap();
    files.power_loss_subset(seed);
    files.track_bytes("t")
}

#[test]
fn a_seeded_subset_is_repeatable_and_varied() {
    assert_eq!(scenario(3), scenario(3));
    let outcomes: BTreeSet<Vec<u8>> = (0..60).map(scenario).collect();
    assert!(outcomes.len() > 5, "only {} outcomes", outcomes.len());
}

#[test]
fn every_seeded_outcome_holds_only_old_or_new_bytes() {
    for seed in 0..200 {
        let bytes = scenario(seed);
        let allowed = [[0u8, 1], [0, 2], [0, 3]];
        for i in 0..3 {
            assert!(
                allowed[i].contains(&bytes[i]),
                "seed {seed} byte {i} = {}",
                bytes[i]
            );
        }
    }
}

#[test]
fn a_power_loss_clears_what_was_pending() {
    let files = FaultFiles::new();
    files.put("t", &[0; 2]);
    files.track("t").write_at(0, &[1]).unwrap();
    files.power_loss_subset(1);
    assert_eq!(0, files.pending_bytes());
}
