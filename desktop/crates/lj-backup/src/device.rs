// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The data folder's files, read whole and committed all together. The phone applies a restore
//! section by section and can stop half-way; here every new file is first written beside its
//! target, then each target is checked to hold still the bytes the restore was computed from, and
//! only then are they swapped in. A failed swap puts back what was swapped before it, so a restore
//! changes every file it means to or none.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::engine::{Files, FILES};

const STAGED_SUFFIX: &str = ".ljbackup-new";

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

/// Why a commit did not happen; in every case the files are as they were.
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

fn staged_path(target: &Path) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(STAGED_SUFFIX);
    target.with_file_name(name)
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

/// Puts `original` back at `target`: its bytes, or no file.
fn put_back(target: &Path, original: &Option<Vec<u8>>) -> io::Result<()> {
    match original {
        Some(bytes) => {
            let staged = staged_path(target);
            write_synced(&staged, bytes)?;
            fs::rename(&staged, target)
        }
        None => match fs::remove_file(target) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
    }
}

/// Writes `writes` into `dir` as one change, given the bytes they were computed from.
/// `rename` swaps a staged file in (a parameter so a test can make one fail).
pub fn commit(
    dir: &Path,
    read: &Files,
    writes: &[(&'static str, Vec<u8>)],
    rename: &mut dyn FnMut(&Path, &Path) -> io::Result<()>,
) -> Result<(), CommitError> {
    let changes: Vec<&(&'static str, Vec<u8>)> = writes
        .iter()
        .filter(|(name, bytes)| read.get(name).and_then(Option::as_ref) != Some(bytes))
        .collect();
    if changes.is_empty() {
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    let mut staged: Vec<PathBuf> = Vec::new();
    let clean = |staged: &[PathBuf]| {
        for path in staged {
            let _ = fs::remove_file(path);
        }
    };
    for (name, bytes) in &changes {
        let path = staged_path(&dir.join(name));
        if let Err(e) = write_synced(&path, bytes) {
            let _ = fs::remove_file(&path);
            clean(&staged);
            return Err(e.into());
        }
        staged.push(path);
    }
    for (name, _) in &changes {
        match current(&dir.join(name)) {
            Ok(now) if now.as_ref() == read.get(name).and_then(Option::as_ref) => {}
            Ok(_) => {
                clean(&staged);
                return Err(CommitError::Changed);
            }
            Err(e) => {
                clean(&staged);
                return Err(e.into());
            }
        }
    }
    for (index, (name, _)) in changes.iter().enumerate() {
        let target = dir.join(name);
        if let Err(e) = rename(&staged[index], &target) {
            // Back to how it was: every file swapped before this one gets its old bytes.
            for (done, _) in &changes[..index] {
                let original = read.get(done).cloned().flatten();
                let _ = put_back(&dir.join(done), &original);
            }
            clean(&staged[index..]);
            return Err(e.into());
        }
    }
    lj_history::files::sync_directory_of(&dir.join(changes[0].0));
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

    #[test]
    fn a_failed_swap_puts_back_every_file_swapped_before_it() {
        let d = dir("rollback");
        fs::write(d.join("favorites.txt"), "a").unwrap();
        let read = read_files(&d).unwrap();
        let writes = vec![
            ("favorites.txt", b"b".to_vec()),
            ("playlists.txt", b"p".to_vec()),
            ("hidden_tracks.txt", b"h".to_vec()),
        ];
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
        assert_eq!(fs::read_to_string(d.join("favorites.txt")).unwrap(), "a");
        assert!(!d.join("playlists.txt").exists());
        assert!(!d.join("hidden_tracks.txt").exists());
        let left: Vec<_> = fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, vec![std::ffi::OsString::from("favorites.txt")]);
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
            commit(&d, &read, &writes, &mut |a, b| fs::rename(a, b)),
            Err(CommitError::Changed)
        ));
        assert_eq!(fs::read_to_string(d.join("favorites.txt")).unwrap(), "a\nz");
        assert!(!d.join("playlists.txt").exists());
        fs::remove_dir_all(&d).unwrap();
    }
}
