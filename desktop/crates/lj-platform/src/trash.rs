// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Moving a file to the system's Trash (the Recycle Bin on Windows), never deleting it.
//!
//! - macOS: `NSFileManager trashItemAtURL:resultingItemURL:error:`, the Finder's own Trash.
//! - Windows: `SHFileOperationW` with `FOF_ALLOWUNDO`, only on a drive that keeps a Recycle Bin
//!   (`SHQueryRecycleBinW`), and with `FOF_WANTNUKEWARNING`: a file the bin cannot take is not
//!   destroyed quietly; the system asks first, and a "no" leaves it where it is.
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

/// Whether this build moves files to the Trash at all. Not on Windows yet: nobody has checked on
/// a real machine that a file the Recycle Bin cannot take (a bin switched off for the drive, a
/// file larger than the bin) stays where it is instead of being destroyed. Until that is seen,
/// [`move_to_trash`] refuses there and nothing is deleted.
pub const AVAILABLE: bool = !cfg!(windows);

/// Moves the file at `path` to the Trash. Gives where it went when the system says
/// (macOS, Linux); `None` on Windows, whose Recycle Bin keeps its own names. A directory is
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
    use std::os::windows::ffi::OsStrExt;
    use std::path::Component;
    use windows_sys::Win32::UI::Shell::{
        SHFileOperationW, SHQueryRecycleBinW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI,
        FOF_SILENT, FOF_WANTNUKEWARNING, FO_DELETE, SHFILEOPSTRUCTW, SHQUERYRBINFO,
    };
    if !AVAILABLE {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "moving files to the Recycle Bin is not switched on in this build",
        ));
    }
    let wide = |p: &std::ffi::OsStr, nuls: usize| -> Vec<u16> {
        let mut w: Vec<u16> = p.encode_wide().collect();
        w.extend(std::iter::repeat_n(0, nuls));
        w
    };
    // The drive's root ("C:\", "\\server\share\"): a drive without a Recycle Bin (most network
    // shares) would delete for good, and is refused.
    let mut root = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Prefix(_) | Component::RootDir => root.push(c.as_os_str()),
            _ => break,
        }
    }
    let root_w = wide(root.as_os_str(), 1);
    let mut info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        i64Size: 0,
        i64NumItems: 0,
    };
    // SAFETY: a NUL-terminated root and a sized SHQUERYRBINFO that outlive the call.
    if unsafe { SHQueryRecycleBinW(root_w.as_ptr(), &mut info) } < 0 {
        return Err(io::Error::other(format!(
            "{} keeps no Recycle Bin",
            root.display()
        )));
    }
    // A list of paths, each NUL-terminated, the list ending in a second NUL.
    let from = wide(path.as_os_str(), 2);
    let mut op = SHFILEOPSTRUCTW {
        hwnd: std::ptr::null_mut(),
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        pTo: std::ptr::null(),
        fFlags: (FOF_ALLOWUNDO
            | FOF_NOCONFIRMATION
            | FOF_WANTNUKEWARNING
            | FOF_SILENT
            | FOF_NOERRORUI) as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };
    // SAFETY: `from` is a double-NUL-terminated list that outlives the call; no window.
    let result = unsafe { SHFileOperationW(&mut op) };
    if result != 0 || op.fAnyOperationsAborted != 0 {
        return Err(io::Error::other(format!(
            "the Recycle Bin did not take {} (code {result})",
            path.display()
        )));
    }
    if std::fs::symlink_metadata(path).is_ok() {
        return Err(io::Error::other(format!(
            "{} is still there",
            path.display()
        )));
    }
    Ok(None)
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
