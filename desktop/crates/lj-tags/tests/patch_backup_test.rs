// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest write/PatchBackupTest.kt

#[path = "write_e_support/mod.rs"]
mod support;

use std::io;

use lj_tags::checksums::Crc32;
use lj_tags::tag_io::RandomAccessSource;
use lj_tags::write::{HeldBytes, PatchBackup, TargetFile, Whose};
use lj_tags::write_plan::{ByteWrite, InPlacePatch};
use support::FaultFiles;

fn original() -> Vec<u8> {
    (0..20u8).collect()
}

fn files_of(bytes: &[u8]) -> FaultFiles {
    let files = FaultFiles::new();
    files.put("t", bytes);
    files
}

fn files() -> FaultFiles {
    files_of(&original())
}

fn patch(writes: Vec<ByteWrite>, new_length: i64) -> InPlacePatch {
    InPlacePatch::new(writes, new_length).expect("a valid patch")
}

fn w(offset: i64, bytes: &[u8]) -> ByteWrite {
    ByteWrite::new(offset, bytes.to_vec())
}

fn capture(files: &FaultFiles, plan: &InPlacePatch) -> PatchBackup {
    PatchBackup::capture(&files.track("t"), plan)
        .unwrap()
        .expect("captured")
}

#[test]
fn a_shrinking_patch_restores_ranges_and_the_cut_tail() {
    let plan = patch(vec![w(2, &[50, 51])], 16);
    let files = files();
    let backup = capture(&files, &plan);
    let t = files.track("t");
    t.write_at(2, &[50, 51]).unwrap();
    t.set_len(16).unwrap();
    assert!(backup.explains(&files.track("t")).unwrap());
    backup.restore(&files.track("t")).unwrap();
    assert_eq!(original(), files.track_bytes("t"));
    assert!(backup.matches(&files.track("t")).unwrap());
}

#[test]
fn a_growing_patch_saves_only_bytes_that_existed() {
    let plan = patch(vec![w(18, &[1, 1, 1, 1])], 22);
    let files = files();
    let backup = capture(&files, &plan);
    assert_eq!(1, backup.ranges.len());
    assert_eq!(2, backup.ranges[0].bytes.len());
    files.track("t").write_at(18, &[1, 1, 1, 1]).unwrap();
    backup.restore(&files.track("t")).unwrap();
    assert_eq!(original(), files.track_bytes("t"));
}

#[test]
fn it_survives_encoding_and_rejects_a_corrupt_copy() {
    let plan = patch(vec![w(0, &[9])], 19);
    let backup = capture(&files(), &plan);
    let mut bytes = backup.encode();
    let decoded = PatchBackup::decode(&bytes).expect("decoded");
    assert_eq!(backup.original_length, decoded.original_length);
    assert_eq!(backup.new_length, decoded.new_length);
    assert_eq!(
        backup.tail.as_ref().unwrap().bytes,
        decoded.tail.as_ref().unwrap().bytes
    );
    assert_eq!(1, decoded.writes.len());
    assert_eq!(backup.writes[0].bytes, decoded.writes[0].bytes);
    let mid = bytes.len() / 2;
    bytes[mid] = bytes[mid].wrapping_add(1);
    assert_eq!(None, PatchBackup::decode(&bytes));
}

#[test]
fn a_torn_patch_is_explained_but_a_foreign_change_is_not() {
    let plan = patch(vec![w(4, &[70, 71, 72])], 20);
    let files = files();
    let backup = capture(&files, &plan);
    files.track("t").write_at(4, &[70]).unwrap(); // torn after one byte
    assert!(backup.explains(&files.track("t")).unwrap());
    files.track("t").write_at(10, &[99]).unwrap(); // another app's edit, outside our ranges
    assert!(!backup.explains(&files.track("t")).unwrap());
}

#[test]
fn a_byte_inside_a_written_range_that_no_patch_leaves_is_not_taken_for_ours() {
    let plan = patch(vec![w(4, &[70, 71, 72])], 20);
    let files = files();
    let backup = capture(&files, &plan);
    // Neither the old 5 nor our 71: storage's fault or someone else's edit, not to be told apart.
    files.track("t").write_at(5, &[33]).unwrap();
    assert!(!backup.explains(&files.track("t")).unwrap());
    assert_eq!(
        Whose::Unsure,
        backup.judge(&files.track("t"), None).unwrap()
    );
    // Asked to, the saved bytes still rebuild the original.
    backup.restore(&files.track("t")).unwrap();
    assert_eq!(original(), files.track_bytes("t"));
}

#[test]
fn another_taggers_edit_in_place_at_the_same_size_is_not_ours() {
    // A tag of 12 bytes at 4, rewritten by the patch; after the crash another tagger writes its
    // own 12 bytes there. Whether our patch had landed in part, in full or not at all, the
    // roll-back must not put our original over their edit.
    let new = [80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91];
    let theirs = *b"Their title!";
    for landed in [0, 5, 12] {
        let plan = patch(vec![w(4, &new)], 20);
        let files = files();
        let backup = capture(&files, &plan);
        files.track("t").write_at(4, &new[..landed]).unwrap();
        files.track("t").write_at(4, &theirs).unwrap();
        assert_eq!(
            Whose::Unsure,
            backup.judge(&files.track("t"), None).unwrap(),
            "{landed} bytes landed"
        );
    }
}

#[test]
fn any_mix_of_the_original_and_the_patch_bytes_is_ours() {
    // A power loss keeps any subset of the unforced pages, so each byte of a range is the
    // original's or ours in no order the writer guarantees; with two writes, the second may land
    // and the first not.
    let first = [90, 91, 92, 93];
    let second = [94, 95, 96];
    let plan = patch(vec![w(2, &first), w(12, &second)], 20);
    for mask in 0u32..(1 << 7) {
        let files = files();
        let backup = capture(&files, &plan);
        let t = files.track("t");
        for (i, byte) in first.iter().chain(&second).enumerate() {
            if mask & (1 << i) != 0 {
                let at = if i < 4 { 2 + i } else { 12 + i - 4 };
                t.write_at(at as u64, &[*byte]).unwrap();
            }
        }
        assert_eq!(
            Whose::Ours,
            backup.judge(&files.track("t"), None).unwrap(),
            "mask {mask:b}"
        );
    }
}

#[test]
fn what_the_writer_held_before_its_roll_back_is_ours() {
    let plan = patch(vec![w(4, &[70, 71, 72])], 20);
    let files = files();
    let backup = capture(&files, &plan);
    // Storage kept 71 as 199; the writer read that back and kept it before rolling back.
    files.track("t").write_at(4, &[70, 199, 72]).unwrap();
    let held = HeldBytes::capture(&files.track("t"), &backup.writes)
        .unwrap()
        .expect("held");
    let held = HeldBytes::decode(&held.encode()).expect("decoded");
    // The roll-back cut after its first byte went back.
    files.track("t").write_at(4, &[4]).unwrap();
    assert_eq!(
        Whose::Ours,
        backup.judge(&files.track("t"), Some(&held)).unwrap()
    );
    assert_eq!(
        Whose::Unsure,
        backup.judge(&files.track("t"), None).unwrap()
    );
    // A byte the writer never saw there still is not.
    files.track("t").write_at(6, &[33]).unwrap();
    assert_eq!(
        Whose::Unsure,
        backup.judge(&files.track("t"), Some(&held)).unwrap()
    );
}

#[test]
fn a_held_copy_that_does_not_check_out_is_none() {
    let held = HeldBytes(vec![w(3, &[1, 2, 3]), w(9, &[4])]);
    let mut bytes = held.encode();
    assert_eq!(Some(held), HeldBytes::decode(&bytes));
    let last = bytes.len() - 9;
    bytes[last] ^= 1;
    assert_eq!(None, HeldBytes::decode(&bytes));
    assert_eq!(None, HeldBytes::decode(&bytes[..4]));
}

#[test]
fn a_change_outside_the_written_ranges_is_theirs() {
    let plan = patch(vec![w(4, &[70, 71, 72])], 20);
    let files = files();
    let backup = capture(&files, &plan);
    files.track("t").write_at(15, &[99]).unwrap();
    assert_eq!(
        Whose::Theirs,
        backup.judge(&files.track("t"), None).unwrap()
    );
}

#[test]
fn what_a_growth_adds_outside_the_writes_must_be_zero() {
    let plan = patch(vec![w(2, &[50]), w(24, &[60, 61])], 26);
    let files = files();
    let backup = capture(&files, &plan);
    files.track("t").set_len(26).unwrap();
    assert_eq!(Whose::Ours, backup.judge(&files.track("t"), None).unwrap());
    files.track("t").write_at(21, &[5]).unwrap();
    assert_eq!(
        Whose::Unsure,
        backup.judge(&files.track("t"), None).unwrap()
    );
}

#[test]
fn a_growth_patch_whose_second_write_starts_past_the_old_end_is_explained_at_every_stage() {
    let plan = patch(vec![w(2, &[50]), w(24, &[60, 61])], 26);
    let files = files();
    let backup = capture(&files, &plan);
    assert!(backup.explains(&files.track("t")).unwrap()); // untouched original
    files.track("t").set_len(26).unwrap(); // the extension landed, its data did not
    assert!(backup.explains(&files.track("t")).unwrap());
    files.track("t").write_at(24, &[60]).unwrap(); // torn
    assert!(backup.explains(&files.track("t")).unwrap());
    let t = files.track("t");
    t.write_at(2, &[50]).unwrap();
    t.write_at(24, &[60, 61]).unwrap();
    assert!(backup.explains(&files.track("t")).unwrap());
    backup.restore(&files.track("t")).unwrap();
    assert_eq!(original(), files.track_bytes("t"));
}

#[test]
fn a_shrinking_patch_whose_tail_starts_past_a_shortened_file_is_explained() {
    let plan = patch(vec![w(2, &[50])], 12);
    let files = files();
    let backup = capture(&files, &plan);
    let t = files.track("t");
    t.write_at(2, &[50]).unwrap();
    t.set_len(12).unwrap();
    assert!(backup.explains(&files.track("t")).unwrap());
}

fn big() -> Vec<u8> {
    (0..400 * 1024).map(|i: i32| (i * 7) as u8).collect()
}

fn big_plan() -> InPlacePatch {
    patch(vec![w(10, &[1, 2])], big().len() as i64)
}

fn explains_after_foreign_change_at(offset: usize) -> bool {
    let big = big();
    let files = files_of(&big);
    let backup = capture(&files, &big_plan());
    files
        .track("t")
        .write_at(offset as u64, &[big[offset].wrapping_add(1)])
        .unwrap();
    backup.explains(&files.track("t")).unwrap()
}

#[test]
fn a_foreign_change_in_the_head_window_of_a_large_file_is_caught() {
    assert!(!explains_after_foreign_change_at(100 * 1024));
}

#[test]
fn a_foreign_change_in_the_tail_window_of_a_large_file_is_caught() {
    assert!(!explains_after_foreign_change_at(big().len() - 10));
}

#[test]
fn a_foreign_change_in_the_unchecked_middle_is_not_seen() {
    // The accepted limit: only the first 256 KiB and last 64 KiB are checked, so an edit to the
    // audio between them goes unnoticed. Recovery then restores the tag ranges around it.
    assert!(explains_after_foreign_change_at(300 * 1024));
}

#[test]
fn a_write_straddling_the_head_window_edge_is_handled() {
    let edge = 256 * 1024;
    let big = big();
    let plan = patch(vec![w(edge - 2, &[1, 2, 3, 4])], big.len() as i64);
    let files = files_of(&big);
    let backup = capture(&files, &plan);
    assert!(backup.explains(&files.track("t")).unwrap());
    files
        .track("t")
        .write_at(edge as u64 - 2, &[1, 2, 3, 4])
        .unwrap();
    assert!(backup.explains(&files.track("t")).unwrap());
    backup.restore(&files.track("t")).unwrap();
    assert_eq!(big, files.track_bytes("t"));
    files
        .track("t")
        .write_at(edge as u64 - 3, &[big[edge as usize - 3].wrapping_add(1)])
        .unwrap();
    assert!(!backup.explains(&files.track("t")).unwrap());
}

#[test]
fn a_truncated_backup_is_rejected() {
    let backup = capture(&files(), &patch(vec![w(0, &[9])], 19));
    let bytes = backup.encode();
    for cut in [1, 3, 8, 9, bytes.len() / 2, bytes.len() - 1] {
        assert_eq!(
            None,
            PatchBackup::decode(&bytes[..bytes.len() - cut]),
            "cut {cut}"
        );
    }
    assert_eq!(None, PatchBackup::decode(&[]));
}

#[test]
fn a_patch_that_keeps_the_length_has_no_tail() {
    let plan = patch(vec![w(2, &[50, 51])], 20);
    let files = files();
    let backup = capture(&files, &plan);
    assert_eq!(None, backup.tail);
    let decoded = PatchBackup::decode(&backup.encode()).expect("decoded");
    assert_eq!(None, decoded.tail);
    files.track("t").write_at(2, &[50, 51]).unwrap();
    assert!(decoded.explains(&files.track("t")).unwrap());
    decoded.restore(&files.track("t")).unwrap();
    assert_eq!(original(), files.track_bytes("t"));
}

#[test]
fn a_tail_flag_other_than_zero_or_one_is_rejected_even_with_a_valid_checksum() {
    let plan = patch(vec![w(2, &[50])], 20);
    let bytes = capture(&files(), &plan).encode();
    let mut body = bytes[..bytes.len() - 8].to_vec();
    let last = body.len() - 1;
    body[last] = 2; // the tail flag is the last int of a backup without a tail
    let forged = [&body[..], &Crc32::of(&body).to_be_bytes()].concat();
    assert_eq!(None, PatchBackup::decode(&forged));
    body[last] = 0;
    let fine = [&body[..], &Crc32::of(&body).to_be_bytes()].concat();
    assert!(PatchBackup::decode(&fine).is_some());
}

/// A source three billion bytes long that reads as zeros.
struct Huge;

impl RandomAccessSource for Huge {
    fn len(&self) -> u64 {
        3_000_000_000
    }

    fn read_at(&self, _offset: u64, buf: &mut [u8]) -> io::Result<()> {
        buf.fill(0);
        Ok(())
    }
}

#[test]
fn a_tail_too_big_for_one_array_is_not_captured() {
    assert_eq!(
        None,
        PatchBackup::capture(&Huge, &patch(Vec::new(), 0)).unwrap()
    );
}
