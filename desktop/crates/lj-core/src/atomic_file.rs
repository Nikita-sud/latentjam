// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The only place that replaces stored files. A crash or a full disk mid-write must leave the old
//! file intact, so we write a temporary file next to it, force it to the disk, rename it over the
//! old one and force the folder. A stored file that cannot be read is kept aside
//! ([`keep_aside`]) rather than written over by the next save.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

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
    let result = (|| {
        let mut f = File::create(&tmp)?;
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

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".tmp");
    path.with_file_name(name)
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
        assert!(!temp_path(&p).exists());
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
        assert!(!temp_path(&p).exists());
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
        // A directory where the temporary file should go makes File::create fail.
        fs::create_dir_all(temp_path(&p)).unwrap();
        assert!(write(&p, b"new").is_err());
        assert_eq!(fs::read(&p).unwrap(), b"old");
        let _ = fs::remove_dir_all(dir);
    }
}
