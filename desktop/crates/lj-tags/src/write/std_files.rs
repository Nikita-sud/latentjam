// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: androidMain write/ChannelTargetFile.kt and write/FileRecoveryDirectory.kt, iosMain
// IosTagFiles.kt (the atomic replacer and its same-volume check), on std::fs.
//
// The desktop has no Kotlin platform file of its own; these follow the Android store (names,
// listing, deletes, free space) and the iOS replacer (rename, both directories synced, reopen and
// force). `lj_core::atomic_file::sync` is `fsync`, and `F_FULLFSYNC` on Apple platforms, as the iOS
// file's `force`. Not ported: the data protection class (an iOS idea).
//
// Not in Kotlin: a save never changes what a track's path is. The library keeps tracks that are
// symbolic links, and files with more than one name. The replacer follows a link to its file and
// renames over that file, so the link stays a link; a link that leads nowhere or round in a loop
// is refused. A file with other names, or a linked file on another volume than the store, is not
// renamed over at all: `way` tells the writer to copy over it from a verified backup instead. And
// what the system keeps beside the bytes goes with them: the owner and group where the system
// allows it, the extended attributes (Finder tags and comments, the quarantine mark, Linux's
// access lists), macOS's access list, the permissions, and the creation date on macOS and
// Windows. The modification time is the save's, as an in-place patch gives it: the library
// notices edited files by it.
//
// Windows: the same rename. std asks for it with POSIX semantics, so it is one NTFS transaction and
// goes through while the player itself still reads the old file. Windows shows a file's creation
// date in Explorer and music programs sort by it, so there it is carried over; the access list,
// the alternate data streams (the "downloaded from the internet" mark) and the attributes other
// than read-only are not (the new file has the store's), which matters only for music shared
// between accounts. Nor are a file's other names seen there: std cannot count them on Windows.

use std::cell::Cell;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use super::write_files::{AtomicReplacer, RecoveryDirectory, ReplaceWay, TargetFile};
use crate::tag_io::RandomAccessSource;

/// A [`TargetFile`] over a file opened for reading and writing. It does not buffer.
pub struct FileTargetFile {
    file: File,
    /// The length after this handle's last change, for when the file system cannot be asked.
    known: Cell<u64>,
}

impl FileTargetFile {
    pub fn new(file: File) -> io::Result<FileTargetFile> {
        let len = file.metadata()?.len();
        Ok(FileTargetFile {
            file,
            known: Cell::new(len),
        })
    }

    /// Opens an existing file for reading and writing.
    pub fn open(path: &Path) -> io::Result<FileTargetFile> {
        FileTargetFile::new(OpenOptions::new().read(true).write(true).open(path)?)
    }
}

impl RandomAccessSource for FileTargetFile {
    fn len(&self) -> u64 {
        match self.file.metadata() {
            Ok(m) => {
                self.known.set(m.len());
                m.len()
            }
            Err(_) => self.known.get(),
        }
    }

    #[cfg(unix)]
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        use std::os::unix::fs::FileExt;
        self.file.read_exact_at(buf, offset)
    }

    #[cfg(windows)]
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        use std::os::windows::fs::FileExt;
        let mut done = 0usize;
        while done < buf.len() {
            let n = self
                .file
                .seek_read(&mut buf[done..], offset + done as u64)?;
            if n == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
            }
            done += n;
        }
        Ok(())
    }
}

impl TargetFile for FileTargetFile {
    #[cfg(unix)]
    fn write_at(&self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        use std::os::unix::fs::FileExt;
        self.file.write_all_at(bytes, offset)?;
        let end = offset + bytes.len() as u64;
        if end > self.known.get() {
            self.known.set(end);
        }
        Ok(())
    }

    #[cfg(windows)]
    fn write_at(&self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        use std::os::windows::fs::FileExt;
        let mut done = 0usize;
        while done < bytes.len() {
            done += self.file.seek_write(&bytes[done..], offset + done as u64)?;
        }
        let end = offset + bytes.len() as u64;
        if end > self.known.get() {
            self.known.set(end);
        }
        Ok(())
    }

    /// As Android's: a shrink truncates, a growth writes a zero at the new last byte, so a disk
    /// that cannot hold it says so now rather than at a later read.
    fn set_len(&self, length: u64) -> io::Result<()> {
        let size = self.len();
        if length < size {
            self.file.set_len(length)?;
            self.known.set(length);
        } else if length > size {
            self.write_at(length - 1, &[0])?;
        }
        Ok(())
    }

    fn force(&self) -> io::Result<()> {
        lj_core::atomic_file::sync(&self.file)
    }
}

/// The recovery store as a plain directory.
pub struct FileRecoveryDirectory {
    root: PathBuf,
}

/// `[A-Za-z0-9_-][A-Za-z0-9._-]*`: only names this store could have made.
fn is_store_name(name: &str) -> bool {
    let ok = |c: char, first: bool| {
        c.is_ascii_alphanumeric() || c == '_' || c == '-' || (!first && c == '.')
    };
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if ok(c, true) => chars.all(|c| ok(c, false)),
        _ => false,
    }
}

impl FileRecoveryDirectory {
    pub fn new(root: impl Into<PathBuf>) -> FileRecoveryDirectory {
        FileRecoveryDirectory { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn file(&self, name: &str) -> io::Result<PathBuf> {
        if !is_store_name(name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("unsafe store name {name}"),
            ));
        }
        fs::create_dir_all(&self.root)?;
        Ok(self.root.join(name))
    }
}

impl RecoveryDirectory for FileRecoveryDirectory {
    fn create(&self, name: &str) -> io::Result<Box<dyn TargetFile>> {
        let path = self.file(name)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)?;
        Ok(Box::new(FileTargetFile::new(file)?))
    }

    /// `None` only when the file is certainly not there: any other failure is an error.
    fn open(&self, name: &str) -> io::Result<Option<Box<dyn TargetFile>>> {
        let path = self.file(name)?;
        match OpenOptions::new().read(true).write(true).open(path) {
            Ok(file) => Ok(Some(Box::new(FileTargetFile::new(file)?))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn delete(&self, name: &str) -> io::Result<()> {
        let path = self.file(name)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => {
                if path.exists() {
                    Err(io::Error::new(
                        e.kind(),
                        format!("cannot delete {}", path.display()),
                    ))
                } else {
                    Ok(())
                }
            }
        }
    }

    fn names(&self) -> io::Result<Vec<String>> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut out = Vec::new();
        for entry in entries {
            let entry = entry?;
            if let Some(name) = entry.file_name().to_str() {
                if is_store_name(name) {
                    out.push(name.to_string());
                }
            }
        }
        out.sort();
        Ok(out)
    }

    fn sync(&self) -> io::Result<()> {
        fs::create_dir_all(&self.root)?;
        sync_directory(&self.root)
    }

    /// Unknown with std alone: passed on as room to spare, as Android does for a failed stat. A
    /// volume that really is full still fails at the write, where the error is `StorageFull`.
    fn free_bytes(&self) -> i64 {
        i64::MAX
    }
}

/// An fsync of a directory, so the entries created, renamed and deleted in it survive a power cut.
#[cfg(unix)]
pub fn sync_directory(path: &Path) -> io::Result<()> {
    lj_core::atomic_file::sync(&File::open(path)?)
}

/// Windows has no directory handle std can open. NTFS writes renames to its log, and the log is
/// written out in order: forcing the renamed file afterwards, as the replacer does, carries the
/// rename before it to the disk.
#[cfg(not(unix))]
pub fn sync_directory(_path: &Path) -> io::Result<()> {
    Ok(())
}

/// Whether two paths, both already resolved by `fs::canonicalize`, start with the same drive or
/// the same network share. A rename is one step only inside a volume.
///
/// A second volume mounted as a folder of the first is not seen here; the rename then fails with
/// "not the same device" and the save reports an error, the track untouched.
#[cfg(windows)]
fn same_windows_volume(a: &Path, b: &Path) -> bool {
    use std::path::{Component, Prefix};
    fn volume(p: &Path) -> Option<Prefix<'_>> {
        match p.components().next() {
            Some(Component::Prefix(prefix)) => Some(prefix.kind()),
            _ => None,
        }
    }
    let same = |x: &std::ffi::OsStr, y: &std::ffi::OsStr| x.eq_ignore_ascii_case(y);
    match (volume(a), volume(b)) {
        (Some(Prefix::VerbatimDisk(x)), Some(Prefix::VerbatimDisk(y)))
        | (Some(Prefix::Disk(x)), Some(Prefix::Disk(y))) => x.eq_ignore_ascii_case(&y),
        (Some(Prefix::VerbatimUNC(s1, d1)), Some(Prefix::VerbatimUNC(s2, d2)))
        | (Some(Prefix::UNC(s1, d1)), Some(Prefix::UNC(s2, d2))) => same(s1, s2) && same(d1, d2),
        (Some(Prefix::Verbatim(x)), Some(Prefix::Verbatim(y))) => same(x, y),
        _ => false,
    }
}

/// How long a rename waits when another program (an antivirus, the search indexer) has the file
/// open for a moment: about half a second in all.
#[cfg(windows)]
const BUSY_WAITS_MS: [u64; 6] = [10, 20, 40, 80, 160, 200];

/// The rename of the replacer. On Windows "access denied" (5), "sharing violation" (32) and "lock
/// violation" (33) are what a file briefly held by another program gives, so those are tried again.
fn rename_over(staged: &Path, path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    for wait in BUSY_WAITS_MS {
        match fs::rename(staged, path) {
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 33)) => {
                std::thread::sleep(std::time::Duration::from_millis(wait));
            }
            done => return done,
        }
    }
    fs::rename(staged, path)
}

/// Gives the staged file what the system keeps of the track beside its bytes, before the rename
/// puts it in the track's place. `real` is the track's own file, `track` what it was found to be.
/// The owner and the creation date are kept where the system allows; anything else that cannot be
/// kept fails the replace, the track untouched.
fn keep_attributes(staged: &Path, real: &Path, track: &fs::Metadata) -> io::Result<()> {
    let not_kept = |_| io::Error::other("the track's attributes could not be kept");
    #[cfg(unix)]
    {
        let to = OpenOptions::new()
            .write(true)
            .open(staged)
            .map_err(not_kept)?;
        let from = File::open(real).map_err(not_kept)?;
        keep_owner(&to, track);
        extended::copy_attributes(&from, &to).map_err(not_kept)?;
        to.set_permissions(track.permissions()).map_err(not_kept)?;
        keep_creation_date(&to, track);
        // Last: an entry that denies changes to the file must not stop the steps before it.
        extended::copy_access_list(&from, &to).map_err(not_kept)
    }
    #[cfg(not(unix))]
    {
        let _ = real;
        #[cfg(windows)]
        if let Ok(to) = OpenOptions::new().write(true).open(staged) {
            keep_creation_date(&to, track);
        }
        fs::set_permissions(staged, track.permissions()).map_err(not_kept)
    }
}

/// The track's owner and group, where the system lets this process give them away: a failure
/// leaves the store's (this process's own), it is not worth failing a save for.
#[cfg(unix)]
fn keep_owner(to: &File, track: &fs::Metadata) {
    use std::os::unix::fs::{fchown, MetadataExt};
    if to
        .metadata()
        .is_ok_and(|m| m.uid() == track.uid() && m.gid() == track.gid())
    {
        return;
    }
    if fchown(to, Some(track.uid()), Some(track.gid())).is_err() {
        // A user may give a file of theirs to any group they are in.
        let _ = fchown(to, None, Some(track.gid()));
    }
}

/// The track's creation date: Explorer, Finder and music programs sort by it, and a tag edit must
/// not make an old file new. A date that cannot be read or set is left alone. Linux has no call
/// that sets it.
#[cfg(any(windows, target_os = "macos"))]
fn keep_creation_date(to: &File, track: &fs::Metadata) {
    #[cfg(target_os = "macos")]
    use std::os::macos::fs::FileTimesExt;
    #[cfg(windows)]
    use std::os::windows::fs::FileTimesExt;
    let Ok(created) = track.created() else { return };
    let _ = to.set_times(fs::FileTimes::new().set_created(created));
}

#[cfg(all(unix, not(target_os = "macos")))]
fn keep_creation_date(_to: &File, _track: &fs::Metadata) {}

/// macOS: the system's own copier, for exactly the attributes asked for.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod extended {
    use std::fs::File;
    use std::io;
    use std::os::fd::AsRawFd;

    fn copy(from: &File, to: &File, what: libc::copyfile_flags_t) -> io::Result<()> {
        // SAFETY: two open descriptors, no state; the call reads one and writes the other.
        let done = unsafe {
            libc::fcopyfile(from.as_raw_fd(), to.as_raw_fd(), std::ptr::null_mut(), what)
        };
        if done >= 0 {
            return Ok(());
        }
        // A volume that cannot hold them (both files are on it) has none to keep.
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::ENOTSUP) {
            Ok(())
        } else {
            Err(e)
        }
    }

    /// Every extended attribute: Finder's tags and comment, the quarantine mark, a resource fork.
    pub fn copy_attributes(from: &File, to: &File) -> io::Result<()> {
        copy(from, to, libc::COPYFILE_XATTR)
    }

    pub fn copy_access_list(from: &File, to: &File) -> io::Result<()> {
        copy(from, to, libc::COPYFILE_ACL)
    }
}

/// Linux: every extended attribute by name. The access list is one of them
/// (`system.posix_acl_access`), so it needs no step of its own. Not built on the machine this was
/// written on; kept to the three calls and their sizes.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
mod extended {
    use std::ffi::CStr;
    use std::fs::File;
    use std::io;
    use std::os::fd::AsRawFd;

    /// The bytes a list or get call gives, asked first for their size; tried again while they
    /// grow between the two calls.
    fn sized(call: impl Fn(*mut u8, usize) -> isize) -> io::Result<Vec<u8>> {
        for _ in 0..4 {
            let size = call(std::ptr::null_mut(), 0);
            if size < 0 {
                return Err(io::Error::last_os_error());
            }
            let mut buf = vec![0u8; size as usize];
            let got = call(buf.as_mut_ptr(), buf.len());
            if got >= 0 {
                buf.truncate(got as usize);
                return Ok(buf);
            }
            let e = io::Error::last_os_error();
            if e.raw_os_error() != Some(libc::ERANGE) {
                return Err(e);
            }
        }
        Err(io::Error::from_raw_os_error(libc::ERANGE))
    }

    pub fn copy_attributes(from: &File, to: &File) -> io::Result<()> {
        let (src, dst) = (from.as_raw_fd(), to.as_raw_fd());
        // SAFETY: `buf` holds `len` writable bytes, or is null with `len` 0.
        let names = match sized(|buf, len| unsafe { libc::flistxattr(src, buf.cast(), len) }) {
            Ok(names) => names,
            // A file system without them (both files are on it) has none to keep.
            Err(e) if e.raw_os_error() == Some(libc::EOPNOTSUPP) => return Ok(()),
            Err(e) => return Err(e),
        };
        for name in names.split_inclusive(|&b| b == 0) {
            let Ok(name) = CStr::from_bytes_with_nul(name) else {
                continue;
            };
            // SAFETY: as above; `name` ends in its NUL.
            let value =
                sized(|buf, len| unsafe { libc::fgetxattr(src, name.as_ptr(), buf.cast(), len) })?;
            // SAFETY: `value` is `value.len()` readable bytes.
            let done = unsafe {
                libc::fsetxattr(dst, name.as_ptr(), value.as_ptr().cast(), value.len(), 0)
            };
            // Labels the system sets (SELinux's, the kernel's trusted names) are its to give.
            let system = [b"security.".as_slice(), b"trusted.".as_slice()]
                .into_iter()
                .any(|p| name.to_bytes().starts_with(p));
            if done != 0 && !system {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    pub fn copy_access_list(_from: &File, _to: &File) -> io::Result<()> {
        Ok(())
    }
}

/// Other Unix systems: nothing beyond the owner and the permissions (the app is not built there).
#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
mod extended {
    use std::fs::File;
    use std::io;

    pub fn copy_attributes(_from: &File, _to: &File) -> io::Result<()> {
        Ok(())
    }

    pub fn copy_access_list(_from: &File, _to: &File) -> io::Result<()> {
        Ok(())
    }
}

/// The track's own file: its path, or for a link the file at the end of it. `linked` says which.
struct RealFile {
    path: PathBuf,
    found: fs::Metadata,
    #[cfg_attr(not(windows), allow(dead_code))]
    linked: bool,
}

/// An error that names the case for a link that leads nowhere or round in a loop, and for a track
/// that is not a plain file. Nothing is changed.
fn real_file(path: &Path) -> io::Result<RealFile> {
    let unreadable = |_| io::Error::other("the track's attributes could not be read");
    let linked = fs::symlink_metadata(path)
        .map_err(unreadable)?
        .file_type()
        .is_symlink();
    let real = if linked {
        fs::canonicalize(path)
            .map_err(|_| io::Error::other("the track is a link that leads to no file"))?
    } else {
        path.to_path_buf()
    };
    let found = fs::symlink_metadata(&real).map_err(unreadable)?;
    if !found.is_file() {
        return Err(io::Error::other("the track is not a file"));
    }
    Ok(RealFile {
        path: real,
        found,
        linked,
    })
}

/// Whether the file has a name besides the one being saved.
#[cfg(unix)]
fn has_other_names(real: &RealFile) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    Ok(real.found.nlink() > 1)
}

/// As above. std does not tell the number of a file's names on Windows, so the system is asked.
/// A count that cannot be had fails the save rather than be guessed: a rename over a file with
/// another name would split the two.
#[cfg(windows)]
fn has_other_names(real: &RealFile) -> io::Result<bool> {
    Ok(names::count(&real.path)? > 1)
}

#[cfg(not(any(unix, windows)))]
fn has_other_names(_real: &RealFile) -> io::Result<bool> {
    Ok(false)
}

/// Windows: how many names (hard links) a file has, from the system's own record of the file.
#[cfg(windows)]
#[allow(unsafe_code)]
mod names {
    use std::fs::OpenOptions;
    use std::io;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;

    /// `BY_HANDLE_FILE_INFORMATION`, field for field.
    #[repr(C)]
    #[derive(Default)]
    struct Facts {
        attributes: u32,
        created: [u32; 2],
        read: [u32; 2],
        written: [u32; 2],
        volume: u32,
        size_high: u32,
        size_low: u32,
        names: u32,
        index_high: u32,
        index_low: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(file: *mut core::ffi::c_void, facts: *mut Facts) -> i32;
    }

    pub fn count(path: &Path) -> io::Result<u32> {
        // No access to the content is asked, and nobody else's is refused: only the record is read.
        let file = OpenOptions::new().access_mode(0).share_mode(7).open(path)?;
        let mut facts = Facts::default();
        // SAFETY: a handle open for the length of the call, and a struct of the system's own
        // layout for it to fill.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle().cast(), &mut facts) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(facts.names)
    }
}

/// Replaces a track with a staged file in the store by one rename, atomic within a volume: the
/// iOS replacer. `resolve` maps a track key to its path.
pub struct RenameReplacer {
    store_root: PathBuf,
    resolve: Box<KeyResolver>,
}

/// Maps a track key to its path.
pub type KeyResolver = dyn Fn(&str) -> Option<PathBuf>;

impl RenameReplacer {
    /// `None` unless the store and `track_root` are on one volume, where a rename cannot be
    /// atomic; the writer then copies over a verified backup instead.
    #[cfg(unix)]
    pub fn for_volume(
        store_root: &Path,
        track_root: &Path,
        resolve: impl Fn(&str) -> Option<PathBuf> + 'static,
    ) -> Option<RenameReplacer> {
        use std::os::unix::fs::MetadataExt;
        let volume = fs::metadata(track_root).ok()?.dev();
        if fs::metadata(store_root).ok()?.dev() != volume {
            return None;
        }
        Some(RenameReplacer {
            store_root: store_root.to_path_buf(),
            resolve: Box::new(resolve),
        })
    }

    /// As above, told by the drive or the network share both folders are on.
    #[cfg(windows)]
    pub fn for_volume(
        store_root: &Path,
        track_root: &Path,
        resolve: impl Fn(&str) -> Option<PathBuf> + 'static,
    ) -> Option<RenameReplacer> {
        let store = fs::canonicalize(store_root).ok()?;
        let tracks = fs::canonicalize(track_root).ok()?;
        if !same_windows_volume(&store, &tracks) {
            return None;
        }
        Some(RenameReplacer {
            store_root: store_root.to_path_buf(),
            resolve: Box::new(resolve),
        })
    }

    #[cfg(not(any(unix, windows)))]
    pub fn for_volume(
        _store_root: &Path,
        _track_root: &Path,
        _resolve: impl Fn(&str) -> Option<PathBuf> + 'static,
    ) -> Option<RenameReplacer> {
        None
    }
}

impl RenameReplacer {
    /// Whether the store's volume holds `real`, so a rename can reach it.
    #[cfg(unix)]
    fn reaches(&self, real: &RealFile) -> io::Result<bool> {
        use std::os::unix::fs::MetadataExt;
        Ok(fs::metadata(&self.store_root)?.dev() == real.found.dev())
    }

    /// The track's folder was checked with the store by `for_volume`; a link may lead off it.
    #[cfg(windows)]
    fn reaches(&self, real: &RealFile) -> io::Result<bool> {
        if !real.linked {
            return Ok(true);
        }
        Ok(same_windows_volume(
            &fs::canonicalize(&self.store_root)?,
            &real.path,
        ))
    }

    #[cfg(not(any(unix, windows)))]
    fn reaches(&self, _real: &RealFile) -> io::Result<bool> {
        Ok(false)
    }

    fn inspect(&self, key: &str) -> io::Result<(RealFile, ReplaceWay)> {
        let path = (self.resolve)(key).ok_or_else(|| io::Error::other("not a writable track"))?;
        let real = real_file(&path)?;
        let way = if has_other_names(&real)? || !self.reaches(&real)? {
            ReplaceWay::CopyOver
        } else {
            ReplaceWay::Rename
        };
        Ok((real, way))
    }
}

impl AtomicReplacer for RenameReplacer {
    fn way(&self, key: &str) -> io::Result<ReplaceWay> {
        Ok(self.inspect(key)?.1)
    }

    fn replace(&self, key: &str, staged_name: &str) -> io::Result<Box<dyn TargetFile>> {
        let (real, way) = self.inspect(key)?;
        if way != ReplaceWay::Rename {
            return Err(io::Error::other(
                "the track has other names or is on another volume; a rename would not reach it",
            ));
        }
        let staged = self.store_root.join(staged_name);
        keep_attributes(&staged, &real.path, &real.found)?;
        rename_over(&staged, &real.path)?;
        if let Some(parent) = real.path.parent() {
            sync_directory(parent)?;
        }
        sync_directory(&self.store_root)?;
        let replaced = FileTargetFile::open(&real.path)?;
        // The attributes set on the staged file are metadata a directory sync may not cover.
        replaced.force()?;
        Ok(Box::new(replaced))
    }
}
