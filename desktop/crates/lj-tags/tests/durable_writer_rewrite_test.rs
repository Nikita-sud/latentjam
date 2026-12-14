// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest write/DurableWriterRewriteTest.kt

#[path = "write_e_support/mod.rs"]
mod support;

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::io;

use lj_tags::write::{
    read, storage_full, AtomicReplacer, DurableWriter, Journal, JournalState, Outcome,
    RecoveryDirectory, TargetFile, WriteResult,
};
use lj_tags::write_plan::WritePlan;
use support::crash_harness::{after_process_death, assert_whole, everywhere, recover_all};
use support::wrappers::{HookedDirectory, HookedFile};
use support::write_fixtures::{expected, new_length, plan, rewrites, Case};
use support::{catch_power_loss, names, FaultFiles, FaultReplacer, TRACK};

fn set_up(case: &Case, files: FaultFiles) -> FaultFiles {
    files.put(TRACK, &case.original);
    files
}

fn write(
    files: &FaultFiles,
    atomic: bool,
    target: &dyn TargetFile,
    case: &Case,
    path: Option<&str>,
) -> WriteResult {
    let replacer = files.replacer();
    let writer = DurableWriter::new(
        &files.directory,
        || "w1".to_string(),
        if atomic {
            Some(&replacer as &dyn AtomicReplacer)
        } else {
            None
        },
    );
    writer.write(TRACK, target, &case.edits, None, path)
}

fn first() -> Case {
    rewrites().remove(0)
}

fn rewrite_length(case: &Case) -> i64 {
    match plan(case) {
        p @ WritePlan::StreamingRewrite(_) => new_length(&p),
        other => panic!("{}: {other:?}", case.name),
    }
}

#[test]
fn every_rewrite_saves_the_edit_both_ways() {
    for atomic in [false, true] {
        for case in rewrites() {
            let new_length = rewrite_length(&case);
            let files = set_up(&case, FaultFiles::new());
            let result = write(&files, atomic, &files.track(TRACK), &case, None);
            assert_eq!(
                WriteResult::Saved {
                    new_length,
                    rewritten: true
                },
                result,
                "{}, atomic={atomic}",
                case.name
            );
            assert_eq!(expected(&case), files.track_bytes(TRACK), "{}", case.name);
            assert_eq!(BTreeSet::new(), files.store_names(), "{}", case.name);
        }
    }
}

#[test]
fn a_copy_over_needs_room_for_the_new_file_and_a_backup_but_an_atomic_replace_only_for_the_new_file(
) {
    let case = first();
    let room = rewrite_length(&case) + 16 * 1024 * 1024 + case.original.len() as i64 / 2;
    let copy_over = set_up(&case, FaultFiles::with_capacity(room));
    assert_eq!(
        WriteResult::NotEnoughSpace,
        write(&copy_over, false, &copy_over.track(TRACK), &case, None)
    );
    assert_eq!(case.original, copy_over.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), copy_over.store_names());
    let atomic = set_up(&case, FaultFiles::with_capacity(room));
    let result = write(&atomic, true, &atomic.track(TRACK), &case, None);
    assert!(matches!(result, WriteResult::Saved { .. }), "{result:?}");
    assert_eq!(expected(&case), atomic.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), atomic.store_names());
}

#[test]
fn a_store_that_fills_while_staging_touches_nothing() {
    let case = first();
    let store = FaultFiles::with_capacity(100);
    store.set_reported_free(Some(i64::MAX));
    let files = set_up(&case, store);
    assert_eq!(
        WriteResult::NotEnoughSpace,
        write(&files, false, &files.track(TRACK), &case, None)
    );
    assert_eq!(case.original, files.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), files.store_names());
}

#[test]
fn a_volume_that_fills_during_the_copy_over_puts_the_original_back() {
    let case = first();
    let files = set_up(&case, FaultFiles::new());
    // Room for the file's own bytes, not for its growth: the copy lands that much, then fails.
    let limit = case.original.len() as u64;
    assert!(rewrite_length(&case) > limit as i64);
    // A track whose volume has no room past `limit` bytes: a write reaching past it lands up to
    // the limit and then fails. `cut_short` is the file as the first such write left it.
    let cut_short: RefCell<Option<Vec<u8>>> = RefCell::new(None);
    let full = HookedFile::new(files.track(TRACK)).on_write(|delegate, offset, bytes| {
        if offset + bytes.len() as u64 <= limit {
            return delegate.write_at(offset, bytes);
        }
        let fits = limit.saturating_sub(offset) as usize;
        if fits > 0 {
            delegate.write_at(offset, &bytes[..fits])?;
        }
        if cut_short.borrow().is_none() {
            *cut_short.borrow_mut() = read(delegate, 0, delegate.len() as i64)?;
        }
        Err(storage_full("volume full"))
    });
    let result = write(&files, false, &full, &case, None);
    let WriteResult::Failed { touched, .. } = result else {
        panic!("{result:?}");
    };
    // The file held other bytes for a while: whoever has it open must be told to read it again.
    assert!(touched);
    // The copy really was cut short over the track, so the original came back from the backup.
    assert_ne!(
        case.original,
        cut_short.borrow().clone().expect("the copy was cut short")
    );
    assert_eq!(case.original, files.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), files.store_names());
}

/// A copy-over that loses power at its first track write; the first `keep` bytes land.
fn interrupted(case: &Case, keep: i64, path: Option<&str>) -> FaultFiles {
    let files = set_up(case, FaultFiles::new());
    files.set_crash_at_track_write(1);
    let _ = catch_power_loss(|| write(&files, false, &files.track(TRACK), case, path));
    files.power_loss(keep);
    files
}

#[test]
fn an_interrupted_rewrite_records_where_the_file_was() {
    let case = first();
    let files = interrupted(&case, 100, Some("/Music/Long.flac"));
    let open = Journal::new(&files.directory).open().unwrap();
    assert_eq!(1, open.len());
    assert_eq!(Some("/Music/Long.flac".to_string()), open[0].path);
}

fn damage_staged(files: &FaultFiles) {
    let staged = files.directory.open("w1.staged").unwrap().unwrap();
    staged.write_at(0, &[0x55]).unwrap();
    staged.force().unwrap();
}

#[test]
fn a_damaged_staged_copy_is_not_finished_but_the_backup_is_put_back() {
    let case = first();
    // The first 100 bytes of the copy landed: neither original nor edit.
    let files = interrupted(&case, 100, None);
    damage_staged(&files);
    assert_eq!(vec![Outcome::Restored], recover_all(&files, false));
    assert_eq!(case.original, files.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), files.store_names());
}

type Loss = (String, Box<dyn Fn(&FaultFiles)>);

/// The crash suites never reach the backup: the staged copy is forced before `REPLACE_PREPARED`,
/// so recovery always finishes forward. Here the staged copy is damaged, so the backup must go
/// back, and power is lost again at every step of that restore.
#[test]
fn a_restore_from_the_backup_cut_off_anywhere_still_ends_whole() {
    let mut first_losses: Vec<Loss> = vec![
        (
            "nothing landed".to_string(),
            Box::new(|f: &FaultFiles| f.power_loss_select(|_, _| false)),
        ),
        (
            "keep 100".to_string(),
            Box::new(|f: &FaultFiles| f.power_loss(100)),
        ),
    ];
    for seed in 0..16i64 {
        first_losses.push((
            format!("subset {seed}"),
            Box::new(move |f: &FaultFiles| f.power_loss_subset(seed)),
        ));
    }
    for case in rewrites() {
        for (first_label, first_loss) in &first_losses {
            let mut recovery_crash = 1;
            loop {
                let rc = recovery_crash;
                let second_losses: Vec<Loss> = vec![
                    (
                        "nothing landed".to_string(),
                        Box::new(|f: &FaultFiles| f.power_loss_select(|_, _| false)),
                    ),
                    (
                        "keep 0".to_string(),
                        Box::new(|f: &FaultFiles| f.power_loss(0)),
                    ),
                    (
                        "everything landed".to_string(),
                        Box::new(|f: &FaultFiles| f.power_loss(i64::MAX)),
                    ),
                    (
                        format!("subset {rc}"),
                        Box::new(move |f: &FaultFiles| f.power_loss_subset(i64::from(rc))),
                    ),
                ];
                let mut crashed = false;
                for (second_label, second_loss) in &second_losses {
                    let files = set_up(&case, FaultFiles::new());
                    files.set_crash_at_track_write(1);
                    let _ =
                        catch_power_loss(|| write(&files, false, &files.track(TRACK), &case, None));
                    first_loss(&files);
                    damage_staged(&files);
                    files.set_crash_at(recovery_crash);
                    let first = catch_power_loss(|| recover_all(&files, false));
                    crashed = first.is_none();
                    let place = format!(
                        "{}: {first_label}, recovery crash {recovery_crash}{}",
                        case.name,
                        if crashed {
                            format!(", {second_label}")
                        } else {
                            String::new()
                        }
                    );
                    let outcomes = match first {
                        Some(o) => o,
                        None => {
                            second_loss(&files);
                            recover_all(&files, false)
                        }
                    };
                    assert!(
                        !outcomes.contains(&Outcome::Stuck)
                            && !outcomes.contains(&Outcome::Foreign),
                        "{place} → {outcomes:?}"
                    );
                    // The edit only when the whole copy landed before the first power loss.
                    assert_whole(&files, &case.original, &expected(&case), &place);
                    if !crashed {
                        break;
                    }
                }
                if !crashed {
                    break;
                }
                recovery_crash += 1;
            }
        }
    }
}

#[test]
fn a_copy_over_is_not_finished_over_a_file_that_is_not_the_one_it_was_writing() {
    let case = first();
    let files = interrupted(&case, 100, None);
    // The key names another song now: the media database was rebuilt and its numbers were given
    // out again.
    let other = rewrites().remove(1).original;
    files.put(TRACK, &other);

    assert_eq!(vec![Outcome::Stuck], recover_all(&files, false));

    assert_eq!(other, files.track_bytes(TRACK));
    // What the interrupted file can be repaired from stays, for the listener to decide.
    let kept = files.store_names();
    assert!(
        kept.is_superset(&names(&["w1.staged", "w1.backup"])),
        "{kept:?}"
    );
}

#[test]
fn a_torn_copy_with_stale_bytes_in_its_new_tail_is_still_finished() {
    let case = first();
    let files = interrupted(&case, 100, None);
    // A file system that grew the file before the power went left whatever lay in the new
    // blocks: bytes that are neither the new copy's nor the original's, past the original's end.
    let torn = files.track_bytes(TRACK);
    let grown = expected(&case).len();
    assert!(grown > case.original.len());
    let mut stale = torn;
    stale.resize(case.original.len(), 0);
    stale.resize(grown, 0x5A);
    files.put(TRACK, &stale);

    assert_eq!(vec![Outcome::Completed], recover_all(&files, false));

    assert_eq!(expected(&case), files.track_bytes(TRACK));
}

/// The operation count at which REPLACE_PREPARED is on storage, found by replaying the save.
fn operations_until_prepared(case: &Case, atomic: bool) -> i32 {
    let mut n = 1;
    loop {
        let files = set_up(case, FaultFiles::new());
        files.set_crash_at(n);
        let _ = catch_power_loss(|| write(&files, atomic, &files.track(TRACK), case, None));
        files.power_loss(0);
        if Journal::new(&files.directory)
            .open()
            .unwrap()
            .iter()
            .any(|r| r.state == JournalState::ReplacePrepared)
        {
            return n;
        }
        n += 1;
    }
}

#[test]
fn a_file_changed_by_another_app_before_the_replace_is_left_alone() {
    for atomic in [false, true] {
        let case = first();
        let files = set_up(&case, FaultFiles::new());
        // Stop right after REPLACE_PREPARED is journaled: the track is still untouched.
        files.set_crash_at(operations_until_prepared(&case, atomic));
        let _ = catch_power_loss(|| write(&files, atomic, &files.track(TRACK), &case, None));
        files.power_loss(0);
        // Another app changes the file's last byte.
        let t = files.track(TRACK);
        t.write_at(
            case.original.len() as u64 - 1,
            &[case.original.last().unwrap().wrapping_add(1)],
        )
        .unwrap();
        t.force().unwrap();
        let changed = files.track_bytes(TRACK);
        assert_eq!(
            vec![Outcome::Foreign],
            recover_all(&files, atomic),
            "atomic={atomic}"
        );
        assert_eq!(changed, files.track_bytes(TRACK));
        assert_eq!(BTreeSet::new(), files.store_names(), "atomic={atomic}");
    }
}

/// Renames, then fails to open what it renamed.
struct OpenFails(FaultReplacer);

impl AtomicReplacer for OpenFails {
    fn replace(&self, key: &str, staged_name: &str) -> io::Result<Box<dyn TargetFile>> {
        drop(self.0.replace(key, staged_name)?);
        Err(io::Error::other("the replaced file could not be opened"))
    }
}

#[test]
fn a_replace_whose_result_cannot_be_opened_is_finished_by_recovery() {
    let case = first();
    let files = set_up(&case, FaultFiles::new());
    let open_fails = OpenFails(files.replacer());
    let result = DurableWriter::new(&files.directory, || "w1".to_string(), Some(&open_fails))
        .write(TRACK, &files.track(TRACK), &case.edits, None, None);
    assert_eq!(WriteResult::RecoveryPending("w1".to_string()), result);
    assert_eq!(vec![Outcome::Completed], recover_all(&files, true));
    assert_eq!(expected(&case), files.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), files.store_names());
}

#[test]
fn a_copy_over_whose_replacing_record_cannot_be_written_is_finished_by_recovery() {
    let case = first();
    let files = set_up(&case, FaultFiles::new());
    // A store where a journal takes its first record but refuses every later one.
    let no_second_record = HookedDirectory::new(&files.directory).on_open(|d, name| {
        let Some(file) = d.open(name)? else {
            return Ok(None);
        };
        if !name.ends_with(".journal") {
            return Ok(Some(file));
        }
        Ok(Some(Box::new(HookedFile::boxed(file).on_write(
            |_, _, _| Err(io::Error::other("the journal could not be written")),
        ))))
    });
    let result = DurableWriter::new(&no_second_record, || "w1".to_string(), None).write(
        TRACK,
        &files.track(TRACK),
        &case.edits,
        None,
        None,
    );
    assert_eq!(WriteResult::RecoveryPending("w1".to_string()), result);
    assert_eq!(case.original, files.track_bytes(TRACK));
    assert_eq!(vec![Outcome::Completed], recover_all(&files, false));
    assert_eq!(expected(&case), files.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), files.store_names());
}

#[test]
fn power_loss_anywhere_during_a_copy_over_leaves_the_original_or_the_edit() {
    for case in rewrites() {
        everywhere(&case, false, false);
    }
}

#[test]
fn power_loss_anywhere_during_an_atomic_replace_leaves_the_original_or_the_edit() {
    for case in rewrites() {
        everywhere(&case, true, false);
    }
}

#[test]
fn a_process_killed_anywhere_in_a_copy_over_and_then_a_power_loss_leaves_the_original_or_the_edit()
{
    for case in rewrites() {
        after_process_death(&case, false, false);
    }
}

#[test]
fn a_process_killed_anywhere_in_an_atomic_replace_and_then_a_power_loss_leaves_the_original_or_the_edit(
) {
    for case in rewrites() {
        after_process_death(&case, true, false);
    }
}
