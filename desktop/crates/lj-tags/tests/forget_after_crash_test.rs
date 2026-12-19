// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Not a Kotlin port: what the desktop's Settings asks of an interrupted save before it offers to
// forget it. Power is lost (or the process killed) at every operation of a save, in place and
// rewrite, and of a save that rolls itself back. Then, whichever button the user presses:
//   - `condition` says Whole only of a track that is byte for byte its original or the edit;
//   - Forget of a track that may be torn first writes a whole copy of the song from what the save
//     kept (`keep_whole_copy`), so the user ends with a whole track or a whole copy, never only a
//     torn file;
//   - Finish leaves the track whole.

#[path = "write_e_support/mod.rs"]
mod support;

use std::collections::BTreeMap;

use lj_tags::write::{
    AtomicReplacer, DurableWriter, JournalState, KeptCopy, Outcome, TagRecovery, TrackCondition,
    WriteResult,
};
use support::crash_harness::{ids, left_for_forget, recover_all, TRACK};
use support::wrappers::FlippingFile;
use support::write_fixtures::{self, Case};
use support::{catch_power_loss, FaultFiles};

const COPY: &str = "copy";

fn save(case: &Case, crash_at: i32, atomic: bool, flip: bool) -> (FaultFiles, Option<WriteResult>) {
    let files = FaultFiles::new();
    files.put(TRACK, &case.original);
    let replacer = files.replacer();
    let writer = DurableWriter::new(
        &files.directory,
        ids(),
        atomic.then_some(&replacer as &dyn AtomicReplacer),
    );
    files.set_crash_at(crash_at);
    let result = catch_power_loss(|| {
        if flip {
            let target = FlippingFile::new(files.track(TRACK));
            writer.write(TRACK, &target, &case.edits, None, None)
        } else {
            writer.write(TRACK, &files.track(TRACK), &case.edits, None, None)
        }
    });
    drop(writer);
    files.set_crash_at(0);
    (files, result)
}

/// The checks on what one crash left. `seen` counts (state, condition) pairs.
fn check(
    files: &FaultFiles,
    original: &[u8],
    edited: &[u8],
    atomic: bool,
    place: &str,
    seen: &mut BTreeMap<String, u32>,
) {
    files.set_crash_at(0);
    let whole = |bytes: &[u8]| bytes == original || bytes == edited;

    // Forget, on a copy of the files.
    let forget = files.copy();
    forget.set_crash_at(0);
    {
        let replacer = forget.replacer();
        let recovery = TagRecovery::new(
            &forget.directory,
            atomic.then_some(&replacer as &dyn AtomicReplacer),
        );
        let mut kept = None;
        for record in recovery.pending().expect("pending") {
            let track = forget.track(TRACK);
            let condition = recovery.condition(&record, Some(&track));
            *seen
                .entry(format!("{:?} {condition:?}", record.state))
                .or_default() += 1;
            // Called whole exactly when it is.
            assert_eq!(
                condition == TrackCondition::Whole,
                whole(&forget.track_bytes(TRACK)),
                "{place}: {:?} called {condition:?}",
                record.state
            );
            if condition != TrackCondition::Whole {
                if !whole(&forget.track_bytes(TRACK)) {
                    *seen.entry(format!("{:?} torn", record.state)).or_default() += 1;
                }
                forget.put(COPY, &[]);
                let copy = forget.track(COPY);
                let made = recovery
                    .keep_whole_copy(&record, Some(&track), &copy)
                    .expect("copy");
                let bytes = forget.track_bytes(COPY);
                match made {
                    Some(KeptCopy::Original) => assert_eq!(bytes, original, "{place}"),
                    Some(KeptCopy::Edited) => assert_eq!(bytes, edited, "{place}"),
                    None => panic!(
                        "{place}: {:?} may be torn and the store holds no whole copy",
                        record.state
                    ),
                }
                kept = Some(bytes);
            }
            recovery.abandon(&record);
        }
        recovery.sweep();
        assert!(recovery.pending().unwrap().is_empty(), "{place}");
        assert!(
            forget.store_names().is_empty(),
            "{place}: {:?}",
            forget.store_names()
        );
        let track = forget.track_bytes(TRACK);
        assert!(
            whole(&track) || kept.as_deref().is_some_and(whole),
            "{place}: after Forget the user holds no whole copy of the song"
        );
    }

    // Finish, on another copy.
    let finish = files.copy();
    finish.set_crash_at(0);
    // A write storage did not keep as written, before the writer read it back, is left for the
    // user to decide on (only a save through the flipping file, whose edit is the original).
    if recover_all(&finish, atomic) == [Outcome::Stuck] && original == edited {
        left_for_forget(&finish, original, place);
        return;
    }
    assert!(
        whole(&finish.track_bytes(TRACK)),
        "{place}: Finish left a torn track"
    );
}

/// One way the unforced changes survive a power loss.
type Loss = Box<dyn Fn(&FaultFiles)>;

fn every_crash(cases: Vec<Case>, atomic: bool, flip: bool) -> BTreeMap<String, u32> {
    support::power_loss::install_hook();
    let mut seen = BTreeMap::new();
    for case in &cases {
        let original = case.original.clone();
        let edited = if flip {
            original.clone()
        } else {
            write_fixtures::expected(case)
        };
        let mut crash_at = 1;
        loop {
            let (probe, finished) = save(case, crash_at, atomic, flip);
            if finished.is_some() {
                break;
            }
            // The process killed: every write so far stays visible.
            let killed = probe.copy();
            killed.process_death();
            check(
                &killed,
                &original,
                &edited,
                atomic,
                &format!("{}: killed at {crash_at}", case.name),
                &mut seen,
            );
            // Power lost: nothing unforced, everything, and a few arbitrary subsets landed.
            let pending = probe.pending_bytes();
            let mut losses: Vec<(String, Loss)> = vec![
                (
                    "nothing landed".into(),
                    Box::new(|f: &FaultFiles| f.power_loss_select(|_, _| false)),
                ),
                (
                    "half landed".into(),
                    Box::new(move |f: &FaultFiles| f.power_loss(pending / 2)),
                ),
                (
                    "everything landed".into(),
                    Box::new(|f: &FaultFiles| f.power_loss(i64::MAX)),
                ),
            ];
            for seed in 0..4 {
                losses.push((
                    format!("subset {seed}"),
                    Box::new(move |f: &FaultFiles| f.power_loss_subset(seed)),
                ));
            }
            for (label, lose) in losses {
                let files = probe.copy();
                lose(&files);
                check(
                    &files,
                    &original,
                    &edited,
                    atomic,
                    &format!("{}: power lost at {crash_at}, {label}", case.name),
                    &mut seen,
                );
            }
            crash_at += 1;
        }
    }
    seen
}

fn saw(seen: &BTreeMap<String, u32>, state: JournalState, condition: TrackCondition) -> bool {
    seen.contains_key(&format!("{state:?} {condition:?}"))
}

#[test]
fn a_crash_anywhere_in_an_in_place_save_leaves_a_whole_track_or_a_whole_copy_on_forget() {
    let seen = every_crash(write_fixtures::in_place(), false, false);
    println!("{seen:#?}");
    // The patch was caught half-written, and caught whole on both sides of it.
    assert!(saw(
        &seen,
        JournalState::PatchPrepared,
        TrackCondition::MayBeTorn
    ));
    assert!(saw(
        &seen,
        JournalState::PatchPrepared,
        TrackCondition::Whole
    ));
}

#[test]
fn a_crash_anywhere_in_a_save_that_rolls_itself_back_leaves_a_whole_track_or_a_whole_copy() {
    let seen = every_crash(write_fixtures::in_place(), false, true);
    println!("{seen:#?}");
    assert!(saw(
        &seen,
        JournalState::RollingBack,
        TrackCondition::MayBeTorn
    ));
}

#[test]
fn a_crash_anywhere_in_a_copy_over_rewrite_leaves_a_whole_track_or_a_whole_copy_on_forget() {
    let seen = every_crash(write_fixtures::rewrites(), false, false);
    println!("{seen:#?}");
    assert!(saw(
        &seen,
        JournalState::Replacing,
        TrackCondition::MayBeTorn
    ));
    assert!(saw(
        &seen,
        JournalState::ReplacePrepared,
        TrackCondition::Whole
    ));
}

#[test]
fn a_crash_anywhere_in_an_atomic_rewrite_leaves_a_whole_track_or_a_whole_copy_on_forget() {
    let seen = every_crash(write_fixtures::rewrites(), true, false);
    println!("{seen:#?}");
    assert!(saw(
        &seen,
        JournalState::ReplacePrepared,
        TrackCondition::Whole
    ));
}

#[test]
fn a_track_that_cannot_be_read_is_never_called_whole() {
    let files = FaultFiles::new();
    let case = &write_fixtures::in_place()[0];
    files.put(TRACK, &case.original);
    let recovery = TagRecovery::new(&files.directory, None);
    for state in [
        JournalState::PatchPrepared,
        JournalState::RollingBack,
        JournalState::Replacing,
    ] {
        let record = lj_tags::write::JournalRecord::new("w1", TRACK, state, 10, 10);
        assert_eq!(
            recovery.condition(&record, None),
            TrackCondition::MayBeTorn,
            "{state:?}"
        );
        // Nothing saved to judge by: not whole either.
        assert_eq!(
            recovery.condition(&record, Some(&files.track(TRACK))),
            TrackCondition::MayBeTorn,
            "{state:?}"
        );
    }
}
