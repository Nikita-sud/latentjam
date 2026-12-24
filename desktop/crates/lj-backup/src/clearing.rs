// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! "Clear history" finished after a stop. The clearing (`HistoryRecorder::forget` of the player)
//! removes several files one after the other; a power cut or a killed process between two of them
//! used to leave the rest next to an emptied log. So a note ([`MARKER_FILE`]) is on the disk
//! before anything is removed, and goes once everything is; one found at the next start is
//! carried out before anything reads or writes the history ([`finish_at_start`]).
//!
//! The note does not say "clear the history": it names every file there was, with what it held
//! (length and hash) and which file it was (its number in the file system, when it was made, when
//! it last changed). Carrying it out touches only that:
//! * the very file, unchanged, is removed;
//! * the very file with more after what it held (a listen recorded since, by a run that could not
//!   finish the clearing or by an older build, which does not know the note) keeps what came
//!   after, and loses what was to be cleared;
//! * any other file of that name (restored, copied back from elsewhere, begun anew) is not what
//!   was to be cleared, even with the very same bytes: it is left alone, and the window says that
//!   something was kept ([`LeftClearing::Kept`]), for it may still hold what was to go (an older
//!   build that wrote its list anew, a data folder copied from elsewhere).
//!
//! A restore also takes the files it brings back out of the note ([`restored`]), those included
//! that already hold what it would write; one that is undone leaves them in it.
//!
//! What cannot be cleared at the start (a read-only disk, a file held by another program) keeps
//! the note; the program runs on, the window says so once ([`take_left`]), and the clearing is
//! tried again before each write of the data folder ([`crate::device::lock_data`]) and at the
//! next start.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use lj_core::atomic_file;
use lj_history::files::{self, names};
use lj_platform::file_identity::FileIdentity;

use crate::device::{self, Digest};
use crate::engine::Files;

/// The listens that finished while a restore held the log, until they are in it: lines of the
/// log's own format, in the order they finished. Not one of the backup's files
/// ([`crate::engine::FILES`]), so a restore neither replaces nor removes it, and a backup does
/// not carry it: its listens are carried once they are in the log, which they are before the
/// next listen is written and at the next start.
pub const HELD_LISTENS_FILE: &str = "listening_history.held.log";

/// Beside [`HELD_LISTENS_FILE`], as it is: the listens a quit during a restore could not append
/// to that file (it refused them while the program ran too), so the quit need not write them into
/// the log the restore is replacing. Added to the log with that file's, after them.
pub const HELD_LISTENS_SPARE_FILE: &str = "listening_history.held.spare.log";

/// The listen in progress, noted now and then while it plays, for a program that does not live to
/// write it (the phone's `ListenCheckpoint`): one line of the log's own format. There only from a
/// listen's first half minute to its end. In no backup, as [`HELD_LISTENS_FILE`].
pub const CHECKPOINT_FILE: &str = "listening_history.now.log";

/// The files of the data folder that "Clear history" removes or empties. Their damaged copies
/// ([`damaged_copies`]) go with them.
pub const CLEARED_FILES: [&str; 7] = [
    names::LISTENING_HISTORY,
    HELD_LISTENS_FILE,
    HELD_LISTENS_SPARE_FILE,
    CHECKPOINT_FILE,
    names::SMART_IMPRESSIONS,
    names::FAVORITE_TIMES,
    names::FORYOU_IMPRESSIONS,
];

/// The note of a clearing under way; there only until everything it names is cleared.
pub const MARKER_FILE: &str = "history.ljclear";
const HEADER: &str = "ljclear 1";
const END: &str = "end";

/// The copies of [`CLEARED_FILES`] set aside in `dir` (`<name>.bad`, `<name>.bad.2`, ..., as
/// [`atomic_file::keep_aside`] names them), whatever they hold. Files only: a folder or a link of
/// such a name is not the program's.
pub fn damaged_copies(dir: &Path) -> Vec<PathBuf> {
    CLEARED_FILES
        .iter()
        .flat_map(|name| atomic_file::kept_copies(&dir.join(name)))
        .filter(|path| fs::symlink_metadata(path).is_ok_and(|m| m.is_file()))
        .collect()
}

/// Whether a damaged copy can be removed, asked before anything is cleared. A missing one is
/// gone already. On Unix a file that is only write-protected can be: its folder decides, and
/// that the folder takes changes is known from the note written into it ([`begin`]).
#[cfg(not(windows))]
pub fn can_be_removed(path: &Path) -> io::Result<()> {
    const EACCES: i32 = 13;
    match fs::OpenOptions::new().write(true).open(path) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) if e.raw_os_error() == Some(EACCES) => Ok(()),
        Err(e) => Err(e),
    }
}

/// Whether a damaged copy can be removed, asked before anything is cleared: it opens for
/// deleting, which a program that holds it refuses. A missing one is gone already.
#[cfg(windows)]
pub fn can_be_removed(path: &Path) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE: u32 = 0x0001_0000;
    atomic_file::while_busy(
        || match fs::OpenOptions::new().access_mode(DELETE).open(path) {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        },
    )
}

/// A file of the note.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    name: String,
    held: Digest,
    identity: FileIdentity,
}

/// Whether `name` is one the note may name: a cleared file, or a damaged copy of one.
fn may_name(name: &str) -> bool {
    CLEARED_FILES.iter().any(|cleared| {
        name.strip_prefix(cleared)
            .is_some_and(|rest| rest.is_empty() || atomic_file::is_kept_suffix(rest))
    })
}

/// A file's bytes and identity, through one handle; `None` when there is no such file, or what is
/// there is no file.
fn read(path: &Path) -> io::Result<Option<(Vec<u8>, FileIdentity)>> {
    match fs::metadata(path) {
        Ok(m) if m.is_file() => {}
        Ok(_) => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    }
    let mut file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    io::Read::read_to_end(&mut file, &mut bytes)?;
    let identity = FileIdentity::of(&file)?;
    Ok(Some((bytes, identity)))
}

/// In the place of a file's number in the note: it was found not to be what was to be cleared.
const KEPT: &str = "kept";

fn encode(entries: &[Entry]) -> String {
    let mut text = format!("{HEADER}\n");
    for e in entries {
        text.push_str(&format!(
            "{}\t{}\t{}\t{}\n",
            e.name,
            e.held.encode(),
            e.identity.file,
            e.identity.changed
        ));
    }
    text.push_str(END);
    text.push('\n');
    text
}

/// The note's files; `None` for one this build does not read whole (nothing is then cleared).
fn decode(text: &str) -> Option<Vec<Entry>> {
    let mut lines = text.lines();
    if lines.next()? != HEADER {
        return None;
    }
    let mut entries = Vec::new();
    for line in lines {
        if line == END {
            return Some(entries);
        }
        let mut fields = line.split('\t');
        let name = fields.next().filter(|name| may_name(name))?.to_owned();
        let held = Digest::decode(fields.next()?)?;
        let identity = FileIdentity {
            file: fields.next()?.to_owned(),
            changed: fields.next()?.to_owned(),
        };
        if fields.next().is_some() {
            return None;
        }
        entries.push(Entry {
            name,
            held,
            identity,
        });
    }
    None
}

/// The note in `dir`: `None` when there is none, or none this build can read ([`note_there`]).
fn note(dir: &Path) -> io::Result<Option<Vec<Entry>>> {
    let bytes = match fs::read(dir.join(MARKER_FILE)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let entries = std::str::from_utf8(&bytes).ok().and_then(decode);
    if entries.is_none() {
        eprintln!(
            "[history] {} cannot be read: no clearing is finished from it",
            dir.join(MARKER_FILE).display()
        );
    }
    Ok(entries)
}

/// Whether a note is in `dir`, readable or not.
fn note_there(dir: &Path) -> bool {
    fs::symlink_metadata(dir.join(MARKER_FILE)).is_ok()
}

fn write_note(dir: &Path, entries: &[Entry]) -> io::Result<()> {
    if entries.is_empty() {
        return remove_note(dir);
    }
    atomic_file::write(&dir.join(MARKER_FILE), encode(entries).as_bytes())
}

/// [`write_note`] once some of an earlier note is done with: in the note's own place where the
/// folder takes no changes, so the next start does not take the files for those that were to go.
/// (Cut off there it cannot be read, and clears nothing.)
fn rewrite_note(dir: &Path, entries: &[Entry]) -> io::Result<()> {
    write_note(dir, entries).or_else(|error| {
        if error.kind() != io::ErrorKind::PermissionDenied {
            return Err(error);
        }
        let mut file = fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(dir.join(MARKER_FILE))
            .map_err(|_| error)?;
        file.write_all(encode(entries).as_bytes())?;
        atomic_file::sync(&file)
    })
}

fn remove_note(dir: &Path) -> io::Result<()> {
    atomic_file::while_busy(|| files::delete_durably(&dir.join(MARKER_FILE)))
}

/// Notes on the disk what a clearing of `dir` is about to remove, over any earlier note. Called
/// holding [`crate::device::lock_data`], before anything is removed. An error means there is no
/// new note; a file that cannot be read is left out of it (this clearing still tries it).
pub fn begin(dir: &Path) -> io::Result<()> {
    let copies = damaged_copies(dir);
    let names = (CLEARED_FILES.iter().map(|name| dir.join(name))).chain(copies);
    let mut entries = Vec::new();
    for path in names {
        match read(&path) {
            Ok(Some((bytes, identity))) => entries.push(Entry {
                name: (path.file_name().unwrap_or_default())
                    .to_string_lossy()
                    .into_owned(),
                held: Digest::of(&bytes),
                identity,
            }),
            Ok(None) => {}
            Err(e) => eprintln!("[history] {} is not noted: {e}", path.display()),
        }
    }
    write_note(dir, &entries)
}

/// The clearing ended, with everything cleared or with nothing (refused): the note goes. One that
/// cannot be removed is emptied.
pub fn end(dir: &Path) {
    if let Err(e) = rewrite_note(dir, &[]) {
        eprintln!("[history] the note of the clearing stays: {e}");
    }
    unfinished().retain(|left| left.dir != dir);
    lock(&LEFT).retain(|(d, _)| d != dir);
}

/// The clearing left something, and the listener was told: tried again before each write. What
/// it did clear leaves the note, so a file begun anew is not taken for one that was kept. When
/// the note names nothing that is left, there is nothing to try again (and nothing to call
/// finished later): what stays is cleared when the listener asks again.
pub fn leave(dir: &Path) {
    let entries = match note(dir) {
        Ok(entries) => entries.unwrap_or_default(),
        Err(e) => {
            eprintln!("[history] the note of the clearing cannot be read: {e}");
            return register(dir, String::new(), Vec::new());
        }
    };
    let (left, gone): (Vec<_>, Vec<_>) = entries
        .into_iter()
        .partition(|e| !matches!(look(dir, e), Ok(Now::Gone | Now::Other)));
    if left.is_empty() {
        return end(dir);
    }
    if let Err(e) = rewrite_note(dir, &left) {
        eprintln!("[history] the note of the clearing stays as it was: {e}");
    }
    let settled = gone.into_iter().map(|e| (e.name, Did::Cleared)).collect();
    register(dir, String::new(), settled);
}

/// A restore in `dir` brought back the files `brought`: they are no longer to be cleared, whatever
/// they hold. Called holding the data folder's lock. An error means the note still names them.
pub(crate) fn restored(dir: &Path, brought: &[&str]) -> io::Result<()> {
    let Some(mut entries) = note(dir)? else {
        return Ok(());
    };
    let before = entries.len();
    entries.retain(|e| !brought.contains(&e.name.as_str()));
    if entries.len() == before {
        return Ok(());
    }
    write_note(dir, &entries)
}

/// Removes the file at `path`, which is what was to be cleared. One of the history's own files
/// that refuses is emptied in its place, as the clearing itself does; a copy is not.
fn remove(path: &Path, wait: bool) -> io::Result<()> {
    let removed = if wait {
        atomic_file::while_busy(|| files::delete_durably(path))
    } else {
        files::delete_durably(path)
    };
    let own = path
        .file_name()
        .is_some_and(|name| CLEARED_FILES.iter().any(|c| name == *c));
    match removed {
        Err(error) if own => fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(path)
            .and_then(|file| atomic_file::sync(&file))
            .map_err(|_| error),
        other => other,
    }
}

/// What stands now where the note's file was.
enum Now {
    /// No such file, or an empty one.
    Gone,
    /// The very file: its bytes, and where what was added since begins (`None`: nothing was).
    Stands(Vec<u8>, Option<usize>),
    /// Another file, or this one written over: not what was to be cleared.
    Other,
}

fn look(dir: &Path, entry: &Entry) -> io::Result<Now> {
    let path = dir.join(&entry.name);
    let Some((bytes, identity)) = read(&path)? else {
        return Ok(Now::Gone);
    };
    let held = usize::try_from(entry.held.len).unwrap_or(usize::MAX);
    let as_it_was = bytes.len() == held && identity == entry.identity;
    let grown = bytes.len() > held && identity.file == entry.identity.file;
    if !(as_it_was || grown) || Digest::of(&bytes[..held]) != entry.held {
        return Ok(if bytes.is_empty() {
            Now::Gone
        } else {
            Now::Other
        });
    }
    // An append to a line cut off ends that line first: the line feed is not the new line's.
    let added = (bytes[held..].iter()).position(|b| !matches!(b, b'\n' | b'\r'));
    Ok(Now::Stands(bytes, added.map(|at| held + at)))
}

/// What became of one of the note's files.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Did {
    /// There was nothing to clear.
    Nothing,
    Cleared,
    /// It is not what was to be cleared: it stays.
    Kept,
}

fn clear_entry(dir: &Path, entry: &Entry, wait: bool) -> io::Result<Did> {
    let path = dir.join(&entry.name);
    let (bytes, added) = match look(dir, entry)? {
        Now::Gone => return Ok(Did::Nothing),
        Now::Other => {
            eprintln!(
                "[history] {} is no longer what was to be cleared: it stays",
                path.display()
            );
            return Ok(Did::Kept);
        }
        Now::Stands(bytes, added) => (bytes, added),
    };
    // A copy of the program on a folder whose lock the system cannot keep may have added a listen
    // while this read the file: that one is not to go.
    let as_read = || {
        if fs::metadata(&path)?.len() == bytes.len() as u64 {
            return Ok(());
        }
        Err(io::Error::other("another program is writing to it"))
    };
    match added {
        None => {
            as_read()?;
            remove(&path, wait)?;
        }
        Some(at) => {
            atomic_file::write_with_check(&path, |out| out.write_all(&bytes[at..]), |_| as_read())?;
        }
    }
    Ok(Did::Cleared)
}

/// `files` (as [`crate::device::read_files`] read them) without what a clearing in `dir` that
/// could not be finished is still to clear, for a backup or a restore to be made from; `None`
/// when there is nothing of that.
pub(crate) fn without_cleared(dir: &Path, files: &Files) -> io::Result<Option<Files>> {
    let mut without: Option<Files> = None;
    for entry in note(dir)?.unwrap_or_default() {
        let Some((name, Some(read))) = files.get_key_value(entry.name.as_str()) else {
            continue;
        };
        if let Now::Stands(bytes, added) = look(dir, &entry)? {
            if bytes == *read {
                let stays = added.map(|at| bytes[at..].to_vec());
                without
                    .get_or_insert_with(|| files.clone())
                    .insert(name, stays);
            }
        }
    }
    Ok(without)
}

/// How a try to carry out the note ended.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Finished {
    /// There was no note.
    NoNote,
    /// Everything it named is gone.
    Whole,
    /// Files that are not what was to be cleared stay, or the note is none this build can read.
    Kept,
}

/// Carries out the note in `dir`, holding the data folder's lock. An error means something is
/// left, and so is the note, for it. `settled`: what became of the files this run is done with,
/// which the note may still name as they were (a folder that takes no changes); it is added to.
fn finish(dir: &Path, wait: bool, settled: &mut Vec<(String, Did)>) -> io::Result<Finished> {
    if device::restore_unfinished(dir) {
        // Its files are part new, part previous: it comes first.
        return Err(io::Error::other("an interrupted restore comes first"));
    }
    let Some(entries) = note(dir)? else {
        if !note_there(dir) {
            return Ok(Finished::NoNote);
        }
        let holds = |name: &&str| fs::metadata(dir.join(name)).is_ok_and(|m| m.len() > 0);
        let left = CLEARED_FILES.iter().any(holds) || !damaged_copies(dir).is_empty();
        return Ok(if left {
            Finished::Kept
        } else {
            Finished::NoNote
        });
    };
    let named = entries.len();
    let mut left = Vec::new();
    let mut changed = false;
    let mut kept = false;
    let mut failed = None;
    for mut entry in entries {
        let before = settled.iter().find(|(name, _)| *name == entry.name);
        let did = match before {
            Some((_, did)) => Ok(*did),
            None => clear_entry(dir, &entry, wait).inspect(|did| {
                changed |= *did == Did::Cleared;
                settled.push((entry.name.clone(), *did));
            }),
        };
        match did {
            Ok(Did::Kept) => {
                kept = true;
                // Whatever is added to it from now on, it is never taken for the file that was to go.
                entry.identity.file = KEPT.to_owned();
                left.push(entry);
            }
            Ok(_) => {}
            Err(e) => {
                let e = io::Error::new(e.kind(), format!("{}: {e}", entry.name));
                failed.get_or_insert(e);
                left.push(entry);
            }
        }
    }
    if changed {
        device::files_changed();
    }
    // Only what is left is looked at again: a file begun anew is not what was kept. What was kept
    // stays noted until the window told it ([`take_left`]): this may be the last write of a quit.
    if left.is_empty() || left.len() < named || kept {
        if let Err(e) = rewrite_note(dir, &left) {
            eprintln!("[history] the note of the clearing stays as it was: {e}");
        }
    }
    if let Some(e) = failed {
        return Err(e);
    }
    Ok(if kept {
        Finished::Kept
    } else {
        Finished::Whole
    })
}

/// What became of a clearing a stop had cut off, for the window ([`take_left`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeftClearing {
    /// Some of it could not be cleared at the start; it is tried again.
    Unfinished,
    /// A later try finished it: what the window shows of the history is gone.
    Finished,
    /// It is over, but a file that changed since (or a note this build cannot read) stays as it
    /// is: only another "Clear history" clears that.
    Kept,
}

static LEFT: Mutex<Vec<(PathBuf, LeftClearing)>> = Mutex::new(Vec::new());

/// A data folder whose clearing is not finished, and the error last put in the log (said again
/// only when it changes).
struct Unfinished {
    dir: PathBuf,
    said: String,
    /// The files of its note this run is done with ([`finish`]).
    settled: Vec<(String, Did)>,
}

static UNFINISHED: Mutex<Vec<Unfinished>> = Mutex::new(Vec::new());

fn lock<T>(m: &'static Mutex<T>) -> MutexGuard<'static, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn unfinished() -> MutexGuard<'static, Vec<Unfinished>> {
    lock(&UNFINISHED)
}

fn register(dir: &Path, said: String, settled: Vec<(String, Did)>) {
    let mut all = unfinished();
    all.retain(|left| left.dir != dir);
    all.push(Unfinished {
        dir: dir.to_path_buf(),
        said,
        settled,
    });
}

fn tell(dir: &Path, left: LeftClearing) {
    let mut all = lock(&LEFT);
    all.retain(|(d, _)| d != dir);
    all.push((dir.to_path_buf(), left));
}

/// What became of a clearing of `dir` a stop had cut off, once: `None` when there was none (or the
/// start finished it, before the window read anything), and after the first call.
pub fn take_left(dir: &Path) -> Option<LeftClearing> {
    let left = {
        let mut all = lock(&LEFT);
        let at = all.iter().position(|(d, _)| d == dir)?;
        all.remove(at).1
    };
    if left == LeftClearing::Kept {
        // Told now. Not over the note of a clearing asked for since.
        let _data = device::lock_data();
        if let Ok(Some(entries)) = note(dir) {
            if entries.iter().all(|e| e.identity.file == KEPT) {
                end(dir);
            }
        }
    }
    Some(left)
}

/// Whether a clearing of `dir` could not be finished in this run so far: its files still hold
/// what is to be cleared, so none of them may be emptied into another.
pub fn is_unfinished(dir: &Path) -> bool {
    unfinished().iter().any(|left| left.dir == dir)
}

/// Whether what is in the file `name` of `dir` is still to be cleared: an unfinished clearing's
/// note names it (or cannot be read).
pub fn is_to_be_cleared(dir: &Path, name: &str) -> bool {
    match note(dir) {
        Ok(entries) => entries.unwrap_or_default().iter().any(|e| e.name == name),
        Err(_) => true,
    }
}

/// At the program's start, after [`crate::device::recover`] and before anything reads or writes
/// the history: finishes the clearing a stop cut off in `dir`. One look at the folder when there
/// is none. What cannot be cleared stays noted, for the window to tell and for later tries.
pub fn finish_at_start(dir: &Path) {
    if !note_there(dir) {
        return;
    }
    let _data = device::lock_data();
    let mut settled = Vec::new();
    match finish(dir, true, &mut settled) {
        Ok(Finished::Whole) => eprintln!("[history] an interrupted Clear history was finished"),
        Ok(Finished::NoNote) => {}
        Ok(Finished::Kept) => tell(dir, LeftClearing::Kept),
        Err(e) => {
            eprintln!(
                "[history] an interrupted Clear history cannot be finished now; it is tried \
                 again before the next write: {e}"
            );
            register(dir, e.to_string(), settled);
            tell(dir, LeftClearing::Unfinished);
        }
    }
}

/// Before a write ([`crate::device::lock_data`], whose lock is held): a clearing that could not be
/// finished is tried again, without waiting for a busy file.
pub(crate) fn settle_left() {
    let all: Vec<(PathBuf, Vec<(String, Did)>)> = unfinished()
        .iter()
        .map(|left| (left.dir.clone(), left.settled.clone()))
        .collect();
    for (dir, mut settled) in all {
        match finish(&dir, false, &mut settled) {
            Ok(finished) => {
                eprintln!("[history] the interrupted Clear history is finished");
                unfinished().retain(|left| left.dir != dir);
                let kept = finished == Finished::Kept;
                tell(
                    &dir,
                    if kept {
                        LeftClearing::Kept
                    } else {
                        LeftClearing::Finished
                    },
                );
            }
            Err(e) => {
                let e = e.to_string();
                let mut all = unfinished();
                if let Some(left) = all.iter_mut().find(|l| l.dir == dir) {
                    left.settled = settled;
                    if left.said != e {
                        eprintln!("[history] the interrupted Clear history is still left: {e}");
                        left.said = e;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::{commit, commit_until, read_files, recover, Recovered};

    const LOG: &str = names::LISTENING_HISTORY;

    fn dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("lj-backup-clearing-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn put(d: &Path, name: &str, text: &str) {
        fs::write(d.join(name), text).unwrap();
    }

    /// As every writer does it, with the data folder's lock: another test of this process that takes
    /// it carries out what this one left, too, and two at once see each other's removals.
    fn before_a_write() {
        drop(device::lock_data());
    }

    fn text(d: &Path, name: &str) -> Option<String> {
        fs::read_to_string(d.join(name)).ok()
    }

    fn noted(d: &Path) -> bool {
        d.join(MARKER_FILE).exists()
    }

    #[test]
    fn a_note_reads_back_and_a_torn_or_foreign_one_clears_nothing() {
        let d = dir("note");
        put(&d, LOG, "a\n");
        put(&d, "favorite_times.txt.bad.2", "b");
        put(&d, names::FAVORITES, "heart");
        begin(&d).unwrap();
        let entries = note(&d).unwrap().unwrap();
        let named: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(named, [LOG, "favorite_times.txt.bad.2"]);
        assert_eq!(decode(&encode(&entries)), Some(entries.clone()));
        let whole = encode(&entries);
        assert_eq!(decode(whole.strip_suffix("end\n").unwrap()), None, "torn");
        assert_eq!(decode(&whole.replace("ljclear 1", "ljclear 2")), None);
        // It never names anything else, wherever it came from.
        for other in [
            "favorites.txt",
            "../listening_history.log",
            "favorites.txt.bad",
            "",
        ] {
            assert_eq!(decode(&whole.replace(LOG, other)), None, "{other}");
        }
        put(&d, MARKER_FILE, "ljclear 2\nwhat a later build writes\n");
        finish_at_start(&d);
        assert_eq!(text(&d, LOG).as_deref(), Some("a\n"));
        assert_eq!(take_left(&d), Some(LeftClearing::Kept));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn only_exactly_named_copies_of_the_cleared_files_are_damaged_copies() {
        let d = dir("copies");
        for name in CLEARED_FILES {
            put(&d, &format!("{name}.bad"), "x");
            put(&d, &format!("{name}.bad.2"), "");
            put(&d, &format!("{name}.bad.11"), "x");
        }
        let near = [
            "listening_history.log.bad.1",
            "listening_history.log.bad.0",
            "listening_history.log.bad.02",
            "listening_history.log.bad.2.txt",
            "listening_history.log.bad.old",
            "listening_history.log.bad2",
            "listening_history.log.backup",
            "my listening_history.log.bad",
            "listening_history.bad",
            "favorites.txt.bad",
            "playlists.txt.bad",
            "hidden_tracks.txt.bad",
            "ui-settings.json.bad",
        ];
        for name in near {
            put(&d, name, "x");
        }
        fs::create_dir(d.join("favorite_times.txt.bad.3")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            d.join("favorites.txt.bad"),
            d.join("favorite_times.txt.bad.4"),
        )
        .unwrap();
        let found = damaged_copies(&d);
        assert_eq!(found.len(), 3 * CLEARED_FILES.len(), "{found:?}");
        for copy in &found {
            let name = copy.file_name().unwrap().to_str().unwrap();
            assert!(may_name(name), "{name}");
        }
        for name in near {
            assert!(!may_name(name), "{name}");
        }
        // Not among the files: Windows drops the dot, and that is the copy itself.
        assert!(!may_name("listening_history.log.bad."));
        // Cut off before anything was removed: the start removes those, and only those.
        begin(&d).unwrap();
        finish_at_start(&d);
        assert_eq!(damaged_copies(&d), Vec::<PathBuf>::new());
        for name in near {
            assert_eq!(text(&d, name).as_deref(), Some("x"), "{name}");
        }
        assert!(d.join("favorite_times.txt.bad.3").is_dir());
        #[cfg(unix)]
        assert!(fs::symlink_metadata(d.join("favorite_times.txt.bad.4")).is_ok());
        assert!(!noted(&d));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn what_was_added_since_stays_and_a_file_begun_anew_is_left_alone() {
        let d = dir("added");
        // A line cut off: the append ends it first.
        put(&d, LOG, "old 1\nold 2");
        put(&d, names::FORYOU_IMPRESSIONS, "old");
        begin(&d).unwrap();
        files::durable_append(&d.join(LOG), "\nnew\n").unwrap();
        fs::remove_file(d.join(names::FORYOU_IMPRESSIONS)).unwrap();
        put(&d, names::FORYOU_IMPRESSIONS, "newer");
        finish_at_start(&d);
        assert_eq!(text(&d, LOG).as_deref(), Some("new\n"));
        assert_eq!(
            text(&d, names::FORYOU_IMPRESSIONS).as_deref(),
            Some("newer")
        );
        // The window has it to tell, also at the next start should this one end before it did.
        assert_eq!(take_left(&d), Some(LeftClearing::Kept));
        assert!(!noted(&d));
        fs::remove_dir_all(&d).unwrap();
    }

    /// The data folder's files put back by hand from a copy: the same bytes and dates as what was
    /// to be cleared, and the note still there. They are not that file, and stay.
    #[test]
    fn a_file_copied_back_by_hand_is_not_cleared() {
        let d = dir("by-hand");
        put(&d, LOG, "listens\n");
        begin(&d).unwrap();
        let log = d.join(LOG);
        let date = fs::metadata(&log).unwrap().modified().unwrap();
        // Put in its place whole, as a file manager does.
        let copy = d.join("copy");
        fs::write(&copy, "listens\n").unwrap();
        let file = fs::OpenOptions::new().write(true).open(&copy).unwrap();
        file.set_modified(date).unwrap();
        drop(file);
        fs::rename(&copy, &log).unwrap();
        finish_at_start(&d);
        assert_eq!(text(&d, LOG).as_deref(), Some("listens\n"));
        // Written over in place, the date put back.
        begin(&d).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        fs::write(&log, "listens\n").unwrap();
        let file = fs::OpenOptions::new().write(true).open(&log).unwrap();
        file.set_modified(date).unwrap();
        drop(file);
        finish_at_start(&d);
        assert_eq!(text(&d, LOG).as_deref(), Some("listens\n"));
        // A listen added to it before the note went does not make it what was to be cleared.
        files::durable_append(&log, "new\n").unwrap();
        finish_at_start(&d);
        assert_eq!(text(&d, LOG).as_deref(), Some("listens\nnew\n"));
        assert_eq!(take_left(&d), Some(LeftClearing::Kept));
        assert!(!noted(&d));
        fs::remove_dir_all(&d).unwrap();
    }

    /// A restore takes its files out of the note: also those it finds as it wants them, and the
    /// hearts' times that come with the hearts. What it does not bring back is still cleared.
    #[test]
    fn a_restore_takes_what_it_brings_back_out_of_the_note() {
        let real = |a: &Path, b: &Path| fs::rename(a, b);
        let d = dir("restored");
        for restored in ["listens\n", "others\n"] {
            put(&d, LOG, "listens\n");
            put(&d, names::FAVORITES, "a");
            put(&d, names::FAVORITE_TIMES, "ft1|61|100");
            put(&d, names::SMART_IMPRESSIONS, "offers\n");
            begin(&d).unwrap();
            let read = read_files(&d).unwrap();
            let writes = [
                (names::FAVORITES, b"a".to_vec()),
                (LOG, restored.as_bytes().to_vec()),
            ];
            commit(&d, &read, &writes, &mut { real }).unwrap();
            finish_at_start(&d);
            assert_eq!(text(&d, LOG).as_deref(), Some(restored));
            assert_eq!(
                text(&d, names::FAVORITE_TIMES).as_deref(),
                Some("ft1|61|100")
            );
            assert_eq!(text(&d, names::SMART_IMPRESSIONS), None);
            assert!(!noted(&d));
        }
        fs::remove_dir_all(&d).unwrap();
    }

    /// A restore that is undone brought nothing back: what was to be cleared is still cleared, or,
    /// where the undoing put another file in its place, said to be kept.
    #[test]
    fn a_restore_undone_over_a_cut_off_clearing_clears_nothing_less() {
        for fails in 0..3 {
            let d = dir("restore-undone");
            put(&d, LOG, "listens\n");
            put(&d, names::FAVORITES, "a");
            put(&d, names::FAVORITE_TIMES, "ft1|61|100");
            begin(&d).unwrap();
            let read = read_files(&d).unwrap();
            let writes = [
                (names::FAVORITES, b"b".to_vec()),
                (LOG, b"restored\n".to_vec()),
            ];
            let mut calls = 0;
            let mut rename = |a: &Path, b: &Path| {
                calls += 1;
                if fails < 2 && calls == fails + 1 {
                    return Err(io::Error::other("test"));
                }
                fs::rename(a, b)
            };
            let done = commit(&d, &read, &writes, &mut rename);
            assert_eq!(done.is_ok(), fails == 2, "{fails}");
            finish_at_start(&d);
            if fails == 2 {
                assert_eq!(text(&d, LOG).as_deref(), Some("restored\n"));
                assert!(text(&d, names::FAVORITE_TIMES).is_some());
            } else {
                assert_eq!(text(&d, LOG), None, "{fails}");
                assert_eq!(text(&d, names::FAVORITE_TIMES), None, "{fails}");
            }
            assert_eq!(take_left(&d), None);
            fs::remove_dir_all(&d).unwrap();
        }
    }

    /// A file that changed since and stays is told, once the clearing is over, and told again at
    /// the next start should the window not have come to it. The copied data folder: all of it.
    #[test]
    fn what_stays_is_told_until_the_window_took_it() {
        let d = dir("kept");
        put(&d, LOG, "listens\n");
        put(&d, names::FAVORITE_TIMES, "ft1|61|100");
        begin(&d).unwrap();
        // An older build wrote its list anew, with one heart more.
        files::atomic_replace_text(&d.join(names::FAVORITE_TIMES), "ft1|61|100\nft1|62|200")
            .unwrap();
        finish_at_start(&d);
        assert_eq!(text(&d, LOG), None);
        lock(&LEFT).retain(|(left, _)| *left != d);
        finish_at_start(&d);
        assert_eq!(take_left(&d), Some(LeftClearing::Kept));
        assert_eq!(take_left(&d), None);
        assert!(!noted(&d));
        assert!(text(&d, names::FAVORITE_TIMES).is_some());
        fs::remove_dir_all(&d).unwrap();
    }

    /// A clearing that left something notes only that: a log begun anew since is not told as kept.
    #[test]
    fn what_a_clearing_did_clear_is_not_told_as_kept() {
        let d = dir("left");
        put(&d, LOG, "listens\n");
        put(&d, names::SMART_IMPRESSIONS, "offers\n");
        begin(&d).unwrap();
        fs::remove_file(d.join(LOG)).unwrap();
        leave(&d);
        put(&d, LOG, "new\n");
        before_a_write();
        assert_eq!(text(&d, LOG).as_deref(), Some("new\n"));
        assert_eq!(text(&d, names::SMART_IMPRESSIONS), None);
        assert_eq!(take_left(&d), Some(LeftClearing::Finished));
        // What stays was never noted (a folder in the file's place): no later try calls it finished.
        begin(&d).unwrap();
        fs::remove_file(d.join(LOG)).unwrap();
        leave(&d);
        before_a_write();
        assert_eq!(take_left(&d), None);
        assert!(!noted(&d));
        fs::remove_dir_all(&d).unwrap();
    }

    /// The restore is cut off too, at each of its renames: finished first, and not cleared.
    #[test]
    fn a_restore_cut_off_over_a_cut_off_clearing_is_kept() {
        for stop in 0..2 {
            let d = dir("restored-cut-off");
            put(&d, LOG, "listens\n");
            put(&d, names::FAVORITES, "a");
            put(&d, names::FAVORITE_TIMES, "ft1|61|100");
            begin(&d).unwrap();
            let read = read_files(&d).unwrap();
            let writes = [
                (names::FAVORITES, b"b".to_vec()),
                (LOG, b"restored\n".to_vec()),
            ];
            let mut real = |a: &Path, b: &Path| fs::rename(a, b);
            commit_until(&d, &read, &writes, &mut real, Some(stop)).unwrap();
            assert_eq!(recover(&d).unwrap(), Recovered::RolledForward);
            finish_at_start(&d);
            assert_eq!(text(&d, LOG).as_deref(), Some("restored\n"));
            assert_eq!(
                text(&d, names::FAVORITE_TIMES).as_deref(),
                Some("ft1|61|100")
            );
            fs::remove_dir_all(&d).unwrap();
        }
    }
}
