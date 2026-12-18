// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Not a Kotlin port: the durable writer over REAL files (std_files: FileTargetFile,
// FileRecoveryDirectory, and RenameReplacer for the atomic path), with every mutating step it
// takes, on the track and in the store, made to fail in turn. At step N the step
//   - returns an error (a failing writer),
//   - writes only the first half of its bytes and then returns an error (a torn write), or
//   - kills the "process" (a panic that unwinds through the writer, as Kotlin's Error would)
//     before the step runs, after which a fresh writer runs recovery from what is on disk.
// After each, and after recovery, the track holds the original bytes or the finished edit, never
// anything else, and the store ends empty. Each fixture of WriteFixtures (in place and rewrite,
// every format) runs in its own fresh directory under the temp dir.

#[path = "write_e_support/mod.rs"]
mod support;

use std::cell::Cell;
use std::fs;
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Once;

use lj_tags::tag_io::RandomAccessSource;
use lj_tags::write::{
    AtomicReplacer, DurableWriter, FileRecoveryDirectory, FileTargetFile, RecoveryDirectory,
    RenameReplacer, TagRecovery, TargetFile, WriteResult,
};
use support::write_fixtures::{self, Case};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    Error,
    Torn,
    Death,
}

#[derive(Debug)]
struct Killed;

fn quiet_hook() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let default = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            if info.payload().downcast_ref::<Killed>().is_none() {
                default(info);
            }
        }));
    });
}

/// Counts every mutating step; at step `at` (1-based) it applies `fault`.
#[derive(Clone)]
struct Steps {
    count: Rc<Cell<u32>>,
    at: u32,
    fault: Fault,
}

impl Steps {
    fn new(at: u32, fault: Fault) -> Steps {
        Steps {
            count: Rc::new(Cell::new(0)),
            at,
            fault,
        }
    }

    /// `Ok(None)` to go on as normal, `Ok(Some(n))` to write only `n` bytes and fail.
    fn step(&self, len: usize) -> io::Result<Option<usize>> {
        let n = self.count.get() + 1;
        self.count.set(n);
        if n != self.at {
            return Ok(None);
        }
        match self.fault {
            Fault::Error => Err(io::Error::other("injected failure")),
            Fault::Torn if len > 1 => Ok(Some(len / 2)),
            Fault::Torn => Err(io::Error::other("injected failure")),
            Fault::Death => panic::panic_any(Killed),
        }
    }
}

struct Faulty {
    inner: Box<dyn TargetFile>,
    steps: Steps,
}

impl RandomAccessSource for Faulty {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.inner.read_at(offset, buf)
    }
}

impl TargetFile for Faulty {
    fn write_at(&self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        match self.steps.step(bytes.len())? {
            None => self.inner.write_at(offset, bytes),
            Some(n) => {
                self.inner.write_at(offset, &bytes[..n])?;
                Err(io::Error::other("injected torn write"))
            }
        }
    }

    fn set_len(&self, length: u64) -> io::Result<()> {
        self.steps.step(0)?;
        self.inner.set_len(length)
    }

    fn force(&self) -> io::Result<()> {
        self.steps.step(0)?;
        self.inner.force()
    }
}

struct FaultyStore<'a> {
    inner: &'a FileRecoveryDirectory,
    steps: Steps,
}

impl RecoveryDirectory for FaultyStore<'_> {
    fn create(&self, name: &str) -> io::Result<Box<dyn TargetFile>> {
        self.steps.step(0)?;
        let inner = self.inner.create(name)?;
        Ok(Box::new(Faulty {
            inner,
            steps: self.steps.clone(),
        }))
    }

    fn open(&self, name: &str) -> io::Result<Option<Box<dyn TargetFile>>> {
        Ok(self.inner.open(name)?.map(|inner| {
            Box::new(Faulty {
                inner,
                steps: self.steps.clone(),
            }) as Box<dyn TargetFile>
        }))
    }

    fn delete(&self, name: &str) -> io::Result<()> {
        self.steps.step(0)?;
        self.inner.delete(name)
    }

    fn names(&self) -> io::Result<Vec<String>> {
        self.inner.names()
    }

    fn sync(&self) -> io::Result<()> {
        self.steps.step(0)?;
        self.inner.sync()
    }

    fn free_bytes(&self) -> i64 {
        self.inner.free_bytes()
    }
}

struct FaultyReplacer<'a> {
    inner: &'a RenameReplacer,
    steps: Steps,
}

impl AtomicReplacer for FaultyReplacer<'_> {
    fn replace(&self, key: &str, staged_name: &str) -> io::Result<Box<dyn TargetFile>> {
        self.steps.step(0)?;
        let inner = self.inner.replace(key, staged_name)?;
        Ok(Box::new(Faulty {
            inner,
            steps: self.steps.clone(),
        }))
    }
}

fn ids() -> impl FnMut() -> String {
    let mut n = 0;
    move || {
        n += 1;
        format!("w{n}")
    }
}

struct Place {
    root: PathBuf,
    track: PathBuf,
    store: FileRecoveryDirectory,
}

fn place(case: &Case, tag: &str) -> Place {
    // Unique per call: the tests of this file run in parallel threads of one process.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("lj-tags-fault-{}-{n}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let track = root.join("track.bin");
    fs::write(&track, &case.original).unwrap();
    // The replacer compares the store's volume with the track's, so the store must exist.
    fs::create_dir_all(root.join("store")).unwrap();
    let store = FileRecoveryDirectory::new(root.join("store"));
    Place { root, track, store }
}

fn key(place: &Place) -> String {
    place.track.to_str().unwrap().to_string()
}

/// `None` where the store and the track are not on one volume: only the atomic test needs it.
fn resolver(place: &Place) -> Option<RenameReplacer> {
    let track = place.track.clone();
    let key = key(place);
    RenameReplacer::for_volume(place.store.root(), &place.root, move |k: &str| {
        (k == key).then(|| track.clone())
    })
}

const ONE_VOLUME: &str = "store and track on one volume";

/// A clean save over a fresh copy: how many mutating steps it takes.
fn steps_of(case: &Case, atomic: bool) -> u32 {
    let place = place(case, "count");
    let steps = Steps::new(0, Fault::Error);
    let store = FaultyStore {
        inner: &place.store,
        steps: steps.clone(),
    };
    let renamer = resolver(&place);
    let replacer = renamer.as_ref().map(|inner| FaultyReplacer {
        inner,
        steps: steps.clone(),
    });
    let writer = DurableWriter::new(
        &store,
        ids(),
        atomic.then(|| replacer.as_ref().expect(ONE_VOLUME) as &dyn AtomicReplacer),
    );
    let target = Faulty {
        inner: Box::new(FileTargetFile::open(&place.track).unwrap()),
        steps: steps.clone(),
    };
    let result = writer.write(&key(&place), &target, &case.edits, None, None);
    drop(target);
    assert!(
        matches!(result, WriteResult::Saved { .. }),
        "{}: {result:?}",
        case.name
    );
    assert_eq!(
        fs::read(&place.track).unwrap(),
        write_fixtures::expected(case),
        "{}",
        case.name
    );
    fs::remove_dir_all(&place.root).unwrap();
    steps.count.get()
}

fn whole(path: &Path, case: &Case, expected: &[u8], what: &str) -> bool {
    let now = fs::read(path).unwrap();
    assert!(
        now == case.original || now == expected,
        "{}: {what}: the track is neither the original nor the edit ({} bytes; original {}, edit {})",
        case.name,
        now.len(),
        case.original.len(),
        expected.len()
    );
    now == expected
}

/// Runs a save that faults at step `at`, then recovery with fresh objects, and checks the track.
/// Returns (the save's result, whether the track ended edited).
fn faulted(case: &Case, atomic: bool, at: u32, fault: Fault) -> (String, bool) {
    let expected = write_fixtures::expected(case);
    let place = place(case, &format!("{at}-{fault:?}-{atomic}"));
    let renamer = resolver(&place);
    let result = {
        let steps = Steps::new(at, fault);
        let store = FaultyStore {
            inner: &place.store,
            steps: steps.clone(),
        };
        let replacer = renamer.as_ref().map(|inner| FaultyReplacer {
            inner,
            steps: steps.clone(),
        });
        let writer = DurableWriter::new(
            &store,
            ids(),
            atomic.then(|| replacer.as_ref().expect(ONE_VOLUME) as &dyn AtomicReplacer),
        );
        let target = Faulty {
            inner: Box::new(FileTargetFile::open(&place.track).unwrap()),
            steps,
        };
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
            writer.write(&key(&place), &target, &case.edits, None, None)
        }));
        match outcome {
            Ok(r) => {
                // A save that reports an outcome has left nothing open: original or edit, now.
                let edited = whole(
                    &place.track,
                    case,
                    &expected,
                    &format!("after {r:?} at step {at}"),
                );
                match &r {
                    WriteResult::Saved { .. } => {
                        assert!(edited, "{}: Saved but not edited", case.name)
                    }
                    WriteResult::Failed { touched: false, .. } | WriteResult::NotEnoughSpace => {
                        assert!(!edited, "{}: untouched failure but edited", case.name)
                    }
                    _ => {}
                }
                format!("{r:?}")
                    .split([' ', '{', '('])
                    .next()
                    .unwrap()
                    .to_string()
            }
            Err(payload) => {
                assert!(
                    payload.is::<Killed>(),
                    "{}: a real panic at step {at}",
                    case.name
                );
                "Killed".to_string()
            }
        }
    };
    // A fresh process: recovery from what is on disk, with nothing failing.
    let recovery = TagRecovery::new(
        &place.store,
        atomic.then(|| renamer.as_ref().expect(ONE_VOLUME) as &dyn AtomicReplacer),
    );
    for record in recovery.pending().unwrap() {
        let target = FileTargetFile::open(&place.track).unwrap();
        recovery.recover(&record, &target);
    }
    recovery.sweep();
    let edited = whole(
        &place.track,
        case,
        &expected,
        &format!("after recovery from {result} at step {at}"),
    );
    assert!(
        place.store.names().unwrap().is_empty(),
        "{}: store not empty after recovery from {result} at step {at}: {:?}",
        case.name,
        place.store.names().unwrap()
    );
    // And the next save of the same edit works and leaves the edit.
    let writer = DurableWriter::new(
        &place.store,
        ids(),
        atomic.then(|| renamer.as_ref().expect(ONE_VOLUME) as &dyn AtomicReplacer),
    );
    let target = FileTargetFile::open(&place.track).unwrap();
    let again = writer.write(&key(&place), &target, &case.edits, None, None);
    drop(target);
    assert!(
        matches!(again, WriteResult::Saved { .. } | WriteResult::NoChange),
        "{}: the save after recovery from {result} at step {at}: {again:?}",
        case.name
    );
    assert_eq!(
        fs::read(&place.track).unwrap(),
        expected,
        "{}: save after recovery",
        case.name
    );
    fs::remove_dir_all(&place.root).unwrap();
    (result, edited)
}

fn every_step(cases: Vec<Case>, atomic: bool) {
    quiet_hook();
    let mut tally = std::collections::BTreeMap::<String, u32>::new();
    let mut runs = 0;
    for case in &cases {
        let total = steps_of(case, atomic);
        assert!(total > 3, "{}: only {total} steps", case.name);
        for at in 1..=total {
            for fault in [Fault::Error, Fault::Torn, Fault::Death] {
                let (result, edited) = faulted(case, atomic, at, fault);
                *tally
                    .entry(format!(
                        "{fault:?} -> {result} -> {}",
                        if edited { "edit" } else { "original" }
                    ))
                    .or_default() += 1;
                runs += 1;
            }
        }
    }
    println!("{runs} faulted saves (atomic: {atomic}): {tally:#?}");
}

#[test]
fn every_step_of_an_in_place_save_on_real_files_leaves_the_original_or_the_edit() {
    every_step(write_fixtures::in_place(), false);
}

#[test]
fn every_step_of_a_copy_over_rewrite_on_real_files_leaves_the_original_or_the_edit() {
    every_step(write_fixtures::rewrites(), false);
}

#[test]
fn every_step_of_an_atomic_rename_rewrite_on_real_files_leaves_the_original_or_the_edit() {
    every_step(write_fixtures::rewrites(), true);
}

// The editor's cover (Replace and Remove), in every format it writes covers into: the same
// guarantee for a save that moves a picture as for one that moves text.

/// Each cover case goes down the path its list names.
fn on_path(cases: Vec<Case>, in_place: bool) -> Vec<Case> {
    for case in &cases {
        let plan = write_fixtures::plan(case);
        assert_eq!(
            matches!(plan, lj_tags::write_plan::WritePlan::InPlacePatch(_)),
            in_place,
            "{}: {plan:?}",
            case.name
        );
    }
    cases
}

#[test]
fn every_step_of_an_in_place_cover_save_on_real_files_leaves_the_original_or_the_edit() {
    every_step(on_path(write_fixtures::covers_in_place(), true), false);
}

#[test]
fn every_step_of_a_copy_over_cover_rewrite_on_real_files_leaves_the_original_or_the_edit() {
    every_step(on_path(write_fixtures::cover_rewrites(), false), false);
}

#[test]
fn every_step_of_an_atomic_rename_cover_rewrite_on_real_files_leaves_the_original_or_the_edit() {
    every_step(on_path(write_fixtures::cover_rewrites(), false), true);
}
