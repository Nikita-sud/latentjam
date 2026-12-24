// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The data folder's files, read whole and committed all together. The phone applies a restore
//! section by section and can stop half-way; here a restore changes every file it means to or
//! none, even when the program is stopped in the middle of it.
//!
//! A commit:
//! 1. writes each new file beside its target (`<name>.ljbackup-new`) and a copy of the target's
//!    bytes as they were read (`<name>.ljbackup-old`), each synced;
//! 2. under the data folder's lock ([`lock_data`]), checks that each target still holds the bytes
//!    the restore was computed from;
//! 3. writes the commit note ([`MANIFEST_FILE`]: every file with the length and hash of its new
//!    and of its previous bytes) beside, syncs it, renames it into place and syncs the folder;
//! 4. renames the new files over their targets and syncs the folder;
//! 5. marks beside the note that its files are settled ([`DONE_FILE`]), removes the note, then the
//!    copies and the mark.
//!
//! A rename that fails (Windows refuses one while an antivirus holds the file) is tried again as
//! every write of a stored file is; a swap that still fails puts the files back, or, failing that,
//! forward, so the program does not run on with a mix.
//!
//! A note found later ([`recover`]: at the program's start, and before any export or restore;
//! one this program left is tried again before each write, in [`lock_data`]) means a commit
//! stopped between 3 and 5. It is rolled forward when every new file is in place or still beside
//! its target, else back to the previous files when every one of them is in place or kept beside;
//! never to a mix. When neither can be done nothing is touched and the note stays. A file that
//! holds neither its new bytes nor its previous ones was written after the commit stopped (the
//! program ran on and recorded a listen, a heart, a playlist edit): it is never replaced. It stays
//! the live file, and the commit's copies of it go beside it under its kept-aside names
//! (`<name>.bad`, `<name>.bad.2`, ...), so no version of it is lost either way.
//! A note marked settled outlived its commit (its removal was refused, or the program stopped just
//! then; the program may have run on and written to the files): it is only removed, and no file
//! is looked at, put back or forward.
//! Staged files with no note beside them are what a commit stopped before 3, or after 5, left:
//! they are removed (only those of the backup's own file names).
//!
//! The lock is also taken by the program's own writers of these files (the window's lists, the
//! player's history), so none of them writes between the check and the renames; each reads its
//! files again when [`restore_generation`] moved since it last read them, so no copy kept in
//! memory from before a restore is written over the restored files.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use lj_history::files::names;

use crate::engine::{Files, FILES};

const STAGED_SUFFIX: &str = ".ljbackup-new";
const PREVIOUS_SUFFIX: &str = ".ljbackup-old";
/// The commit note, present only while a commit's files are being renamed into place.
pub const MANIFEST_FILE: &str = "restore.ljbackup-commit";
const MANIFEST_TEMP: &str = "restore.ljbackup-commit.tmp";
const MANIFEST_HEADER: &str = "ljbackup-commit 1";
const MANIFEST_END: &str = "end";
/// Written beside the note once a commit's files are settled, just before the note goes: should
/// the note outlive it (its removal refused, the program stopped), a later finishing knows the
/// files are settled and only removes the note, whatever was written to them since.
const DONE_FILE: &str = "restore.ljbackup-done";
const DONE_HEADER: &str = "ljbackup-done 1";

/// Held by whoever writes the backup's files in this program: a commit's check and renames, and
/// every writer that keeps a copy in memory.
static DATA: Mutex<()> = Mutex::new(());
/// One commit or recovery at a time (taken before [`DATA`]; the staging is done under it only, so
/// the writers wait for the renames, not for the writing of a long history).
static COMMITS: Mutex<()> = Mutex::new(());
/// Moves on every time a commit or a recovery changed the files.
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn lock(m: &'static Mutex<()>) -> MutexGuard<'static, ()> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The data folder's lock: a writer of a backup's file holds it while it writes, after checking
/// [`restore_generation`].
///
/// A restore this program left half-way (its note unfinished) is finished first, under the
/// lock, when it can be now: the write then reads the files again ([`restore_generation`] moved)
/// and goes to a folder that is all new or all previous. So is a "Clear history" that could not
/// be finished ([`crate::clearing`]).
pub fn lock_data() -> MutexGuard<'static, ()> {
    let data = lock(&DATA);
    settle_left();
    crate::clearing::settle_left();
    data
}

/// The data folders a restore is under way in ([`crate::restore_snapshot`], from before its first
/// read of the files to the end of its last commit), once for each restore.
static RESTORING: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Says, while it lives, that a restore is under way in its data folder
/// ([`lock_data_unless_restoring`]). Made by [`crate::restore_snapshot`] before it reads the
/// files, holding no other lock; the folder's list is a leaf lock, held by no one who takes
/// another.
#[must_use]
pub struct RestoreUnderWay(PathBuf);

impl RestoreUnderWay {
    pub fn begin(dir: &Path) -> RestoreUnderWay {
        lock_restoring().push(dir.to_path_buf());
        RestoreUnderWay(dir.to_path_buf())
    }
}

impl Drop for RestoreUnderWay {
    fn drop(&mut self) {
        let mut restoring = lock_restoring();
        if let Some(at) = restoring.iter().position(|d| *d == self.0) {
            restoring.remove(at);
        }
    }
}

fn lock_restoring() -> MutexGuard<'static, Vec<PathBuf>> {
    RESTORING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a restore is under way in `dir` ([`RestoreUnderWay`]).
pub fn restore_under_way(dir: &Path) -> bool {
    lock_restoring().iter().any(|d| d == dir)
}

/// [`lock_data`] for a writer that must not write while a restore is under way in `dir` (an
/// import of listens from another service): `None`, the lock let go again, when one is. Such a
/// restore plans from the files as it reads them and plans again when one changed before its
/// commit; a replace would then drop what was written meanwhile, though the writer was told it
/// was written. The player keeps its listens back for that time instead
/// (`HistoryRecorder::hold`); a writer that cannot is refused, and writes nothing.
///
/// Asked under the lock: a restore that begins after the answer commits only once the write is
/// done and the lock let go, and reads the written file or finds it changed and reads it again,
/// so the write lands before it, whole; one that ended before the answer committed before it.
/// Taken as [`lock_data`] (it waits for a listen, a heart or a commit's renames being written),
/// in the same place of the lock order: before the listening log's own lock and every store's.
pub fn lock_data_unless_restoring(dir: &Path) -> Option<MutexGuard<'static, ()>> {
    let data = lock_data();
    if restore_under_way(dir) {
        return None;
    }
    Some(data)
}

/// Whether someone holds the data folder's lock now (for the checks of the program's writers:
/// a test asks it from inside a write that must hold it).
pub fn data_lock_held() -> bool {
    matches!(DATA.try_lock(), Err(std::sync::TryLockError::WouldBlock))
}

/// How many times a restore (or the finishing of one, or a writer through [`files_changed`]) has
/// changed the files in this program. A writer that keeps a file's content in memory reads it
/// again when this moved since it last did; it reads the number before the files.
pub fn restore_generation() -> u64 {
    GENERATION.load(Ordering::SeqCst)
}

/// Says that a writer of this program that keeps no copy of the files (a duplicate merge, its
/// undo) changed them: [`restore_generation`] moves on, so every writer that keeps a copy reads
/// the files again before it writes. Called while holding [`lock_data`], after the writes.
pub fn files_changed() {
    GENERATION.fetch_add(1, Ordering::SeqCst);
}

/// Reads every file a backup touches; a missing one is `None`.
pub fn read_files(dir: &Path) -> io::Result<Files> {
    let mut files = Files::new();
    for name in FILES {
        let bytes = match fs::read(dir.join(name)) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        files.insert(name, bytes);
    }
    Ok(files)
}

/// Why a commit did not happen; in every case the files are as they were, or, when they could
/// be brought neither back nor forward, the commit note stays ([`restore_unfinished`]) and it is
/// finished before the next write or at the next start, never to a mix.
#[derive(Debug)]
pub enum CommitError {
    /// A file changed since it was read (a listen recorded, a heart toggled): compute again.
    Changed,
    Io(io::Error),
}

impl From<io::Error> for CommitError {
    fn from(e: io::Error) -> Self {
        CommitError::Io(e)
    }
}

fn with_suffix(target: &Path, suffix: &str) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    target.with_file_name(name)
}

fn staged_path(target: &Path) -> PathBuf {
    with_suffix(target, STAGED_SUFFIX)
}

fn previous_path(target: &Path) -> PathBuf {
    with_suffix(target, PREVIOUS_SUFFIX)
}

fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    lj_core::atomic_file::sync(&file)
}

/// Opens the file at `path`; `None` when there is none.
fn open(path: &Path) -> io::Result<Option<File>> {
    match File::open(path) {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Hands `file` to `consume` piece by piece until it answers false or the file ends.
fn each_piece(mut file: File, mut consume: impl FnMut(&[u8]) -> bool) -> io::Result<()> {
    let mut piece = vec![0; 64 * 1024];
    loop {
        match file.read(&mut piece) {
            Ok(0) => return Ok(()),
            Ok(count) if consume(&piece[..count]) => {}
            Ok(_) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// Whether the file at `path` holds just `bytes` (`None`: whether there is no file).
fn holds(path: &Path, bytes: Option<&[u8]>) -> io::Result<bool> {
    let (file, mut left) = match (open(path)?, bytes) {
        (Some(file), Some(bytes)) => (file, bytes),
        (file, bytes) => return Ok(file.is_none() && bytes.is_none()),
    };
    let mut same = true;
    each_piece(file, |piece| {
        match left.strip_prefix(piece) {
            Some(rest) => left = rest,
            None => same = false,
        }
        same
    })?;
    Ok(same && left.is_empty())
}

fn current(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

type Remove<'a> = dyn FnMut(&Path) -> io::Result<()> + 'a;

/// `remove`, tried again while another program holds the file, as [`rename_busy`]; a file that is
/// not there is no error.
fn remove_busy(remove: &mut Remove, path: &Path) -> io::Result<()> {
    lj_core::atomic_file::while_busy(|| match remove(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    })
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    remove_busy(&mut |p| fs::remove_file(p), path)
}

fn sync_dir(dir: &Path) {
    lj_history::files::sync_directory_of(&dir.join(MANIFEST_FILE));
}

/// A file's length and 64-bit FNV-1a hash: enough to tell a file's new bytes from its previous
/// ones (not a guard against anyone forging a file).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Digest {
    pub(crate) len: u64,
    hash: u64,
}

impl Digest {
    const EMPTY: Digest = Digest {
        len: 0,
        hash: 0xcbf2_9ce4_8422_2325,
    };

    pub(crate) fn of(bytes: &[u8]) -> Digest {
        let mut digest = Digest::EMPTY;
        digest.add(bytes);
        digest
    }

    fn add(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.hash ^= u64::from(b);
            self.hash = self.hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        self.len += bytes.len() as u64;
    }

    fn of_file(path: &Path) -> io::Result<Option<Digest>> {
        let Some(file) = open(path)? else {
            return Ok(None);
        };
        let mut digest = Digest::EMPTY;
        each_piece(file, |piece| {
            digest.add(piece);
            true
        })?;
        Ok(Some(digest))
    }

    pub(crate) fn encode(&self) -> String {
        format!("{}:{:016x}", self.len, self.hash)
    }

    pub(crate) fn decode(text: &str) -> Option<Digest> {
        let (len, hash) = text.split_once(':')?;
        Some(Digest {
            len: len.parse().ok()?,
            hash: u64::from_str_radix(hash, 16).ok()?,
        })
    }
}

/// One file of a commit: its new bytes, and its bytes before (`None`: there was no file).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    name: &'static str,
    new: Digest,
    previous: Option<Digest>,
}

/// Moves on for every note this program writes ([`encode_manifest`]).
static NOTES: AtomicU64 = AtomicU64::new(0);

/// A commit's note. After its `end` line, one that makes it unlike every other note (when, which
/// process, which of its notes), so a settled mark ([`encode_done`]) left beside one is never
/// taken for a later note of the same files: every reader of a note, this build's and the
/// earlier ones', stops at `end`.
fn encode_manifest(entries: &[Entry]) -> String {
    let mut text = format!("{MANIFEST_HEADER}\n");
    for e in entries {
        let previous = e.previous.map_or_else(|| "-".to_owned(), |d| d.encode());
        text.push_str(&format!("{}\t{}\t{previous}\n", e.name, e.new.encode()));
    }
    text.push_str(MANIFEST_END);
    text.push('\n');
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    text.push_str(&format!(
        "made {at} {} {}\n",
        std::process::id(),
        NOTES.fetch_add(1, Ordering::Relaxed)
    ));
    text
}

/// The start of the line of a commit's note, after its `end`, that names the files the restore
/// wants as they already were.
const AS_IT_IS: &str = "as it is";

/// The files the note `note` says the restore wants as they already were.
fn wanted_as_it_is(note: &[u8]) -> Vec<&str> {
    let text = std::str::from_utf8(note).unwrap_or_default();
    let line = text.lines().find_map(|l| l.strip_prefix(AS_IT_IS));
    line.unwrap_or_default().split('\t').collect()
}

/// The note's entries; `None` for a note this build does not read whole (it then touches nothing).
fn decode_manifest(text: &str) -> Option<Vec<Entry>> {
    let mut lines = text.lines();
    if lines.next()? != MANIFEST_HEADER {
        return None;
    }
    let mut entries = Vec::new();
    for line in lines.by_ref() {
        if line == MANIFEST_END {
            return (!entries.is_empty()).then_some(entries);
        }
        let mut fields = line.split('\t');
        let name = fields.next()?;
        // Only the backup's own files: a note never names anything else to rename or remove.
        let name = *FILES.iter().find(|f| **f == name)?;
        let new = Digest::decode(fields.next()?)?;
        let previous = match fields.next()? {
            "-" => None,
            d => Some(Digest::decode(d)?),
        };
        if fields.next().is_some() || entries.iter().any(|e: &Entry| e.name == name) {
            return None;
        }
        entries.push(Entry {
            name,
            new,
            previous,
        });
    }
    None
}

fn write_manifest(dir: &Path, note: &str) -> io::Result<()> {
    write_manifest_with(dir, note, &mut |from, to| fs::rename(from, to))
}

/// [`write_manifest`], its rename by `rename` (tried again while the file is busy).
fn write_manifest_with(dir: &Path, note: &str, rename: &mut Rename) -> io::Result<()> {
    let temp = dir.join(MANIFEST_TEMP);
    let written = write_synced(&temp, note.as_bytes())
        .and_then(|()| rename_busy(rename, &temp, &dir.join(MANIFEST_FILE)));
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    sync_dir(dir);
    written
}

/// What [`recover`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recovered {
    /// No commit was under way.
    Nothing,
    /// A commit was under way: every new file is now in place.
    RolledForward,
    /// A commit was under way and could not be finished: every previous file is back.
    RolledBack,
}

type Rename<'a> = dyn FnMut(&Path, &Path) -> io::Result<()> + 'a;

/// `rename`, tried again while another program holds the file (Windows: an antivirus, the search
/// indexer), as every write of a stored file is ([`lj_core::atomic_file::while_busy`]).
fn rename_busy(rename: &mut Rename, from: &Path, to: &Path) -> io::Result<()> {
    lj_core::atomic_file::while_busy(|| rename(from, to))
}

/// Which way a commit's note is finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    /// Every new file in place.
    Forward,
    /// Every previous file back (and a file there was none of removed).
    Back,
}

impl Way {
    fn recovered(self) -> Recovered {
        match self {
            Way::Forward => Recovered::RolledForward,
            Way::Back => Recovered::RolledBack,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Way::Forward => "forward",
            Way::Back => "back",
        }
    }
}

/// The settled mark of the note whose bytes are `note`: the way its files went, and the note's
/// digest, so a mark is never taken for a later note's.
fn encode_done(way: Way, note: &[u8]) -> String {
    format!(
        "{DONE_HEADER}\n{}\t{}\n",
        way.word(),
        Digest::of(note).encode()
    )
}

/// The way a settled mark says the note `note` went; `None` for no mark, a torn one, or another
/// note's.
fn decode_done(mark: &[u8], note: &[u8]) -> Option<Way> {
    let mut lines = std::str::from_utf8(mark).ok()?.lines();
    if lines.next()? != DONE_HEADER {
        return None;
    }
    let (word, digest) = lines.next()?.split_once('\t')?;
    if lines.next().is_some() || Digest::decode(digest)? != Digest::of(note) {
        return None;
    }
    [Way::Forward, Way::Back]
        .into_iter()
        .find(|w| w.word() == word)
}

/// What one of a commit's files holds now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Holds {
    /// The commit's new bytes.
    New,
    /// The bytes it was computed from (or no file, when there was none).
    Previous,
    /// Neither: written after the commit stopped (the program ran on, wrote a listen or a heart
    /// into it), or by someone else. Never replaced: it stays the live file, and the commit's
    /// copies of it are kept beside it ([`keep_copies`]).
    Other,
}

/// One of a commit's files as found now.
struct Look {
    target: PathBuf,
    holds: Holds,
    /// The new bytes are staged beside it.
    staged: bool,
    /// The previous bytes are kept beside it, or there was no previous file.
    kept: bool,
    /// There was no file before the commit.
    none_before: bool,
}

fn look(dir: &Path, entries: &[Entry]) -> io::Result<Vec<Look>> {
    entries
        .iter()
        .map(|e| {
            let target = dir.join(e.name);
            let now = Digest::of_file(&target)?;
            let holds = if now == Some(e.new) {
                Holds::New
            } else if now == e.previous {
                Holds::Previous
            } else {
                Holds::Other
            };
            let staged = Digest::of_file(&staged_path(&target))? == Some(e.new);
            let kept = match e.previous {
                Some(previous) => Digest::of_file(&previous_path(&target))? == Some(previous),
                None => true,
            };
            Ok(Look {
                target,
                holds,
                staged,
                kept,
                none_before: e.previous.is_none(),
            })
        })
        .collect()
}

/// Whether every file that holds the commit's new or previous bytes can be brought `way`. A file
/// that holds neither does not stop it: it is not touched.
fn can(way: Way, looks: &[Look]) -> bool {
    looks.iter().all(|l| match (way, l.holds) {
        (_, Holds::Other) | (Way::Forward, Holds::New) | (Way::Back, Holds::Previous) => true,
        (Way::Forward, Holds::Previous) => l.staged,
        (Way::Back, Holds::New) => l.kept,
    })
}

/// A file written after a restore stopped, which its finishing left as it is, and where the
/// restore's own versions of it (its restored one, the one from before) were kept beside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptBeside {
    pub file: PathBuf,
    pub copies: Vec<PathBuf>,
}

/// Keeps the commit's copies of `target` (its staged new bytes, its previous bytes), which holds
/// neither of them, beside it under its kept-aside names (`<name>.bad`, `.bad.2`, ...), so that
/// the finishing of the note, which removes the copies, removes no version of the file. Each
/// copy kept is told in `told`.
fn keep_copies(target: &Path, told: &mut Vec<KeptBeside>) -> io::Result<()> {
    for (copy, what) in [
        (staged_path(target), "the restored version"),
        (previous_path(target), "the version from before the restore"),
    ] {
        if fs::symlink_metadata(&copy).is_err() {
            continue;
        }
        let kept = lj_core::atomic_file::keep_beside(target, &copy)?;
        eprintln!(
            "[backup] {} changed after a restore stopped half-way: it stays as it is, and {what} \
             is kept as {}",
            target.display(),
            kept.display()
        );
        match told.iter_mut().find(|k| k.file == target) {
            Some(k) => k.copies.push(kept),
            None => told.push(KeptBeside {
                file: target.to_path_buf(),
                copies: vec![kept],
            }),
        }
    }
    Ok(())
}

/// Brings every file of the commit `way`, when each that holds its new or previous bytes can be;
/// `None` when one cannot (then nothing was touched). A file that holds neither stays as it is,
/// the commit's copies of it kept beside it (told in `kept`): no version of it is lost, whichever
/// way it goes.
fn roll(
    dir: &Path,
    entries: &[Entry],
    way: Way,
    rename: &mut Rename,
    kept: &mut Vec<KeptBeside>,
) -> Option<io::Result<()>> {
    let looks = match look(dir, entries) {
        Ok(looks) => looks,
        Err(e) => return Some(Err(e)),
    };
    if !can(way, &looks) {
        return None;
    }
    let mut steps = || -> io::Result<()> {
        for l in looks.iter().filter(|l| l.holds == Holds::Other) {
            keep_copies(&l.target, kept)?;
        }
        for l in &looks {
            match (way, l.holds) {
                (Way::Forward, Holds::Previous) => {
                    rename_busy(rename, &staged_path(&l.target), &l.target)?
                }
                // Only the commit's own new file is removed: it holds the new bytes.
                (Way::Back, Holds::New) if l.none_before => {
                    lj_core::atomic_file::while_busy(|| fs::remove_file(&l.target))?
                }
                (Way::Back, Holds::New) => {
                    rename_busy(rename, &previous_path(&l.target), &l.target)?
                }
                _ => {}
            }
        }
        Ok(())
    };
    Some(steps())
}

/// Tries each of `ways` in turn (each looks at the files afresh) until one brings every file there;
/// the first error when none did, or `InvalidData` when none could be tried. The files left as
/// they are, with where their copies went, are told in `kept`.
fn settle(
    dir: &Path,
    entries: &[Entry],
    rename: &mut Rename,
    ways: &[Way],
    kept: &mut Vec<KeptBeside>,
) -> io::Result<Way> {
    let mut failed = None;
    for &way in ways {
        match roll(dir, entries, way, rename, kept) {
            Some(Ok(())) => return Ok(way),
            Some(Err(e)) => {
                failed.get_or_insert(e);
            }
            None => {}
        }
    }
    Err(failed.unwrap_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "an interrupted restore has neither all its new files nor all its previous ones: \
             left as it is",
        )
    }))
}

/// Removes the staged files and copies of the backup's file names, and a half-written note.
fn sweep(dir: &Path) -> io::Result<()> {
    let mut first_error = None;
    let mut remove = |path: PathBuf| {
        if let Err(e) = remove_if_present(&path) {
            first_error.get_or_insert(e);
        }
    };
    for name in FILES {
        let target = dir.join(name);
        remove(staged_path(&target));
        remove(previous_path(&target));
    }
    remove(dir.join(MANIFEST_TEMP));
    remove(dir.join(DONE_FILE));
    first_error.map_or(Ok(()), Err)
}

/// The commit whose note's bytes are `note` is decided (its files are all new or all previous,
/// as `way` brought them): that is marked beside the note, then the note goes (by `remove`), then
/// the copies and the mark.
///
/// First, what the restore brought back leaves the note of a "Clear history" still to be finished;
/// a restore that was undone brought nothing back, and leaves that note as it is.
fn finish(dir: &Path, way: Way, note: &[u8], remove: &mut Remove) -> io::Result<()> {
    sync_dir(dir);
    if way == Way::Forward {
        let entries = std::str::from_utf8(note).ok().and_then(decode_manifest);
        let mut brought: Vec<&str> = entries.iter().flatten().map(|e| e.name).collect();
        brought.extend(wanted_as_it_is(note));
        crate::clearing::restored(dir, &brought)?;
    }
    if let Err(e) = write_synced(&dir.join(DONE_FILE), encode_done(way, note).as_bytes()) {
        // Unmarked, a note that outlives this is finished as one cut off (no file written since
        // is replaced either way).
        eprintln!("[backup] the restore's files are settled, but that could not be marked: {e}");
    }
    finish_settled(dir, remove)
}

/// The note of a commit whose files are settled goes (by `remove`), then the copies and the mark.
fn finish_settled(dir: &Path, remove: &mut Remove) -> io::Result<()> {
    sync_dir(dir);
    remove_busy(remove, &dir.join(MANIFEST_FILE))?;
    sync_dir(dir);
    sweep(dir)
}

/// The data folders whose commit note is left unfinished in this program (a commit that could
/// neither finish nor put its files back, a [`recover`] that failed): before each write of their
/// files ([`lock_data`]) it is tried again.
static UNSETTLED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn mark_unsettled(dir: &Path, left: bool) {
    let mut unsettled = UNSETTLED.lock().unwrap_or_else(PoisonError::into_inner);
    unsettled.retain(|d| d != dir);
    if left {
        unsettled.push(dir.to_path_buf());
    }
}

/// Whether a commit note is in `dir`: a restore stopped with its files not all new nor all
/// previous, finished (forward or back) before the next write, export, restore or start.
pub fn restore_unfinished(dir: &Path) -> bool {
    fs::symlink_metadata(dir.join(MANIFEST_FILE)).is_ok()
}

/// Under both locks: finishes the note in `dir`, if there is one; the files it left as they are
/// are told in `kept`.
fn recover_held(dir: &Path, kept: &mut Vec<KeptBeside>) -> io::Result<Recovered> {
    let result = recover_note(dir, kept);
    mark_unsettled(dir, result.is_err() && restore_unfinished(dir));
    result
}

fn recover_note(dir: &Path, kept: &mut Vec<KeptBeside>) -> io::Result<Recovered> {
    let text = match fs::read(dir.join(MANIFEST_FILE)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            sweep(dir)?;
            return Ok(Recovered::Nothing);
        }
        Err(e) => return Err(e),
        Ok(bytes) => bytes,
    };
    let entries = std::str::from_utf8(&text)
        .ok()
        .and_then(decode_manifest)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "{} cannot be read, so an interrupted restore is left as it is",
                    dir.join(MANIFEST_FILE).display()
                ),
            )
        })?;
    // Its files were settled before (the note outlived that): they are not looked at again, so
    // none written since is put back or forward.
    if let Some(way) = current(&dir.join(DONE_FILE))?.and_then(|mark| decode_done(&mark, &text)) {
        finish_settled(dir, &mut real_remove)?;
        return Ok(way.recovered());
    }
    let mut rename = |from: &Path, to: &Path| fs::rename(from, to);
    let outcome = settle(dir, &entries, &mut rename, &[Way::Forward, Way::Back], kept);
    GENERATION.fetch_add(1, Ordering::SeqCst);
    let way = outcome?;
    finish(dir, way, &text, &mut real_remove)?;
    Ok(way.recovered())
}

fn recover_locked(dir: &Path, kept: &mut Vec<KeptBeside>) -> io::Result<Recovered> {
    let _data = lock(&DATA);
    recover_held(dir, kept)
}

/// What [`recover`] did with a restore a stop had cut off, for the window to tell the listener
/// once ([`take_left_restore`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeftRestore {
    /// [`Recovered::RolledForward`] (the restore is complete) or [`Recovered::RolledBack`] (it is
    /// undone: the files are as before it); `None`: it could not be finished now, and its note
    /// stays, tried again before the next write of the files.
    pub way: Option<Recovered>,
    /// The files written after it stopped, left as they are, and where its copies of them went.
    pub kept: Vec<KeptBeside>,
}

/// The data folders whose cut-off restore [`recover`] finished, or found it could not, or a later
/// write finished ([`lock_data`]), and the window was not told of yet.
static LEFT: Mutex<Vec<(PathBuf, LeftRestore)>> = Mutex::new(Vec::new());

/// What the last [`recover`] of `dir` did with a restore a stop had cut off, or the write that
/// finished it later ([`lock_data`]), once: `None` when there was none, and after the first call.
pub fn take_left_restore(dir: &Path) -> Option<LeftRestore> {
    let mut left = LEFT.lock().unwrap_or_else(PoisonError::into_inner);
    let at = left.iter().position(|(d, _)| d == dir)?;
    Some(left.remove(at).1)
}

fn tell_left_restore(dir: &Path, result: &io::Result<Recovered>, kept: Vec<KeptBeside>) {
    let way = match result {
        Ok(Recovered::Nothing) => return,
        Ok(way) => Some(*way),
        Err(_) if restore_unfinished(dir) => None,
        Err(_) => return,
    };
    let mut left = LEFT.lock().unwrap_or_else(PoisonError::into_inner);
    left.retain(|(d, _)| d != dir);
    left.push((dir.to_path_buf(), LeftRestore { way, kept }));
}

/// Finishes a commit a stop interrupted (forward, or back when it cannot go forward) and removes
/// staged files left with no commit note. At the program's start and before an export or a
/// restore. An error means something was left as it is, the note included, for a later try:
/// then every write of the backup's files ([`lock_data`]) tries again first. A file written
/// meanwhile (it holds neither the commit's new bytes nor its previous ones) is never replaced:
/// it stays, and the commit's copies of it are kept beside it. What it did with a note is kept
/// for the window to tell ([`take_left_restore`]).
pub fn recover(dir: &Path) -> io::Result<Recovered> {
    let _commits = lock(&COMMITS);
    let mut kept = Vec::new();
    let result = recover_locked(dir, &mut kept);
    tell_left_restore(dir, &result, kept);
    result
}

/// Before a write ([`lock_data`], whose lock is held): a note this program left unfinished is
/// tried again, unless a commit or a recovery is under way (it finishes the note itself).
fn settle_left() {
    let dirs: Vec<PathBuf> = UNSETTLED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|d| settles_here(d))
        .cloned()
        .collect();
    if dirs.is_empty() {
        return;
    }
    let _commits = match COMMITS.try_lock() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return,
    };
    for dir in dirs {
        let mut kept = Vec::new();
        let result = recover_held(&dir, &mut kept);
        match &result {
            Ok(Recovered::Nothing) => {}
            Ok(done) => eprintln!(
                "[backup] the restore that stopped half-way in {} is finished: {done:?}",
                dir.display()
            ),
            Err(e) => eprintln!("[backup] a restore that stopped half-way is still left: {e}"),
        }
        // Finished now: the window tells which way it went at its next message
        // ([`take_left_restore`]). One still left was told already, and is not told at each write.
        if result.is_ok() {
            tell_left_restore(&dir, &result, kept);
        }
    }
}

#[cfg(not(test))]
fn settles_here(_: &Path) -> bool {
    true
}

#[cfg(test)]
thread_local! {
    /// In this crate's tests, which run side by side, only the folder a test names on its own
    /// thread is finished before a write: no test finishes another's note under it.
    static SETTLES_HERE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn settles_here(dir: &Path) -> bool {
    SETTLES_HERE.with(|d| d.borrow().as_deref() == Some(dir))
}

/// Writes `writes` into `dir` as one change, given the bytes they were computed from.
/// `rename` swaps a staged file in, and back after a failure (a parameter so a test can make one
/// fail).
pub fn commit(
    dir: &Path,
    read: &Files,
    writes: &[(&'static str, Vec<u8>)],
    rename: &mut Rename,
) -> Result<(), CommitError> {
    commit_until(dir, read, writes, rename, None)
}

fn real_remove(path: &Path) -> io::Result<()> {
    fs::remove_file(path)
}

/// A swap of `commit` failed with `error`, some files new and some not, both locks held: back to
/// how it was (each rename tried again while the file is busy); failing that, forward (the files
/// that did not swap may now); failing that, back once more. Only when none of them brings every
/// file one way does the note stay, the folder marked for [`lock_data`] to try again before the
/// next write. `Ok` when the files ended all new: the restore is done after all.
fn failed_swap(
    dir: &Path,
    entries: &[Entry],
    note: &str,
    rename: &mut Rename,
    remove: &mut Remove,
    error: io::Error,
) -> Result<(), CommitError> {
    let settled = settle(
        dir,
        entries,
        rename,
        &[Way::Back, Way::Forward, Way::Back],
        &mut Vec::new(),
    );
    let finished = settled
        .as_ref()
        .ok()
        .map(|&way| finish(dir, way, note.as_bytes(), remove));
    let left = restore_unfinished(dir);
    mark_unsettled(dir, left);
    match (settled, finished) {
        (Ok(Way::Forward), Some(_)) if !left => {
            eprintln!("[backup] a file of the restore was busy ({error}); it is in place now");
            Ok(())
        }
        (Ok(_), Some(_)) if !left => Err(error.into()),
        (settled, finished) => {
            let why = match (settled, finished) {
                (Err(e), _) => format!("putting the files back failed: {e}"),
                (_, Some(Err(e))) => format!("the note could not be removed: {e}"),
                _ => "the note could not be removed".to_owned(),
            };
            Err(CommitError::Io(io::Error::new(
                error.kind(),
                format!(
                    "{error}; {why}; the commit note stays, so the restore is finished (forward \
                     or back) before the next write or at the next start"
                ),
            )))
        }
    }
}

/// [`commit`], stopping as a crash would after `stop_after` renames when it is given (tests).
pub(crate) fn commit_until(
    dir: &Path,
    read: &Files,
    writes: &[(&'static str, Vec<u8>)],
    rename: &mut Rename,
    stop_after: Option<usize>,
) -> Result<(), CommitError> {
    commit_with(dir, read, writes, rename, &mut real_remove, stop_after)
}

/// [`commit_until`], the note removed by `remove` (a parameter so a test can make it fail).
fn commit_with(
    dir: &Path,
    read: &Files,
    writes: &[(&'static str, Vec<u8>)],
    rename: &mut Rename,
    remove: &mut Remove,
    stop_after: Option<usize>,
) -> Result<(), CommitError> {
    let changes: Vec<&(&'static str, Vec<u8>)> = writes
        .iter()
        .filter(|(name, bytes)| read.get(name).and_then(Option::as_ref) != Some(bytes))
        .collect();
    // What it wants as it is already, which only a "Clear history" still to be finished must not
    // take: also the hearts' times, which come with the hearts and are not written when they are
    // as they are to be.
    let mut as_it_is: Vec<&str> = writes.iter().map(|(name, _)| *name).collect();
    if as_it_is.contains(&names::FAVORITES) && !as_it_is.contains(&names::FAVORITE_TIMES) {
        as_it_is.push(names::FAVORITE_TIMES);
    }
    as_it_is.retain(|name| !changes.iter().any(|(changed, _)| changed == name));
    if changes.is_empty() {
        let _data = lock(&DATA);
        for name in &as_it_is {
            if !holds(&dir.join(name), read.get(name).and_then(Option::as_deref))? {
                return Err(CommitError::Changed);
            }
        }
        return Ok(crate::clearing::restored(dir, &as_it_is)?);
    }
    let _commits = lock(&COMMITS);
    fs::create_dir_all(dir)?;
    if recover_locked(dir, &mut Vec::new())? != Recovered::Nothing {
        // An earlier restore was finished just now: what was read is not what is there.
        return Err(CommitError::Changed);
    }
    let entries: Vec<Entry> = changes
        .iter()
        .map(|(name, bytes)| Entry {
            name,
            new: Digest::of(bytes),
            previous: read.get(name).and_then(Option::as_deref).map(Digest::of),
        })
        .collect();
    let staging = changes.iter().try_for_each(|(name, bytes)| {
        let target = dir.join(name);
        write_synced(&staged_path(&target), bytes)?;
        match read.get(name).and_then(Option::as_ref) {
            Some(previous) => write_synced(&previous_path(&target), previous),
            None => Ok(()),
        }
    });
    if let Err(e) = staging {
        let _ = sweep(dir);
        return Err(e.into());
    }
    let data = lock(&DATA);
    for (name, _) in &changes {
        match holds(&dir.join(name), read.get(name).and_then(Option::as_deref)) {
            Ok(true) => {}
            other => {
                drop(data);
                let _ = sweep(dir);
                return Err(match other {
                    Err(e) => e.into(),
                    Ok(_) => CommitError::Changed,
                });
            }
        }
    }
    // A "Clear history" still to be finished takes none of them once the commit is through
    // ([`finish`]): until then they are what was to be cleared, should this restore be undone.
    let mut note = encode_manifest(&entries);
    note.push_str(&format!("{AS_IT_IS}\t{}\n", as_it_is.join("\t")));
    if let Err(e) = write_manifest(dir, &note) {
        drop(data);
        let _ = sweep(dir);
        return Err(e.into());
    }
    for (index, e) in entries.iter().enumerate() {
        if stop_after == Some(index) {
            return Ok(());
        }
        let target = dir.join(e.name);
        if let Err(error) = rename_busy(rename, &staged_path(&target), &target) {
            GENERATION.fetch_add(1, Ordering::SeqCst);
            return failed_swap(dir, &entries, &note, rename, remove, error);
        }
    }
    GENERATION.fetch_add(1, Ordering::SeqCst);
    if let Err(e) = finish(dir, Way::Forward, note.as_bytes(), remove) {
        // Every file is in place; the note is finished forward at the next start.
        eprintln!("[backup] the restore's leftovers stay until the next start: {e}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_writer_that_must_not_write_during_a_restore_is_refused_only_while_one_is_under_way() {
        let d = dir("restoring");
        let other = dir("restoring-other");
        assert!(lock_data_unless_restoring(&d).is_some());
        let first = RestoreUnderWay::begin(&d);
        let second = RestoreUnderWay::begin(&d);
        assert!(lock_data_unless_restoring(&d).is_none());
        // Another folder's writer is not.
        assert!(lock_data_unless_restoring(&other).is_some());
        drop(first);
        assert!(
            lock_data_unless_restoring(&d).is_none(),
            "one restore still"
        );
        drop(second);
        let held = lock_data_unless_restoring(&d);
        assert!(held.is_some() && data_lock_held());
        drop(held);
        // Refused, the lock was let go again: this thread takes it once more.
        let _restoring = RestoreUnderWay::begin(&d);
        assert!(lock_data_unless_restoring(&d).is_none());
        drop(lock_data());
    }

    fn dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("lj-backup-device-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names_in(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn real(a: &Path, b: &Path) -> io::Result<()> {
        fs::rename(a, b)
    }

    /// favorites "a" → "b", playlists none → "p", hidden "h0" → "h".
    fn three(d: &Path) -> (Files, Vec<(&'static str, Vec<u8>)>) {
        fs::write(d.join("favorites.txt"), "a").unwrap();
        fs::write(d.join("hidden_tracks.txt"), "h0").unwrap();
        let read = read_files(d).unwrap();
        let writes = vec![
            ("favorites.txt", b"b".to_vec()),
            ("playlists.txt", b"p".to_vec()),
            ("hidden_tracks.txt", b"h".to_vec()),
        ];
        (read, writes)
    }

    fn assert_new(d: &Path) {
        assert_eq!(fs::read_to_string(d.join("favorites.txt")).unwrap(), "b");
        assert_eq!(fs::read_to_string(d.join("playlists.txt")).unwrap(), "p");
        assert_eq!(
            fs::read_to_string(d.join("hidden_tracks.txt")).unwrap(),
            "h"
        );
        assert_eq!(
            names_in(d),
            ["favorites.txt", "hidden_tracks.txt", "playlists.txt"]
        );
    }

    fn assert_previous(d: &Path) {
        assert_eq!(fs::read_to_string(d.join("favorites.txt")).unwrap(), "a");
        assert_eq!(
            fs::read_to_string(d.join("hidden_tracks.txt")).unwrap(),
            "h0"
        );
        assert_eq!(names_in(d), ["favorites.txt", "hidden_tracks.txt"]);
    }

    #[test]
    fn a_failed_swap_puts_back_every_file_swapped_before_it() {
        let d = dir("rollback");
        let (read, writes) = three(&d);
        let mut calls = 0;
        let mut rename = |from: &Path, to: &Path| {
            calls += 1;
            if calls == 3 {
                return Err(io::Error::other("disk full"));
            }
            fs::rename(from, to)
        };
        assert!(matches!(
            commit(&d, &read, &writes, &mut rename),
            Err(CommitError::Io(_))
        ));
        assert_previous(&d);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_failed_put_back_is_reported_and_the_next_start_finishes_forward() {
        let d = dir("putback");
        let (read, writes) = three(&d);
        let mut calls = 0;
        // The second swap fails, and so does every rename after it (the putting back).
        let mut rename = |from: &Path, to: &Path| {
            calls += 1;
            if calls >= 2 {
                return Err(io::Error::other("the disk went away"));
            }
            fs::rename(from, to)
        };
        let Err(CommitError::Io(e)) = commit(&d, &read, &writes, &mut rename) else {
            panic!("the commit must fail");
        };
        assert!(
            e.to_string().contains("putting the files back failed"),
            "{e}"
        );
        assert!(d.join(MANIFEST_FILE).exists());
        assert_eq!(recover(&d).unwrap(), Recovered::RolledForward);
        assert_new(&d);
        fs::remove_dir_all(&d).unwrap();
    }

    /// The versions kept beside `name` in `d` (its kept-aside names), sorted.
    fn kept_beside(d: &Path, name: &str) -> Vec<String> {
        let prefix = format!("{name}.bad");
        let mut v: Vec<String> = fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap())
            .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
            .map(|e| fs::read_to_string(e.path()).unwrap())
            .collect();
        v.sort();
        v
    }

    fn read(d: &Path, name: &str) -> String {
        fs::read_to_string(d.join(name)).unwrap()
    }

    #[test]
    fn a_file_written_after_a_stop_stays_when_the_restore_goes_forward() {
        let d = dir("thirdforward");
        let (read_before, writes) = three(&d);
        // Favourites is new; playlists and hidden are still staged.
        commit_until(&d, &read_before, &writes, &mut real, Some(1)).unwrap();
        // The program ran on: a heart on the restored favourites, a track hidden in the old list.
        fs::write(d.join("favorites.txt"), "b\nheart").unwrap();
        fs::write(d.join("hidden_tracks.txt"), "h0\nmore").unwrap();
        assert_eq!(recover(&d).unwrap(), Recovered::RolledForward);
        assert_eq!(read(&d, "favorites.txt"), "b\nheart");
        assert_eq!(read(&d, "hidden_tracks.txt"), "h0\nmore");
        assert_eq!(read(&d, "playlists.txt"), "p");
        // Every other version of the two is beside them.
        assert_eq!(kept_beside(&d, "favorites.txt"), ["a"]);
        assert_eq!(kept_beside(&d, "hidden_tracks.txt"), ["h", "h0"]);
        assert!(!restore_unfinished(&d));
        assert_eq!(recover(&d).unwrap(), Recovered::Nothing);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_file_written_after_a_stop_stays_when_the_restore_goes_back() {
        let d = dir("thirdback");
        let (read_before, writes) = three(&d);
        commit_until(&d, &read_before, &writes, &mut real, Some(2)).unwrap();
        // Hidden's new file is lost, so the commit goes back; favourites was written meanwhile.
        fs::remove_file(staged_path(&d.join("hidden_tracks.txt"))).unwrap();
        fs::write(d.join("favorites.txt"), "b\nheart").unwrap();
        assert_eq!(recover(&d).unwrap(), Recovered::RolledBack);
        assert_eq!(read(&d, "favorites.txt"), "b\nheart");
        assert_eq!(read(&d, "hidden_tracks.txt"), "h0");
        assert_eq!(kept_beside(&d, "favorites.txt"), ["a"]);
        assert_eq!(
            names_in(&d),
            ["favorites.txt", "favorites.txt.bad", "hidden_tracks.txt"]
        );
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_failed_put_back_is_tried_again_before_the_commit_gives_up() {
        let d = dir("putbackagain");
        let (read_before, writes) = three(&d);
        let playlists = d.join("playlists.txt");
        let favourites_before = previous_path(&d.join("favorites.txt"));
        let mut put_backs = 0;
        // Another program holds the playlists for good; the first putting back of the favourites
        // fails too.
        let mut rename = |from: &Path, to: &Path| {
            if to == playlists {
                return Err(io::Error::other("held by another program"));
            }
            if from == favourites_before {
                put_backs += 1;
                if put_backs == 1 {
                    return Err(io::Error::other("held for a moment"));
                }
            }
            fs::rename(from, to)
        };
        assert!(matches!(
            commit(&d, &read_before, &writes, &mut rename),
            Err(CommitError::Io(_))
        ));
        assert_eq!(put_backs, 2);
        assert_previous(&d);
        assert!(!restore_unfinished(&d));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_swap_that_works_on_a_later_try_finishes_the_restore() {
        let d = dir("swapagain");
        let (read_before, writes) = three(&d);
        let mut calls = 0;
        // The second swap and the first putting back fail; then every rename works.
        let mut rename = |from: &Path, to: &Path| {
            calls += 1;
            if calls == 2 || calls == 3 {
                return Err(io::Error::other("held for a moment"));
            }
            fs::rename(from, to)
        };
        commit(&d, &read_before, &writes, &mut rename).unwrap();
        assert_new(&d);
        fs::remove_dir_all(&d).unwrap();
    }

    /// The disk refuses every rename from the second swap on: the note stays, the program runs on
    /// over the mix and writes; the finishing keeps every one of those writes.
    fn left_half_way(name: &str) -> PathBuf {
        let d = dir(name);
        let (read_before, writes) = three(&d);
        let mut calls = 0;
        let mut rename = |from: &Path, to: &Path| {
            calls += 1;
            if calls >= 2 {
                return Err(io::Error::other("the disk went away"));
            }
            fs::rename(from, to)
        };
        assert!(matches!(
            commit(&d, &read_before, &writes, &mut rename),
            Err(CommitError::Io(_))
        ));
        assert!(restore_unfinished(&d));
        d
    }

    #[test]
    fn writes_after_a_restore_left_half_way_are_kept_by_its_finishing() {
        let d = left_half_way("leftwrites");
        {
            // Favourites is new: a heart on it; hidden is as before: a track hidden in it.
            let _data = lock_data();
            fs::write(d.join("favorites.txt"), "b\nheart").unwrap();
            fs::write(d.join("hidden_tracks.txt"), "h0\nmore").unwrap();
        }
        assert_eq!(recover(&d).unwrap(), Recovered::RolledForward);
        assert_eq!(read(&d, "favorites.txt"), "b\nheart");
        assert_eq!(read(&d, "hidden_tracks.txt"), "h0\nmore");
        assert_eq!(read(&d, "playlists.txt"), "p");
        assert_eq!(kept_beside(&d, "favorites.txt"), ["a"]);
        assert_eq!(kept_beside(&d, "hidden_tracks.txt"), ["h", "h0"]);
        assert!(!restore_unfinished(&d));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_restore_left_half_way_is_finished_before_the_next_write() {
        let d = left_half_way("leftlock");
        SETTLES_HERE.with(|h| *h.borrow_mut() = Some(d.clone()));
        let before = restore_generation();
        // A write while a commit or a recovery is under way (the other tests', side by side)
        // leaves the note to it; the first write when none is finishes it.
        let mut tries = 0;
        loop {
            let _data = lock_data();
            if !restore_unfinished(&d) {
                // The writer reads the files again (the generation moved) and finds them all new.
                assert!(restore_generation() > before);
                assert_new(&d);
                break;
            }
            tries += 1;
            assert!(tries < 2_000, "never finished");
            drop(_data);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        SETTLES_HERE.with(|h| *h.borrow_mut() = None);
        let unsettled = UNSETTLED.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(!unsettled.contains(&d));
        drop(unsettled);
        // Which way it went is kept for the window, once.
        assert_eq!(
            take_left_restore(&d),
            Some(LeftRestore {
                way: Some(Recovered::RolledForward),
                kept: Vec::new(),
            })
        );
        assert_eq!(take_left_restore(&d), None);
        fs::remove_dir_all(&d).unwrap();
    }

    /// Windows refuses a rename while another program holds the file (sharing violation, 32):
    /// the swap is tried again, as every write of a stored file is.
    #[cfg(windows)]
    #[test]
    fn a_swap_refused_while_the_file_is_busy_is_tried_again() {
        let d = dir("busy");
        let (read_before, writes) = three(&d);
        let mut refusals = 0;
        let mut rename = |from: &Path, to: &Path| {
            if to.ends_with("playlists.txt") && refusals < 2 {
                refusals += 1;
                return Err(io::Error::from_raw_os_error(32));
            }
            fs::rename(from, to)
        };
        commit(&d, &read_before, &writes, &mut rename).unwrap();
        assert_eq!(refusals, 2);
        assert_new(&d);
        fs::remove_dir_all(&d).unwrap();
    }

    /// The note's rename into place, and a removal (of the note, of a copy), are tried again too.
    #[cfg(windows)]
    #[test]
    fn the_note_s_rename_and_a_removal_refused_while_busy_are_tried_again() {
        let d = dir("busynote");
        let entries = vec![Entry {
            name: "favorites.txt",
            new: Digest::of(b"b"),
            previous: None,
        }];
        let mut refusals = 0;
        let mut rename = |from: &Path, to: &Path| {
            if to.ends_with(MANIFEST_FILE) && refusals < 2 {
                refusals += 1;
                return Err(io::Error::from_raw_os_error(32));
            }
            fs::rename(from, to)
        };
        write_manifest_with(&d, &encode_manifest(&entries), &mut rename).unwrap();
        assert_eq!(refusals, 2);
        assert_eq!(names_in(&d), [MANIFEST_FILE]);

        let mut refusals = 0;
        let mut remove = |path: &Path| {
            if refusals < 2 {
                refusals += 1;
                return Err(io::Error::from_raw_os_error(32));
            }
            fs::remove_file(path)
        };
        remove_busy(&mut remove, &d.join(MANIFEST_FILE)).unwrap();
        assert_eq!(refusals, 2);
        assert!(names_in(&d).is_empty());
        // Gone already: no error, and no try again.
        let mut tries = 0;
        let mut gone = |path: &Path| {
            tries += 1;
            fs::remove_file(path)
        };
        remove_busy(&mut gone, &d.join(MANIFEST_FILE)).unwrap();
        assert_eq!(tries, 1);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_stop_after_any_number_of_renames_is_rolled_forward_whole() {
        for stopped in 0..3 {
            let d = dir(&format!("crash{stopped}"));
            let (read, writes) = three(&d);
            commit_until(&d, &read, &writes, &mut real, Some(stopped)).unwrap();
            assert!(d.join(MANIFEST_FILE).exists());
            let before = restore_generation();
            assert_eq!(recover(&d).unwrap(), Recovered::RolledForward);
            assert!(restore_generation() > before);
            assert_new(&d);
            assert_eq!(recover(&d).unwrap(), Recovered::Nothing);
            fs::remove_dir_all(&d).unwrap();
        }
    }

    /// Every file was swapped in, but the note could not be removed (held by another program) and
    /// the program ran on: hearts undone back to the old list, a playlist edited. The finishing
    /// at the next start only removes the note: it neither puts a file back nor keeps copies.
    #[test]
    fn a_restore_whose_note_outlived_it_is_not_done_again_over_later_changes() {
        let d = dir("settledleft");
        let (read_before, writes) = three(&d);
        let mut remove = |path: &Path| {
            if path.ends_with(MANIFEST_FILE) {
                return Err(io::Error::other("held by another program"));
            }
            fs::remove_file(path)
        };
        commit_with(&d, &read_before, &writes, &mut real, &mut remove, None).unwrap();
        assert!(restore_unfinished(&d));
        fs::write(d.join("favorites.txt"), "a").unwrap();
        fs::write(d.join("playlists.txt"), "p\nmore").unwrap();
        assert_eq!(recover(&d).unwrap(), Recovered::RolledForward);
        assert_eq!(read(&d, "favorites.txt"), "a");
        assert_eq!(read(&d, "playlists.txt"), "p\nmore");
        assert_eq!(read(&d, "hidden_tracks.txt"), "h");
        assert_eq!(
            names_in(&d),
            ["favorites.txt", "hidden_tracks.txt", "playlists.txt"]
        );
        assert_eq!(recover(&d).unwrap(), Recovered::Nothing);
        fs::remove_dir_all(&d).unwrap();
    }

    /// A start ([`recover`]) after a stop at each stage of a commit: the window is told which way
    /// it went once, and a start after that tells nothing.
    #[test]
    fn each_way_a_cut_off_restore_ends_is_told_once() {
        let told = |d: &Path, way: Option<Recovered>, kept: Vec<KeptBeside>| {
            assert_eq!(take_left_restore(d), Some(LeftRestore { way, kept }));
            assert_eq!(take_left_restore(d), None);
        };
        let told_nothing_more = |d: &Path| {
            assert_eq!(recover(d).unwrap(), Recovered::Nothing);
            assert_eq!(take_left_restore(d), None);
        };
        // After each number of renames: finished forward.
        for stopped in 0..3 {
            let d = dir(&format!("told{stopped}"));
            let (read_before, writes) = three(&d);
            commit_until(&d, &read_before, &writes, &mut real, Some(stopped)).unwrap();
            assert_eq!(take_left_restore(&d), None);
            recover(&d).unwrap();
            told(&d, Some(Recovered::RolledForward), Vec::new());
            told_nothing_more(&d);
            fs::remove_dir_all(&d).unwrap();
        }
        // A new file lost: undone.
        let d = dir("toldback");
        let (read_before, writes) = three(&d);
        commit_until(&d, &read_before, &writes, &mut real, Some(2)).unwrap();
        fs::remove_file(staged_path(&d.join("hidden_tracks.txt"))).unwrap();
        recover(&d).unwrap();
        told(&d, Some(Recovered::RolledBack), Vec::new());
        told_nothing_more(&d);
        fs::remove_dir_all(&d).unwrap();
        // Two files written after the stop: each is named with where its other versions went.
        let d = dir("toldkept");
        let (read_before, writes) = three(&d);
        commit_until(&d, &read_before, &writes, &mut real, Some(1)).unwrap();
        fs::write(d.join("favorites.txt"), "b\nheart").unwrap();
        fs::write(d.join("hidden_tracks.txt"), "h0\nmore").unwrap();
        recover(&d).unwrap();
        let favorites = d.join("favorites.txt");
        let hidden = d.join("hidden_tracks.txt");
        told(
            &d,
            Some(Recovered::RolledForward),
            vec![
                KeptBeside {
                    file: favorites.clone(),
                    copies: vec![d.join("favorites.txt.bad")],
                },
                KeptBeside {
                    file: hidden.clone(),
                    copies: vec![
                        d.join("hidden_tracks.txt.bad"),
                        d.join("hidden_tracks.txt.bad.2"),
                    ],
                },
            ],
        );
        assert_eq!(read(&d, "hidden_tracks.txt.bad"), "h");
        assert_eq!(read(&d, "hidden_tracks.txt.bad.2"), "h0");
        told_nothing_more(&d);
        fs::remove_dir_all(&d).unwrap();
        // Settled, but the note outlived it: told once, as the way it went.
        let d = dir("toldsettled");
        let (read_before, writes) = three(&d);
        let mut remove = |path: &Path| {
            if path.ends_with(MANIFEST_FILE) {
                return Err(io::Error::other("held by another program"));
            }
            fs::remove_file(path)
        };
        commit_with(&d, &read_before, &writes, &mut real, &mut remove, None).unwrap();
        recover(&d).unwrap();
        told(&d, Some(Recovered::RolledForward), Vec::new());
        told_nothing_more(&d);
        fs::remove_dir_all(&d).unwrap();
        // Neither way can be done: told that it is left, at every start while it is.
        let d = dir("toldleft");
        let (read_before, writes) = three(&d);
        commit_until(&d, &read_before, &writes, &mut real, Some(1)).unwrap();
        fs::remove_file(staged_path(&d.join("hidden_tracks.txt"))).unwrap();
        fs::remove_file(previous_path(&d.join("favorites.txt"))).unwrap();
        for _ in 0..2 {
            assert!(recover(&d).is_err());
            told(&d, None, Vec::new());
        }
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_mark_of_another_note_is_not_taken_for_this_one() {
        let d = dir("othermark");
        let (read, writes) = three(&d);
        commit_until(&d, &read, &writes, &mut real, Some(1)).unwrap();
        fs::write(d.join(DONE_FILE), encode_done(Way::Back, b"another note")).unwrap();
        assert_eq!(recover(&d).unwrap(), Recovered::RolledForward);
        assert_new(&d);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_stop_with_a_new_file_lost_is_rolled_back_whole() {
        let d = dir("crashlost");
        let (read, writes) = three(&d);
        commit_until(&d, &read, &writes, &mut real, Some(2)).unwrap();
        // Favorites and playlists are in place; hidden's new file is gone.
        fs::remove_file(staged_path(&d.join("hidden_tracks.txt"))).unwrap();
        assert_eq!(recover(&d).unwrap(), Recovered::RolledBack);
        assert_previous(&d);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_note_that_can_be_done_neither_way_touches_nothing() {
        let d = dir("neither");
        let (read, writes) = three(&d);
        commit_until(&d, &read, &writes, &mut real, Some(1)).unwrap();
        fs::remove_file(staged_path(&d.join("hidden_tracks.txt"))).unwrap();
        fs::remove_file(previous_path(&d.join("favorites.txt"))).unwrap();
        let before = names_in(&d);
        assert!(recover(&d).is_err());
        assert_eq!(names_in(&d), before);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_unreadable_note_touches_nothing() {
        let d = dir("badnote");
        let (read, writes) = three(&d);
        commit_until(&d, &read, &writes, &mut real, Some(1)).unwrap();
        fs::write(
            d.join(MANIFEST_FILE),
            "ljbackup-commit 1\n../../etc/passwd\t1:0\t-\nend\n",
        )
        .unwrap();
        let before = names_in(&d);
        assert!(recover(&d).is_err());
        assert_eq!(names_in(&d), before);
        // And a restore refuses while it is there.
        assert!(matches!(
            commit(&d, &read_files(&d).unwrap(), &writes, &mut real),
            Err(CommitError::Io(_))
        ));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn staged_files_with_no_note_are_removed_and_nothing_else() {
        let d = dir("strays");
        fs::write(d.join("favorites.txt"), "a").unwrap();
        fs::write(d.join("favorites.txt.ljbackup-new"), "b").unwrap();
        fs::write(d.join("playlists.txt.ljbackup-old"), "p").unwrap();
        fs::write(d.join(MANIFEST_TEMP), "half").unwrap();
        fs::write(d.join("song.flac.ljbackup-new"), "not ours").unwrap();
        assert_eq!(recover(&d).unwrap(), Recovered::Nothing);
        assert_eq!(names_in(&d), ["favorites.txt", "song.flac.ljbackup-new"]);
        assert_eq!(fs::read_to_string(d.join("favorites.txt")).unwrap(), "a");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_note_names_every_file_with_its_new_and_previous_bytes() {
        let entries = vec![
            Entry {
                name: "favorites.txt",
                new: Digest::of(b"b"),
                previous: Some(Digest::of(b"a")),
            },
            Entry {
                name: "playlists.txt",
                new: Digest::of(b""),
                previous: None,
            },
        ];
        let text = encode_manifest(&entries);
        assert_eq!(decode_manifest(&text), Some(entries.clone()));
        // Cut short, it is not read.
        let end = text.find("\nend\n").unwrap() + 1;
        assert_eq!(decode_manifest(&text[..end]), None);
        // No two notes are the same, even of the same files: a settled mark left beside one is
        // never taken for the next one's.
        let again = encode_manifest(&entries);
        assert_ne!(again, text);
        assert_eq!(decode_manifest(&again), Some(entries.clone()));
        assert_eq!(
            decode_done(
                encode_done(Way::Forward, text.as_bytes()).as_bytes(),
                again.as_bytes()
            ),
            None
        );
        // A reader stops at `end`, as the earlier builds' do.
        assert_eq!(decode_manifest(&text[..end + 4]), Some(entries));
    }

    #[test]
    fn a_commit_moves_the_generation_on() {
        let d = dir("generation");
        let (read, writes) = three(&d);
        let before = restore_generation();
        commit(&d, &read, &writes, &mut real).unwrap();
        assert!(restore_generation() > before);
        assert_new(&d);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_file_changed_since_it_was_read_stops_the_commit() {
        let d = dir("changed");
        fs::write(d.join("favorites.txt"), "a").unwrap();
        let read = read_files(&d).unwrap();
        fs::write(d.join("favorites.txt"), "a\nz").unwrap();
        let writes = vec![
            ("favorites.txt", b"b".to_vec()),
            ("playlists.txt", b"p".to_vec()),
        ];
        assert!(matches!(
            commit(&d, &read, &writes, &mut real),
            Err(CommitError::Changed)
        ));
        assert_eq!(fs::read_to_string(d.join("favorites.txt")).unwrap(), "a\nz");
        assert_eq!(names_in(&d), ["favorites.txt"]);
        fs::remove_dir_all(&d).unwrap();
    }
}
