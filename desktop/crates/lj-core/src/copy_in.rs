// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Copying a song's file into a folder of the library. Nothing that is there is ever written
//! over or removed, the original is only read, and the copy has its real name only once it is
//! whole and on the disk: until then it is one of [`crate::atomic_file`]'s temporary files, which
//! no scan takes for a song.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::atomic_file::{
    remove_stale_temps, sync, sync_folder_of, temp_path, while_busy, STALE_TEMP_AGE,
};
use crate::filename::cap_bytes;
use crate::model::Track;

/// How a copy ended when nothing failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopyIn {
    /// The new file.
    Copied(PathBuf),
    /// The library has this very content already, here. Nothing was written.
    AlreadyThere(PathBuf),
    /// Stopped by `cancel`. Nothing is left of it.
    Cancelled,
}

const CHUNK: usize = 1 << 20;

/// The longest file name, in bytes: Linux allows this many, macOS and Windows as many UTF-16
/// units, which are never more.
const MAX_NAME: usize = 255;

/// Copies `from` into `folder` under its own name, or `name (2).ext` and so on when another file
/// has that. `library` is looked through first for the same content. `progress` is told the
/// share done. Not for the window's thread.
pub fn copy_in(
    from: &Path,
    folder: &Path,
    library: &[Track],
    cancel: &AtomicBool,
    mut progress: impl FnMut(f32),
) -> io::Result<CopyIn> {
    let mut source = File::open(from)?;
    let before = source.metadata()?;
    if !before.is_file() {
        return Err(io::Error::other("not a file"));
    }
    let name = visible_name(from).ok_or_else(|| io::Error::other("no file name"))?;
    for t in library.iter().filter(|t| t.file_size == before.len()) {
        if same_content(from, &t.path, cancel) {
            return Ok(CopyIn::AlreadyThere(t.path.clone()));
        }
    }
    if let Name::Same(path) = name_for(from, folder, &name, cancel)? {
        return Ok(CopyIn::AlreadyThere(path));
    }
    // What a copy left when the program was ended in the middle of it.
    remove_stale_temps(folder, 0, STALE_TEMP_AGE);

    // Not named after the song: a long name with the ending would be too long for the disk.
    let temp = temp_path(&folder.join("adding"));
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = (|| {
        let mut buf = vec![0u8; CHUNK];
        let mut done = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Ok(CopyIn::Cancelled);
            }
            let n = match source.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            done += n as u64;
            // Still being written by another program: it might never end.
            if done > before.len() {
                return Err(changed());
            }
            out.write_all(&buf[..n])?;
            progress((done as f64 / before.len().max(1) as f64).min(1.0) as f32);
        }
        let after = fs::metadata(from)?;
        if done != before.len()
            || after.len() != before.len()
            || after.modified().ok() != before.modified().ok()
        {
            return Err(changed());
        }
        if let Ok(at) = before.modified() {
            let _ = out.set_modified(at);
        }
        sync(&out)?;
        drop(out);
        loop {
            let to = match name_for(from, folder, &name, cancel)? {
                Name::Same(path) => return Ok(CopyIn::AlreadyThere(path)),
                Name::Free(to) => to,
            };
            if cancel.load(Ordering::Relaxed) {
                return Ok(CopyIn::Cancelled);
            }
            match put_new(&temp, &to) {
                Ok(()) => {
                    sync_folder_of(&to);
                    return Ok(CopyIn::Copied(to));
                }
                // Another program took the name just now.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
    })();
    // Moved away already when it became the song.
    let _ = fs::remove_file(&temp);
    result
}

fn changed() -> io::Error {
    io::Error::other("the file changed while it was copied")
}

/// The file's name without the dots that would hide it from a scan.
fn visible_name(from: &Path) -> Option<OsString> {
    let name = from.file_name()?;
    match name.to_str().map(|n| n.trim_start_matches('.')) {
        Some(n) if !n.is_empty() => Some(n.into()),
        _ => Some(name.to_owned()),
    }
}

enum Name {
    Free(PathBuf),
    /// A file of this name or of a numbered one has the same content.
    Same(PathBuf),
}

fn name_for(from: &Path, folder: &Path, name: &OsStr, cancel: &AtomicBool) -> io::Result<Name> {
    for n in 1.. {
        let path = folder.join(numbered(name, n));
        match fs::symlink_metadata(&path) {
            Ok(_) if same_content(from, &path, cancel) => return Ok(Name::Same(path)),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Name::Free(path)),
            Err(e) => return Err(e),
        }
    }
    unreachable!("a folder does not hold every number")
}

/// `song.mp3`, `song (2).mp3`, `song (3).mp3`…, the name cut where the number would make it too
/// long for the disk.
fn numbered(name: &OsStr, n: u32) -> OsString {
    if n == 1 {
        return name.to_owned();
    }
    let path = Path::new(name);
    let number = format!(" ({n})");
    let (mut stem, mut end) = (path.file_stem().unwrap_or_default(), OsString::new());
    if let Some(ext) = path.extension() {
        end.push(".");
        end.push(ext);
    }
    if number.len() + end.len() >= MAX_NAME {
        // Too long to be an extension.
        (stem, end) = (name, OsString::new());
    }
    let room = MAX_NAME.saturating_sub(number.len() + end.len());
    let mut out = match stem.to_str() {
        _ if stem.len() <= room => stem.to_owned(),
        Some(s) => cap_bytes(s, room).into(),
        None => cap_bytes(&stem.to_string_lossy(), room).into(),
    };
    out.push(number);
    out.push(end);
    out
}

/// Whether both files can be read and hold the same bytes.
fn same_content(a: &Path, b: &Path, cancel: &AtomicBool) -> bool {
    let compare = || -> io::Result<bool> {
        let (ma, mb) = (fs::metadata(a)?, fs::metadata(b)?);
        // Looked at first: opening a pipe would wait for ever.
        if !ma.is_file() || !mb.is_file() || ma.len() != mb.len() {
            return Ok(false);
        }
        let (mut a, mut b) = (File::open(a)?, File::open(b)?);
        let (mut x, mut y) = (vec![0u8; CHUNK], vec![0u8; CHUNK]);
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Ok(false);
            }
            let n = a.read(&mut x)?;
            if n == 0 {
                return Ok(b.read(&mut y)? == 0);
            }
            b.read_exact(&mut y[..n])?;
            if x[..n] != y[..n] {
                return Ok(false);
            }
        }
    };
    compare().unwrap_or(false)
}

/// Gives the finished file `temp` the name `to`; `AlreadyExists` when anything has it.
fn put_new(temp: &Path, to: &Path) -> io::Result<()> {
    // A second name for the file, which the system makes only when it is free.
    match fs::hard_link(temp, to) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(e),
        // Disks without such names (FAT, exFAT, many network drives).
        Err(_) => put_over_own(temp, to),
    }
}

/// The same with an empty file made first, only when the name is free, and then replaced: what
/// the rename replaces is always our own.
fn put_over_own(temp: &Path, to: &Path) -> io::Result<()> {
    drop(OpenOptions::new().write(true).create_new(true).open(to)?);
    while_busy(|| fs::rename(temp, to)).inspect_err(|_| {
        if fs::metadata(to).is_ok_and(|m| m.len() == 0) {
            let _ = fs::remove_file(to);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TagInfo;

    struct Dirs {
        root: PathBuf,
        from: PathBuf,
        music: PathBuf,
    }

    fn dirs(name: &str) -> Dirs {
        let root = std::env::temp_dir().join(format!("lj-copy-in-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let music = root.join("music");
        fs::create_dir_all(&music).unwrap();
        let from = root.join("a song, 'one'.mp3");
        fs::write(&from, vec![7u8; CHUNK * 2 + 5]).unwrap();
        Dirs { root, from, music }
    }

    fn copy(d: &Dirs, library: &[Track]) -> io::Result<CopyIn> {
        copy_in(&d.from, &d.music, library, &AtomicBool::new(false), |_| {})
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_copy_is_whole_and_leaves_the_original() {
        let d = dirs("whole");
        let mut told = Vec::new();
        let never = AtomicBool::new(false);
        let done = copy_in(&d.from, &d.music, &[], &never, |p| told.push(p)).unwrap();
        let to = d.music.join("a song, 'one'.mp3");
        assert_eq!(done, CopyIn::Copied(to.clone()));
        assert_eq!(fs::read(&to).unwrap(), fs::read(&d.from).unwrap());
        assert_eq!(names(&d.music), ["a song, 'one'.mp3"]);
        assert_eq!(told.last(), Some(&1.0));
        let at = |p: &Path| fs::metadata(p).unwrap().modified().unwrap();
        let apart = match at(&to).duration_since(at(&d.from)) {
            Ok(t) => t,
            Err(e) => e.duration(),
        };
        assert!(apart.as_secs() < 3, "it keeps the file's date");
        let _ = fs::remove_dir_all(&d.root);
    }

    #[test]
    fn a_name_that_is_taken_is_never_written_over() {
        let d = dirs("taken");
        let there = d.music.join("a song, 'one'.mp3");
        fs::write(&there, "another song").unwrap();
        fs::create_dir(d.music.join("a song, 'one' (2).mp3")).unwrap();
        let third = d.music.join("a song, 'one' (3).mp3");
        assert_eq!(copy(&d, &[]).unwrap(), CopyIn::Copied(third.clone()));
        assert_eq!(fs::read(&there).unwrap(), b"another song");
        // Again: the numbered copy is the same song.
        assert_eq!(copy(&d, &[]).unwrap(), CopyIn::AlreadyThere(third));
        assert_eq!(names(&d.music).len(), 3);
        let _ = fs::remove_dir_all(&d.root);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_nowhere_has_its_name() {
        let d = dirs("link");
        let link = d.music.join("a song, 'one'.mp3");
        let nowhere = d.root.join("nowhere.mp3");
        std::os::unix::fs::symlink(&nowhere, &link).unwrap();
        let second = d.music.join("a song, 'one' (2).mp3");
        assert_eq!(copy(&d, &[]).unwrap(), CopyIn::Copied(second));
        assert!(!nowhere.exists());
        let _ = fs::remove_dir_all(&d.root);
    }

    #[test]
    fn a_song_the_library_has_elsewhere_is_not_copied() {
        let d = dirs("known");
        let other = d.root.join("other name.mp3");
        fs::copy(&d.from, &other).unwrap();
        let size = fs::metadata(&other).unwrap().len();
        let near = d.root.join("same size.mp3");
        fs::write(&near, vec![8u8; size as usize]).unwrap();
        let track = |p: &Path| Track::from_tags(p.to_path_buf(), TagInfo::default(), size, 0);
        let library = [track(&near), track(&other)];
        assert_eq!(copy(&d, &library).unwrap(), CopyIn::AlreadyThere(other));
        assert!(names(&d.music).is_empty());
        let _ = fs::remove_dir_all(&d.root);
    }

    #[test]
    fn a_copy_that_is_stopped_or_fails_leaves_nothing() {
        let d = dirs("stopped");
        let cancel = AtomicBool::new(false);
        let stop = |_| cancel.store(true, Ordering::Relaxed);
        let done = copy_in(&d.from, &d.music, &[], &cancel, stop).unwrap();
        assert_eq!(done, CopyIn::Cancelled);
        assert!(names(&d.music).is_empty());

        // The original grows while it is read.
        let never = AtomicBool::new(false);
        let grow = |_| {
            let mut f = OpenOptions::new().append(true).open(&d.from).unwrap();
            f.write_all(b"more").unwrap();
        };
        assert!(copy_in(&d.from, &d.music, &[], &never, grow).is_err());
        assert!(names(&d.music).is_empty());
        assert!(copy_in(&d.root.join("none.mp3"), &d.music, &[], &never, |_| {}).is_err());
        assert!(copy_in(&d.from, &d.root.join("none"), &[], &never, |_| {}).is_err());
        let _ = fs::remove_dir_all(&d.root);
    }

    #[test]
    fn a_disk_without_second_names_keeps_what_is_there_too() {
        let d = dirs("plain");
        let (temp, to) = (d.root.join("t"), d.music.join("x.mp3"));
        fs::write(&temp, "new").unwrap();
        fs::write(&to, "old").unwrap();
        let e = put_over_own(&temp, &to).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&to).unwrap(), b"old");
        let free = d.music.join("y.mp3");
        put_over_own(&temp, &free).unwrap();
        assert_eq!(fs::read(&free).unwrap(), b"new");
        // The rename fails: the empty file goes.
        let gone = d.music.join("z.mp3");
        assert!(put_over_own(&d.root.join("none"), &gone).is_err());
        assert!(!gone.exists());
        let _ = fs::remove_dir_all(&d.root);
    }

    /// Linux allows 255 bytes a name; the ending stays, and no letter is cut in two.
    #[test]
    fn a_numbered_name_fits_the_disk() {
        for letter in ["a", "п", "東", "🎵"] {
            let name = letter.repeat(251 / letter.len()) + ".mp3";
            for n in [2, 10] {
                let out = numbered(OsStr::new(&name), n);
                let out = out.to_str().unwrap();
                assert!(out.len() <= 255, "{} bytes", out.len());
                let stem = out.strip_suffix(&format!(" ({n}).mp3")).unwrap();
                assert!(name.starts_with(stem) && stem.len() > 240, "{out}");
            }
        }
        // An "ending" too long to be one.
        let out = numbered(OsStr::new(&("a.".to_owned() + &"b".repeat(253))), 2);
        assert_eq!(out.len(), 255);
        let short = numbered(OsStr::new(&("a".repeat(247) + ".mp3")), 2);
        assert_eq!(short.len(), 255);
        assert!(short.to_str().unwrap().starts_with(&"a".repeat(247)));

        let d = dirs("long");
        let long = d.root.join("п".repeat(125) + ".mp3");
        fs::rename(&d.from, &long).unwrap();
        fs::write(d.music.join(long.file_name().unwrap()), "another song").unwrap();
        let done = copy_in(&long, &d.music, &[], &AtomicBool::new(false), |_| {}).unwrap();
        assert!(matches!(done, CopyIn::Copied(_)));
        assert_eq!(names(&d.music).len(), 2);
        let _ = fs::remove_dir_all(&d.root);
    }

    #[test]
    fn a_hidden_file_gets_a_name_a_scan_sees() {
        assert_eq!(visible_name(Path::new("/x/.a.mp3")).unwrap(), "a.mp3");
        assert_eq!(numbered(OsStr::new("a.b.mp3"), 2), "a.b (2).mp3");
        assert_eq!(numbered(OsStr::new("a"), 3), "a (3)");
    }
}
