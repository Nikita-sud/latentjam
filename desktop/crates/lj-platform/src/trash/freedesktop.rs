// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The freedesktop.org Trash specification (1.0), as far as a program that trashes files needs
//! it: which trash takes a file, the `.trashinfo` beside it, and a name no other trashed file
//! has. Only standard-library Unix calls, so it is built and tested on macOS as well, where the
//! system's own Trash is used instead.
//!
//! A file goes to the home trash (`$XDG_DATA_HOME/Trash`) when it is on that trash's device;
//! otherwise to its volume's: `$topdir/.Trash/$uid` when `$topdir/.Trash` is a real folder with
//! the sticky bit and that folder can be made or used, else `$topdir/.Trash-$uid`, made when
//! missing. The file's folder is taken with its links resolved (the file itself is not followed:
//! a link is trashed as a link), so the volume, and the `Path=` relative to its top, are those of
//! the place the file really is.
//!
//! The file is moved into the trash on its own device without replacing anything there: on Linux
//! by `renameat2(RENAME_NOREPLACE)`; where that call or the filesystem does not have it (and on
//! the other Unix systems) by a hard link in the trash and then the removal of the file's old
//! name, which is a move as well: the file's bytes are never copied and never unlinked, and a
//! name taken meanwhile fails the link instead of being replaced. A filesystem with neither
//! refuses the move. When the move fails the file stays and its `.trashinfo` is taken back; a
//! name another program took meanwhile makes the next free one tried.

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

/// Where a file is to go: the trash's folder, the one to use when that one cannot be (a volume's
/// `.Trash-$uid` after its `.Trash/$uid`), and the volume's top folder when it is a volume's trash
/// (the `.trashinfo` then names the file relative to it).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Choice {
    pub root: PathBuf,
    pub fallback: Option<PathBuf>,
    pub top: Option<PathBuf>,
}

/// How a file is moved to its place in the trash: never over anything that is there.
type Move<'a> = &'a dyn Fn(&Path, &Path) -> io::Result<()>;

/// Moves `file` (an absolute path) into the trash the specification gives it; gives its new path.
/// `local_s`: now, in local time, seconds since 1970 (the `DeletionDate`).
pub(crate) fn trash(
    file: &Path,
    home_trash: &Path,
    uid: u32,
    local_s: i64,
    dev: Device<'_>,
) -> io::Result<PathBuf> {
    trash_with(file, home_trash, uid, local_s, dev, &move_no_replace)
}

fn trash_with(
    file: &Path,
    home_trash: &Path,
    uid: u32,
    local_s: i64,
    dev: Device<'_>,
    mv: Move<'_>,
) -> io::Result<PathBuf> {
    let file = &resolve_parent(file)?;
    let choice = choose(file, home_trash, uid, dev)?;
    let root = prepare_first(&choice, uid)?;
    let name = file
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a path with no file name"))?;
    let named = match &choice.top {
        Some(top) => file.strip_prefix(top).unwrap_or(file),
        None => file,
    };
    let text = trashinfo(named.as_os_str().as_bytes(), local_s);
    let mut from = 1;
    loop {
        let (stored, info, taken) = reserve(&root, name, &text, from)?;
        match mv(file, &stored) {
            Ok(()) => return Ok(stored),
            Err(e) => {
                // The file stays where it is; so does nothing of it in the trash.
                let _ = fs::remove_file(&info);
                if e.kind() == io::ErrorKind::AlreadyExists {
                    // Another program took the name after it was found free: the next one.
                    from = taken + 1;
                    continue;
                }
                return Err(io::Error::new(
                    e.kind(),
                    format!("{} could not be moved to the Trash: {e}", file.display()),
                ));
            }
        }
    }
}

/// `file` with the links of its folder resolved; the file itself is not followed (a link is
/// trashed as a link, not what it points to).
pub(crate) fn resolve_parent(file: &Path) -> io::Result<PathBuf> {
    let name = file
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a path with no file name"))?;
    let parent = file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a file with no folder"))?;
    Ok(fs::canonicalize(parent)?.join(name))
}

/// Renames `from` to `to` when nothing is at `to`, else fails with `AlreadyExists` and changes
/// nothing (see the module).
pub(crate) fn move_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    match rename_no_replace(from, to) {
        Ok(()) => return Ok(()),
        // The kernel (before 3.15) or the filesystem has no such rename: the link below.
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP)
            ) => {}
        Err(e) => return Err(e),
    }
    link_then_unlink(from, to)
}

/// `renameat2(AT_FDCWD, from, AT_FDCWD, to, RENAME_NOREPLACE)`, through `syscall` (the C library
/// may predate its wrapper).
#[cfg(target_os = "linux")]
fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    use std::ffi::CString;
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both are NUL-ended strings that live through the call, which only reads them; the
    // other arguments are plain integers of the types the system call takes.
    let done = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if done == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// The file gets the name `to` as a second hard link (which fails when anything has that name),
/// then loses its name `from`: a move in two steps, on the same device, that never replaces nor
/// copies. A filesystem without hard links refuses it, and the file stays.
pub(crate) fn link_then_unlink(from: &Path, to: &Path) -> io::Result<()> {
    fs::hard_link(from, to)?;
    let same = |a: &Path, b: &Path| match (fs::symlink_metadata(a), fs::symlink_metadata(b)) {
        (Ok(a), Ok(b)) => Some(a.dev() == b.dev() && a.ino() == b.ino()),
        _ => None,
    };
    match same(from, to) {
        Some(true) => {}
        // A system whose link followed a symbolic link: `to` is a second name of what it points
        // to, which keeps its own; the link is not moved.
        Some(false) => {
            let _ = fs::remove_file(to);
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("{} could not be linked as itself", from.display()),
            ));
        }
        None => {
            return Err(io::Error::other(format!(
                "{} was linked to {} and then could not be found: both names are left",
                from.display(),
                to.display()
            )))
        }
    }
    if let Err(e) = fs::remove_file(from) {
        // The file keeps its name; the trash's second name of it goes (only while it is that).
        if same(from, to) == Some(true) {
            let _ = fs::remove_file(to);
        }
        return Err(e);
    }
    Ok(())
}

/// Which trash takes `file` (see the module).
pub(crate) fn choose(
    file: &Path,
    home_trash: &Path,
    uid: u32,
    dev: Device<'_>,
) -> io::Result<Choice> {
    // A file is on its folder's device (asked of the folder, so a link is not followed).
    let folder = file
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a file with no folder"))?;
    let device = dev(folder)?;
    if dev(existing_ancestor(home_trash))? == device {
        return Ok(Choice {
            root: home_trash.to_path_buf(),
            fallback: None,
            top: None,
        });
    }
    let top = mount_top(file, device, dev)?;
    let shared = top.join(".Trash");
    let own = top.join(format!(".Trash-{uid}"));
    let (root, fallback) = if shared_trash_usable(&shared) {
        (shared.join(uid.to_string()), Some(own))
    } else {
        (own, None)
    };
    Ok(Choice {
        root,
        fallback,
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

/// The trash the choice can use: its first, else its fallback (the specification's
/// `$topdir/.Trash-$uid` when `$topdir/.Trash/$uid` cannot be made or used).
fn prepare_first(choice: &Choice, uid: u32) -> io::Result<PathBuf> {
    match prepare(&choice.root, uid) {
        Ok(()) => Ok(choice.root.clone()),
        Err(first) => match &choice.fallback {
            Some(fallback) => prepare(fallback, uid)
                .map(|()| fallback.clone())
                .map_err(|e| io::Error::new(e.kind(), format!("{first}; and {e}"))),
            None => Err(first),
        },
    }
}

/// Makes the trash's `files` and `info` folders where missing, for this user alone; a trash
/// folder that is a link, or another user's, is refused.
fn prepare(root: &Path, uid: u32) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true).mode(0o700);
    builder.create(root)?;
    let meta = fs::symlink_metadata(root)?;
    if !meta.file_type().is_dir() || meta.uid() != uid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is not a trash folder of this user", root.display()),
        ));
    }
    for sub in ["files", "info"] {
        let dir = root.join(sub);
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
/// for the first `NAME`, from the `from`th on, that neither `files` nor `info` holds. Gives
/// `files/NAME`, the info file and the number of the name.
fn reserve(
    root: &Path,
    name: &OsStr,
    text: &str,
    from: u32,
) -> io::Result<(PathBuf, PathBuf, u32)> {
    for n in from..=MAX_NAMES {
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
                if let Err(e) = f
                    .write_all(text.as_bytes())
                    .and_then(|()| lj_core::atomic_file::sync(&f))
                {
                    let _ = fs::remove_file(&info);
                    return Err(e);
                }
                return Ok((stored, info, n));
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

/// The longest name given in the trash: a name has 255 bytes, and `.trashinfo` follows it.
const MAX_NAME: usize = 255 - ".trashinfo".len();

/// The `n`th name tried for `name`: itself, then `stem.2.ext`, `stem.3.ext`, … (a name that
/// begins with its only dot, `.hidden`, has no extension). The start of a long name is cut short
/// so that `NAME.trashinfo` fits in a name too; the info file's `Path` keeps the whole one.
pub(crate) fn candidate_name(name: &OsStr, n: u32) -> OsString {
    let bytes = name.as_bytes();
    if n <= 1 && bytes.len() <= MAX_NAME {
        return name.to_os_string();
    }
    let number = if n <= 1 {
        String::new()
    } else {
        format!(".{n}")
    };
    let dot = bytes.iter().rposition(|&b| b == b'.').filter(|&i| i > 0);
    // What follows the last dot of a name with a dot in its text is no ending to keep whole.
    let dot = dot.filter(|&i| bytes.len() - i <= MAX_NAME / 2);
    let (stem, ending) = bytes.split_at(dot.unwrap_or(bytes.len()));
    let mut end = stem.len().min(MAX_NAME - number.len() - ending.len());
    // Not in the middle of a character (of UTF-8, which a name need not be).
    if end < stem.len() {
        let cut = end;
        while end > cut.saturating_sub(3) && stem[end] & 0xC0 == 0x80 {
            end -= 1;
        }
    }
    let mut out = Vec::with_capacity(end + number.len() + ending.len());
    out.extend_from_slice(&stem[..end]);
    out.extend_from_slice(number.as_bytes());
    out.extend_from_slice(ending);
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
        // With its links resolved (macOS's temporary folder is under one), as a trash sees it.
        fs::canonicalize(&dir).unwrap()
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
                fallback: None,
                top: None
            }
        );
        let other = choose(Path::new("/media/disk/Music/b.mp3"), home, 1000, &dev).unwrap();
        assert_eq!(
            other,
            Choice {
                root: PathBuf::from("/media/disk/.Trash-1000"),
                fallback: None,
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
        assert_eq!(choice.fallback, Some(dir.join(".Trash-501")));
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

    #[test]
    fn a_move_never_replaces_what_has_the_name() {
        let dir = temp("noreplace");
        let (a, b) = (dir.join("a.mp3"), dir.join("b.mp3"));
        fs::write(&a, b"mine").unwrap();
        fs::write(&b, b"theirs").unwrap();
        assert_eq!(
            move_no_replace(&a, &b).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            link_then_unlink(&a, &b).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&a).unwrap(), b"mine");
        assert_eq!(fs::read(&b).unwrap(), b"theirs");
        // A free name: moved, the same file (not a copy), one name only.
        let ino = fs::metadata(&a).unwrap().ino();
        let c = dir.join("c.mp3");
        move_no_replace(&a, &c).unwrap();
        assert!(!a.exists());
        assert_eq!(fs::metadata(&c).unwrap().ino(), ino);
        assert_eq!(fs::metadata(&c).unwrap().nlink(), 1);
        // The two-step move on its own as well (Linux takes the other path first).
        let d = dir.join("d.mp3");
        link_then_unlink(&c, &d).unwrap();
        assert!(!c.exists());
        assert_eq!(fs::metadata(&d).unwrap().ino(), ino);
        assert_eq!(fs::metadata(&d).unwrap().nlink(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_taken_after_it_was_found_free_is_left_and_the_next_one_taken() {
        let dir = temp("race");
        let music = dir.join("Music");
        fs::create_dir_all(&music).unwrap();
        let uid = fs::metadata(&dir).unwrap().uid();
        let home_trash = dir.join("Trash");
        let file = music.join("s.mp3");
        fs::write(&file, b"mine").unwrap();
        // Another program writes `files/s.mp3` (without its info) just before the move.
        let racer = |from: &Path, to: &Path| {
            if to.file_name() == Some(OsStr::new("s.mp3")) {
                fs::write(to, b"theirs").unwrap();
            }
            move_no_replace(from, to)
        };
        let went = trash_with(&file, &home_trash, uid, 0, &real_dev, &racer).unwrap();
        assert_eq!(went, home_trash.join("files").join("s.2.mp3"));
        assert_eq!(fs::read(&went).unwrap(), b"mine");
        assert_eq!(
            fs::read(home_trash.join("files").join("s.mp3")).unwrap(),
            b"theirs"
        );
        assert!(!home_trash.join("info").join("s.mp3.trashinfo").exists());
        assert!(home_trash.join("info").join("s.2.mp3.trashinfo").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_under_a_linked_folder_goes_to_the_volume_it_is_on_named_from_its_top() {
        let dir = temp("linked");
        let volume = dir.join("volume");
        fs::create_dir_all(volume.join("Music")).unwrap();
        let uid = fs::metadata(&dir).unwrap().uid();
        // `dir/home/Music` is a link to the volume's `Music`.
        fs::create_dir_all(dir.join("home")).unwrap();
        std::os::unix::fs::symlink(volume.join("Music"), dir.join("home").join("Music")).unwrap();
        let file = dir.join("home").join("Music").join("v.mp3");
        fs::write(&file, b"v").unwrap();
        // The volume is a device of its own; the rest, the home trash's included, another.
        let dev = |p: &Path| Ok(if p.starts_with(&volume) { 9 } else { 1 });
        let home_trash = dir.join("home").join("Trash");
        let went = trash(&file, &home_trash, uid, 0, &dev).unwrap();
        let root = volume.join(format!(".Trash-{uid}"));
        assert_eq!(went, root.join("files").join("v.mp3"));
        let info = fs::read_to_string(root.join("info").join("v.mp3.trashinfo")).unwrap();
        assert!(info.contains("\nPath=Music/v.mp3\n"), "{info}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_link_is_trashed_as_a_link_and_what_it_points_to_stays() {
        let dir = temp("symlink");
        let uid = fs::metadata(&dir).unwrap().uid();
        let target = dir.join("target.mp3");
        fs::write(&target, b"t").unwrap();
        let link = dir.join("link.mp3");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let home_trash = dir.join("Trash");
        let went = trash(&link, &home_trash, uid, 0, &real_dev).unwrap();
        assert!(fs::symlink_metadata(&went)
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(fs::symlink_metadata(&link).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"t");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_shared_trash_whose_user_folder_cannot_be_used_gives_way_to_trash_uid() {
        let dir = temp("fallback");
        let uid = fs::metadata(&dir).unwrap().uid();
        let shared = dir.join(".Trash");
        fs::create_dir(&shared).unwrap();
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o1777)).unwrap();
        // `.Trash/$uid` is a link: never used.
        let elsewhere = dir.join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, shared.join(uid.to_string())).unwrap();
        fs::create_dir(dir.join("Music")).unwrap();
        let file = dir.join("Music").join("f.mp3");
        fs::write(&file, b"f").unwrap();
        let dev = |p: &Path| Ok(if p.starts_with(&dir) { 7 } else { 1 });
        let went = trash(&file, Path::new("/elsewhere/Trash"), uid, 0, &dev).unwrap();
        assert_eq!(
            went,
            dir.join(format!(".Trash-{uid}"))
                .join("files")
                .join("f.mp3")
        );
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_too_long_for_its_info_file_is_shortened_in_the_trash() {
        let dir = temp("long");
        let music = dir.join("Music");
        fs::create_dir_all(&music).unwrap();
        let uid = fs::metadata(&dir).unwrap().uid();
        let home_trash = dir.join("Trash");
        let name = format!("{}.flac", "s".repeat(249));
        for body in [&b"one"[..], b"two"] {
            let file = music.join(&name);
            fs::write(&file, body).unwrap();
            let went = trash(&file, &home_trash, uid, 0, &real_dev).unwrap();
            assert!(!file.exists());
            assert_eq!(fs::read(&went).unwrap(), body);
            assert_eq!(went.extension(), Some(OsStr::new("flac")));
            let mut info = went.file_name().unwrap().to_os_string();
            info.push(".trashinfo");
            let text = fs::read_to_string(home_trash.join("info").join(info)).unwrap();
            assert!(text.contains(&name), "the info file keeps the whole name");
        }
        // Cut between letters, whatever they take.
        let long = OsString::from(format!("{}.mp3", "п".repeat(125)));
        for n in [1, 2, 12_345] {
            let cut = candidate_name(&long, n).into_string().unwrap();
            assert!(cut.len() + ".trashinfo".len() <= 255 && cut.ends_with(".mp3"));
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
