// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The only place that replaces stored files. A crash or a full disk mid-write must leave the old
//! file intact, so we write a temporary file next to it and rename it over the old one.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Replaces `path` with `bytes`. On any failure the old file stays as it was.
pub fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = temp_path(path);
    let result = (|| {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        // The data must be on disk before the rename makes it the real file.
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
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
