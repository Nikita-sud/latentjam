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
//!   was to be cleared, even with the very same bytes: it is left alone.
//!
//! A restore also takes the files it brings back out of the note before it commits
//! ([`restored`]), those included that already hold what it would write.
//!
//! What cannot be cleared at the start (a read-only disk, a file held by another program) keeps
//! the note; the program runs on, the window says so once ([`take_left`]), and the clearing is
//! tried again before each write of the data folder ([`crate::device::lock_data`]) and at the
//! next start.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use lj_core::atomic_file;
use lj_history::files::{self, names};
use lj_platform::file_identity::FileIdentity;

use crate::device::{self, Digest};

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

/// The files of the data folder that "Clear history" removes or empties. Their damaged copies
/// ([`damaged_copies`]) go with them.
pub const CLEARED_FILES: [&str; 6] = [
    names::LISTENING_HISTORY,
    HELD_LISTENS_FILE,
    HELD_LISTENS_SPARE_FILE,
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

/// The note in `dir`: `None` when there is none, or none this build can read.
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

fn write_note(dir: &Path, entries: &[Entry]) -> io::Result<()> {
    if entries.is_empty() {
        return remove_note(dir);
    }
    atomic_file::write(&dir.join(MARKER_FILE), encode(entries).as_bytes())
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
/// cannot be removed names only what is gone, or what was asked to go.
pub fn end(dir: &Path) {
    if let Err(e) = remove_note(dir) {
        eprintln!("[history] the note of the clearing stays: {e}");
    }
    unfinished().retain(|left| left.dir != dir);
    lock(&LEFT).retain(|(d, _)| d != dir);
}

/// The clearing left something, and the listener was told: tried again before each write.
pub fn leave(dir: &Path) {
    register(dir, String::new());
}

/// The restore about to commit in `dir` brings back the files `written`: they are no longer to be
/// cleared, whatever they hold. Called holding the data folder's lock, before the commit is
/// decided; an error means the note still names them, and the restore must not go ahead.
pub(crate) fn restored(dir: &Path, written: &[&str]) -> io::Result<()> {
    let Some(mut entries) = note(dir)? else {
        return Ok(());
    };
    let before = entries.len();
    entries.retain(|e| {
        !written.contains(&e.name.as_str())
            // The hearts' times come with the hearts; a restore that finds them as they are to be
            // does not write them.
            && !(e.name == names::FAVORITE_TIMES && written.contains(&names::FAVORITES))
    });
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
            .and_then(|file| file.sync_all())
            .map_err(|_| error),
        other => other,
    }
}

/// Clears what is left of `entry`; whether anything changed.
fn clear_entry(dir: &Path, entry: &Entry, wait: bool) -> io::Result<bool> {
    let path = dir.join(&entry.name);
    let Some((bytes, identity)) = read(&path)? else {
        return Ok(false);
    };
    let held = usize::try_from(entry.held.len).unwrap_or(usize::MAX);
    let as_it_was = bytes.len() == held && identity == entry.identity;
    let grown = bytes.len() > held && identity.file == entry.identity.file;
    if !(as_it_was || grown) || Digest::of(&bytes[..held]) != entry.held {
        if !bytes.is_empty() {
            eprintln!(
                "[history] {} is no longer what was to be cleared: it stays",
                path.display()
            );
        }
        return Ok(false);
    }
    // An append to a line cut off ends that line first: the line feed is not the new line's.
    let added = &bytes[held..];
    let start = (added.iter()).position(|b| !matches!(b, b'\n' | b'\r'));
    match start {
        None => remove(&path, wait)?,
        Some(start) => files::atomic_replace(&path, |out| out.write_all(&added[start..]))?,
    }
    Ok(true)
}

/// Carries out the note in `dir`, holding the data folder's lock; whether there was one. An error
/// means something is left, and so is the note.
fn finish(dir: &Path, wait: bool) -> io::Result<bool> {
    if device::restore_unfinished(dir) {
        // Its files are part new, part previous: it comes first.
        return Err(io::Error::other("an interrupted restore comes first"));
    }
    let Some(entries) = note(dir)? else {
        return Ok(false);
    };
    let mut changed = false;
    let mut failed = None;
    for entry in &entries {
        match clear_entry(dir, entry, wait) {
            Ok(c) => changed |= c,
            Err(e) => {
                let e = io::Error::new(e.kind(), format!("{}: {e}", entry.name));
                failed.get_or_insert(e);
            }
        }
    }
    if changed {
        device::files_changed();
    }
    if let Some(e) = failed {
        return Err(e);
    }
    if let Err(e) = remove_note(dir) {
        // It names nothing that is still there.
        eprintln!("[history] the note of a finished clearing stays: {e}");
    }
    Ok(true)
}

/// What became of a clearing a stop had cut off, for the window ([`take_left`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeftClearing {
    /// Some of it could not be cleared at the start; it is tried again.
    Unfinished,
    /// A later try finished it: what the window shows of the history is gone.
    Finished,
}

static LEFT: Mutex<Vec<(PathBuf, LeftClearing)>> = Mutex::new(Vec::new());

/// A data folder whose clearing is not finished, and the error last put in the log (said again
/// only when it changes).
struct Unfinished {
    dir: PathBuf,
    said: String,
}

static UNFINISHED: Mutex<Vec<Unfinished>> = Mutex::new(Vec::new());

fn lock<T>(m: &'static Mutex<T>) -> MutexGuard<'static, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn unfinished() -> MutexGuard<'static, Vec<Unfinished>> {
    lock(&UNFINISHED)
}

fn register(dir: &Path, said: String) {
    let mut all = unfinished();
    all.retain(|left| left.dir != dir);
    all.push(Unfinished {
        dir: dir.to_path_buf(),
        said,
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
    let mut all = lock(&LEFT);
    let at = all.iter().position(|(d, _)| d == dir)?;
    Some(all.remove(at).1)
}

/// Whether a clearing of `dir` could not be finished in this run so far: its files still hold
/// what is to be cleared, so none of them may be emptied into another.
pub fn is_unfinished(dir: &Path) -> bool {
    unfinished().iter().any(|left| left.dir == dir)
}

/// At the program's start, after [`crate::device::recover`] and before anything reads or writes
/// the history: finishes the clearing a stop cut off in `dir`. One look at the folder when there
/// is none. What cannot be cleared stays noted, for the window to tell and for later tries.
pub fn finish_at_start(dir: &Path) {
    if fs::symlink_metadata(dir.join(MARKER_FILE)).is_err() {
        return;
    }
    let _data = device::lock_data();
    match finish(dir, true) {
        Ok(true) => eprintln!("[history] an interrupted Clear history was finished"),
        Ok(false) => {}
        Err(e) => {
            eprintln!(
                "[history] an interrupted Clear history cannot be finished now; it is tried \
                 again before the next write: {e}"
            );
            register(dir, e.to_string());
            tell(dir, LeftClearing::Unfinished);
        }
    }
}

/// Before a write ([`crate::device::lock_data`], whose lock is held): a clearing that could not be
/// finished is tried again, without waiting for a busy file.
pub(crate) fn settle_left() {
    let dirs: Vec<PathBuf> = unfinished().iter().map(|left| left.dir.clone()).collect();
    for dir in dirs {
        match finish(&dir, false) {
            Ok(_) => {
                eprintln!("[history] the interrupted Clear history is finished");
                unfinished().retain(|left| left.dir != dir);
                tell(&dir, LeftClearing::Finished);
            }
            Err(e) => {
                let e = e.to_string();
                let mut all = unfinished();
                if let Some(left) = all.iter_mut().find(|l| l.dir == dir && l.said != e) {
                    eprintln!("[history] the interrupted Clear history is still left: {e}");
                    left.said = e;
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
        assert_eq!(take_left(&d), None);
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
            "listening_history.log.bad.",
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
