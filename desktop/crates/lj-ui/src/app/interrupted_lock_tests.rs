// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The lock of the tag saves ([`store`]) while a half-saved file is looked at: a drive that does
//! not answer holds up no save of a song on another. The looks are the tests' own; each lets go
//! when its test fails, too.

use std::cell::Cell;
use std::sync::mpsc::channel;
use std::time::Duration;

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

#[test]
fn a_song_is_saved_while_the_drive_of_a_half_saved_one_does_not_answer() {
    let root = scratch("read");
    let (recovery, path) = (
        recovery_dir(&root.join("data")),
        root.join("music/half.mp3"),
    );
    cut_off(&recovery, &path, 200, "w1");
    let saved = Cell::new(None);
    let read = read_looking(&recovery, true, &HashMap::new(), &|tr, records, path| {
        saved.set(Some(another_song_is_saved(&root)));
        look(tr, records, path)
    });
    assert_eq!(saved.get(), Some(true), "the save waited for the look");
    // The other song's save, come and gone meanwhile, changes nothing of what is said.
    assert_eq!(read.records.map(|r| r.len()), Some(1));
    assert_eq!(read.there, HashMap::from([(KEY.to_string(), true)]));
    assert!(read.whole.is_empty(), "half written");
}

#[test]
fn a_look_at_a_file_saved_again_meanwhile_does_not_count() {
    let root = scratch("again");
    let (recovery, path) = (
        recovery_dir(&root.join("data")),
        root.join("music/half.mp3"),
    );
    cut_off(&recovery, &path, 200, "w1");
    let looks = Cell::new(0);
    let read = read_looking(&recovery, false, &HashMap::new(), &|tr, records, at| {
        looks.set(looks.get() + 1);
        if looks.get() > 1 {
            return look(tr, records, at);
        }
        // Seen whole; then finished, and another save of it cut off.
        let done = finish(&recovery, &[(KEY.into(), path.clone())]);
        assert!(done[0].1.finished(), "{done:?}");
        cut_off(&recovery, &path, 200, "w2");
        Look {
            there: Some(false),
            whole: true,
        }
    });
    assert_eq!(looks.get(), 2);
    assert_eq!(read.records.unwrap()[0].write_id, "w2");
    assert_eq!(read.there, HashMap::from([(KEY.to_string(), true)]));
    assert!(read.whole.is_empty());

    // Finished meanwhile: nothing waits, and nothing is said of the file.
    let read = read_looking(&recovery, false, &HashMap::new(), &|_, _, _| {
        finish(&recovery, &[(KEY.into(), path.clone())]);
        Look {
            there: Some(false),
            whole: false,
        }
    });
    assert_eq!(read.records, Some(Vec::new()));
    assert!(read.there.is_empty() && read.whole.is_empty());
}

#[test]
fn a_song_is_saved_while_a_finish_or_a_forget_waits_for_its_drive() {
    let root = scratch("finish");
    let (recovery, path) = (
        recovery_dir(&root.join("data")),
        root.join("music/half.mp3"),
    );
    let asked = Cell::new(0);
    let ask = |at: &Path| {
        assert_eq!(at, path);
        asked.set(asked.get() + 1);
        assert!(another_song_is_saved(&root), "the save waited");
    };
    cut_off(&recovery, &path, 200, "w1");
    let files = [(KEY.to_string(), path.clone())];
    let done = finish_looking(&recovery, &files, &|| false, &ask);
    assert_eq!(done[0].1, Finished::Restored);
    cut_off(&recovery, &path, 200, "w2");
    let forgot = forget_looking(&recovery, KEY, Some(&path), &ask);
    assert_eq!(forgot, Forgot::Finished(Finished::Restored));
    assert_eq!((asked.get(), open(&recovery)), (2, 0));
}
