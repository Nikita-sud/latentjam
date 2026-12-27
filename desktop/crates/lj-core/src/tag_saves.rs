// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The program's own tag saves, noted in the data folder. A save changes a file's size and time,
//! by which its sound vector and its measured loudness are kept, and not its sound: with the note
//! they are found again under what the file was before (the phone's `AudioCarryOverStore`).
//!
//! One line per event, only ever added to the end: `begun-v1|<old>|<id>` just before a save
//! writes its first byte, `saved-v1|<old>|<new>|<id>` once the file is known to be whole again,
//! where `<old>` and `<new>` are `<size>:<time in ms>` and the id is in hex. A save cut off leaves
//! the first alone, and whoever finishes it adds the second.
//!
//! A line says what was true of two states of one file and stays true, so none is taken out when
//! it has been used: the analysis process and the player read the file each in its own time, and
//! neither writes it. Past [`MAX_BYTES`] the beginnings of ended saves go, then the oldest. A line lost, damaged or never written
//! costs one more analysis; one that is no longer of use names a state the file does not have.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::UNIX_EPOCH;

use crate::atomic_file;

/// The file's name in the data folder.
pub const FILE_NAME: &str = "tag-saves.txt";

/// Past it the file is made shorter ([`TagSaves::shorten`]). It holds one edit of a very large
/// library: the line of an ended save is some 250 bytes for a path of 100 letters, 450 where a
/// letter takes two bytes, so more than 50,000 of the longer ones.
pub const MAX_BYTES: u64 = 32 * 1024 * 1024;

const BEGUN: &str = "begun-v1";
const SAVED: &str = "saved-v1";

/// One writer at a time: a line is added whole, and none is added while the older half goes.
static WRITING: Mutex<()> = Mutex::new(());

/// A file's size and modification time, as a scan keeps them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Revision {
    pub size: u64,
    pub mtime_ms: i64,
}

impl Revision {
    /// Of the file at `path` now; `None` when the system does not tell.
    pub fn of(path: &Path) -> Option<Revision> {
        let md = fs::metadata(path).ok()?;
        let mtime_ms = match md.modified().ok()?.duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_millis() as i64,
            Err(e) => -(e.duration().as_millis() as i64),
        };
        Some(Revision {
            size: md.len(),
            mtime_ms,
        })
    }

    fn text(self) -> String {
        format!("{}:{}", self.size, self.mtime_ms)
    }

    fn parse(text: &str) -> Option<Revision> {
        let (size, mtime_ms) = text.split_once(':')?;
        Some(Revision {
            size: size.parse().ok()?,
            mtime_ms: mtime_ms.parse().ok()?,
        })
    }
}

/// The notes of one data folder. Making one reads nothing.
#[derive(Clone, Debug)]
pub struct TagSaves {
    path: PathBuf,
}

impl TagSaves {
    pub fn in_dir(data: &Path) -> TagSaves {
        TagSaves {
            path: data.join(FILE_NAME),
        }
    }

    /// A save of the song `id` is about to write its first byte into the file, which is `old`.
    pub fn begin(&self, id: &str, old: Revision) {
        // Not forced to the disk: a line lost with the power costs one more analysis.
        self.add(&format!("{BEGUN}|{}|{}\n", old.text(), hex(id)), false);
    }

    /// The save that began with `old` ended with a whole file, now `new`: the edit, or what was
    /// there before it put back.
    pub fn saved(&self, id: &str, old: Revision, new: Revision) {
        if old != new {
            let line = format!("{SAVED}|{}|{}|{}\n", old.text(), new.text(), hex(id));
            self.add(&line, true);
        }
    }

    /// An interrupted save of `id` was finished, either way, and the file is whole and `new`.
    /// `sizes`: how long the interrupted saves say the file was before them; a begun save of
    /// another length is not one of them.
    pub fn finished(&self, id: &str, sizes: &[u64], new: Revision) {
        let old = self.read().open(id).filter(|old| sizes.contains(&old.size));
        if let Some(old) = old {
            self.saved(id, old, new);
        }
    }

    /// What is noted. A damaged line is passed over, and a last one cut short; a file that is not
    /// there or cannot be read notes nothing.
    pub fn read(&self) -> Noted {
        let mut noted = Noted::default();
        for line in self.text().unwrap_or_default().lines() {
            if let Some((id, note)) = parse(line) {
                noted.0.entry(id).or_default().push(note);
            }
        }
        noted
    }

    /// The whole lines of the file, the newest [`MAX_BYTES`] of it at most.
    fn text(&self) -> io::Result<String> {
        let mut file = File::open(&self.path)?;
        let skipped = file.metadata()?.len().saturating_sub(MAX_BYTES);
        file.seek(SeekFrom::Start(skipped))?;
        let mut bytes = Vec::new();
        file.take(MAX_BYTES).read_to_end(&mut bytes)?;
        let end = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        bytes.truncate(end);
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn add(&self, line: &str, force: bool) {
        let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
        let added = || -> io::Result<()> {
            if let Some(dir) = self.path.parent() {
                fs::create_dir_all(dir)?;
            }
            let mut file = File::options()
                .read(true)
                .append(true)
                .create(true)
                .open(&self.path)?;
            let mut last = *b"\n";
            if file.metadata()?.len() > 0 {
                file.seek(SeekFrom::End(-1))?;
                file.read_exact(&mut last)?;
            }
            // A line cut short is closed so that it never reads as a whole one.
            let start = if last == *b"\n" { "" } else { "|\n" };
            file.write_all(format!("{start}{line}").as_bytes())?;
            if force {
                atomic_file::sync(&file)?;
            }
            let length = file.metadata()?.len();
            drop(file);
            if length > MAX_BYTES {
                self.shorten()?;
            }
            Ok(())
        };
        if let Err(e) = added() {
            eprintln!("[tags] a save could not be noted, its song may be analysed again: {e}");
        }
    }

    /// Leaves out each `begun` line that another of its song follows, which nobody reads again,
    /// and, where that is not enough, the older half.
    fn shorten(&self) -> io::Result<()> {
        let whole = self.text()?;
        let mut followed = HashSet::new();
        let mut lines: Vec<&str> = Vec::new();
        for line in whole.lines().rev() {
            let id = line.rsplit('|').next().unwrap_or_default();
            if followed.insert(id) || !line.starts_with(BEGUN) {
                lines.push(line);
            }
        }
        let mut text = String::with_capacity(whole.len());
        for line in lines.iter().rev() {
            text.push_str(line);
            text.push('\n');
        }
        if (text.len() as u64) < MAX_BYTES / 4 * 3 {
            return atomic_file::write(&self.path, text.as_bytes());
        }
        let half = text.len() / 2;
        // By bytes: the middle may fall into a letter of a damaged line.
        let cut = text.as_bytes()[half..].iter().position(|b| *b == b'\n');
        let from = cut.map_or(text.len(), |at| half + at + 1);
        atomic_file::write(&self.path, &text.as_bytes()[from..])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Note {
    Begun(Revision),
    Saved { old: Revision, new: Revision },
}

/// What [`TagSaves::read`] found, by song, the oldest first.
#[derive(Clone, Debug, Default)]
pub struct Noted(HashMap<String, Vec<Note>>);

impl Noted {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// What the file of `id` was before the saves that led to it as it is `now`, the latest
    /// first, with the same sound each time. Empty when no save of ours left the file as it is:
    /// another program has changed it since, or none of ours ever did.
    pub fn before(&self, id: &str, now: Revision) -> Vec<Revision> {
        let mut same = vec![now];
        for note in self.0.get(id).into_iter().flatten().rev() {
            if let Note::Saved { old, new } = note {
                if same.contains(new) && !same.contains(old) {
                    same.push(*old);
                }
            }
        }
        same.remove(0);
        same
    }

    /// What the file of `id` was before its last save, when that has not been told to have ended.
    fn open(&self, id: &str) -> Option<Revision> {
        match self.0.get(id)?.last()? {
            Note::Begun(old) => Some(*old),
            Note::Saved { .. } => None,
        }
    }
}

fn parse(line: &str) -> Option<(String, Note)> {
    let parts: Vec<&str> = line.split('|').collect();
    match parts[..] {
        [BEGUN, old, id] => Some((unhex(id)?, Note::Begun(Revision::parse(old)?))),
        [SAVED, old, new, id] => Some((
            unhex(id)?,
            Note::Saved {
                old: Revision::parse(old)?,
                new: Revision::parse(new)?,
            },
        )),
        _ => None,
    }
}

fn hex(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<String> {
    let digits: Option<Vec<u8>> = text
        .chars()
        .map(|c| c.to_digit(16).map(|d| d as u8))
        .collect();
    let digits = digits.filter(|d| d.len().is_multiple_of(2))?;
    String::from_utf8(digits.chunks(2).map(|d| (d[0] << 4) | d[1]).collect()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests::temp_dir;

    fn at(size: u64, mtime_ms: i64) -> Revision {
        Revision { size, mtime_ms }
    }

    #[test]
    fn saves_that_followed_one_another_lead_back_to_the_first() {
        let dir = temp_dir("tag-saves-chain");
        let saves = TagSaves::in_dir(&dir);
        assert!(saves.read().is_empty());
        let (a, b, c) = (at(10, 1), at(12, -2), at(11, 3));
        saves.begin("é|1", a);
        saves.saved("é|1", a, b);
        saves.saved("other", a, c);
        saves.saved("é|1", b, c);
        let noted = saves.read();
        assert_eq!(noted.before("é|1", c), [b, a]);
        assert_eq!(noted.before("é|1", b), [a]);
        assert!(noted.before("é|1", a).is_empty());
        assert_eq!(noted.before("other", c), [a]);
        // Changed by another program, after the saves or between two of them.
        assert!(noted.before("é|1", at(11, 4)).is_empty());
        saves.saved("é|1", at(11, 4), at(9, 5));
        assert_eq!(saves.read().before("é|1", at(9, 5)), [at(11, 4)]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_interrupted_save_is_noted_by_who_finishes_it() {
        let dir = temp_dir("tag-saves-open");
        let saves = TagSaves::in_dir(&dir);
        let (a, b) = (at(10, 1), at(12, 2));
        // None began.
        saves.finished("x", &[10], b);
        assert!(saves.read().is_empty());
        saves.begin("x", a);
        assert!(saves.read().before("x", b).is_empty());
        // The save finished was of a file of another length.
        saves.finished("x", &[11], b);
        assert!(saves.read().before("x", b).is_empty());
        saves.finished("x", &[10], b);
        assert_eq!(saves.read().before("x", b), [a]);
        // It has ended: nothing is left to finish.
        saves.finished("x", &[10], at(13, 3));
        assert!(saves.read().before("x", at(13, 3)).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn damage_costs_its_own_line_only() {
        let dir = temp_dir("tag-saves-damage");
        let saves = TagSaves::in_dir(&dir);
        let (a, b, c) = (at(10, 1), at(12, 2), at(14, 3));
        saves.saved("x", a, b);
        let path = dir.join(FILE_NAME);
        let good = fs::read(&path).unwrap();
        let bad = b"\xff\xfe\nsaved-v1|1|2|78\nsaved-v1|1:1|2:2|7\nsaved-v1|1:1|2:2|\xc3\xa9\nx\n";
        // The last line lacks its end: it may be a longer one cut short.
        let cut = b"saved-v1|12:2|14:3|78";
        fs::write(&path, [&bad[..], &good[..], &cut[..]].concat()).unwrap();
        assert_eq!(saves.read().before("x", b), [a]);
        assert!(saves.read().before("x", c).is_empty());
        // The next line starts on its own.
        saves.saved("x", b, c);
        assert_eq!(saves.read().before("x", c), [b, a]);
        // A folder in its place: nothing noted, nothing breaks.
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        saves.saved("x", a, b);
        assert!(saves.read().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_grown_too_long_loses_its_older_half() {
        let dir = temp_dir("tag-saves-long");
        let saves = TagSaves::in_dir(&dir);
        let path = dir.join(FILE_NAME);
        let line = format!("{SAVED}|1:1|2:2|{}\n", hex(&"o".repeat(200)));
        let lines = MAX_BYTES as usize / line.len() + 1;
        fs::write(&path, line.repeat(lines)).unwrap();
        saves.saved("new", at(1, 1), at(2, 2));
        let length = fs::metadata(&path).unwrap().len();
        assert!(length < MAX_BYTES * 3 / 5, "{length}");
        let noted = saves.read();
        assert_eq!(noted.before("new", at(2, 2)), [at(1, 1)]);
        assert_eq!(noted.0.len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    /// One edit of very many songs: none is forgotten for the lines of saves that ended.
    #[test]
    fn the_beginnings_of_ended_saves_go_before_any_save_does() {
        let dir = temp_dir("tag-saves-many");
        let saves = TagSaves::in_dir(&dir);
        let path = dir.join(FILE_NAME);
        let mut text = String::new();
        let mut songs = 0;
        while text.len() as u64 <= MAX_BYTES {
            let id = hex(&format!("{songs:0>200}"));
            text += &format!("{BEGUN}|1:1|{id}\n{SAVED}|1:1|2:2|{id}\n");
            songs += 1;
        }
        fs::write(&path, text).unwrap();
        saves.begin("open", at(1, 1));
        let length = fs::metadata(&path).unwrap().len();
        assert!(length < MAX_BYTES * 3 / 5, "{length}");
        let noted = saves.read();
        assert_eq!(noted.0.len(), songs + 1);
        for song in [0, songs - 1] {
            let id = format!("{song:0>200}");
            assert_eq!(noted.before(&id, at(2, 2)), [at(1, 1)]);
        }
        assert_eq!(noted.open("open"), Some(at(1, 1)));
        let _ = fs::remove_dir_all(&dir);
    }

    /// The scan's own reading of a file's size and time.
    #[test]
    fn a_revision_is_what_a_scan_keeps() {
        let dir = temp_dir("tag-saves-revision");
        let path = dir.join("a.mp3");
        fs::write(&path, b"12345").unwrap();
        for ms in [1_500_000_000_123i64, -5_000] {
            let span = std::time::Duration::from_millis(ms.unsigned_abs());
            let time = if ms < 0 {
                UNIX_EPOCH - span
            } else {
                UNIX_EPOCH + span
            };
            let file = File::options().write(true).open(&path).unwrap();
            // Some file systems have no time before 1970.
            if file.set_modified(time).is_err() {
                continue;
            }
            drop(file);
            assert_eq!(Revision::of(&path), Some(at(5, ms)));
        }
        assert_eq!(Revision::of(&dir.join("gone")), None);
        let _ = fs::remove_dir_all(&dir);
    }
}
