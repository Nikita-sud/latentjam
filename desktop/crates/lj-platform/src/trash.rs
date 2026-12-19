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

/// The second name the Windows move keeps beside a file while the system works (a hard link:
/// the same file, its bytes and its attributes, under one more name). Here rather than in
/// [`windows`] so that its rules are tested on every system.
///
/// One left behind by a program that stopped meanwhile is never deleted while it may be the
/// file's only name: it loses its name only when the file still has its own name; when that name
/// is free it gets it back (the file was in the bin as well, or nowhere else); when another file
/// took that name, it is left alone. It is not hidden: an attribute set on it would be set on the
/// file itself.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) mod keep {
    use std::ffi::{OsStr, OsString};
    use std::path::{Path, PathBuf};

    const MARK: &str = ".latentjam-keep-";

    /// `NAME.latentjam-keep-PID` beside `path`.
    pub(crate) fn name(path: &Path, pid: u32) -> PathBuf {
        let mut name = path.file_name().map(OsString::from).unwrap_or_default();
        name.push(format!("{MARK}{pid}"));
        path.with_file_name(name)
    }

    /// The file's own name and the process of a second name, or `None` for any other name.
    pub(crate) fn parse(name: &OsStr) -> Option<(OsString, u32)> {
        let (own, pid) = name.to_str()?.rsplit_once(MARK)?;
        if own.is_empty() || pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some((OsString::from(own), pid.parse().ok()?))
    }

    /// What becomes of a second name left behind.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Action {
        /// The file has its own name still: the second name goes.
        Remove,
        /// The file's own name is free: the second name becomes it again.
        PutBack,
        /// Another file has the name: nothing is touched.
        Leave,
    }

    /// `own`: what has the file's own name now: nothing (`None`), the same file (`Some(true)`)
    /// or another (`Some(false)`).
    pub(crate) fn action(own: Option<bool>) -> Action {
        match own {
            Some(true) => Action::Remove,
            None => Action::PutBack,
            Some(false) => Action::Leave,
        }
    }
}

/// Whether this build moves files to the Trash at all. On Windows since the automatic checks
/// showed, on x64 and arm64 machines, that a file the Recycle Bin cannot take (a bin switched off
/// for the drive, a file larger than the bin, a network path, a `subst` letter) stays where it is
/// and no window appears ([`windows`]).
pub const AVAILABLE: bool = true;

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
        ignore = "the Recycle Bin has its own test, which also removes the bin's note of the file"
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
    fn a_second_name_left_behind_is_known_by_its_name_and_never_the_only_name_removed() {
        use std::ffi::OsStr;
        let at = keep::name(Path::new("/m/a.b.flac"), 42);
        assert_eq!(at, Path::new("/m/a.b.flac.latentjam-keep-42"));
        assert_eq!(
            keep::parse(at.file_name().unwrap()),
            Some(("a.b.flac".into(), 42))
        );
        for other in [
            "a.flac",
            ".latentjam-keep-1",
            "a.flac.latentjam-keep-",
            "a.flac.latentjam-keep-1x",
        ] {
            assert_eq!(keep::parse(OsStr::new(other)), None, "{other}");
        }
        assert_eq!(keep::action(Some(true)), keep::Action::Remove);
        assert_eq!(keep::action(None), keep::Action::PutBack);
        assert_eq!(keep::action(Some(false)), keep::Action::Leave);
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
