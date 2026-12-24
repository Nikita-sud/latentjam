// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The only place that replaces stored files. A crash or a full disk mid-write must leave the old
//! file intact, so we write a temporary file next to it, force it to the disk, rename it over the
//! old one and force the folder.
//!
//! A stored file is read with [`read_stored`]. One whose bytes do not parse is kept aside
//! ([`keep_aside`]) rather than written over by the next save. One that cannot be read at all
//! (an I/O error, a permission, another program holding it) is left where it is: its content is
//! most likely fine, only this read failed. The program runs on its defaults, and no write
//! replaces that file while it cannot be read: a write first reads it again, and is refused
//! while that fails; once it reads, the file, which holds what this run never loaded, is kept
//! aside before the write replaces it.
//!
//! Each write has a temporary file of its own (`.<name>.<process>.<number>.ljtmp`, made only if
//! no file has that name): two writers of one file, in one process or two, never write into the
//! same temporary file, and one's failure never removes the other's. What a writer that died
//! left is removed by [`remove_stale_temps`].

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

/// What [`read_stored`] found.
#[derive(Debug)]
pub enum Stored {
    /// No such file: nothing was stored yet.
    Missing,
    /// Its bytes.
    Read(Vec<u8>),
    /// It is there (or may be) but could not be read: not written over until it can be.
    Unreadable(io::Error),
}

/// The stored files whose last read in this process failed (not "missing"): no write replaces
/// one of them before it reads again ([`clear_to_write`]).
static UNREAD: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

fn unread() -> MutexGuard<'static, Option<HashSet<PathBuf>>> {
    UNREAD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Reads the stored file `path`. A read that fails for another reason than a missing file marks
/// it unread: until a later read of it succeeds, a [`write`] of it reads it again first and is
/// refused while that fails, so a run on defaults never replaces a file it could not load.
pub fn read_stored(path: &Path) -> Stored {
    let read = fs::read(path);
    let mut unread = unread();
    match read {
        Ok(bytes) => {
            if let Some(set) = unread.as_mut() {
                set.remove(path);
            }
            Stored::Read(bytes)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if let Some(set) = unread.as_mut() {
                set.remove(path);
            }
            Stored::Missing
        }
        Err(e) => {
            unread
                .get_or_insert_with(HashSet::new)
                .insert(path.to_path_buf());
            Stored::Unreadable(e)
        }
    }
}

/// Before `path` is replaced: when its last read failed, it is read again. Still failing, the
/// write is refused (the file stays, for a later start to read). Read now, its bytes are what
/// this run never loaded, so the file is kept aside before the write replaces it. Held under
/// the lock of the unread files, so two writes cannot both keep it aside.
fn clear_to_write(path: &Path) -> io::Result<()> {
    let mut unread = unread();
    let Some(set) = unread.as_mut().filter(|set| set.contains(path)) else {
        return Ok(());
    };
    match fs::read(path) {
        Ok(_) => {
            let bad = move_aside(path)?;
            eprintln!(
                "[files] {} could not be read when the program started and can be now; what it \
                 held is kept as {} before it is written",
                path.display(),
                bad.display()
            );
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(io::Error::new(
                e.kind(),
                format!(
                    "{} could not be read, so it is not written over: {e}",
                    path.display()
                ),
            ))
        }
    }
    set.remove(path);
    Ok(())
}

/// Replaces `path` with `bytes`. On any failure the old file stays as it was. A file whose last
/// [`read_stored`] failed is not replaced while it still cannot be read.
pub fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_with(path, |f| f.write_all(bytes))
}

/// Replaces `path` with what `fill` writes into the new file (for content too large to build in
/// memory first). On any failure, `fill`'s own included, the old file stays as it was. A file
/// whose last [`read_stored`] failed is not replaced while it still cannot be read.
pub fn write_with(
    path: &Path,
    fill: impl FnOnce(&mut File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    write_with_check(path, fill, |_| Ok(()))
}

/// [`write_with`], with `check` run on the finished new file, written and on the disk, just
/// before it replaces `path`: an error from `check` stops the write, which leaves `path` as it
/// is. For a writer that must first make sure `path` still holds what it read (another copy of
/// the program may have added to it meanwhile).
pub fn write_with_check(
    path: &Path,
    fill: impl FnOnce(&mut File) -> std::io::Result<()>,
    check: impl FnOnce(&File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    clear_to_write(path)?;
    let tmp = temp_path(path);
    // Made only when no file has its name: a file of that name is someone else's, and is
    // neither written into nor removed.
    let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let result = (|| {
        fill(&mut f)?;
        // The data must be on disk before the rename makes it the real file.
        sync(&f)?;
        check(&f)?;
        drop(f);
        while_busy(|| fs::rename(&tmp, path))?;
        // The rename itself must survive a power cut too. Best effort: the new file is already
        // the real one, and a folder that cannot be opened (Windows has no handle for it) does
        // not make the write a failure.
        sync_folder_of(path);
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// How many files kept aside one stored file has at most (`<name>.bad`, `<name>.bad.2`, ...).
/// Each is a whole stored file (settings, the folder list, the saved queue: kilobytes, at most a
/// few megabytes), so room is not what bounds them: the bound only keeps a fault that comes back
/// at every start from filling the folder. Ten is far more breakages of one file than anyone
/// lets pass before looking, and holds every one of the files of a person who has not.
pub const KEPT_ASIDE: usize = 10;

/// Moves the stored file `path`, whose bytes did not parse, aside beside it, so that the next
/// save does not write over it, and says so in the log under `who`. Returns where it went.
///
/// Each time it goes to a new name, after the ones kept before: `<name>.bad`, then
/// `<name>.bad.2`, `<name>.bad.3` and so on. When more than [`KEPT_ASIDE`] are kept, the oldest
/// but the first go: the first is the file as it was before the program ever ran on defaults
/// over it.
pub fn keep_aside(path: &Path, who: &str) -> std::io::Result<PathBuf> {
    let moved = move_aside(path);
    match &moved {
        Ok(bad) => eprintln!(
            "[{who}] {} could not be read; it is kept as {} and the defaults are used",
            path.display(),
            bad.display()
        ),
        Err(e) => eprintln!(
            "[{who}] {} could not be read, nor kept aside ({e}); it is not written over",
            path.display()
        ),
    }
    moved
}

/// Moves `copy`, another version of the stored file `path` (one that must not be lost, but must
/// not stay where it is either), to the next of `path`'s kept-aside names, beside the ones
/// [`keep_aside`] keeps: `<name>.bad`, `<name>.bad.2`, ... (never over a file there). Returns
/// where it went. `path` itself is not touched.
pub fn keep_beside(path: &Path, copy: &Path) -> std::io::Result<PathBuf> {
    move_aside_from(path, copy)
}

/// The kept-aside names of `path` and their numbers (`.bad` is 1), oldest first.
fn kept_aside(path: &Path) -> Vec<(u64, PathBuf)> {
    let Some(dir) = path.parent() else {
        return Vec::new();
    };
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    let mut base = path.file_name().unwrap_or_default().to_os_string();
    base.push(".bad");
    let base = base.to_string_lossy().into_owned();
    let mut found: Vec<(u64, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let number = aside_number(name.strip_prefix(base.as_str())?)?;
            Some((number, entry.path()))
        })
        .collect();
    found.sort();
    found
}

/// The number of a kept-aside name, from what follows its `.bad`.
fn aside_number(rest: &str) -> Option<u64> {
    if rest.is_empty() {
        return Some(1);
    }
    let digits = rest.strip_prefix('.')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|n| *n >= 2)
}

/// Whether `suffix`, what follows a stored file's name, is exactly one [`keep_aside`] gives:
/// `.bad`, `.bad.2`, `.bad.3`, ... (not `.bad.1`, `.bad.02` or `.bad.old`).
pub fn is_kept_suffix(suffix: &str) -> bool {
    suffix
        .strip_prefix(".bad")
        .is_some_and(|rest| aside_number(rest).is_some_and(|n| n == 1 || rest == format!(".{n}")))
}

/// What stands beside the stored file `path` under exactly the names [`keep_aside`] gives
/// ([`is_kept_suffix`]), oldest first.
pub fn kept_copies(path: &Path) -> Vec<PathBuf> {
    let kept = kept_aside(path);
    kept.into_iter()
        .filter(|(n, copy)| *copy == aside_name(path, *n))
        .map(|(_, copy)| copy)
        .collect()
}

/// The name of kept-aside file number `n` of `path`.
fn aside_name(path: &Path, n: u64) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".bad");
    if n > 1 {
        name.push(format!(".{n}"));
    }
    path.with_file_name(name)
}

/// Moves `path` to the next kept-aside name (never over a file there) and keeps at most
/// [`KEPT_ASIDE`] of them.
fn move_aside(path: &Path) -> io::Result<PathBuf> {
    move_aside_from(path, path)
}

/// Moves `from` to the next kept-aside name of `path` and keeps at most [`KEPT_ASIDE`] of them.
fn move_aside_from(path: &Path, from: &Path) -> io::Result<PathBuf> {
    let kept = kept_aside(path);
    let mut n = kept.last().map_or(1, |(n, _)| n + 1);
    let mut bad = aside_name(path, n);
    while fs::symlink_metadata(&bad).is_ok() {
        n += 1;
        bad = aside_name(path, n);
    }
    // A rename, not a copy: whatever made the file unreadable, its bytes move as they are.
    while_busy(|| fs::rename(from, &bad))?;
    sync_folder_of(path);
    let kept = kept_aside(path);
    if kept.len() > KEPT_ASIDE {
        // The first is kept; the oldest after it go.
        for (_, old) in kept.iter().skip(1).take(kept.len() - KEPT_ASIDE) {
            let _ = fs::remove_file(old);
        }
        sync_folder_of(path);
    }
    Ok(bad)
}

/// Forces what was written to `file` (or, on Unix, the entries of a folder) to the disk. Every
/// durable write goes through here, not through [`File::sync_all`]: on Apple systems that asks
/// for a flush of the drive's own cache (`F_FULLFSYNC`), which some volumes (network shares
/// among them) do not have and refuse. Those get a plain `fsync`, as on the phone. Any other
/// error stays one: an `fsync` after a failed write can succeed with nothing written.
pub fn sync(file: &File) -> io::Result<()> {
    let synced = file.sync_all();
    #[cfg(target_vendor = "apple")]
    if synced.as_ref().is_err_and(no_full_flush) {
        return plain_fsync(file);
    }
    synced
}

/// `ENOTSUP`, `EINVAL` and `ENOTTY`: the volume does not know `F_FULLFSYNC`.
#[cfg(target_vendor = "apple")]
fn no_full_flush(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(45 | 22 | 25))
}

#[cfg(target_vendor = "apple")]
fn plain_fsync(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    extern "C" {
        fn fsync(fd: std::ffi::c_int) -> std::ffi::c_int;
    }
    loop {
        // SAFETY: the descriptor is open for as long as `file` is borrowed.
        if unsafe { fsync(file.as_raw_fd()) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

#[cfg(unix)]
pub(crate) fn sync_folder_of(path: &Path) {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        let _ = File::open(dir).and_then(|d| sync(&d));
    }
}

/// Windows has no folder handle std can open; NTFS logs the rename in order with the file.
#[cfg(not(unix))]
pub(crate) fn sync_folder_of(_path: &Path) {}

/// Waits between tries while another program holds the old file open: about half a second in all,
/// short enough for the caller to block on.
const BUSY_WAITS_MS: [u64; 6] = [10, 20, 40, 80, 160, 200];

/// Windows refuses to replace a file that an antivirus, the search indexer or a backup tool has
/// open at that moment; they let go within milliseconds. Access denied (5), sharing violation (32)
/// and lock violation (33) are what the rename reports then. A read-only old file reports 5 too
/// and still fails, after the waits.
#[cfg(windows)]
fn is_busy(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(5 | 32 | 33))
}

/// Elsewhere a rename over an open file succeeds, so no error means "try again".
#[cfg(not(windows))]
fn is_busy(_: &std::io::Error) -> bool {
    false
}

/// Runs `op`, a rename or a removal of a stored file, again while it fails because another
/// program holds the file at that moment (Windows; see [`is_busy`]), with the waits a [`write`]
/// gets: about half a second in all. Elsewhere it runs once. Returns the last error.
pub fn while_busy<T>(op: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    retry(op, is_busy, &BUSY_WAITS_MS, std::thread::sleep)
}

/// Runs `op`; while it fails with an error `busy` accepts, waits the next of `waits_ms` and runs
/// it again. Returns the last error once the waits are used up.
fn retry<T>(
    mut op: impl FnMut() -> std::io::Result<T>,
    busy: impl Fn(&std::io::Error) -> bool,
    waits_ms: &[u64],
    mut sleep: impl FnMut(Duration),
) -> std::io::Result<T> {
    let mut waits = waits_ms.iter();
    loop {
        match op() {
            Err(e) if busy(&e) => match waits.next() {
                Some(&ms) => sleep(Duration::from_millis(ms)),
                None => return Err(e),
            },
            other => return other,
        }
    }
}

/// The end of every temporary file's name.
const TEMP_END: &str = ".ljtmp";

/// How much of a stored file's name its temporary name repeats: a name has 255 bytes on Linux, and
/// the dots, the process, the number and [`TEMP_END`] take at most 39.
const TEMP_STORED_BYTES: usize = 200;

static TEMPS: AtomicU64 = AtomicU64::new(0);

/// A new temporary name beside `path`: `.<name>.<process>.<number>.ljtmp`, unique to this write
/// among the writes of this process, and to this process among those running. Of a long name only
/// the start is taken: the whole must fit where the file's own name does.
pub(crate) fn temp_path(path: &Path) -> PathBuf {
    let mut name = OsString::from(".");
    let stored = path.file_name().unwrap_or_default();
    if stored.len() <= TEMP_STORED_BYTES {
        name.push(stored);
    } else {
        let stored = stored.to_string_lossy();
        name.push(crate::filename::cap_bytes(&stored, TEMP_STORED_BYTES));
    }
    name.push(format!(
        ".{}.{}{TEMP_END}",
        std::process::id(),
        TEMPS.fetch_add(1, Ordering::Relaxed)
    ));
    path.with_file_name(name)
}

/// The process that made the temporary file named `name`, if it is one of [`temp_path`]'s.
fn temp_owner(name: &std::ffi::OsStr) -> Option<u32> {
    // The stored file's own name may hold anything (even bytes that are not UTF-8), so the
    // name is read from its end, which is ours and ASCII.
    let name = name.to_string_lossy();
    let rest = name.strip_prefix('.')?.strip_suffix(TEMP_END)?;
    let mut parts = rest.rsplitn(3, '.');
    let number = parts.next()?;
    let process = parts.next()?;
    let stored = parts.next()?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    (digits(number) && digits(process) && !stored.is_empty())
        .then(|| process.parse().ok())
        .flatten()
}

/// How old (since its last write) a temporary file of another process must be before
/// [`remove_stale_temps`] takes it for one whose writer died: a write keeps its temporary file
/// for the time of one save and writes to it all along, so no living writer leaves one untouched
/// this long.
pub const STALE_TEMP_AGE: Duration = Duration::from_secs(60 * 60);

/// Removes, in `dir` and its folders down to `depth` levels, the temporary files [`write`] left
/// when its process died between making one and renaming it: only names of the form it makes,
/// never one of this process, never one written to within `older_than` (a writer of another
/// process may still be at it, e.g. a copy of the program on a folder whose lock the system
/// cannot keep). Returns how many went. Safe to run beside writers.
pub fn remove_stale_temps(dir: &Path, depth: usize, older_than: Duration) -> usize {
    let now = SystemTime::now();
    let me = std::process::id();
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if depth > 0 {
                removed += remove_stale_temps(&entry.path(), depth - 1, older_than);
            }
            continue;
        }
        if !kind.is_file() || temp_owner(&entry.file_name()).is_none_or(|owner| owner == me) {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|age| age >= older_than);
        if old && fs::remove_file(entry.path()).is_ok() {
            eprintln!(
                "[files] removed {}, left by a write that never finished",
                entry.path().display()
            );
            removed += 1;
        }
    }
    removed
}

/// The temporary files earlier builds left in the data folder when they stopped mid-write, by
/// their exact names: before each write had a temporary file of its own, [`write`] wrote every
/// stored file through `<name>.tmp` beside it (folders, settings, the saved queue, the analysis
/// state, the map's rebuild request), and the settings before that through `ui-settings.tmp`.
/// No build writes these names any more, so nothing else ever removes one. (The analysis
/// tables' own `<table>.tmp` is not here: their store still uses that name and removes it.)
pub const OLD_DATA_TEMPS: &[&str] = &[
    "folders.json.tmp",
    "ui-settings.json.tmp",
    "ui-settings.tmp",
    "playback.json.tmp",
    "analysis_desktop.json.tmp",
    "map_rebuild_requested_at.txt.tmp",
];

/// The same for the cache folder: the scan's cache and the graphics card remembered.
pub const OLD_CACHE_TEMPS: &[&str] = &["scan-cache-v1.json.tmp", "graphics-card-v1.txt.tmp"];

/// Removes from `dir` (that folder only, not its folders) each of `names` that is a plain file
/// not written to within `older_than`: what an earlier build left of a write it never finished
/// ([`OLD_DATA_TEMPS`], [`OLD_CACHE_TEMPS`]). Any other name, a folder or a link of one of these
/// names, and a fresh one (an earlier build may still run on the folder: it took no lock) stay.
/// Returns how many went.
pub fn remove_old_temps(dir: &Path, names: &[&str], older_than: Duration) -> usize {
    let now = SystemTime::now();
    let mut removed = 0;
    for name in names {
        let path = dir.join(name);
        // Not followed: a link is not one of the files a write made.
        let Ok(md) = fs::symlink_metadata(&path) else {
            continue;
        };
        let old = md
            .modified()
            .ok()
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|age| age >= older_than);
        if md.is_file() && old && fs::remove_file(&path).is_ok() {
            eprintln!(
                "[files] removed {}, left by an earlier build's write that never finished",
                path.display()
            );
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error, ErrorKind};

    fn busy_kind(e: &Error) -> bool {
        e.kind() == ErrorKind::PermissionDenied
    }

    #[test]
    fn retry_waits_while_busy_then_succeeds() {
        let mut calls = 0;
        let mut slept = Vec::new();
        let result = retry(
            || {
                calls += 1;
                if calls < 3 {
                    Err(Error::from(ErrorKind::PermissionDenied))
                } else {
                    Ok(calls)
                }
            },
            busy_kind,
            &[10, 20, 40],
            |d| slept.push(d.as_millis()),
        );
        assert_eq!(result.unwrap(), 3);
        assert_eq!(slept, [10, 20]);
    }

    #[test]
    fn retry_gives_up_after_the_last_wait() {
        let mut calls = 0;
        let mut slept = 0;
        let result: std::io::Result<()> = retry(
            || {
                calls += 1;
                Err(Error::from(ErrorKind::PermissionDenied))
            },
            busy_kind,
            &[10, 20],
            |_| slept += 1,
        );
        assert_eq!(result.unwrap_err().kind(), ErrorKind::PermissionDenied);
        assert_eq!((calls, slept), (3, 2));
    }

    #[test]
    fn retry_returns_other_errors_at_once() {
        let mut calls = 0;
        let result: std::io::Result<()> = retry(
            || {
                calls += 1;
                Err(Error::from(ErrorKind::NotFound))
            },
            busy_kind,
            &[10, 20],
            |_| panic!("must not wait"),
        );
        assert_eq!(result.unwrap_err().kind(), ErrorKind::NotFound);
        assert_eq!(calls, 1);
    }

    #[test]
    fn replaces_and_leaves_no_temp_file() {
        let dir = crate::library::tests::temp_dir("atomic");
        let p = dir.join("sub").join("f.json");
        write(&p, b"one").unwrap();
        write(&p, b"two").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"two");
        assert_eq!(fs::read_dir(p.parent().unwrap()).unwrap().count(), 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn replaces_a_file_deeper_than_260_characters() {
        let dir = crate::library::tests::temp_dir("atomic-deep");
        let p = crate::library::tests::deep_dir(&dir).join("f.json");
        write(&p, b"one").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"one");
        write(&p, b"two").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"two");
        assert_eq!(fs::read_dir(p.parent().unwrap()).unwrap().count(), 1);
        let _ = fs::remove_dir_all(dir);
    }

    /// Two writers of one file at once (two copies of the program, or two threads): each has a
    /// temporary file of its own, so neither writes into the other's and the file ends whole,
    /// as the last rename left it.
    #[test]
    fn two_writers_of_one_file_never_tear_it() {
        let dir = crate::library::tests::temp_dir("atomic-two");
        let p = dir.join("favorites.txt");
        write(&p, b"old").unwrap();
        write_with(&p, |f| {
            f.write_all(b"first half of A,")?;
            // B writes the whole file while A is half-way through its own.
            write(&p, b"all of B").unwrap();
            f.write_all(b" second half of A")
        })
        .unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"first half of A, second half of A");
        assert_eq!(
            fs::read_dir(&dir).unwrap().count(),
            1,
            "no temporary file left"
        );
        let _ = fs::remove_dir_all(dir);
    }

    /// A writer that fails removes its own temporary file, never another writer's.
    #[test]
    fn a_failed_write_leaves_another_writers_temporary_file() {
        let dir = crate::library::tests::temp_dir("atomic-fail-other");
        let p = dir.join("f.json");
        write(&p, b"old").unwrap();
        let mut others = None;
        let failed = write_with(&p, |_| {
            let other = temp_path(&p);
            fs::write(&other, b"another writer's").unwrap();
            others = Some(other);
            Err(std::io::Error::other("full disk"))
        });
        assert!(failed.is_err());
        let other = others.unwrap();
        assert_eq!(fs::read(&other).unwrap(), b"another writer's");
        assert_eq!(fs::read(&p).unwrap(), b"old");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn temporary_names_say_whose_they_are() {
        let t = temp_path(Path::new("/d/ui-settings.json"));
        let name = t.file_name().unwrap();
        assert_eq!(temp_owner(name), Some(std::process::id()));
        assert_ne!(t, temp_path(Path::new("/d/ui-settings.json")));
        for other in [
            "ui-settings.json",
            "ui-settings.json.tmp",
            ".ui-settings.json.ljtmp",
            ".x.12.ljtmp",
            ".x.a.1.ljtmp",
            "..12.3.ljtmp",
        ] {
            assert_eq!(temp_owner(std::ffi::OsStr::new(other)), None, "{other}");
        }
        assert_eq!(
            temp_owner(std::ffi::OsStr::new(".a.b.json.77.3.ljtmp")),
            Some(77)
        );
    }

    /// Only a temporary file of another process, untouched for long, is taken for a dead
    /// writer's; this process's, a fresh one, and every other name stay.
    #[test]
    fn stale_temporary_files_of_dead_writers_are_removed() {
        let dir = crate::library::tests::temp_dir("atomic-stale");
        let sub = dir.join("analysis");
        fs::create_dir_all(&sub).unwrap();
        let hour_ago = SystemTime::now() - Duration::from_secs(2 * 60 * 60);
        let make = |p: &Path, old: bool| {
            fs::write(p, b"x").unwrap();
            if old {
                File::options()
                    .write(true)
                    .open(p)
                    .unwrap()
                    .set_modified(hour_ago)
                    .unwrap();
            }
        };
        let dead = dir.join(".favorites.txt.999999999.4.ljtmp");
        let dead_deeper = sub.join(".rows.bin.999999999.0.ljtmp");
        let fresh = dir.join(".playlists.txt.999999999.5.ljtmp");
        let mine = temp_path(&dir.join("ui-settings.json"));
        let user = dir.join("notes.ljtmp");
        let real = dir.join("favorites.txt");
        make(&dead, true);
        make(&dead_deeper, true);
        make(&fresh, false);
        make(&mine, true);
        make(&user, true);
        make(&real, true);
        assert_eq!(remove_stale_temps(&dir, 0, STALE_TEMP_AGE), 1);
        assert!(!dead.exists() && dead_deeper.exists());
        assert_eq!(remove_stale_temps(&dir, 1, STALE_TEMP_AGE), 1);
        assert!(!dead_deeper.exists());
        assert!(fresh.exists() && mine.exists() && user.exists() && real.exists());
        let _ = fs::remove_dir_all(dir);
    }

    /// Only the exact names earlier builds wrote, only when untouched for long, only in the
    /// folder given: the stored files beside them, other `.tmp` names, a folder or a fresh file
    /// of such a name and the folders below all stay.
    #[test]
    fn old_temporary_names_of_earlier_builds_are_removed_when_stale() {
        let dir = crate::library::tests::temp_dir("atomic-old-temps");
        let sub = dir.join("analysis");
        fs::create_dir_all(&sub).unwrap();
        let long_ago = SystemTime::now() - Duration::from_secs(2 * 60 * 60);
        let make = |p: &Path, old: bool| {
            fs::write(p, b"x").unwrap();
            if old {
                File::options()
                    .write(true)
                    .open(p)
                    .unwrap()
                    .set_modified(long_ago)
                    .unwrap();
            }
        };
        let folders = dir.join("folders.json.tmp");
        let settings = dir.join("ui-settings.tmp");
        let fresh = dir.join("playback.json.tmp");
        let real = dir.join("folders.json");
        let other = dir.join("notes.json.tmp");
        let table = dir.join("smart_text_index.bin.tmp");
        let deeper = sub.join("folders.json.tmp");
        for (p, old) in [
            (&folders, true),
            (&settings, true),
            (&fresh, false),
            (&real, true),
            (&other, true),
            (&table, true),
            (&deeper, true),
        ] {
            make(p, old);
        }
        // A folder of one of the names is not a file a write made.
        fs::create_dir_all(dir.join("analysis_desktop.json.tmp")).unwrap();
        assert_eq!(remove_old_temps(&dir, OLD_DATA_TEMPS, STALE_TEMP_AGE), 2);
        assert!(!folders.exists() && !settings.exists());
        for p in [&fresh, &real, &other, &table, &deeper] {
            assert!(p.exists(), "{}", p.display());
        }
        assert!(dir.join("analysis_desktop.json.tmp").is_dir());
        // Nothing left to do: a second run removes nothing; a missing folder is no error.
        assert_eq!(remove_old_temps(&dir, OLD_DATA_TEMPS, STALE_TEMP_AGE), 0);
        assert_eq!(
            remove_old_temps(&dir.join("none"), OLD_CACHE_TEMPS, STALE_TEMP_AGE),
            0
        );
        let cache = dir.join("scan-cache-v1.json.tmp");
        make(&cache, true);
        assert_eq!(remove_old_temps(&dir, OLD_CACHE_TEMPS, STALE_TEMP_AGE), 1);
        assert!(!cache.exists());
        let _ = fs::remove_dir_all(dir);
    }

    /// A link of one of the names is left, and so is what it points to.
    #[cfg(unix)]
    #[test]
    fn an_old_temporary_name_that_is_a_link_is_left() {
        let dir = crate::library::tests::temp_dir("atomic-old-link");
        let target = dir.join("music.flac");
        fs::write(&target, b"song").unwrap();
        let link = dir.join("folders.json.tmp");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(remove_old_temps(&dir, OLD_DATA_TEMPS, Duration::ZERO), 0);
        assert!(fs::symlink_metadata(&link).is_ok());
        assert_eq!(fs::read(&target).unwrap(), b"song");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_that_does_not_parse_is_kept_aside_in_generations() {
        let dir = crate::library::tests::temp_dir("atomic-aside");
        let p = dir.join("f.json");
        fs::write(&p, b"torn 1").unwrap();
        let bad = keep_aside(&p, "test").unwrap();
        assert_eq!(bad, dir.join("f.json.bad"));
        assert!(!p.exists());
        assert_eq!(fs::read(&bad).unwrap(), b"torn 1");
        // A second breakage never takes the place of the first.
        fs::write(&p, b"torn 2").unwrap();
        assert_eq!(keep_aside(&p, "test").unwrap(), dir.join("f.json.bad.2"));
        assert_eq!(fs::read(&bad).unwrap(), b"torn 1");
        assert_eq!(fs::read(dir.join("f.json.bad.2")).unwrap(), b"torn 2");
        assert!(!p.exists());
        // Nothing there: an error, nothing made.
        assert!(keep_aside(&p, "test").is_err());
        assert_eq!(kept_aside(&p).len(), 2);
        // Past the bound the first stays and the oldest after it go.
        for i in 3..=KEPT_ASIDE as u64 + 3 {
            fs::write(&p, format!("torn {i}")).unwrap();
            assert_eq!(keep_aside(&p, "test").unwrap(), aside_name(&p, i));
        }
        let kept = kept_aside(&p);
        assert_eq!(kept.len(), KEPT_ASIDE);
        assert_eq!(fs::read(&kept[0].1).unwrap(), b"torn 1");
        let last = KEPT_ASIDE as u64 + 3;
        let numbers: Vec<u64> = kept.iter().map(|(n, _)| *n).collect();
        let mut expected = vec![1];
        expected.extend(last + 2 - KEPT_ASIDE as u64..=last);
        assert_eq!(numbers, expected);
        // Other names beside it are no generation of it.
        fs::write(dir.join("f.json.bad.x"), b"").unwrap();
        fs::write(dir.join("f.json.badge"), b"").unwrap();
        assert_eq!(kept_aside(&p).len(), KEPT_ASIDE);
        let _ = fs::remove_dir_all(dir);
    }

    /// Another version of a stored file goes to the next kept-aside name of it, after the ones
    /// there; the stored file itself stays.
    #[test]
    fn another_version_is_kept_beside_after_the_ones_kept_before() {
        let dir = crate::library::tests::temp_dir("atomic-beside");
        let p = dir.join("favorites.txt");
        fs::write(&p, b"live").unwrap();
        fs::write(dir.join("favorites.txt.bad"), b"kept before").unwrap();
        let copy = dir.join("favorites.txt.ljbackup-new");
        fs::write(&copy, b"another version").unwrap();
        assert_eq!(
            keep_beside(&p, &copy).unwrap(),
            dir.join("favorites.txt.bad.2")
        );
        assert!(!copy.exists());
        assert_eq!(fs::read(&p).unwrap(), b"live");
        assert_eq!(
            fs::read(dir.join("favorites.txt.bad")).unwrap(),
            b"kept before"
        );
        assert_eq!(
            fs::read(dir.join("favorites.txt.bad.2")).unwrap(),
            b"another version"
        );
        // Nothing there to keep: an error, nothing made.
        assert!(keep_beside(&p, &copy).is_err());
        assert_eq!(kept_aside(&p).len(), 2);
        let _ = fs::remove_dir_all(dir);
    }

    /// A file that cannot be read is not written over: the write reads it again and is refused
    /// while that fails; once it reads, it is kept aside before the write replaces it.
    #[cfg(unix)]
    #[test]
    fn a_file_that_could_not_be_read_is_not_written_over() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::library::tests::temp_dir("atomic-unread");
        let p = dir.join("ui-settings.json");
        fs::write(&p, b"the person's settings").unwrap();
        // A file without read permission reads as an error that is not "missing", except for
        // root.
        fs::set_permissions(&p, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&p).is_ok() {
            // Running as root: permissions do not stop a read; nothing to see here.
            fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
            let _ = fs::remove_dir_all(dir);
            return;
        }
        assert!(matches!(read_stored(&p), Stored::Unreadable(_)));
        let refused = write(&p, b"defaults").unwrap_err();
        assert!(
            refused.to_string().contains("not written over"),
            "{refused}"
        );
        fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"the person's settings");
        // Readable again: kept aside, then written.
        write(&p, b"defaults and a change").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"defaults and a change");
        assert_eq!(
            fs::read(dir.join("ui-settings.json.bad")).unwrap(),
            b"the person's settings"
        );
        // From then on it is a file like any other.
        write(&p, b"another change").unwrap();
        assert_eq!(kept_aside(&p).len(), 1);
        let _ = fs::remove_dir_all(dir);
    }

    /// The library's folder list that cannot be read is not taken for an empty one: adding a
    /// folder is refused (the window says so) rather than writing a list of one over it.
    #[cfg(unix)]
    #[test]
    fn a_folder_list_that_cannot_be_read_is_not_written_over() {
        use crate::library::Library;
        use std::os::unix::fs::PermissionsExt;
        let root = crate::library::tests::temp_dir("folders-unread");
        let dirs = crate::traits::AppDirs {
            data: root.join("data"),
            cache: root.join("cache"),
        };
        fs::create_dir_all(&dirs.data).unwrap();
        let mut lib = Library::open(&dirs);
        lib.add_folder(PathBuf::from("/m/a")).unwrap();
        lib.add_folder(PathBuf::from("/m/b")).unwrap();
        let file = dirs.data.join("folders.json");
        let before = fs::read(&file).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&file).is_ok() {
            let _ = fs::remove_dir_all(root);
            return;
        }
        let mut lib = Library::open(&dirs);
        assert!(lib.folders().is_empty());
        assert!(lib.add_folder(PathBuf::from("/m/c")).is_err());
        assert!(lib.folders().is_empty());
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(fs::read(&file).unwrap(), before);
        assert!(!dirs.data.join("folders.json.bad").exists());
        assert_eq!(
            Library::open(&dirs).folders(),
            [PathBuf::from("/m/a"), PathBuf::from("/m/b")]
        );
        let _ = fs::remove_dir_all(root);
    }

    /// A read that succeeds (or finds nothing) clears the mark, so later writes go ahead.
    #[test]
    fn a_later_read_clears_the_unread_mark() {
        let dir = crate::library::tests::temp_dir("atomic-unread-clear");
        let p = dir.join("folders.json");
        // A folder in the file's place reads as an error that is not "missing".
        fs::create_dir_all(&p).unwrap();
        assert!(matches!(read_stored(&p), Stored::Unreadable(_)));
        fs::remove_dir(&p).unwrap();
        assert!(matches!(read_stored(&p), Stored::Missing));
        write(&p, b"{}").unwrap();
        assert!(matches!(read_stored(&p), Stored::Read(b) if b == b"{}"));
        assert!(kept_aside(&p).is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn failure_keeps_old_file() {
        let dir = crate::library::tests::temp_dir("atomic-fail");
        let p = dir.join("f.json");
        write(&p, b"old").unwrap();
        // A write that fails half-way (a full disk) keeps the old file and leaves nothing.
        assert!(write_with(&p, |f| {
            f.write_all(b"ne")?;
            Err(std::io::Error::other("full disk"))
        })
        .is_err());
        assert_eq!(fs::read(&p).unwrap(), b"old");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_check_that_fails_keeps_the_old_file_and_one_that_passes_sees_the_new_bytes() {
        let dir = crate::library::tests::temp_dir("atomic-check");
        let p = dir.join("f.json");
        write(&p, b"old").unwrap();
        let refused = write_with_check(
            &p,
            |f| f.write_all(b"new"),
            |_| Err(std::io::Error::other("changed meanwhile")),
        );
        assert!(refused.is_err());
        assert_eq!(fs::read(&p).unwrap(), b"old");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let mut seen = 0;
        write_with_check(
            &p,
            |f| f.write_all(b"newer"),
            |f| {
                seen = f.metadata()?.len();
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(seen, 5, "the check runs on the finished new file");
        assert_eq!(fs::read(&p).unwrap(), b"newer");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn only_the_names_keep_aside_gives_are_kept_copies() {
        for suffix in [".bad", ".bad.2", ".bad.10"] {
            assert!(is_kept_suffix(suffix), "{suffix}");
        }
        for suffix in [
            "",
            ".ba",
            ".bad.",
            ".bad.0",
            ".bad.1",
            ".bad.02",
            ".bad.x",
            ".bad.2x",
            ".bad.2.txt",
            ".bad2",
            ".Bad",
            "x.bad",
            ".bad.-2",
            ".bad.99999999999999999999",
        ] {
            assert!(!is_kept_suffix(suffix), "{suffix}");
        }
    }

    #[test]
    fn a_temporary_name_fits_beside_the_longest_name_a_disk_takes() {
        let long = [
            format!("{}.m3u8", "a".repeat(250)),
            format!("{}.m3u8", "п".repeat(125)),
        ];
        for name in long {
            assert_eq!(name.len(), 255);
            let temp = temp_path(&Path::new("/m").join(&name));
            let temp = temp.file_name().unwrap();
            assert!(temp.len() <= 255, "{} bytes", temp.len());
            assert_eq!(temp_owner(temp), Some(std::process::id()));
        }
    }
}
