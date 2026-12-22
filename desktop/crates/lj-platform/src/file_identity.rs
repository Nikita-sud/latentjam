// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Which file an open file is, and when it last changed, beyond its bytes and its date.

use std::fs::File;
use std::io;

/// Which file it is and when it last changed, by what the file system keeps and a copy does not
/// carry over: a file put in another's place differs even when its bytes and its date do not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileIdentity {
    /// Its number and when it was made: the same for as long as it is this file.
    pub file: String,
    /// Every change of it moves this on.
    pub changed: String,
}

#[cfg(unix)]
fn read(file: &File) -> io::Result<FileIdentity> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata()?;
    // Not every file system keeps when a file was made.
    let made = (m.created().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Ok(FileIdentity {
        file: format!("{}.{made}", m.ino()),
        changed: format!("{}.{}", m.ctime(), m.ctime_nsec()),
    })
}

#[cfg(windows)]
fn read(file: &File) -> io::Result<FileIdentity> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileBasicInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
        BY_HANDLE_FILE_INFORMATION, FILE_BASIC_INFO,
    };
    let handle = file.as_raw_handle();
    // SAFETY: both are plain data for which all zeroes is a value.
    let (mut by_handle, mut basic): (BY_HANDLE_FILE_INFORMATION, FILE_BASIC_INFO) =
        unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
    // SAFETY: the handle is open for as long as `file` lives, and each call writes into a
    // structure of the size it is told.
    let read = unsafe {
        GetFileInformationByHandle(handle, &mut by_handle) != 0
            && GetFileInformationByHandleEx(
                handle,
                FileBasicInfo,
                (&raw mut basic).cast(),
                std::mem::size_of::<FILE_BASIC_INFO>() as u32,
            ) != 0
    };
    if !read {
        return Err(io::Error::last_os_error());
    }
    Ok(FileIdentity {
        file: format!(
            "{}.{}.{}",
            by_handle.nFileIndexHigh, by_handle.nFileIndexLow, basic.CreationTime
        ),
        changed: format!("{}.{}", basic.ChangeTime, basic.LastWriteTime),
    })
}

impl FileIdentity {
    /// The identity of the open file `file`. An error where the system does not tell it.
    pub fn of(file: &File) -> io::Result<FileIdentity> {
        read(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// An append changes when the file last changed, not which file it is; a copy put in its
    /// place, with the same bytes and the same date, is another file.
    #[test]
    fn a_file_keeps_its_identity_and_a_copy_in_its_place_has_another() {
        let dir = std::env::temp_dir().join(format!("lj-platform-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a");
        let of = |path: &std::path::Path| FileIdentity::of(&File::open(path).unwrap()).unwrap();
        std::fs::write(&path, "one").unwrap();
        let first = of(&path);
        assert_eq!(of(&path), first, "reading changes nothing");
        std::thread::sleep(std::time::Duration::from_millis(30));
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        file.write_all(b"two").unwrap();
        file.sync_all().unwrap();
        drop(file);
        let grown = of(&path);
        assert_eq!(grown.file, first.file);
        assert_ne!(grown.changed, first.changed);
        let date = std::fs::metadata(&path).unwrap().modified().unwrap();
        let copy = dir.join("b");
        std::fs::write(&copy, "onetwo").unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(&copy).unwrap();
        file.set_modified(date).unwrap();
        drop(file);
        std::fs::rename(&copy, &path).unwrap();
        assert_ne!(of(&path), grown);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
