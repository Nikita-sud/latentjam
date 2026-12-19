// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The only place that replaces stored files. A crash or a full disk mid-write must leave the old
//! file intact, so we write a temporary file next to it, force it to the disk, rename it over the
//! old one and force the folder. A stored file that cannot be read is kept aside
//! ([`keep_aside`]) rather than written over by the next save.
//!
//! Each write has a temporary file of its own (`.<name>.<process>.<number>.ljtmp`, made only if
//! no file has that name): two writers of one file, in one process or two, never write into the
//! same temporary file, and one's failure never removes the other's. What a writer that died
//! left is removed by [`remove_stale_temps`].

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// Replaces `path` with `bytes`. On any failure the old file stays as it was.
pub fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_with(path, |f| f.write_all(bytes))
}

/// Replaces `path` with what `fill` writes into the new file (for content too large to build in
/// memory first). On any failure, `fill`'s own included, the old file stays as it was.
pub fn write_with(
    path: &Path,
    fill: impl FnOnce(&mut File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = temp_path(path);
    // Made only when no file has its name: a file of that name is someone else's, and is
    // neither written into nor removed.
    let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let result = (|| {
        fill(&mut f)?;
        // The data must be on disk before the rename makes it the real file.
        f.sync_all()?;
        drop(f);
        retry(
            || fs::rename(&tmp, path),
            is_busy,
            &BUSY_WAITS_MS,
            std::thread::sleep,
        )?;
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

/// Moves the stored file `path`, which could not be read or parsed, to "<name>.bad" beside it
/// (one generation: an older `.bad` is replaced), so that the next save does not write over it,
/// and says so in the log under `who`. Returns where it went.
pub fn keep_aside(path: &Path, who: &str) -> std::io::Result<PathBuf> {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".bad");
    let bad = path.with_file_name(name);
    // The rename replaces an older `.bad` on every system (on Windows too: std asks for it). The
    // older one is not removed first: when `path` then turned out to be missing, the copy kept
    // aside was gone for nothing, as the Windows machines of the automatic checks showed.
    let moved = fs::rename(path, &bad);
    match &moved {
        Ok(()) => {
            sync_folder_of(path);
            eprintln!(
                "[{who}] {} could not be read; it is kept as {} and the defaults are used",
                path.display(),
                bad.display()
            );
        }
        Err(e) => eprintln!(
            "[{who}] {} could not be read, nor kept aside ({e}); it is not written over",
            path.display()
        ),
    }
    moved.map(|()| bad)
}

#[cfg(unix)]
fn sync_folder_of(path: &Path) {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        let _ = File::open(dir).and_then(|d| d.sync_all());
    }
}

/// Windows has no folder handle std can open; NTFS logs the rename in order with the file.
#[cfg(not(unix))]
fn sync_folder_of(_path: &Path) {}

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

static TEMPS: AtomicU64 = AtomicU64::new(0);

/// A new temporary name beside `path`: `.<name>.<process>.<number>.ljtmp`, unique to this write
/// among the writes of this process, and to this process among those running.
fn temp_path(path: &Path) -> PathBuf {
    let mut name = OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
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

    #[test]
    fn an_unreadable_file_is_kept_aside_one_generation() {
        let dir = crate::library::tests::temp_dir("atomic-aside");
        let p = dir.join("f.json");
        fs::write(&p, b"torn 1").unwrap();
        let bad = keep_aside(&p, "test").unwrap();
        assert_eq!(bad, dir.join("f.json.bad"));
        assert!(!p.exists());
        assert_eq!(fs::read(&bad).unwrap(), b"torn 1");
        fs::write(&p, b"torn 2").unwrap();
        keep_aside(&p, "test").unwrap();
        assert_eq!(fs::read(&bad).unwrap(), b"torn 2");
        assert!(!p.exists());
        // Nothing there: an error, nothing made.
        assert!(keep_aside(&p, "test").is_err());
        assert_eq!(fs::read(&bad).unwrap(), b"torn 2");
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
}
