// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The freedesktop.org Trash specification (1.0), as far as a program that trashes files needs
//! it: which trash takes a file, the `.trashinfo` beside it, and a name no other trashed file
//! has. Only standard-library Unix calls, so it is built and tested on macOS as well, where the
//! system's own Trash is used instead.
//!
//! A file goes to the home trash (`$XDG_DATA_HOME/Trash`) when it is on that trash's device;
//! otherwise to its volume's: `$topdir/.Trash/$uid` when `$topdir/.Trash` is a real folder with
//! the sticky bit, else `$topdir/.Trash-$uid`, made when missing. The file is renamed into the
//! trash, which keeps it on its device; nothing is copied, and nothing is ever unlinked. When the
//! rename fails the file stays and its `.trashinfo` is taken back.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// How many names are tried for one file before the trash is called full of its namesakes.
const MAX_NAMES: u32 = 10_000;

/// The device a path is on (`stat`'s `st_dev`), asked of the caller so the choice of trash can
/// be tried with made-up devices.
pub(crate) type Device<'a> = &'a dyn Fn(&Path) -> io::Result<u64>;

/// Where a file is to go: the trash's folder, and the volume's top folder when it is a volume's
/// trash (the `.trashinfo` then names the file relative to it).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Choice {
    pub root: PathBuf,
    pub top: Option<PathBuf>,
}

/// Moves `file` (an absolute path) into the trash the specification gives it; gives its new path.
/// `local_s`: now, in local time, seconds since 1970 (the `DeletionDate`).
pub(crate) fn trash(
    file: &Path,
    home_trash: &Path,
    uid: u32,
    local_s: i64,
    dev: Device<'_>,
) -> io::Result<PathBuf> {
    let choice = choose(file, home_trash, uid, dev)?;
    prepare(&choice, uid)?;
    let name = file
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a path with no file name"))?;
    let named = match &choice.top {
        Some(top) => file.strip_prefix(top).unwrap_or(file),
        None => file,
    };
    let text = trashinfo(named.as_os_str().as_bytes(), local_s);
    let (stored, info) = reserve(&choice.root, name, &text)?;
    if let Err(e) = fs::rename(file, &stored) {
        // The file stays where it is; so does nothing of it in the trash.
        let _ = fs::remove_file(&info);
        return Err(io::Error::new(
            e.kind(),
            format!("{} could not be moved to the Trash: {e}", file.display()),
        ));
    }
    Ok(stored)
}

/// Which trash takes `file` (see the module).
pub(crate) fn choose(
    file: &Path,
    home_trash: &Path,
    uid: u32,
    dev: Device<'_>,
) -> io::Result<Choice> {
    let device = dev(file)?;
    if dev(existing_ancestor(home_trash))? == device {
        return Ok(Choice {
            root: home_trash.to_path_buf(),
            top: None,
        });
    }
    let top = mount_top(file, device, dev)?;
    let shared = top.join(".Trash");
    let root = if shared_trash_usable(&shared) {
        shared.join(uid.to_string())
    } else {
        top.join(format!(".Trash-{uid}"))
    };
    Ok(Choice {
        root,
        top: Some(top),
    })
}

/// The nearest folder at or above `path` that exists (the home trash may not be made yet).
fn existing_ancestor(path: &Path) -> &Path {
    let mut at = path;
    while fs::symlink_metadata(at).is_err() {
        match at.parent() {
            Some(up) => at = up,
            None => break,
        }
    }
    at
}

/// The top folder of the volume `file` is on: the highest folder above it on the same device.
fn mount_top(file: &Path, device: u64, dev: Device<'_>) -> io::Result<PathBuf> {
    let mut top = file
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a file with no folder"))?;
    while let Some(up) = top.parent() {
        if dev(up)? != device {
            break;
        }
        top = up;
    }
    Ok(top.to_path_buf())
}

/// `$topdir/.Trash` may be used: a folder, not a link, with the sticky bit.
fn shared_trash_usable(shared: &Path) -> bool {
    fs::symlink_metadata(shared).is_ok_and(|m| {
        m.file_type().is_dir()
            && !m.file_type().is_symlink()
            && m.permissions().mode() & 0o1000 != 0
    })
}

/// Makes the trash's `files` and `info` folders where missing, for this user alone; a trash
/// folder that is a link, or another user's, is refused.
fn prepare(choice: &Choice, uid: u32) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true).mode(0o700);
    builder.create(&choice.root)?;
    let meta = fs::symlink_metadata(&choice.root)?;
    if !meta.file_type().is_dir() || meta.uid() != uid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{} is not a trash folder of this user",
                choice.root.display()
            ),
        ));
    }
    for sub in ["files", "info"] {
        let dir = choice.root.join(sub);
        builder.create(&dir)?;
        if !fs::symlink_metadata(&dir)?.file_type().is_dir() {
            return Err(io::Error::other(format!(
                "{} is not a folder",
                dir.display()
            )));
        }
    }
    Ok(())
}

/// Takes a name in the trash: writes `info/NAME.trashinfo` (made only if no such file is there)
/// for the first `NAME` that neither `files` nor `info` holds. Gives `files/NAME` and the info file.
fn reserve(root: &Path, name: &OsStr, text: &str) -> io::Result<(PathBuf, PathBuf)> {
    for n in 1..=MAX_NAMES {
        let candidate = candidate_name(name, n);
        let stored = root.join("files").join(&candidate);
        if fs::symlink_metadata(&stored).is_ok() {
            continue;
        }
        let mut info_name = candidate.clone();
        info_name.push(".trashinfo");
        let info = root.join("info").join(info_name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&info)
        {
            Ok(mut f) => {
                if let Err(e) = f.write_all(text.as_bytes()).and_then(|()| f.sync_all()) {
                    let _ = fs::remove_file(&info);
                    return Err(e);
                }
                return Ok((stored, info));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other(format!(
        "the Trash holds {MAX_NAMES} files named {}",
        name.to_string_lossy()
    )))
}

/// The `n`th name tried for `name`: itself, then `stem.2.ext`, `stem.3.ext`, … (a name that
/// begins with its only dot, `.hidden`, has no extension).
pub(crate) fn candidate_name(name: &OsStr, n: u32) -> OsString {
    if n <= 1 {
        return name.to_os_string();
    }
    let bytes = name.as_bytes();
    let dot = bytes.iter().rposition(|&b| b == b'.').filter(|&i| i > 0);
    let mut out = Vec::with_capacity(bytes.len() + 6);
    match dot {
        Some(i) => {
            out.extend_from_slice(&bytes[..i]);
            out.extend_from_slice(format!(".{n}").as_bytes());
            out.extend_from_slice(&bytes[i..]);
        }
        None => {
            out.extend_from_slice(bytes);
            out.extend_from_slice(format!(".{n}").as_bytes());
        }
    }
    OsString::from_vec(out)
}

/// The `.trashinfo` text for a file named `path` (absolute, or relative to the volume's top
/// folder), trashed at `local_s`.
pub(crate) fn trashinfo(path: &[u8], local_s: i64) -> String {
    format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        escape(path),
        rfc3339_local(local_s)
    )
}

/// The path as a URL's path is written (RFC 2396): every byte but the unreserved ones and `/`
/// as `%XX`.
pub(crate) fn escape(path: &[u8]) -> String {
    let mut out = String::with_capacity(path.len());
    for &b in path {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `YYYY-MM-DDThh:mm:ss` of a local time in seconds since 1970.
pub(crate) fn rfc3339_local(local_s: i64) -> String {
    let days = local_s.div_euclid(86_400);
    let secs = local_s.rem_euclid(86_400);
    // Days to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lj-fdo-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn real_dev(p: &Path) -> io::Result<u64> {
        fs::metadata(p).map(|m| m.dev())
    }

    #[test]
    fn the_trashinfo_text_is_the_specifications() {
        // 2026-12-18 22:49:50 local.
        let at = 1_797_634_190;
        assert_eq!(rfc3339_local(at), "2026-12-18T22:49:50");
        assert_eq!(rfc3339_local(0), "1970-01-01T00:00:00");
        assert_eq!(rfc3339_local(951_782_400), "2000-02-29T00:00:00");
        assert_eq!(
            trashinfo(b"/home/u/Music/A b/\xc3\xa9t\xc3\xa9 #1.mp3", at),
            "[Trash Info]\nPath=/home/u/Music/A%20b/%C3%A9t%C3%A9%20%231.mp3\nDeletionDate=2026-12-18T22:49:50\n"
        );
        assert_eq!(escape(b"Music/x%y.flac"), "Music/x%25y.flac");
    }

    #[test]
    fn a_name_the_trash_holds_takes_a_number_before_its_extension() {
        let n = |s: &str, i| candidate_name(OsStr::new(s), i).into_string().unwrap();
        assert_eq!(n("song.mp3", 1), "song.mp3");
        assert_eq!(n("song.mp3", 2), "song.2.mp3");
        assert_eq!(n("a.b.flac", 3), "a.b.3.flac");
        assert_eq!(n("README", 2), "README.2");
        assert_eq!(n(".hidden", 2), ".hidden.2");
    }

    #[test]
    fn the_home_trash_takes_a_file_on_its_device_and_a_volume_trash_the_others() {
        // Made-up devices: home on 1, a second disk mounted at /media/disk on 2.
        let devices: HashMap<&str, u64> = [
            ("/", 1),
            ("/home", 1),
            ("/home/u", 1),
            ("/home/u/.local", 1),
            ("/home/u/Music", 1),
            ("/home/u/Music/a.mp3", 1),
            ("/media", 1),
            ("/media/disk", 2),
            ("/media/disk/Music", 2),
            ("/media/disk/Music/b.mp3", 2),
        ]
        .into();
        let dev = |p: &Path| {
            devices
                .get(p.to_str().unwrap())
                .copied()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        };
        // The made-up home trash is missing; its nearest folder that is, here none, is "/".
        let home = Path::new("/home/u/.local/share/Trash-made-up");
        let on_home = choose(Path::new("/home/u/Music/a.mp3"), home, 1000, &dev).unwrap();
        assert_eq!(
            on_home,
            Choice {
                root: home.to_path_buf(),
                top: None
            }
        );
        let other = choose(Path::new("/media/disk/Music/b.mp3"), home, 1000, &dev).unwrap();
        assert_eq!(
            other,
            Choice {
                root: PathBuf::from("/media/disk/.Trash-1000"),
                top: Some(PathBuf::from("/media/disk")),
            }
        );
    }

    #[test]
    fn a_shared_trash_with_the_sticky_bit_takes_a_folder_per_user() {
        let dir = temp("shared");
        let shared = dir.join(".Trash");
        fs::create_dir(&shared).unwrap();
        assert!(!shared_trash_usable(&shared));
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o1777)).unwrap();
        assert!(shared_trash_usable(&shared));
        // Every folder of `dir` and below is "another device" than the home trash.
        let file = dir.join("Music").join("c.mp3");
        let dev = |p: &Path| Ok(if p.starts_with(&dir) { 7 } else { 1 });
        let choice = choose(&file, Path::new("/elsewhere/Trash"), 501, &dev).unwrap();
        assert_eq!(choice.root, shared.join("501"));
        assert_eq!(choice.top.as_deref(), Some(dir.as_path()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_trashed_file_lands_under_files_with_its_info_and_namesakes_are_kept_apart() {
        let dir = temp("move");
        let music = dir.join("Music");
        fs::create_dir_all(&music).unwrap();
        let uid = fs::metadata(&dir).unwrap().uid();
        // A trash of this test's own, on the same device: the home trash of the specification.
        let home_trash = dir.join("home").join(".local").join("share").join("Trash");
        let mut went = Vec::new();
        for body in [&b"one"[..], b"two"] {
            let file = music.join("Song name.mp3");
            fs::write(&file, body).unwrap();
            went.push(trash(&file, &home_trash, uid, 1_797_634_190, &real_dev).unwrap());
            assert!(!file.exists());
        }
        assert_eq!(went[0], home_trash.join("files").join("Song name.mp3"));
        assert_eq!(went[1], home_trash.join("files").join("Song name.2.mp3"));
        assert_eq!(fs::read(&went[0]).unwrap(), b"one");
        assert_eq!(fs::read(&went[1]).unwrap(), b"two");
        let info =
            fs::read_to_string(home_trash.join("info").join("Song name.2.mp3.trashinfo")).unwrap();
        let named = escape(music.join("Song name.mp3").as_os_str().as_bytes());
        assert_eq!(
            info,
            format!("[Trash Info]\nPath={named}\nDeletionDate=2026-12-18T22:49:50\n")
        );
        let mode = fs::metadata(home_trash.join("files"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_rename_that_fails_leaves_the_file_and_takes_its_info_back() {
        let dir = temp("fail");
        let music = dir.join("Music");
        fs::create_dir_all(&music).unwrap();
        let uid = fs::metadata(&dir).unwrap().uid();
        let file = music.join("kept.mp3");
        fs::write(&file, b"kept").unwrap();
        let home_trash = dir.join("Trash");
        // `files/kept.mp3` cannot be made: `files` is a plain file, not a folder.
        fs::create_dir_all(home_trash.join("info")).unwrap();
        fs::write(home_trash.join("files"), b"").unwrap();
        assert!(trash(&file, &home_trash, uid, 0, &real_dev).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"kept");
        assert_eq!(fs::read_dir(home_trash.join("info")).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_volume_trash_names_the_file_from_the_volumes_top() {
        let dir = temp("volume");
        let music = dir.join("Music");
        fs::create_dir_all(&music).unwrap();
        let uid = fs::metadata(&dir).unwrap().uid();
        let file = music.join("v.mp3");
        fs::write(&file, b"v").unwrap();
        // `dir` is a volume of its own; the home trash is on another device.
        let dev = |p: &Path| Ok(if p.starts_with(&dir) { 9 } else { 1 });
        let went = trash(&file, Path::new("/elsewhere/Trash"), uid, 0, &dev).unwrap();
        let root = dir.join(format!(".Trash-{uid}"));
        assert_eq!(went, root.join("files").join("v.mp3"));
        let info = fs::read_to_string(root.join("info").join("v.mp3.trashinfo")).unwrap();
        assert!(info.contains("\nPath=Music/v.mp3\n"), "{info}");
        // A volume trash that is another user's is refused, and the file stays.
        let other = music.join("w.mp3");
        fs::write(&other, b"w").unwrap();
        assert!(trash(&other, Path::new("/elsewhere/Trash"), uid + 1, 0, &dev).is_err());
        assert!(other.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
