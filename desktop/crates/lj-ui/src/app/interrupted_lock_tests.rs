// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A half-saved file on a drive that does not answer: it holds up no save of a song on another
//! ([`store`]), and neither the other files' looks nor their Finish and Forget. The looks are the
//! tests' own; each lets go when its test fails, too.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::mpsc::{Receiver, Sender};

use lj_tags::tag_model::TagEdits;
use lj_tags::write::DurableWriter;

use super::super::tagform::{self, Saved};
use super::*;

/// Only there so that a broken run ends.
const NEVER: Duration = Duration::from_secs(30);

const KEY: &str = "half saved";

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("lj-tag-lock-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    crate::test_wait::gone_after_test(&root);
    std::fs::create_dir_all(root.join("music")).unwrap();
    root
}

/// An ID3v2.3 MP3 with `padding` zero bytes after its title, then MPEG frames.
fn mp3(padding: usize) -> Vec<u8> {
    let mut body = b"TIT2\0\0\0\x04\0\0\0Old".to_vec();
    body.resize(body.len() + padding, 0);
    let size = body.len();
    let mut out = b"ID3\x03\0\0".to_vec();
    out.extend([0, 0, (size >> 7) as u8, (size & 0x7F) as u8]);
    out.extend(body);
    for _ in 0..60 {
        out.extend([0xFF, 0xFB, 0x90, 0x64]);
        out.resize(out.len() + 413, 7);
    }
    out
}

fn title(new: &str) -> TagEdits {
    TagEdits {
        title: Some(new.into()),
        ..TagEdits::default()
    }
}

/// The track, whose storage takes nothing more once a save has written into it: the save can be
/// neither finished nor undone, as when its drive goes away.
struct Lost {
    file: FileTargetFile,
    gone: Cell<bool>,
}

impl Lost {
    fn answer(&self) -> io::Result<()> {
        if self.gone.get() {
            return Err(io::Error::other("the drive went away"));
        }
        Ok(())
    }
}

impl RandomAccessSource for Lost {
    fn len(&self) -> u64 {
        self.file.len()
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.answer()?;
        self.file.read_at(offset, buf)
    }
}

impl TargetFile for Lost {
    fn write_at(&self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        self.answer()?;
        self.gone.set(true);
        self.file.write_at(offset, &bytes[..bytes.len() / 2])?;
        self.answer()
    }
    fn set_len(&self, length: u64) -> io::Result<()> {
        self.answer()?;
        self.file.set_len(length)
    }
    fn force(&self) -> io::Result<()> {
        self.answer()?;
        self.file.force()
    }
}

/// A save of the file at `path` cut off at its first write, as the save `id`.
fn cut_off(recovery: &Path, path: &Path, padding: usize, id: &str) {
    std::fs::write(path, mp3(padding)).unwrap();
    std::fs::create_dir_all(recovery).unwrap();
    let dir = FileRecoveryDirectory::new(recovery);
    let target = Lost {
        file: FileTargetFile::open(path).unwrap(),
        gone: Cell::new(false),
    };
    let writer = DurableWriter::new(&dir, || id.to_string(), None);
    let _ = writer.write(
        KEY,
        &target,
        &title("New"),
        None,
        Some(&path.to_string_lossy()),
    );
    assert_eq!(open(recovery), 1, "{id}");
}

fn open(recovery: &Path) -> usize {
    let dir = FileRecoveryDirectory::new(recovery);
    let open = TagRecovery::new(&dir, None).pending().unwrap();
    open.len()
}

/// Saves the tags of another song from a thread of its own, as the window does; whether that
/// ended while the caller, a look at the half-saved file, went on.
fn another_song_is_saved(root: &Path) -> bool {
    let (recovery, path) = (
        recovery_dir(&root.join("data")),
        root.join("music/good.mp3"),
    );
    std::fs::write(&path, mp3(200)).unwrap();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let seen = tagform::read(&path).unwrap();
        let saved = tagform::save(&recovery, &path, "good", &title("Mine"), &seen);
        let _ = tx.send(matches!(saved, Saved::Done));
    });
    rx.recv_timeout(NEVER).unwrap_or(false)
}

/// Drives of a test's own: no other test asks through them. They have all the time there is.
fn drives() -> Drives {
    Drives {
        no_answer: NEVER * 4,
        out: Box::leak(Box::default()),
        ..Drives::real()
    }
}

/// [`drives`] on which the look `look` is made.
fn looking(
    look: impl Fn(&TagRecovery, &[JournalRecord], Option<&Path>, &Progress) -> Look
        + Send
        + Sync
        + 'static,
) -> Drives {
    Drives {
        look: Arc::new(look),
        ..drives()
    }
}

/// The half-saved file of a test, in its folder.
fn half(root: &Path) -> (PathBuf, PathBuf) {
    let path = root.join("music/half.mp3");
    (recovery_dir(&root.join("data")), path)
}

#[test]
fn a_song_is_saved_while_the_drive_of_a_half_saved_one_does_not_answer() {
    let root = scratch("read");
    let (recovery, path) = half(&root);
    cut_off(&recovery, &path, 200, "w1");
    let saved = Arc::new(AtomicBool::new(false));
    let drives = looking({
        let (saved, root) = (saved.clone(), root.clone());
        move |tr, records, path, read| {
            saved.store(another_song_is_saved(&root), Ordering::SeqCst);
            look(tr, records, path, read)
        }
    });
    let read = read_asking(&recovery, true, &HashMap::new(), &drives);
    assert!(saved.load(Ordering::SeqCst), "the save waited for the look");
    // The other song's save, come and gone meanwhile, changes nothing of what is said.
    assert_eq!(read.records.map(|r| r.len()), Some(1));
    assert_eq!(read.there, HashMap::from([(KEY.to_string(), true)]));
    assert!(read.whole.is_empty(), "half written");
}

#[test]
fn a_look_at_a_file_saved_again_meanwhile_does_not_count() {
    let root = scratch("again");
    let (recovery, path) = half(&root);
    cut_off(&recovery, &path, 200, "w1");
    let looks = Arc::new(AtomicUsize::new(0));
    let again = looking({
        let (looks, recovery, path) = (looks.clone(), recovery.clone(), path.clone());
        move |tr, records, at, read| {
            if looks.fetch_add(1, Ordering::SeqCst) > 0 {
                return look(tr, records, at, read);
            }
            // Seen whole; then finished, and another save of it cut off.
            let done = finish(&recovery, &[(KEY.into(), path.clone())]);
            assert!(done[0].1.finished(), "{done:?}");
            cut_off(&recovery, &path, 200, "w2");
            Look {
                there: Some(false),
                whole: true,
            }
        }
    });
    let read = read_asking(&recovery, false, &HashMap::new(), &again);
    assert_eq!(looks.load(Ordering::SeqCst), 2);
    assert_eq!(read.records.unwrap()[0].write_id, "w2");
    assert_eq!(read.there, HashMap::from([(KEY.to_string(), true)]));
    assert!(read.whole.is_empty());

    // Finished meanwhile: nothing waits, and nothing is said of the file.
    let finished = looking({
        let (recovery, path) = (recovery.clone(), path.clone());
        move |_, _, _, _| {
            finish(&recovery, &[(KEY.into(), path.clone())]);
            Look {
                there: Some(false),
                whole: false,
            }
        }
    });
    let read = read_asking(&recovery, false, &HashMap::new(), &finished);
    assert_eq!(read.records, Some(Vec::new()));
    assert!(read.there.is_empty() && read.whole.is_empty());
}

#[test]
fn a_song_is_saved_while_a_finish_or_a_forget_waits_for_its_drive() {
    let root = scratch("finish");
    let (recovery, path) = half(&root);
    let asked = Arc::new(AtomicUsize::new(0));
    let drives = Drives {
        touch: Arc::new({
            let (asked, root) = (asked.clone(), root.clone());
            move |_| {
                if another_song_is_saved(&root) {
                    asked.fetch_add(1, Ordering::SeqCst);
                }
            }
        }),
        ..drives()
    };
    cut_off(&recovery, &path, 200, "w1");
    let files = [(KEY.to_string(), path.clone())];
    let done = finish_asking(&recovery, &files, &|| false, &drives);
    assert_eq!(done[0].1, Finished::Restored);
    cut_off(&recovery, &path, 200, "w2");
    let forgot = forget_asking(&recovery, KEY, Some(&path), &drives);
    assert_eq!(forgot, Forgot::Finished(Finished::Restored));
    assert_eq!(asked.load(Ordering::SeqCst), 2, "the save waited");
    assert_eq!(open(&recovery), 0);
}

/// A drive that does not answer until the test lets it, or ends.
struct Dead {
    let_go: Option<Sender<()>>,
    waits: Arc<Mutex<Receiver<()>>>,
    /// How often it was asked.
    asked: Arc<AtomicUsize>,
}

impl Dead {
    fn new() -> Dead {
        let (tx, rx) = channel();
        Dead {
            let_go: Some(tx),
            waits: Arc::new(Mutex::new(rx)),
            asked: Arc::default(),
        }
    }

    /// Drives with a short patience, where the file at `path` is on this one.
    fn drives(&self, path: &Path) -> Drives {
        let (waits, asked, dead) = (self.waits.clone(), self.asked.clone(), path.to_path_buf());
        let wait = Arc::new(move |at: &Path| {
            if at == dead {
                asked.fetch_add(1, Ordering::SeqCst);
                let _ = waits.lock().unwrap_or_else(PoisonError::into_inner).recv();
            }
        });
        let first = wait.clone();
        Drives {
            no_answer: Duration::from_secs(3),
            look: Arc::new(move |tr, records, path, read| {
                if let Some(path) = path {
                    first(path);
                }
                look(tr, records, path, read)
            }),
            touch: Arc::new(move |path| {
                wait(path);
                touch(path);
            }),
            ..drives()
        }
    }

    /// The drive answers again, and what was asked of it has ended.
    fn back(&mut self, drives: &Drives) {
        self.let_go = None;
        while !drives.out.files().is_empty() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// A second half-saved file: the records of [`cut_off`] name the first.
const OTHER: &str = "other half";

fn cut_off_other(recovery: &Path, path: &Path) {
    let aside = recovery.with_file_name("other-recovery");
    cut_off(&aside, path, 200, "w9");
    let dir = FileRecoveryDirectory::new(&aside);
    let record = TagRecovery::new(&dir, None).pending().unwrap().remove(0);
    for file in std::fs::read_dir(&aside).unwrap() {
        let file = file.unwrap();
        std::fs::rename(file.path(), recovery.join(file.file_name())).unwrap();
    }
    let renamed = JournalRecord {
        target: OTHER.into(),
        ..record
    };
    let dir = FileRecoveryDirectory::new(recovery);
    lj_tags::write::Journal::new(&dir).append(&renamed).unwrap();
}

#[test]
fn a_drive_that_does_not_answer_keeps_no_other_file_from_being_shown_and_finished() {
    let root = scratch("dead");
    let (recovery, path) = half(&root);
    let good = root.join("music/good half.mp3");
    cut_off(&recovery, &path, 200, "w1");
    cut_off_other(&recovery, &good);
    let before = std::fs::read(&path).unwrap();
    let mut dead = Dead::new();
    let drives = dead.drives(&path);

    // However often it is read: both files wait, the one is there, of the other nothing is known,
    // and one thread waits for its drive.
    for _ in 0..20 {
        let read = read_asking(&recovery, true, &HashMap::new(), &drives);
        assert_eq!(read.records.map(|r| r.len()), Some(2));
        assert_eq!(read.there, HashMap::from([(OTHER.to_string(), true)]));
        assert!(read.whole.is_empty());
    }
    assert_eq!(dead.asked.load(Ordering::SeqCst), 1);

    // Finish now ends with the one and leaves the other; Forget gives nothing up.
    let files = [
        (KEY.to_string(), path.clone()),
        (OTHER.to_string(), good.clone()),
    ];
    let done = finish_asking(&recovery, &files, &|| false, &drives);
    assert_eq!(done[0].1, Finished::Waiting);
    assert_eq!(done[1].1, Finished::Restored);
    assert_eq!(std::fs::read(&good).unwrap(), mp3(200));
    let forget = || forget_asking(&recovery, KEY, Some(&path), &drives);
    assert_eq!(forget(), Forgot::NotForgotten);
    assert_eq!(
        (open(&recovery), std::fs::read(&path).unwrap()),
        (1, before)
    );
    assert_eq!(dead.asked.load(Ordering::SeqCst), 1);

    // The drive is back: the file is asked as any other.
    dead.back(&drives);
    let read = read_asking(&recovery, true, &HashMap::new(), &drives);
    assert_eq!(read.there, HashMap::from([(KEY.to_string(), true)]));
    assert_eq!(forget(), Forgot::Finished(Finished::Restored));
    assert_eq!(std::fs::read(&path).unwrap(), mp3(200));
}

/// A Finish or a Forget is what first meets the drive, with no look out before it.
#[test]
fn a_finish_and_a_forget_on_a_drive_that_does_not_answer_end_with_nothing_done() {
    let root = scratch("dead-finish");
    let (recovery, path) = half(&root);
    cut_off(&recovery, &path, 200, "w1");
    let before = std::fs::read(&path).unwrap();
    let files = [(KEY.to_string(), path.clone())];
    let finish = |d: &Drives| finish_asking(&recovery, &files, &|| false, d)[0].1;
    let forget = |d: &Drives| forget_asking(&recovery, KEY, Some(&path), d);
    let (one, two) = (Dead::new(), Dead::new());
    assert_eq!(finish(&one.drives(&path)), Finished::Waiting);
    assert_eq!(forget(&two.drives(&path)), Forgot::NotForgotten);
    assert_eq!(
        (open(&recovery), std::fs::read(&path).unwrap()),
        (1, before)
    );
}

#[test]
fn a_late_answer_is_not_taken_for_the_next_one() {
    let path = Path::new("a file");
    let mut dead = Dead::new();
    let drives = dead.drives(path);
    let wait = drives.touch.clone();
    let late = drives.answer(path, move |_| {
        wait(Path::new("a file"));
        "late"
    });
    assert_eq!(late, None);
    assert_eq!(drives.answer(path, |_| "not asked"), None);
    dead.back(&drives);
    let patient = Drives {
        no_answer: NEVER,
        ..drives
    };
    assert_eq!(patient.answer(path, |_| "now"), Some("now"));
}

/// Two ask a file at once, as a read and a Forget may: the second waits for the first's answer and
/// then has its own, and is not told that the drive is dead.
#[test]
fn a_file_being_asked_is_asked_again_once_it_has_answered() {
    let path = Path::new("a file");
    let drives = drives();
    let (go, wait) = channel::<()>();
    let (begun, has_begun) = channel();
    let first = std::thread::spawn({
        let drives = drives.clone();
        move || {
            drives.answer(path, move |_| {
                begun.send(()).unwrap();
                let _ = wait.recv();
                "first"
            })
        }
    });
    has_begun.recv().unwrap();
    let second = std::thread::spawn({
        let drives = drives.clone();
        move || drives.answer(path, |_| "second")
    });
    // Time to come as far as the first; on a slow machine it comes later, to the same end.
    std::thread::sleep(Duration::from_millis(100));
    drop(go);
    assert_eq!(first.join().unwrap(), Some("first"));
    assert_eq!(second.join().unwrap(), Some("second"));
    assert!(drives.out.files().is_empty());
}

/// A look longer than the limit is waited for as long as pieces of the file come.
#[test]
fn a_slow_drive_that_goes_on_giving_is_waited_for() {
    // The limit runs out `waits` times; in the first `pieces` of them a piece came.
    let look = |waits: usize, pieces: usize| {
        let (read, mut n) = (Progress::default(), 0);
        wait_while_read(&read, || {
            n += 1;
            if n <= pieces {
                read.step();
            }
            if n <= waits {
                Err(RecvTimeoutError::Timeout)
            } else {
                Ok("looked at")
            }
        })
    };
    assert_eq!(look(0, 0), Some("looked at"));
    assert_eq!(look(50, 50), Some("looked at"));
    assert_eq!(look(50, 49), None);
    // The pieces of a whole look are counted.
    let root = scratch("pieces");
    let path = root.join("music/big.mp3");
    std::fs::write(&path, vec![1; 3 * PIECE + 1]).unwrap();
    let read = Progress::default();
    let track = Followed {
        track: open_to_read(&path).unwrap(),
        read: &read,
    };
    let mut bytes = vec![0; 3 * PIECE + 1];
    track.read_at(0, &mut bytes).unwrap();
    assert!(read.steps() == 4 && bytes.iter().all(|b| *b == 1));
}
