// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Moving a file to the system's Trash (the Recycle Bin on Windows), never deleting it.
//!
//! - macOS: `NSFileManager trashItemAtURL:resultingItemURL:error:`, the Finder's own Trash.
//! - Windows: the system's `IFileOperation` without any window, watched file by file
//!   ([`windows`]): only on a drive whose Recycle Bin is on and large enough, and a file the
//!   system would destroy instead of recycling is refused before it is touched.
//! - Linux and the other Unix systems: the freedesktop.org Trash specification, in our own code
//!   ([`freedesktop`]): the home trash for a file on its device, else the volume's `.Trash/$uid`
//!   or `.Trash-$uid`, a `.trashinfo` file beside each. A file is only ever renamed into a trash
//!   on its own device: it is never copied and never unlinked.
//!
//! Whatever cannot be trashed fails with an error, and the file stays where it was.

use std::io;
use std::path::{Path, PathBuf};

#[cfg(unix)]
pub(crate) mod freedesktop;
#[cfg(windows)]
mod windows;

/// Whether this build moves files to the Trash at all. Not on Windows yet: nobody has checked on
/// a real machine that a file the Recycle Bin cannot take (a bin switched off for the drive, a
/// file larger than the bin) stays where it is instead of being destroyed. Until that is seen,
/// [`move_to_trash`] refuses there and nothing is deleted.
pub const AVAILABLE: bool = !cfg!(windows);

/// Moves the file at `path` to the Trash. Gives where it went when the system says
/// (its place in the Recycle Bin on Windows). A directory is
/// refused, and so is a path that names nothing.
pub fn move_to_trash(path: &Path) -> io::Result<Option<PathBuf>> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is a folder, not a file", path.display()),
        ));
    }
    let path = std::path::absolute(path)?;
    system(&path)
}

#[cfg(target_os = "macos")]
fn system(path: &Path) -> io::Result<Option<PathBuf>> {
    use objc2_foundation::{NSFileManager, NSURL};
    let url = NSURL::from_file_path(path).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} cannot be named to the system", path.display()),
        )
    })?;
    objc2::rc::autoreleasepool(|_| {
        let mut went = None;
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, Some(&mut went))
            .map_err(|e| io::Error::other(e.localizedDescription().to_string()))?;
        Ok(went.and_then(|u| u.to_file_path()))
    })
}

#[cfg(windows)]
fn system(path: &Path) -> io::Result<Option<PathBuf>> {
    if !AVAILABLE {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "moving files to the Recycle Bin is not switched on in this build",
        ));
    }
    windows::recycle(path)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn system(path: &Path) -> io::Result<Option<PathBuf>> {
    use std::os::unix::fs::MetadataExt;
    // The owner of /proc/self is this process's user.
    let uid = std::fs::metadata("/proc/self")?.uid();
    let data_home = match std::env::var_os("XDG_DATA_HOME").map(PathBuf::from) {
        Some(p) if p.is_absolute() => p,
        _ => match std::env::var_os("HOME").map(PathBuf::from) {
            Some(home) if home.is_absolute() => home.join(".local").join("share"),
            _ => return Err(io::Error::other("no home folder: no Trash to move to")),
        },
    };
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let local_s = (now_ms + crate::LocalZone::system().offset_ms(now_ms)).div_euclid(1000);
    let dev = |p: &Path| std::fs::metadata(p).map(|m| m.dev());
    freedesktop::trash(path, &data_home.join("Trash"), uid, local_s, &dev).map(Some)
}

#[cfg(not(any(unix, windows)))]
fn system(path: &Path) -> io::Result<Option<PathBuf>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        format!("no Trash on this system for {}", path.display()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one test that uses the real Trash: a file made here, in a folder of its own, is moved
    /// there, then taken out of the Trash again. Nothing else is touched.
    #[test]
    #[cfg_attr(
        windows,
        ignore = "the Recycle Bin gives no name for a trashed file to take back out"
    )]
    fn a_file_made_here_goes_to_the_real_trash_and_is_taken_out_again() {
        let dir = std::env::temp_dir().join(format!("lj-trash-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("latentjam-trash-test-{}.txt", std::process::id()));
        std::fs::write(&file, b"latentjam trash test").unwrap();
        let went = move_to_trash(&file).expect("the Trash takes a file of ours");
        assert!(!file.exists(), "the file left its folder");
        let went = went.expect("the system says where it went");
        assert_eq!(std::fs::read(&went).unwrap(), b"latentjam trash test");
        // Out of the Trash again: the item is the one just put there, and only it.
        std::fs::remove_file(&went).unwrap();
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let name = went.file_name().unwrap().to_os_string();
            let mut info = name;
            info.push(".trashinfo");
            let info = went
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("info")
                .join(info);
            std::fs::remove_file(info).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_or_nothing_is_refused_and_left_alone() {
        let dir = std::env::temp_dir().join(format!("lj-trash-refuse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            move_to_trash(&dir).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(dir.is_dir());
        assert_eq!(
            move_to_trash(&dir.join("missing.mp3")).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
