// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest write/DurableWriterPatchTest.kt

#[path = "write_e_support/mod.rs"]
mod support;

use std::cell::Cell;
use std::collections::BTreeSet;

use lj_tags::tag_model::{TagEdits, TagRefusal};
use lj_tags::write::{
    DurableWriter, Journal, JournalState, KeptCopy, Outcome, TagRecovery, TargetFile,
    TrackCondition, WriteResult,
};
use lj_tags::write_plan::WritePlan;
use support::crash_harness::{
    after_process_death, after_process_death_finishing, everywhere, everywhere_finishing,
    finish_all, recover_all,
};
use support::wrappers::{FlippingFile, HookedDirectory};
use support::write_fixtures::{expected, in_place, plan, Case};
use support::{catch_power_loss, FaultFiles, TRACK};

fn set_up(case: &Case, files: FaultFiles) -> FaultFiles {
    files.put(TRACK, &case.original);
    files
}

fn writer(files: &FaultFiles) -> DurableWriter<'_> {
    DurableWriter::new(&files.directory, || "w1".to_string(), None)
}

fn first() -> Case {
    in_place().remove(0)
}

fn patch_writes(case: &Case) -> usize {
    match plan(case) {
        WritePlan::InPlacePatch(p) => p.writes().len(),
        other => panic!("{}: {other:?}", case.name),
    }
}

#[test]
fn every_in_place_case_saves_the_edit_and_leaves_nothing_behind() {
    for case in in_place() {
        let new_length = match plan(&case) {
            WritePlan::InPlacePatch(p) => p.new_length(),
            other => panic!("{}: {other:?}", case.name),
        };
        let files = set_up(&case, FaultFiles::new());
        let result = writer(&files).write(TRACK, &files.track(TRACK), &case.edits, None, None);
        assert_eq!(
            WriteResult::Saved {
                new_length,
                rewritten: false
            },
            result,
            "{}",
            case.name
        );
        assert_eq!(expected(&case), files.track_bytes(TRACK), "{}", case.name);
        assert_eq!(BTreeSet::new(), files.store_names(), "{}", case.name);
    }
}

#[test]
fn an_in_place_save_syncs_the_store_three_times() {
    let case = first();
    let files = set_up(&case, FaultFiles::new());
    let syncs = Cell::new(0);
    let counting = HookedDirectory::new(&files.directory).on_sync(|d| {
        syncs.set(syncs.get() + 1);
        d.sync()
    });
    let result = DurableWriter::new(&counting, || "w1".to_string(), None).write(
        TRACK,
        &files.track(TRACK),
        &case.edits,
        None,
        None,
    );
    assert!(matches!(result, WriteResult::Saved { .. }), "{result:?}");
    // Two before the track is touched (the saved bytes, then the record), and one to close: DONE is
    // already durable, so the save's files and its journal go under a single sync.
    assert_eq!(3, syncs.get());
    assert_eq!(BTreeSet::new(), files.store_names());
}

#[test]
fn a_save_that_changes_nothing_writes_nothing() {
    let case = first();
    let files = set_up(&case, FaultFiles::new());
    let edits = TagEdits {
        title: Some("Old".to_string()),
        ..TagEdits::default()
    };
    assert_eq!(
        WriteResult::NoChange,
        writer(&files).write(TRACK, &files.track(TRACK), &edits, None, None)
    );
    assert_eq!(0, files.operations());
}

#[test]
fn an_unsupported_file_is_left_as_it_is() {
    let files = FaultFiles::new();
    files.put(TRACK, &[7; 100]);
    let edits = TagEdits {
        title: Some("x".to_string()),
        ..TagEdits::default()
    };
    assert_eq!(
        WriteResult::Refused(TagRefusal::UnsupportedFormat),
        writer(&files).write(TRACK, &files.track(TRACK), &edits, None, None)
    );
    assert_eq!(0, files.operations());
}

#[test]
fn no_room_in_the_store_touches_nothing() {
    let case = first();
    let files = set_up(&case, FaultFiles::with_capacity(100));
    assert_eq!(
        WriteResult::NotEnoughSpace,
        writer(&files).write(TRACK, &files.track(TRACK), &case.edits, None, None)
    );
    assert_eq!(case.original, files.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), files.store_names());
}

#[test]
fn a_store_that_fills_during_the_save_touches_nothing() {
    let case = first();
    let store = FaultFiles::with_capacity(10);
    store.set_reported_free(Some(i64::MAX));
    let files = set_up(&case, store);
    assert_eq!(
        WriteResult::NotEnoughSpace,
        writer(&files).write(TRACK, &files.track(TRACK), &case.edits, None, None)
    );
    assert_eq!(case.original, files.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), files.store_names());
}

#[test]
fn no_room_on_the_volume_for_a_growing_patch_touches_nothing() {
    let case = in_place()
        .into_iter()
        .find(|c| c.name == "m4a whose last moov grows")
        .unwrap();
    let new_length = match plan(&case) {
        WritePlan::InPlacePatch(p) => p.new_length(),
        other => panic!("{other:?}"),
    };
    assert!(new_length > case.original.len() as i64);
    let files = set_up(&case, FaultFiles::new());
    assert_eq!(
        WriteResult::NotEnoughSpace,
        writer(&files).write(TRACK, &files.track(TRACK), &case.edits, Some(0), None)
    );
    assert_eq!(case.original, files.track_bytes(TRACK));
}

#[test]
fn a_write_that_does_not_read_back_is_rolled_back() {
    let case = first();
    let files = set_up(&case, FaultFiles::new());
    let flipping = FlippingFile::new(files.track(TRACK));
    let result = writer(&files).write(TRACK, &flipping, &case.edits, None, None);
    assert!(matches!(result, WriteResult::Failed { .. }), "{result:?}");
    assert_eq!(case.original, files.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), files.store_names());
}

/// A save that loses power at its first track write, then everything lands.
fn interrupted(case: &Case, path: Option<&str>) -> FaultFiles {
    let files = set_up(case, FaultFiles::new());
    files.set_crash_at_track_write(1);
    let _ = catch_power_loss(|| {
        writer(&files).write(TRACK, &files.track(TRACK), &case.edits, None, path)
    });
    files.power_loss(i64::MAX);
    files
}

#[test]
fn a_file_with_an_open_record_is_not_edited_again_until_recovered() {
    let case = first();
    let files = interrupted(&case, None);
    let result = writer(&files).write(TRACK, &files.track(TRACK), &case.edits, None, None);
    assert!(
        matches!(result, WriteResult::RecoveryPending(_)),
        "{result:?}"
    );
}

#[test]
fn an_interrupted_save_records_where_the_file_was() {
    let case = first();
    let files = interrupted(&case, Some("/Music/Song.mp3"));
    let open = Journal::new(&files.directory).open().unwrap();
    assert_eq!(1, open.len());
    assert_eq!(Some("/Music/Song.mp3".to_string()), open[0].path);
}

#[test]
fn recovery_rolls_back_an_interrupted_patch() {
    let case = first();
    let files = interrupted(&case, None);
    assert_eq!(vec![Outcome::RolledBack], recover_all(&files, false));
    assert_eq!(case.original, files.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), files.store_names());
}

#[test]
fn recovery_leaves_a_file_someone_else_changed() {
    let case = first();
    let files = interrupted(&case, None);
    // Another tagger rewrites the last byte of the file (audio, outside every range we wrote).
    let last = case.original.len() as u64 - 1;
    let t = files.track(TRACK);
    t.write_at(last, &[case.original.last().unwrap().wrapping_add(1)])
        .unwrap();
    t.force().unwrap();
    let changed = files.track_bytes(TRACK);
    assert_eq!(vec![Outcome::Foreign], recover_all(&files, false));
    assert_eq!(changed, files.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), files.store_names());
}

/// The patch fails its read-back and is forced; power is lost at the roll-back's first write.
fn cut_in_own_roll_back(case: &Case) -> FaultFiles {
    let files = set_up(case, FaultFiles::new());
    files.set_crash_at_track_write(patch_writes(case) as i32 + 1);
    let _ = catch_power_loss(|| {
        writer(&files).write(
            TRACK,
            &FlippingFile::new(files.track(TRACK)),
            &case.edits,
            None,
            None,
        )
    });
    files.power_loss_select(|_, _| false);
    files
}

#[test]
fn power_loss_during_the_writers_own_roll_back_is_finished_by_recovery() {
    let case = first();
    let files = cut_in_own_roll_back(&case);
    assert_ne!(
        case.original,
        files.track_bytes(TRACK),
        "the flipped patch is on storage"
    );
    assert_eq!(vec![Outcome::RolledBack], recover_all(&files, false));
    assert_eq!(case.original, files.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), files.store_names());
}

/// Another app's change to the track.
type Change = Box<dyn Fn(&dyn TargetFile)>;

#[test]
fn recovery_leaves_a_rolling_back_file_someone_else_changed_since() {
    let case = first();
    let head = case.original[0].wrapping_add(1);
    let changes: Vec<(&str, Change)> = vec![
        // Another tagger rewrote the file with a different layout: here, one byte longer.
        (
            "a different length",
            Box::new(|t: &dyn TargetFile| t.write_at(t.len(), &[1]).unwrap()),
        ),
        // Byte 0 of the ID3 header lies in the head window, outside every range we wrote.
        (
            "a head byte outside our ranges",
            Box::new(move |t: &dyn TargetFile| t.write_at(0, &[head]).unwrap()),
        ),
    ];
    for (name, change) in changes {
        let files = cut_in_own_roll_back(&case);
        let open = Journal::new(&files.directory).open().unwrap();
        assert_eq!(1, open.len(), "{name}");
        assert_eq!(JournalState::RollingBack, open[0].state, "{name}");
        let t = files.track(TRACK);
        change(&t);
        t.force().unwrap();
        let found = files.track_bytes(TRACK);
        assert_eq!(vec![Outcome::Foreign], recover_all(&files, false), "{name}");
        assert_eq!(found, files.track_bytes(TRACK), "{name}");
        assert_eq!(BTreeSet::new(), files.store_names(), "{name}");
    }
}

#[test]
fn power_loss_anywhere_in_the_writers_own_roll_back_leaves_the_original() {
    for case in in_place() {
        everywhere(&case, false, true);
    }
}

#[test]
fn power_loss_anywhere_leaves_the_original_or_the_edit() {
    for case in in_place() {
        everywhere(&case, false, false);
    }
}

#[test]
fn a_process_killed_anywhere_and_then_a_power_loss_leaves_the_original_or_the_edit() {
    for case in in_place() {
        after_process_death(&case, false, false);
    }
}

#[test]
fn a_process_killed_anywhere_in_the_writers_own_roll_back_and_then_a_power_loss_leaves_the_original(
) {
    for case in in_place() {
        after_process_death(&case, false, true);
    }
}

/// The track after `interrupted`, with the patch's writes all landed: the save was cut after its
/// patch verified and before `Done` was journaled.
fn applied(case: &Case) -> FaultFiles {
    let files = interrupted(case, None);
    files.put(TRACK, &expected(case));
    files
}

fn settle_all(files: &FaultFiles) -> Vec<Outcome> {
    let recovery = TagRecovery::new(&files.directory, None);
    let outcomes = recovery
        .pending()
        .unwrap()
        .iter()
        .map(|r| recovery.settle(r, &files.track(TRACK)))
        .collect();
    recovery.sweep();
    outcomes
}

#[test]
fn settling_a_complete_patch_keeps_the_edit_the_library_shows() {
    for case in in_place() {
        let files = applied(&case);
        assert_eq!(
            vec![Outcome::Completed],
            settle_all(&files),
            "{}",
            case.name
        );
        assert_eq!(expected(&case), files.track_bytes(TRACK), "{}", case.name);
        assert_eq!(BTreeSet::new(), files.store_names(), "{}", case.name);
        // `recover`, the phone's recovery, still undoes it (the desktop's Finish now keeps it:
        // `finishing_a_complete_patch_keeps_the_edit`).
        let files = applied(&case);
        assert_eq!(vec![Outcome::RolledBack], recover_all(&files, false));
        assert_eq!(case.original, files.track_bytes(TRACK), "{}", case.name);
    }
}

#[test]
fn settling_an_untouched_track_closes_the_patch_as_rolled_back() {
    let case = first();
    let files = interrupted(&case, None);
    files.put(TRACK, &case.original);
    assert_eq!(vec![Outcome::RolledBack], settle_all(&files));
    assert_eq!(case.original, files.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), files.store_names());
}

#[test]
fn settling_a_patch_the_writer_was_rolling_back_rolls_it_back_even_when_complete() {
    // `RollingBack`: the writer found the edit wrong. Its bytes are not kept, whatever they are.
    let case = first();
    let files = applied(&case);
    let journal = Journal::new(&files.directory);
    let open = journal.open().unwrap();
    journal
        .append(&open[0].with_state(JournalState::RollingBack))
        .unwrap();
    assert_eq!(vec![Outcome::RolledBack], settle_all(&files));
    assert_eq!(case.original, files.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), files.store_names());
}

#[test]
fn settling_a_track_cut_mid_patch_rolls_it_back() {
    let case = first();
    let files = interrupted(&case, None);
    let WritePlan::InPlacePatch(p) = plan(&case) else {
        panic!("{}", case.name)
    };
    let w = &p.writes()[0];
    // Half of the first write landed.
    files.put(TRACK, &case.original);
    files
        .track(TRACK)
        .write_at(w.offset as u64, &w.bytes[..w.bytes.len() / 2])
        .unwrap();
    assert_eq!(vec![Outcome::RolledBack], settle_all(&files));
    assert_eq!(case.original, files.track_bytes(TRACK));
}

/// Another tagger rewrote the bytes of our first write, at the same size, after the crash.
fn rewritten_by_another_tagger(case: &Case, landed: usize) -> FaultFiles {
    let files = interrupted(case, None);
    let WritePlan::InPlacePatch(p) = plan(case) else {
        panic!("{}", case.name)
    };
    let w = &p.writes()[0];
    files.put(TRACK, &case.original);
    let t = files.track(TRACK);
    t.write_at(w.offset as u64, &w.bytes[..landed.min(w.bytes.len())])
        .unwrap();
    let start = w.offset as usize;
    let theirs: Vec<u8> = (0..w.bytes.len())
        .map(|i| {
            // Neither the original's byte nor ours.
            let (old, new) = (case.original[start + i], w.bytes[i]);
            (0..=255u8).find(|b| *b != old && *b != new).unwrap()
        })
        .collect();
    t.write_at(w.offset as u64, &theirs).unwrap();
    t.force().unwrap();
    files
}

#[test]
fn recovery_does_not_put_our_original_over_another_taggers_edit_in_our_ranges() {
    let case = first();
    for landed in [0, 1, usize::MAX] {
        let files = rewritten_by_another_tagger(&case, landed);
        let found = files.track_bytes(TRACK);
        // Left exactly as found, and so is the store, for the user to decide on.
        assert_eq!(vec![Outcome::Stuck], recover_all(&files, false), "{landed}");
        assert_eq!(found, files.track_bytes(TRACK), "{landed}");
        let recovery = TagRecovery::new(&files.directory, None);
        let open = recovery.pending().unwrap();
        assert_eq!(1, open.len(), "{landed}");
        assert_eq!(
            TrackCondition::MayBeTorn,
            recovery.condition(&open[0], Some(&files.track(TRACK)))
        );
        // A save waits for it too.
        assert_eq!(vec![Outcome::Stuck], settle_all(&files), "{landed}");
        assert_eq!(found, files.track_bytes(TRACK), "{landed}");
        // Forget keeps the original beside the track first; the track keeps their edit.
        files.put("copy", &[]);
        let kept = recovery
            .keep_whole_copy(&open[0], Some(&files.track(TRACK)), &files.track("copy"))
            .unwrap();
        assert_eq!(Some(KeptCopy::Original), kept, "{landed}");
        assert_eq!(case.original, files.track_bytes("copy"), "{landed}");
        recovery.abandon(&open[0]);
        recovery.sweep();
        assert_eq!(found, files.track_bytes(TRACK), "{landed}");
        assert_eq!(BTreeSet::new(), files.store_names(), "{landed}");
    }
}

#[test]
fn finishing_a_complete_patch_keeps_the_edit() {
    // Cut after every write landed and before `Done`: Finish now keeps the user's edit.
    for case in in_place() {
        let files = applied(&case);
        assert_eq!(
            vec![Outcome::Completed],
            finish_all(&files, false),
            "{}",
            case.name
        );
        assert_eq!(expected(&case), files.track_bytes(TRACK), "{}", case.name);
        assert_eq!(BTreeSet::new(), files.store_names(), "{}", case.name);
        assert!(Journal::new(&files.directory).open().unwrap().is_empty());
    }
}

#[test]
fn finishing_an_untouched_track_closes_the_patch_as_rolled_back() {
    let case = first();
    let files = interrupted(&case, None);
    files.put(TRACK, &case.original);
    assert_eq!(vec![Outcome::RolledBack], finish_all(&files, false));
    assert_eq!(case.original, files.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), files.store_names());
}

#[test]
fn finishing_a_track_cut_mid_patch_rolls_it_back_as_recovery_does() {
    let mut tried = 0;
    for case in in_place() {
        let WritePlan::InPlacePatch(p) = plan(&case) else {
            panic!("{}", case.name)
        };
        let writes = p.writes();
        // Every write but the last half landed, at the planned length: not the complete patch.
        let last = writes.last().unwrap();
        let mut torn = expected(&case);
        let start = last.offset as usize + last.bytes.len() / 2;
        let end = last.offset as usize + last.bytes.len();
        // Below the original's end its bytes, past it (where the file grows) zero.
        let kept = end.min(case.original.len());
        if start < kept {
            torn[start..kept].copy_from_slice(&case.original[start..kept]);
        }
        let grown = start.max(case.original.len());
        let grown_end = end.min(torn.len());
        if grown < grown_end {
            torn[grown..grown_end].fill(0);
        }
        if torn == expected(&case) {
            continue; // The second half writes what was there: nothing is torn.
        }
        let files = interrupted(&case, None);
        files.put(TRACK, &torn);
        let by_recovery = files.copy();
        let finished = finish_all(&files, false);
        assert_eq!(recover_all(&by_recovery, false), finished, "{}", case.name);
        assert_eq!(vec![Outcome::RolledBack], finished, "{}", case.name);
        assert_eq!(case.original, files.track_bytes(TRACK), "{}", case.name);
        assert_eq!(BTreeSet::new(), files.store_names(), "{}", case.name);
        tried += 1;
    }
    assert!(tried > 0, "no case was cut");
}

#[test]
fn finishing_a_patch_the_writer_was_rolling_back_rolls_it_back_even_when_complete() {
    let case = first();
    let files = applied(&case);
    let journal = Journal::new(&files.directory);
    let open = journal.open().unwrap();
    journal
        .append(&open[0].with_state(JournalState::RollingBack))
        .unwrap();
    assert_eq!(vec![Outcome::RolledBack], finish_all(&files, false));
    assert_eq!(case.original, files.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), files.store_names());
}

#[test]
fn finishing_a_complete_patch_another_tagger_changed_in_our_ranges_leaves_it_as_found() {
    for case in in_place() {
        let WritePlan::InPlacePatch(p) = plan(&case) else {
            panic!("{}", case.name)
        };
        let w = &p.writes()[0];
        let files = applied(&case);
        // One byte of our first write, after it landed, is neither ours nor the original's.
        let i = w.bytes.len() / 2;
        let at = w.offset as usize + i;
        let old = case.original.get(at).copied().unwrap_or(0);
        let theirs = (0..=255u8).find(|b| *b != old && *b != w.bytes[i]).unwrap();
        let t = files.track(TRACK);
        t.write_at(at as u64, &[theirs]).unwrap();
        t.force().unwrap();
        let found = files.track_bytes(TRACK);
        assert_ne!(expected(&case), found, "{}", case.name);
        // Not taken for our edit: Finish goes as recovery does, which leaves it for the user.
        assert_eq!(
            vec![Outcome::Stuck],
            finish_all(&files, false),
            "{}",
            case.name
        );
        assert_eq!(found, files.track_bytes(TRACK), "{}", case.name);
        assert_eq!(
            1,
            Journal::new(&files.directory).open().unwrap().len(),
            "{}",
            case.name
        );
    }
}

#[test]
fn finishing_a_complete_patch_another_tagger_changed_outside_our_ranges_leaves_it_as_found() {
    let case = first();
    let files = applied(&case);
    let head = expected(&case)[0].wrapping_add(1);
    let t = files.track(TRACK);
    t.write_at(0, &[head]).unwrap();
    t.force().unwrap();
    let found = files.track_bytes(TRACK);
    assert_eq!(vec![Outcome::Foreign], finish_all(&files, false));
    assert_eq!(found, files.track_bytes(TRACK));
    assert_eq!(BTreeSet::new(), files.store_names());
}

#[test]
fn power_loss_anywhere_and_finish_now_leave_the_original_or_the_edit() {
    for case in in_place() {
        everywhere_finishing(&case, false, false);
        everywhere_finishing(&case, false, true);
    }
}

#[test]
fn a_process_killed_anywhere_and_finish_now_leave_the_original_or_the_edit() {
    for case in in_place() {
        after_process_death_finishing(&case, false, false);
        after_process_death_finishing(&case, false, true);
    }
}
