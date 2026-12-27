// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What the tag saves note of themselves (`lj_core::tag_saves`), by which a song keeps its
//! analysis and its loudness: a save in place and one that writes the file anew, several in a
//! row, one cut off at any write and finished later, and files another program changed. Temp
//! folders and synthetic files only.

use std::cell::Cell;
use std::fs;
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, UNIX_EPOCH};

use lj_core::tag_saves::{Revision, TagSaves};
use lj_tags::tag_io::RandomAccessSource;
use lj_tags::tag_model::TagEdits;
use lj_tags::write::{FileRecoveryDirectory, FileTargetFile, TargetFile};

use super::super::interrupted::{self, Finished};
use super::{read, save, write_into, Saved};

const KEY: &str = "song";

/// An ID3v2.3 MP3 with `padding` zero bytes after its title, then MPEG frames. Dated long ago:
/// a save of it has another time.
fn song(root: &Path, padding: usize) -> PathBuf {
    let mut body = b"TIT2\0\0\0\x04\0\0\0Old".to_vec();
    body.extend(vec![0; padding]);
    let mut bytes = b"ID3\x03\0\0\0\0".to_vec();
    bytes.extend([(body.len() >> 7) as u8, (body.len() & 0x7F) as u8]);
    bytes.extend(body);
    for i in 0..60usize {
        bytes.extend([0xFF, 0xFB, 0x90, 0x64]);
        bytes.extend((0..413).map(|k| ((i * 31 + k) % 251) as u8));
    }
    let path = root.join("song.mp3");
    fs::write(&path, bytes).unwrap();
    date(&path, 0);
    path
}

fn date(path: &Path, seconds: u64) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000 + seconds))
        .unwrap();
}

fn scratch(tag: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("lj-tag-saves-{}-{n}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("data")).unwrap();
    d
}

fn recovery(root: &Path) -> PathBuf {
    interrupted::recovery_dir(&root.join("data"))
}

fn now(path: &Path) -> Revision {
    Revision::of(path).unwrap()
}

/// What the notes say the file at `path` was before it became what it is.
fn before(root: &Path, path: &Path) -> Vec<Revision> {
    let noted = TagSaves::in_dir(&root.join("data")).read();
    noted.before(KEY, now(path))
}

fn title(text: &str) -> TagEdits {
    TagEdits {
        title: Some(text.to_string()),
        ..TagEdits::default()
    }
}

fn save_title(root: &Path, path: &Path, text: &str) -> Saved {
    save(
        &recovery(root),
        path,
        KEY,
        &title(text),
        &read(path).unwrap(),
    )
}

#[test]
fn a_save_notes_what_the_file_was_and_what_it_became() {
    for padding in [200, 0] {
        let root = scratch("noted");
        let path = song(&root, padding);
        let first = now(&path);
        assert_eq!(save_title(&root, &path, "A first new title"), Saved::Done);
        assert_ne!(now(&path), first);
        assert_eq!(before(&root, &path), [first], "padding {padding}");
        // Nothing to change: nothing written, nothing noted.
        let notes = root.join("data").join(lj_core::tag_saves::FILE_NAME);
        let noted = fs::read(&notes).unwrap();
        assert_eq!(
            save_title(&root, &path, "A first new title"),
            Saved::Nothing
        );
        assert_eq!(fs::read(&notes).unwrap(), noted);
        // A second one leads back through the first.
        assert_eq!(
            save_title(&root, &path, "And yet another title"),
            Saved::Done
        );
        assert_eq!(before(&root, &path).last(), Some(&first));
        // Another program writes the file, then we do: what it was before that is another sound.
        date(&path, 50);
        assert!(before(&root, &path).is_empty());
        let theirs = now(&path);
        assert_eq!(
            save_title(&root, &path, "The last title of them"),
            Saved::Done
        );
        assert_eq!(before(&root, &path), [theirs]);
        fs::remove_dir_all(&root).unwrap();
    }
}

/// The track: the program dies before its `at`-th write (from 1), or another program changes the
/// file when it is first read.
struct Track {
    file: FileTargetFile,
    at: u32,
    writes: Rc<Cell<u32>>,
    changed: Option<PathBuf>,
    read: Cell<bool>,
}

impl Track {
    fn step(&self) {
        self.writes.set(self.writes.get() + 1);
        if self.writes.get() == self.at {
            // Not `panic!`: nothing is wrong, and nothing is to be printed.
            panic::resume_unwind(Box::new(()));
        }
    }
}

impl RandomAccessSource for Track {
    fn len(&self) -> u64 {
        self.file.len()
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        if !self.read.replace(true) {
            if let Some(path) = &self.changed {
                date(path, 70);
            }
        }
        self.file.read_at(offset, buf)
    }
}

impl TargetFile for Track {
    fn write_at(&self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        self.step();
        self.file.write_at(offset, bytes)
    }
    fn set_len(&self, length: u64) -> io::Result<()> {
        self.step();
        self.file.set_len(length)
    }
    fn force(&self) -> io::Result<()> {
        self.file.force()
    }
}

/// Saves a longer title; `None` when the program died of it. And the writes it came to.
fn save_through(root: &Path, path: &Path, at: u32, changed: bool) -> (Option<Saved>, u32) {
    let seen = read(path).unwrap();
    fs::create_dir_all(recovery(root)).unwrap();
    let dir = FileRecoveryDirectory::new(recovery(root));
    let writes = Rc::new(Cell::new(0));
    let track = Track {
        file: FileTargetFile::open(path).unwrap(),
        at,
        writes: Rc::clone(&writes),
        changed: changed.then(|| path.to_path_buf()),
        read: Cell::new(false),
    };
    let edits = title("A title longer than the old one");
    let saved = panic::catch_unwind(AssertUnwindSafe(|| {
        write_into(track, &dir, path, KEY, &edits, &seen, false).0
    }));
    (saved.ok(), writes.get())
}

#[test]
fn a_save_cut_off_at_any_write_and_finished_later_is_noted() {
    for padding in [200, 0] {
        for settled in [false, true] {
            let mut at = 0;
            loop {
                at += 1;
                let what = format!("padding {padding}, write {at}, settled {settled}");
                let root = scratch("cut");
                let path = song(&root, padding);
                let first = now(&path);
                let (saved, writes) = save_through(&root, &path, at, false);
                if writes < at {
                    assert_eq!(saved, Some(Saved::Done), "{what}");
                    fs::remove_dir_all(&root).unwrap();
                    break;
                }
                assert_eq!(saved, None, "{what}");
                if now(&path) != first {
                    assert!(before(&root, &path).is_empty(), "{what}: not finished yet");
                }
                let finished = if settled {
                    interrupted::settle_key(&recovery(&root), KEY, &path)
                } else {
                    interrupted::finish(&recovery(&root), &[(KEY.into(), path.clone())])[0].1
                };
                assert!(
                    matches!(finished, Finished::Recovered | Finished::Restored),
                    "{what}: {finished:?}"
                );
                if now(&path) != first {
                    // With room for the title it is a patch, and the rest of the file is not looked at.
                    let known = if padding == 0 { vec![first] } else { vec![] };
                    assert_eq!(before(&root, &path), known, "{what}");
                }
                fs::remove_dir_all(&root).unwrap();
            }
            assert!(at > 1);
        }
    }
}

/// Unix only: Windows does not let another program write a file that is being saved.
#[cfg(unix)]
#[test]
fn a_file_changed_while_it_is_saved_is_not_taken_for_the_one_before() {
    let root = scratch("meanwhile");
    let path = song(&root, 200);
    let (saved, _) = save_through(&root, &path, 0, true);
    assert_eq!(saved, Some(Saved::Done));
    assert!(before(&root, &path).is_empty());
    fs::remove_dir_all(&root).unwrap();
}
