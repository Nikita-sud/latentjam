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
//! 5. removes the note, then the copies.
//!
//! A note found later ([`recover`]: at the program's start, and before any export or restore)
//! means a commit stopped between 3 and 5. It is rolled forward when every new file is in place
//! or still beside its target, else back to the previous files when every one of them is in place
//! or kept beside; never to a mix. When neither can be done nothing is touched and the note stays.
//! Staged files with no note beside them are what a commit stopped before 3, or after 5, left:
//! they are removed (only those of the backup's own file names).
//!
//! The lock is also taken by the program's own writers of these files (the window's lists, the
//! player's history), so none of them writes between the check and the renames; each reads its
//! files again when [`restore_generation`] moved since it last read them, so no copy kept in
//! memory from before a restore is written over the restored files.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::engine::{Files, FILES};

const STAGED_SUFFIX: &str = ".ljbackup-new";
const PREVIOUS_SUFFIX: &str = ".ljbackup-old";
/// The commit note, present only while a commit's files are being renamed into place.
pub const MANIFEST_FILE: &str = "restore.ljbackup-commit";
const MANIFEST_TEMP: &str = "restore.ljbackup-commit.tmp";
const MANIFEST_HEADER: &str = "ljbackup-commit 1";
const MANIFEST_END: &str = "end";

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
pub fn lock_data() -> MutexGuard<'static, ()> {
    lock(&DATA)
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

/// Why a commit did not happen; in every case the files are as they were (or, when putting them
/// back failed, the commit note stays and [`recover`] finishes the commit, never to a mix).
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
    file.sync_all()
}

fn current(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn sync_dir(dir: &Path) {
    lj_history::files::sync_directory_of(&dir.join(MANIFEST_FILE));
}

/// A file's length and 64-bit FNV-1a hash: enough to tell a file's new bytes from its previous
/// ones (not a guard against anyone forging a file).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Digest {
    len: u64,
    hash: u64,
}

impl Digest {
    fn of(bytes: &[u8]) -> Digest {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in bytes {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        Digest {
            len: bytes.len() as u64,
            hash,
        }
    }

    fn of_file(path: &Path) -> io::Result<Option<Digest>> {
        Ok(current(path)?.map(|b| Digest::of(&b)))
    }

    fn encode(&self) -> String {
        format!("{}:{:016x}", self.len, self.hash)
    }

    fn decode(text: &str) -> Option<Digest> {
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

fn encode_manifest(entries: &[Entry]) -> String {
    let mut text = format!("{MANIFEST_HEADER}\n");
    for e in entries {
        let previous = e.previous.map_or_else(|| "-".to_owned(), |d| d.encode());
        text.push_str(&format!("{}\t{}\t{previous}\n", e.name, e.new.encode()));
    }
    text.push_str(MANIFEST_END);
    text.push('\n');
    text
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

fn write_manifest(dir: &Path, entries: &[Entry]) -> io::Result<()> {
    let temp = dir.join(MANIFEST_TEMP);
    let written = write_synced(&temp, encode_manifest(entries).as_bytes())
        .and_then(|()| fs::rename(&temp, dir.join(MANIFEST_FILE)));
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

/// Puts every new file in place, when each is in place or staged beside; `None` when one is
/// neither (then nothing was touched).
fn roll_forward(dir: &Path, entries: &[Entry], rename: &mut Rename) -> Option<io::Result<()>> {
    let mut moves = Vec::new();
    for e in entries {
        let target = dir.join(e.name);
        match Digest::of_file(&target) {
            Ok(Some(d)) if d == e.new => continue,
            Ok(_) => {}
            Err(err) => return Some(Err(err)),
        }
        match Digest::of_file(&staged_path(&target)) {
            Ok(Some(d)) if d == e.new => moves.push((staged_path(&target), target)),
            Ok(_) => return None,
            Err(err) => return Some(Err(err)),
        }
    }
    Some(moves.iter().try_for_each(|(from, to)| rename(from, to)))
}

/// Puts every previous file back (and removes a file there was none of), when each is in place or
/// kept beside; `None` when one is neither (then nothing was touched).
fn roll_back(dir: &Path, entries: &[Entry], rename: &mut Rename) -> Option<io::Result<()>> {
    enum Step {
        Move(PathBuf, PathBuf),
        Remove(PathBuf),
    }
    let mut steps = Vec::new();
    for e in entries {
        let target = dir.join(e.name);
        let now = match Digest::of_file(&target) {
            Ok(d) => d,
            Err(err) => return Some(Err(err)),
        };
        match e.previous {
            Some(previous) if now == Some(previous) => {}
            Some(previous) => match Digest::of_file(&previous_path(&target)) {
                Ok(Some(d)) if d == previous => {
                    steps.push(Step::Move(previous_path(&target), target))
                }
                Ok(_) => return None,
                Err(err) => return Some(Err(err)),
            },
            None if now.is_none() => {}
            // Only the commit's own new file is removed; anything else there is left alone.
            None if now == Some(e.new) => steps.push(Step::Remove(target)),
            None => return None,
        }
    }
    Some(steps.iter().try_for_each(|step| match step {
        Step::Move(from, to) => rename(from, to),
        Step::Remove(path) => fs::remove_file(path),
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
    first_error.map_or(Ok(()), Err)
}

/// The commit is decided (its files are all new or all previous): the note goes, then the copies.
fn finish(dir: &Path) -> io::Result<()> {
    sync_dir(dir);
    remove_if_present(&dir.join(MANIFEST_FILE))?;
    sync_dir(dir);
    sweep(dir)
}

fn recover_locked(dir: &Path) -> io::Result<Recovered> {
    let text = match fs::read(dir.join(MANIFEST_FILE)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            sweep(dir)?;
            return Ok(Recovered::Nothing);
        }
        Err(e) => return Err(e),
        Ok(bytes) => bytes,
    };
    let entries = String::from_utf8(text)
        .ok()
        .as_deref()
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
    let _data = lock_data();
    let mut rename = |from: &Path, to: &Path| fs::rename(from, to);
    let outcome = match roll_forward(dir, &entries, &mut rename) {
        Some(r) => r.map(|()| Recovered::RolledForward),
        None => match roll_back(dir, &entries, &mut rename) {
            Some(r) => r.map(|()| Recovered::RolledBack),
            None => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "an interrupted restore has neither all its new files nor all its previous ones: \
                 left as it is",
            )),
        },
    };
    GENERATION.fetch_add(1, Ordering::SeqCst);
    let outcome = outcome?;
    finish(dir)?;
    Ok(outcome)
}

/// Finishes a commit a stop interrupted (forward, or back when it cannot go forward) and removes
/// staged files left with no commit note. At the program's start and before an export or a
/// restore. An error means something was left as it is, the note included, for a later try.
pub fn recover(dir: &Path) -> io::Result<Recovered> {
    let _commits = lock(&COMMITS);
    recover_locked(dir)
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

/// [`commit`], stopping as a crash would after `stop_after` renames when it is given (tests).
pub(crate) fn commit_until(
    dir: &Path,
    read: &Files,
    writes: &[(&'static str, Vec<u8>)],
    rename: &mut Rename,
    stop_after: Option<usize>,
) -> Result<(), CommitError> {
    let changes: Vec<&(&'static str, Vec<u8>)> = writes
        .iter()
        .filter(|(name, bytes)| read.get(name).and_then(Option::as_ref) != Some(bytes))
        .collect();
    if changes.is_empty() {
        return Ok(());
    }
    let _commits = lock(&COMMITS);
    fs::create_dir_all(dir)?;
    if recover_locked(dir)? != Recovered::Nothing {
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
    let data = lock_data();
    for (name, _) in &changes {
        match current(&dir.join(name)) {
            Ok(now) if now.as_ref() == read.get(name).and_then(Option::as_ref) => {}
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
    if let Err(e) = write_manifest(dir, &entries) {
        drop(data);
        let _ = sweep(dir);
        return Err(e.into());
    }
    for (index, e) in entries.iter().enumerate() {
        if stop_after == Some(index) {
            return Ok(());
        }
        let target = dir.join(e.name);
        if let Err(error) = rename(&staged_path(&target), &target) {
            GENERATION.fetch_add(1, Ordering::SeqCst);
            // Back to how it was: every file swapped before this one gets its old bytes.
            let back = match roll_back(dir, &entries, rename) {
                Some(Ok(())) => finish(dir).map_err(|e| format!("the leftovers stay: {e}")),
                Some(Err(e)) => Err(format!("putting the files back failed: {e}")),
                None => Err("the previous files are not all there to put back".to_owned()),
            };
            return Err(match back {
                Ok(()) => error.into(),
                Err(why) => CommitError::Io(io::Error::new(
                    error.kind(),
                    format!(
                        "{error}; {why}; the commit note stays, so the next start finishes the \
                         restore"
                    ),
                )),
            });
        }
    }
    GENERATION.fetch_add(1, Ordering::SeqCst);
    if let Err(e) = finish(dir) {
        // Every file is in place; the note is finished forward at the next start.
        eprintln!("[backup] the restore's leftovers stay until the next start: {e}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(decode_manifest(&text), Some(entries));
        // Cut short, it is not read.
        assert_eq!(decode_manifest(text.trim_end_matches("end\n")), None);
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
