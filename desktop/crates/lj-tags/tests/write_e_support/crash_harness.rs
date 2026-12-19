// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: CrashHarness.kt
//
// Power lost at every operation of a save (with nothing, a byte-count prefix, or an arbitrary
// subset of the unforced changes surviving) and then lost again at every operation of the recovery
// that follows. Whatever happens, the track must end as the original or the verified edit, byte
// for byte, and the store must end empty.

use std::collections::BTreeSet;

use lj_tags::write::{AtomicReplacer, DurableWriter, KeptCopy, Outcome, TagRecovery, WriteResult};

use super::fault_files::FaultFiles;
use super::power_loss::catch_power_loss;
use super::wrappers::FlippingFile;
use super::write_fixtures::{self, Case};

pub const TRACK: &str = "track";

/// Seeds of `power_loss_subset` tried at every crash point.
const SUBSET_SEEDS: i64 = 16;

/// One way the unforced changes can survive a power loss.
struct Survival {
    label: String,
    apply: Box<dyn Fn(&FaultFiles)>,
}

fn survival(label: String, apply: impl Fn(&FaultFiles) + 'static) -> Survival {
    Survival {
        label,
        apply: Box::new(apply),
    }
}

/// Write ids `w1`, `w2`, …
pub fn ids() -> impl FnMut() -> String {
    let mut n = 0;
    move || {
        n += 1;
        format!("w{n}")
    }
}

/// One save with power lost at operation `crash_at`; the files are left as the crash left them.
/// With `flip` the save writes through a [`FlippingFile`], so it always ends in its own roll-back.
fn save(case: &Case, crash_at: i32, atomic: bool, flip: bool) -> (FaultFiles, Option<WriteResult>) {
    let files = FaultFiles::new();
    files.put(TRACK, &case.original);
    let replacer = files.replacer();
    let writer = DurableWriter::new(
        &files.directory,
        ids(),
        if atomic {
            Some(&replacer as &dyn AtomicReplacer)
        } else {
            None
        },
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
    (files, result)
}

pub fn recover_all(files: &FaultFiles, atomic: bool) -> Vec<Outcome> {
    recover_or_finish_all(files, atomic, false)
}

/// [`recover_all`] the way the desktop's "Finish now" does it (`TagRecovery::finish`).
pub fn finish_all(files: &FaultFiles, atomic: bool) -> Vec<Outcome> {
    recover_or_finish_all(files, atomic, true)
}

fn recover_or_finish_all(files: &FaultFiles, atomic: bool, finish: bool) -> Vec<Outcome> {
    let replacer = files.replacer();
    let recovery = TagRecovery::new(
        &files.directory,
        if atomic {
            Some(&replacer as &dyn AtomicReplacer)
        } else {
            None
        },
    );
    let outcomes = recovery
        .pending()
        .expect("pending")
        .iter()
        .map(|r| {
            if finish {
                recovery.finish(r, &files.track(&r.target))
            } else {
                recovery.recover(r, &files.track(&r.target))
            }
        })
        .collect();
    recovery.sweep();
    outcomes
}

fn samples(pending: i64) -> BTreeSet<i64> {
    if pending <= 64 {
        (0..=pending).collect()
    } else {
        [0, 1, pending / 2, pending - 1, pending]
            .into_iter()
            .collect()
    }
}

/// Every storage state a crash can leave: nothing unforced landed (not `power_loss(0)`, which
/// lands a leading length change), byte-count prefixes, and seeded arbitrary subsets.
fn survivals(pending: i64) -> Vec<Survival> {
    let mut out = vec![survival("nothing landed".into(), |f| {
        f.power_loss_select(|_, _| false)
    })];
    for keep in samples(pending) {
        out.push(survival(format!("keep {keep}"), move |f| {
            f.power_loss(keep)
        }));
    }
    for seed in 0..SUBSET_SEEDS {
        out.push(survival(format!("subset {seed}"), move |f| {
            f.power_loss_subset(seed)
        }));
    }
    out
}

/// The second power loss, during recovery: nothing, `power_loss(0)`, everything, and one seeded
/// subset that differs per scenario.
fn losses_during_recovery(seed: i64) -> Vec<Survival> {
    vec![
        survival("nothing landed".into(), |f| {
            f.power_loss_select(|_, _| false)
        }),
        survival("keep 0".into(), |f| f.power_loss(0)),
        survival("everything landed".into(), |f| f.power_loss(i64::MAX)),
        survival(format!("subset {seed}"), move |f| f.power_loss_subset(seed)),
    ]
}

/// Runs `case` with power lost everywhere. With `flip` every save's patch fails its read-back,
/// so the save rolls itself back: then the only whole outcome is the original.
pub fn everywhere(case: &Case, atomic: bool, flip: bool) {
    everywhere_with(case, atomic, flip, false)
}

/// [`everywhere`], recovered the way "Finish now" does it.
pub fn everywhere_finishing(case: &Case, atomic: bool, flip: bool) {
    everywhere_with(case, atomic, flip, true)
}

fn everywhere_with(case: &Case, atomic: bool, flip: bool, finish: bool) {
    let recover_all =
        |files: &FaultFiles, atomic: bool| recover_or_finish_all(files, atomic, finish);
    let edited = if flip {
        case.original.clone()
    } else {
        write_fixtures::expected(case)
    };
    let mut crash_at = 1;
    loop {
        let (probe, finished) = save(case, crash_at, atomic, flip);
        if let Some(finished) = finished {
            if flip {
                assert!(
                    matches!(finished, WriteResult::Failed { .. }),
                    "{}: {finished:?}",
                    case.name
                );
            } else {
                assert!(
                    matches!(finished, WriteResult::Saved { .. }),
                    "{}: {finished:?}",
                    case.name
                );
            }
            assert_whole(
                &probe,
                &case.original,
                &edited,
                &format!("{}, no crash", case.name),
            );
            return;
        }
        for (index, survival) in survivals(probe.pending_bytes()).iter().enumerate() {
            let mut recovery_crash = 1;
            loop {
                let place = format!(
                    "{}: crash {crash_at}, {}, recovery crash {recovery_crash}",
                    case.name, survival.label
                );
                let seed = (i64::from(crash_at) * 1_000 + index as i64) * 1_000
                    + i64::from(recovery_crash);
                let mut crashed = false;
                for again in losses_during_recovery(seed) {
                    let files = probe.copy();
                    (survival.apply)(&files);
                    let found = files.track_bytes(TRACK);
                    files.set_crash_at(recovery_crash);
                    let first = catch_power_loss(|| recover_all(&files, atomic));
                    crashed = first.is_none();
                    let label = if crashed {
                        format!("{place}, {}", again.label)
                    } else {
                        place.clone()
                    };
                    let outcomes = match first {
                        Some(o) => o,
                        None => {
                            (again.apply)(&files);
                            recover_all(&files, atomic)
                        }
                    };
                    if flip && outcomes == [Outcome::Stuck] {
                        assert_eq!(found, files.track_bytes(TRACK), "{label}: written over");
                        left_for_forget(&files, &case.original, &label);
                    } else {
                        assert_recovered(&outcomes, &label);
                        assert_whole(&files, &case.original, &edited, &label);
                    }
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
        crash_at += 1;
    }
}

/// The process is killed at every operation of a save, so its unforced writes stay visible. The
/// recovery that follows is itself cut by a power loss at every operation, and when it finishes,
/// power is lost after it. After each power loss, every state from `survivals` is tried.
pub fn after_process_death(case: &Case, atomic: bool, flip: bool) {
    after_process_death_with(case, atomic, flip, false)
}

/// [`after_process_death`], recovered the way "Finish now" does it.
pub fn after_process_death_finishing(case: &Case, atomic: bool, flip: bool) {
    after_process_death_with(case, atomic, flip, true)
}

fn after_process_death_with(case: &Case, atomic: bool, flip: bool, finish: bool) {
    let recover_all =
        |files: &FaultFiles, atomic: bool| recover_or_finish_all(files, atomic, finish);
    let edited = if flip {
        case.original.clone()
    } else {
        write_fixtures::expected(case)
    };
    let mut crash_at = 1;
    loop {
        let (base, finished) = save(case, crash_at, atomic, flip);
        if finished.is_some() {
            return;
        }
        base.process_death();
        let mut recovery_crash = 1;
        loop {
            let probe = base.copy();
            probe.set_crash_at(recovery_crash);
            let cut = catch_power_loss(|| recover_all(&probe, atomic)).is_none();
            for survival in survivals(probe.pending_bytes()) {
                let files = base.copy();
                files.set_crash_at(recovery_crash);
                let first = catch_power_loss(|| recover_all(&files, atomic));
                let place = format!(
                    "{}: killed at {crash_at}, {}, then {}",
                    case.name,
                    if first.is_none() {
                        format!("recovery cut at {recovery_crash}")
                    } else {
                        "recovered".to_string()
                    },
                    survival.label
                );
                (survival.apply)(&files);
                let outcomes = match first {
                    Some(o) => o,
                    None => recover_all(&files, atomic),
                };
                if flip && outcomes == [Outcome::Stuck] {
                    left_for_forget(&files, &case.original, &place);
                    continue;
                }
                assert_recovered(&outcomes, &place);
                assert_whole(&files, &case.original, &edited, &place);
            }
            if !cut {
                break;
            }
            recovery_crash += 1;
        }
        crash_at += 1;
    }
}

/// A save through a [`FlippingFile`]: storage did not keep a byte of the patch as written, and
/// the crash came before the writer read it back and kept what it found. That byte cannot be told
/// from another program's edit (`PatchBackup::judge`), so recovery left the track as found and its
/// record open. What Forget then keeps beside the track is the original, and Forget empties the
/// store.
pub fn left_for_forget(files: &FaultFiles, original: &[u8], place: &str) {
    files.set_crash_at(0);
    let recovery = TagRecovery::new(&files.directory, None);
    let records = recovery.pending().expect("pending");
    assert_eq!(1, records.len(), "{place}: {records:?}");
    files.put("kept", &[]);
    let kept = recovery
        .keep_whole_copy(&records[0], Some(&files.track(TRACK)), &files.track("kept"))
        .expect("copy");
    assert_eq!(Some(KeptCopy::Original), kept, "{place}");
    assert_eq!(original, files.track_bytes("kept"), "{place}");
    recovery.abandon(&records[0]);
    recovery.sweep();
    assert_eq!(BTreeSet::new(), files.store_names(), "{place}");
}

/// Our own crash never leaves a file for another try, nor mistakes it for someone else's.
fn assert_recovered(outcomes: &[Outcome], place: &str) {
    if outcomes.contains(&Outcome::Stuck) || outcomes.contains(&Outcome::Foreign) {
        panic!("{place} → {outcomes:?}");
    }
}

pub fn assert_whole(files: &FaultFiles, original: &[u8], edited: &[u8], place: &str) {
    let now = files.track_bytes(TRACK);
    assert!(
        now == original || now == edited,
        "{place}: the track is neither original nor edited"
    );
    assert_eq!(
        BTreeSet::new(),
        files.store_names(),
        "{place}: the store kept files"
    );
}
