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
// every format) runs in its own fresh directory under the temp dir. The same again with the track
// a relative symbolic link to a file in another folder, as the library keeps it: the link must
// stay a link through every fault and every recovery, and its file is what ends whole.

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
use lj_tags::tag_model::{CoverInfo, TagEdits, TagSnapshot};
use lj_tags::write::{
    AtomicReplacer, DurableWriter, FileRecoveryDirectory, FileTargetFile, Outcome,
    RecoveryDirectory, RenameReplacer, ReplaceWay, TagRecovery, TargetFile, TrackCondition,
    WriteResult,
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

    fn way(&self, key: &str) -> io::Result<ReplaceWay> {
        self.inner.way(key)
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
    /// The track as the library spells it: the file, or a link to it.
    track: PathBuf,
    link: Link,
    store: FileRecoveryDirectory,
}

/// What the track's path is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Link {
    /// The file itself, its only name.
    None,
    /// A relative symbolic link to the file in another folder.
    Symbolic,
    /// One of two names of the file (a hard link): the atomic writer copies over it instead.
    Hard,
}

fn place(case: &Case, tag: &str, link: Link) -> Place {
    // Unique per call: the tests of this file run in parallel threads of one process.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("lj-tags-fault-{}-{n}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let track = if link == Link::Symbolic {
        fs::create_dir_all(root.join("archive")).unwrap();
        fs::create_dir_all(root.join("music")).unwrap();
        fs::write(root.join("archive").join("real.bin"), &case.original).unwrap();
        let link = root.join("music").join("track.bin");
        link_to(&relative_target(), &link);
        link
    } else {
        let track = root.join("track.bin");
        fs::write(&track, &case.original).unwrap();
        if link == Link::Hard {
            fs::hard_link(&track, root.join("other name.bin")).unwrap();
        }
        track
    };
    // The replacer compares the store's volume with the track's, so the store must exist.
    fs::create_dir_all(root.join("store")).unwrap();
    let store = FileRecoveryDirectory::new(root.join("store"));
    Place {
        root,
        track,
        link,
        store,
    }
}

/// Where a linked track's link points: its file, by a path relative to the link's folder.
fn relative_target() -> PathBuf {
    Path::new("..").join("archive").join("real.bin")
}

#[cfg(unix)]
fn link_to(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// Windows lets only some accounts make links: without the right, the linked runs are skipped.
#[cfg(windows)]
fn link_to(target: &Path, link: &Path) {
    std::os::windows::fs::symlink_file(target, link).unwrap();
}

#[cfg(windows)]
fn can_link() -> bool {
    let dir = std::env::temp_dir().join(format!("lj-tags-can-link-{}", std::process::id()));
    let _ = fs::create_dir_all(&dir);
    let made = std::os::windows::fs::symlink_file("x", dir.join("l")).is_ok();
    let _ = fs::remove_dir_all(&dir);
    made
}

#[cfg(unix)]
fn can_link() -> bool {
    true
}

/// A linked track is still the same link after whatever happened; the other name of a hard-linked
/// one still shows what the track shows.
fn still_linked(place: &Place, case: &Case, what: &str) {
    if place.link == Link::Hard {
        assert_eq!(
            fs::read(&place.track).unwrap(),
            fs::read(place.root.join("other name.bin")).unwrap(),
            "{}: {what}: the names were split",
            case.name
        );
    }
    if place.link == Link::Symbolic {
        let found = fs::symlink_metadata(&place.track).unwrap();
        assert!(
            found.file_type().is_symlink(),
            "{}: {what}: the link became a file",
            case.name
        );
        assert_eq!(
            relative_target(),
            fs::read_link(&place.track).unwrap(),
            "{}: {what}",
            case.name
        );
    }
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
fn steps_of(case: &Case, atomic: bool, link: Link) -> u32 {
    let place = place(case, "count", link);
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
    still_linked(&place, case, "a clean save");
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
fn faulted(case: &Case, atomic: bool, link: Link, at: u32, fault: Fault) -> (String, bool) {
    let expected = write_fixtures::expected(case);
    let place = place(case, &format!("{at}-{fault:?}-{atomic}-{link:?}"), link);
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
    still_linked(
        &place,
        case,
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
    still_linked(&place, case, "the save after recovery");
    fs::remove_dir_all(&place.root).unwrap();
    (result, edited)
}

/// What the editor's form shows of a file, and a save leaves as it is unless it is asked to: its
/// eleven fields, the cover and how many other pictures it holds.
type Shown = (Vec<Option<String>>, Option<CoverInfo>, i32);

fn shown(t: &TagSnapshot) -> Shown {
    let n = |v: Option<i32>| v.map(|n| n.to_string());
    (
        vec![
            t.title.clone(),
            t.artist.clone(),
            t.album.clone(),
            t.album_artist.clone(),
            t.genre.clone(),
            t.year.clone(),
            n(t.track_number),
            n(t.track_total),
            n(t.disc_number),
            n(t.disc_total),
            t.lyrics.clone(),
        ],
        t.cover.clone(),
        t.other_pictures,
    )
}

fn tags_of(bytes: &[u8]) -> TagSnapshot {
    lj_tags::read_tags_to_show(&lj_tags::tag_io::ByteArraySource::new(bytes))
        .unwrap()
        .expect("tags")
}

const SETTLED_GENRE: &str = "Settled genre";

/// The editor's next save of the track after a fault at step `at`, as the desktop's form makes
/// it (lj-ui `tagform::save`): the form is filled from the track when every open record finds it
/// whole (the library shows only such a track), else it is a form still open from before the
/// faulted save, filled from the original. Every open record is settled; the save of a new
/// genre goes ahead only when the track still shows what the form was filled from, and then the
/// track shows exactly that plus the genre. A save that does not go ahead leaves a whole track.
/// Returns how it went.
fn editor_save_after(case: &Case, atomic: bool, at: u32, fault: Fault) -> String {
    let expected = write_fixtures::expected(case);
    let place = place(case, &format!("editor-{at}-{fault:?}-{atomic}"), Link::None);
    let renamer = resolver(&place);
    let replacer = || atomic.then(|| renamer.as_ref().expect(ONE_VOLUME) as &dyn AtomicReplacer);
    {
        let steps = Steps::new(at, fault);
        let store = FaultyStore {
            inner: &place.store,
            steps: steps.clone(),
        };
        let faulty = renamer.as_ref().map(|inner| FaultyReplacer {
            inner,
            steps: steps.clone(),
        });
        let writer = DurableWriter::new(
            &store,
            ids(),
            atomic.then(|| faulty.as_ref().expect(ONE_VOLUME) as &dyn AtomicReplacer),
        );
        let target = Faulty {
            inner: Box::new(FileTargetFile::open(&place.track).unwrap()),
            steps,
        };
        let _ = panic::catch_unwind(AssertUnwindSafe(|| {
            writer.write(&key(&place), &target, &case.edits, None, None)
        }));
    }
    let what = format!("{}: editor after {fault:?} at step {at}", case.name);
    let recovery = TagRecovery::new(&place.store, replacer());
    let records = recovery.pending().unwrap();
    let before = fs::read(&place.track).unwrap();
    let shown_whole = {
        let track = FileTargetFile::open(&place.track).unwrap();
        records.iter().all(|r| {
            recovery.condition(r, Some(&track as &dyn RandomAccessSource)) == TrackCondition::Whole
        })
    };
    let seen = if shown_whole {
        tags_of(&before)
    } else {
        tags_of(&case.original)
    };
    for record in &records {
        let target = FileTargetFile::open(&place.track).unwrap();
        let outcome = recovery.settle(record, &target);
        assert!(
            matches!(outcome, Outcome::Completed | Outcome::RolledBack),
            "{what}: settled {:?} as {outcome:?}",
            record.state
        );
    }
    recovery.sweep();
    assert!(place.store.names().unwrap().is_empty(), "{what}: store");
    let now = fs::read(&place.track).unwrap();
    assert!(
        now == case.original || now == expected,
        "{what}: the track is not whole after settling"
    );
    if shown_whole {
        assert_eq!(
            before, now,
            "{what}: a whole track was written while settled"
        );
    }
    let mut wanted = shown(&seen);
    if shown(&tags_of(&now)) != wanted {
        // The editor refuses and asks for the form to be opened again; only a form filled
        // before the track was finished or undone can be out of date.
        assert!(
            !shown_whole,
            "{what}: a form filled from the whole track is out of date"
        );
        fs::remove_dir_all(&place.root).unwrap();
        return "refused".to_string();
    }
    let genre = TagEdits {
        genre: Some(SETTLED_GENRE.to_string()),
        ..TagEdits::default()
    };
    let writer = DurableWriter::new(&place.store, ids(), replacer());
    let target = FileTargetFile::open(&place.track).unwrap();
    let saved = writer.write(&key(&place), &target, &genre, None, None);
    drop(target);
    assert!(
        matches!(saved, WriteResult::Saved { .. } | WriteResult::NoChange),
        "{what}: {saved:?}"
    );
    wanted.0[4] = Some(SETTLED_GENRE.to_string());
    assert_eq!(
        wanted,
        shown(&tags_of(&fs::read(&place.track).unwrap())),
        "{what}: the track is not what the form showed plus the new genre"
    );
    fs::remove_dir_all(&place.root).unwrap();
    let states: Vec<String> = records.iter().map(|r| format!("{:?}", r.state)).collect();
    format!(
        "{} {} {states:?}",
        if shown_whole { "shown" } else { "stale form" },
        if now == expected {
            "kept edit"
        } else {
            "original"
        }
    )
}

fn editor_every_step(cases: Vec<Case>, atomic: bool, must: &[&str]) {
    quiet_hook();
    let mut tally = std::collections::BTreeMap::<String, u32>::new();
    for case in &cases {
        let total = steps_of(case, atomic, Link::None);
        for at in 1..=total {
            for fault in [Fault::Error, Fault::Torn, Fault::Death] {
                let how = editor_save_after(case, atomic, at, fault);
                *tally.entry(format!("{fault:?} -> {how}")).or_default() += 1;
            }
        }
    }
    println!("editor saves after a fault (atomic: {atomic}): {tally:#?}");
    for state in must {
        assert!(
            tally.keys().any(|k| k.contains(state)),
            "{state}: {tally:#?}"
        );
    }
}

#[test]
fn after_every_step_of_an_in_place_save_the_next_save_keeps_what_the_form_showed() {
    // The narrow window: the patch verified, `Done` not yet journaled. The edit the library shows
    // is kept, not rolled back under the form.
    let kept = &["shown kept edit [\"PatchPrepared\"]"];
    editor_every_step(write_fixtures::in_place(), false, kept);
    editor_every_step(write_fixtures::covers_in_place(), false, kept);
}

#[test]
fn after_every_step_of_a_copy_over_rewrite_the_next_save_keeps_what_the_form_showed() {
    // A prepared rewrite under a form that shows the original is dropped, not finished forward.
    let dropped = &["shown original [\"ReplacePrepared\"]"];
    editor_every_step(write_fixtures::rewrites(), false, dropped);
    editor_every_step(write_fixtures::cover_rewrites(), false, dropped);
}

#[test]
fn after_every_step_of_an_atomic_rewrite_the_next_save_keeps_what_the_form_showed() {
    editor_every_step(
        write_fixtures::rewrites(),
        true,
        &["shown original [\"ReplacePrepared\"]"],
    );
}

fn every_step(cases: Vec<Case>, atomic: bool) {
    every_step_of(cases, atomic, Link::None);
}

fn every_step_of(cases: Vec<Case>, atomic: bool, link: Link) {
    if link == Link::Symbolic && !can_link() {
        println!("skipped: this account cannot make symbolic links");
        return;
    }
    quiet_hook();
    let mut tally = std::collections::BTreeMap::<String, u32>::new();
    let mut runs = 0;
    for case in &cases {
        let total = steps_of(case, atomic, link);
        assert!(total > 3, "{}: only {total} steps", case.name);
        for at in 1..=total {
            for fault in [Fault::Error, Fault::Torn, Fault::Death] {
                let (result, edited) = faulted(case, atomic, link, at, fault);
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
    println!("{runs} faulted saves (atomic: {atomic}, link: {link:?}): {tally:#?}");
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

// The track a symbolic link: every journal state a fault can stop at (PatchPrepared, RollingBack,
// ReplacePrepared, Replacing) is recovered through the link, into its file.

#[test]
fn every_step_of_an_in_place_save_through_a_link_leaves_the_original_or_the_edit() {
    every_step_of(write_fixtures::in_place(), false, Link::Symbolic);
}

#[test]
fn every_step_of_a_copy_over_rewrite_through_a_link_leaves_the_original_or_the_edit() {
    every_step_of(write_fixtures::rewrites(), false, Link::Symbolic);
}

#[test]
fn every_step_of_an_atomic_rename_rewrite_through_a_link_leaves_the_original_or_the_edit() {
    every_step_of(write_fixtures::rewrites(), true, Link::Symbolic);
}

/// The writer, given a replacer, copies over a file with two names rather than split them: every
/// step of that copy, and its recovery with the replacer present, keeps the names together.
#[test]
fn every_step_of_a_rewrite_of_a_hard_linked_track_keeps_its_names_together() {
    every_step_of(write_fixtures::rewrites(), true, Link::Hard);
}
