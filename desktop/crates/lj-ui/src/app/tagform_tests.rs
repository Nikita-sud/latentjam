// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Edit tags form's save after an earlier save of the same file was cut off: the program
//! killed at every step that save took, on the track and in the journal's folder. Then, as after
//! a restart, the form is filled from the file when the library shows it (every open record finds
//! it whole), else after Settings' Finish; one more field is changed and saved through
//! `tagform::save`. What ends in the file must be what the form showed plus that change, and the
//! file must read. Also: a form still open from before the cut-off save, and a file another
//! program changed under an open form. Temp folders and synthetic files only.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Once;

use lj_tags::tag_io::{ByteArraySource, RandomAccessSource};
use lj_tags::tag_model::TagEdits;
use lj_tags::write::{
    DurableWriter, FileRecoveryDirectory, FileTargetFile, RecoveryDirectory, TargetFile,
};
use lj_tags::write_plan::WritePlan;

use super::super::interrupted;
use super::super::tagform::{self, Field, Saved, TagForm};
use crate::strings as s;

#[derive(Debug)]
struct Killed;

fn quiet() {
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

/// Counts every step that changes the track or the journal's folder; the `at`-th (1-based) fails
/// with an error, or kills the program (a panic) before it runs.
#[derive(Clone)]
struct Steps {
    count: Rc<Cell<u32>>,
    at: u32,
    kill: bool,
}

impl Steps {
    fn step(&self) -> io::Result<()> {
        let n = self.count.get() + 1;
        self.count.set(n);
        if n != self.at {
            return Ok(());
        }
        if self.kill {
            panic::panic_any(Killed);
        }
        Err(io::Error::other("injected failure"))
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
        self.steps.step()?;
        self.inner.write_at(offset, bytes)
    }
    fn set_len(&self, length: u64) -> io::Result<()> {
        self.steps.step()?;
        self.inner.set_len(length)
    }
    fn force(&self) -> io::Result<()> {
        self.steps.step()?;
        self.inner.force()
    }
}

struct FaultyStore<'a> {
    inner: &'a FileRecoveryDirectory,
    steps: Steps,
}

impl RecoveryDirectory for FaultyStore<'_> {
    fn create(&self, name: &str) -> io::Result<Box<dyn TargetFile>> {
        self.steps.step()?;
        Ok(Box::new(Faulty {
            inner: self.inner.create(name)?,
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
        self.steps.step()?;
        self.inner.delete(name)
    }
    fn names(&self) -> io::Result<Vec<String>> {
        self.inner.names()
    }
    fn sync(&self) -> io::Result<()> {
        self.steps.step()?;
        self.inner.sync()
    }
    fn free_bytes(&self) -> i64 {
        self.inner.free_bytes()
    }
}

fn syncsafe(n: usize) -> [u8; 4] {
    [
        ((n >> 21) & 0x7F) as u8,
        ((n >> 14) & 0x7F) as u8,
        ((n >> 7) & 0x7F) as u8,
        (n & 0x7F) as u8,
    ]
}

fn frame(id: &str, value: &str) -> Vec<u8> {
    let mut payload = vec![0u8];
    payload.extend_from_slice(value.as_bytes());
    let mut f = id.as_bytes().to_vec();
    f.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    f.extend_from_slice(&[0, 0]);
    f.extend(payload);
    f
}

/// An ID3v2.3 MP3 with `padding` zero bytes after its frames, then MPEG frames.
fn mp3(padding: usize) -> Vec<u8> {
    let mut body = frame("TIT2", "Old title");
    body.extend(frame("TPE1", "Someone"));
    body.extend(frame("TALB", "Old album"));
    body.extend(vec![0; padding]);
    let mut out = b"ID3\x03\x00\x00".to_vec();
    out.extend_from_slice(&syncsafe(body.len()));
    out.extend(body);
    for i in 0..60usize {
        out.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
        out.extend((0..413).map(|k| ((i * 31 + k) % 251) as u8));
    }
    out
}

fn scratch(tag: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("lj-tagform-{}-{n}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("music")).unwrap();
    d
}

const KEY: &str = "song";

fn track(root: &Path) -> PathBuf {
    root.join("music").join("song.mp3")
}

fn recovery(root: &Path) -> PathBuf {
    interrupted::recovery_dir(&root.join("data"))
}

fn ids() -> impl FnMut() -> String {
    let mut n = 0;
    move || {
        n += 1;
        format!("w{n}")
    }
}

fn title(t: &str) -> TagEdits {
    TagEdits {
        title: Some(t.to_string()),
        ..TagEdits::default()
    }
}

/// The first save, with step `at` failing (or killing the program); `at` 0 runs it through.
/// Returns how many steps it took.
fn first_save(root: &Path, original: &[u8], edits: &TagEdits, at: u32, kill: bool) -> u32 {
    fs::write(track(root), original).unwrap();
    fs::create_dir_all(recovery(root)).unwrap();
    let dir = FileRecoveryDirectory::new(recovery(root));
    let steps = Steps {
        count: Rc::new(Cell::new(0)),
        at,
        kill,
    };
    let store = FaultyStore {
        inner: &dir,
        steps: steps.clone(),
    };
    let writer = DurableWriter::new(&store, ids(), None);
    let target = Faulty {
        inner: Box::new(FileTargetFile::open(&track(root)).unwrap()),
        steps: steps.clone(),
    };
    let path = track(root).to_string_lossy().into_owned();
    let _ = panic::catch_unwind(AssertUnwindSafe(|| {
        writer.write(KEY, &target, edits, None, Some(&path))
    }));
    steps.count.get()
}

/// What the form shows, field by field.
fn values(form: &TagForm) -> Vec<String> {
    Field::ALL
        .iter()
        .map(|f| form.get(*f).to_string())
        .collect()
}

/// The file's tags as a fresh form would show them.
fn now(path: &Path) -> Vec<String> {
    let snap = tagform::read(path).expect("the file reads");
    values(&TagForm::new(path.to_path_buf(), KEY.into(), &snap))
}

/// After the first save was cut at `at`: the library shows the file or Settings finishes it,
/// the form opens, the album is changed and saved. Returns how it went.
fn next_save(root: &Path, original: &[u8], edited: &[u8], at: u32, kill: bool) -> String {
    let what = format!("cut at step {at} (kill {kill})");
    let paths = HashMap::from([(KEY.to_string(), track(root))]);
    let read = interrupted::read(&recovery(root), false, &paths);
    let records = read.records.clone().expect("the journal reads");
    let shown = records.is_empty() || read.whole.contains(KEY);
    let how = if shown {
        "shown"
    } else {
        // Under repair: not in the library until Settings' Finish.
        let done = interrupted::finish(&recovery(root), &[(KEY.to_string(), track(root))]);
        assert!(
            matches!(
                done[0].1,
                interrupted::Finished::Recovered | interrupted::Finished::Restored
            ),
            "{what}: {done:?}"
        );
        "finished first"
    };
    let before = fs::read(track(root)).unwrap();
    assert!(
        before == original || before == edited,
        "{what}: the file is not whole"
    );
    let mut form = TagForm::new(
        track(root),
        KEY.into(),
        &tagform::read(&track(root)).unwrap(),
    );
    form.set(Field::Album, "New album".into());
    assert_eq!(
        tagform::save(
            &recovery(root),
            &track(root),
            KEY,
            &form.edits(),
            &form.seen
        ),
        Saved::Done,
        "{what}"
    );
    assert_eq!(
        values(&form),
        now(&track(root)),
        "{what}: the file is not what the form showed plus the new album"
    );
    let states: Vec<String> = records.iter().map(|r| format!("{:?}", r.state)).collect();
    format!(
        "{how} {} {states:?}",
        if before == edited { "edit" } else { "original" }
    )
}

fn every_step(original: Vec<u8>, edits: TagEdits, in_place: bool) -> BTreeMap<String, u32> {
    quiet();
    let plan = lj_tags::tag_codec::plan(&ByteArraySource::new(&original), &edits).unwrap();
    assert_eq!(
        in_place,
        matches!(plan, WritePlan::InPlacePatch(_)),
        "{plan:?}"
    );
    let clean = scratch("clean");
    let total = first_save(&clean, &original, &edits, 0, false);
    let edited = fs::read(track(&clean)).unwrap();
    assert_ne!(edited, original);
    fs::remove_dir_all(&clean).unwrap();
    let mut tally = BTreeMap::new();
    for at in 1..=total {
        for kill in [false, true] {
            let root = scratch("cut");
            first_save(&root, &original, &edits, at, kill);
            let how = next_save(&root, &original, &edited, at, kill);
            *tally.entry(how).or_default() += 1;
            fs::remove_dir_all(&root).unwrap();
        }
    }
    println!("{tally:#?}");
    tally
}

#[test]
fn after_an_in_place_save_cut_at_any_step_the_next_save_keeps_what_the_form_showed() {
    // The same length: the patch fits where the old title was.
    let tally = every_step(mp3(64), title("New title"), true);
    // The review's window: the patch verified, `Done` not journaled. The file the library shows
    // keeps the edit; the next save does not undo it under the form.
    assert!(
        tally.contains_key("shown edit [\"PatchPrepared\"]"),
        "{tally:#?}"
    );
}

#[test]
fn after_a_rewrite_cut_at_any_step_the_next_save_keeps_what_the_form_showed() {
    let tally = every_step(
        mp3(0),
        title("A much longer title than the file had room for"),
        false,
    );
    // A prepared rewrite under a form that shows the original is dropped, not finished into the
    // file on top of the new album.
    assert!(
        tally.contains_key("shown original [\"ReplacePrepared\"]"),
        "{tally:#?}"
    );
}

#[test]
fn a_form_open_before_a_save_that_did_not_finish_saves_what_it_shows() {
    // In one run of the program: the save failed at a step and left its record open, the form
    // stayed open with its edit, and Save is pressed again.
    quiet();
    for (original, edits) in [
        (mp3(64), title("New title")),
        (
            mp3(0),
            title("A much longer title than the file had room for"),
        ),
    ] {
        let clean = scratch("clean");
        let total = first_save(&clean, &original, &edits, 0, false);
        fs::remove_dir_all(&clean).unwrap();
        for at in 1..=total {
            let root = scratch("open");
            let mut form = TagForm::new(
                track(&root),
                KEY.into(),
                &lj_tags::read_tags_to_show(&ByteArraySource::new(&original))
                    .unwrap()
                    .unwrap(),
            );
            form.set(Field::Title, edits.title.clone().unwrap());
            first_save(&root, &original, &form.edits(), at, false);
            let saved = tagform::save(
                &recovery(&root),
                &track(&root),
                KEY,
                &form.edits(),
                &form.seen,
            );
            assert!(
                matches!(saved, Saved::Done | Saved::Nothing),
                "step {at}: {saved:?}"
            );
            assert_eq!(values(&form), now(&track(&root)), "step {at}");
            fs::remove_dir_all(&root).unwrap();
        }
    }
}

#[test]
fn a_file_changed_under_an_open_form_is_not_saved_into() {
    let root = scratch("changed");
    let original = mp3(64);
    fs::write(track(&root), &original).unwrap();
    let mut form = TagForm::new(
        track(&root),
        KEY.into(),
        &tagform::read(&track(&root)).unwrap(),
    );
    form.set(Field::Album, "New album".into());
    // Another program retitles the file while the form is open.
    let mut other = TagForm::new(
        track(&root),
        KEY.into(),
        &tagform::read(&track(&root)).unwrap(),
    );
    other.set(Field::Title, "Their title".into());
    assert_eq!(
        tagform::save(
            &recovery(&root),
            &track(&root),
            KEY,
            &other.edits(),
            &other.seen
        ),
        Saved::Done
    );
    let theirs = fs::read(track(&root)).unwrap();
    assert_eq!(
        tagform::save(
            &recovery(&root),
            &track(&root),
            KEY,
            &form.edits(),
            &form.seen
        ),
        Saved::Failed(s::tag_changed_since().to_string())
    );
    assert_eq!(theirs, fs::read(track(&root)).unwrap(), "nothing written");
    // A change to a field the save itself sets is no reason to refuse it.
    let mut retitle = form.clone();
    retitle.set(Field::Title, "My title".into());
    retitle.set(Field::Album, "Old album".into());
    assert_eq!(
        tagform::save(
            &recovery(&root),
            &track(&root),
            KEY,
            &retitle.edits(),
            &retitle.seen
        ),
        Saved::Done
    );
    assert_eq!(values(&retitle), now(&track(&root)));
    fs::remove_dir_all(&root).unwrap();
}

/// The track with its `at`-th (1-based) read or write refused as Windows refuses one while
/// another program has the file.
struct Held {
    file: FileTargetFile,
    at: u32,
    uses: Rc<Cell<u32>>,
}

impl Held {
    fn use_it(&self) -> io::Result<()> {
        self.uses.set(self.uses.get() + 1);
        if self.uses.get() == self.at {
            return Err(lj_platform::in_use::error("held".into()));
        }
        Ok(())
    }
}

impl RandomAccessSource for Held {
    fn len(&self) -> u64 {
        self.file.len()
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.use_it()?;
        self.file.read_at(offset, buf)
    }
}

impl TargetFile for Held {
    fn write_at(&self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        self.use_it()?;
        self.file.write_at(offset, bytes)
    }
    fn set_len(&self, length: u64) -> io::Result<()> {
        self.use_it()?;
        self.file.set_len(length)
    }
    fn force(&self) -> io::Result<()> {
        self.use_it()?;
        self.file.force()
    }
}

/// Whichever read or write of the track another program's use of it refuses, in a save in place
/// and in one that rewrites the file: the save says that the file is in use and leaves it as it
/// was, goes through, or, when the refusal falls into the copying over the track, leaves the save
/// to be finished as any interrupted one.
#[test]
fn a_save_refused_because_another_program_has_the_file_says_so() {
    for padding in [400, 0] {
        let original = mp3(padding);
        let edits = title("A title longer than the old one, so that it needs the room");
        let (mut refused, mut left, mut at) = (0, 0, 0);
        loop {
            at += 1;
            let root = scratch("held");
            fs::write(track(&root), &original).unwrap();
            fs::create_dir_all(recovery(&root)).unwrap();
            let seen = tagform::read(&track(&root)).unwrap();
            let uses = Rc::new(Cell::new(0));
            let file = Held {
                file: FileTargetFile::open(&track(&root)).unwrap(),
                at,
                uses: uses.clone(),
            };
            let dir = FileRecoveryDirectory::new(recovery(&root));
            let (saved, _) =
                super::write_into(file, &dir, &track(&root), KEY, &edits, &seen, false);
            let now = fs::read(track(&root)).unwrap();
            // Refused while the new file was being copied over the track: the record stays, and
            // the next look at it, the other program gone, makes the file whole.
            let pending = saved == Saved::Failed(s::tag_recovery_pending().to_string());
            if pending {
                interrupted::settle_key(&recovery(&root), KEY, &track(&root));
                let whole = tagform::read(&track(&root)).unwrap();
                assert!(
                    whole.title == seen.title || whole.title == edits.title,
                    "padding {padding}, use {at}"
                );
                assert_eq!(
                    interrupted::settle_key(&recovery(&root), KEY, &track(&root)),
                    interrupted::Finished::Unchanged
                );
            }
            fs::remove_dir_all(&root).unwrap();
            match saved {
                Saved::Done => assert_ne!(now, original),
                Saved::Failed(_) if pending => {
                    left += 1;
                    println!(
                        "padding {padding}: use {at} of the file leaves the save to be finished"
                    );
                }
                Saved::Failed(words) => {
                    assert_eq!(words, s::file_in_use(), "padding {padding}, use {at}");
                    assert_eq!(now, original, "padding {padding}, use {at}");
                    refused += 1;
                }
                Saved::Nothing => panic!("padding {padding}, use {at}: nothing to save?"),
            }
            if uses.get() < at {
                break;
            }
        }
        println!("padding {padding}: {refused} refused, {left} left to finish, of {at}");
        assert!(
            refused > 3 && left < refused,
            "padding {padding}: {refused}, {left} of {at}"
        );
    }
}

/// The same from the system itself: the file held by another handle that does not share it, then
/// one that shares it for reading only, then one that locks it. The form does not open on a file
/// it cannot read, and a save says why.
#[cfg(windows)]
#[test]
fn a_file_windows_refuses_for_another_program_is_said_to_be_in_use() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = scratch("held-really");
    let path = track(&root);
    let original = mp3(400);
    fs::write(&path, &original).unwrap();
    let seen = tagform::read(&path).unwrap();
    let edits = title("New title");
    let save = || tagform::save(&recovery(&root), &path, KEY, &edits, &seen);
    let in_use = || s::file_in_use().to_string();
    const SHARE_READ: u32 = 1;

    let held = fs::File::options().read(true).share_mode(0).open(&path);
    assert_eq!(tagform::read(&path), Err(in_use()), "not shared");
    assert_eq!(save(), Saved::Failed(in_use()), "not shared");
    drop(held.unwrap());

    let held = fs::File::options()
        .read(true)
        .share_mode(SHARE_READ)
        .open(&path);
    assert!(tagform::read(&path).is_ok(), "shared for reading");
    assert_eq!(save(), Saved::Failed(in_use()), "shared for reading");
    drop(held.unwrap());

    let held = fs::File::options().write(true).open(&path).unwrap();
    held.lock().unwrap();
    assert_eq!(tagform::read(&path), Err(in_use()), "locked");
    assert_eq!(save(), Saved::Failed(in_use()), "locked");
    drop(held);

    assert_eq!(fs::read(&path).unwrap(), original, "left as it was");
    assert_eq!(save(), Saved::Done, "let go");
    fs::remove_dir_all(&root).unwrap();
}
