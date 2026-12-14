// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: androidMain write/ChannelTargetFile.kt and write/FileRecoveryDirectory.kt, iosMain
// IosTagFiles.kt (the atomic replacer and its same-volume check), on std::fs.
//
// The desktop has no Kotlin platform file of its own; these follow the Android store (names,
// listing, deletes, free space) and the iOS replacer (rename, both directories synced, reopen and
// force). std's `File::sync_all` is `fsync`, and `F_FULLFSYNC` on Apple platforms, as the iOS
// file's `force`. Not ported: keeping the track's creation date and data protection class across
// the rename (std has no call for them); the permissions are kept.
//
// Windows: the same rename. std asks for it with POSIX semantics, so it is one NTFS transaction and
// goes through while the player itself still reads the old file. Windows shows a file's creation
// date in Explorer and music programs sort by it, so there it is carried over; the access list is
// not (the new file has the store's), which matters only for music shared between accounts.

use std::cell::Cell;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use super::write_files::{AtomicReplacer, RecoveryDirectory, TargetFile};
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
        self.file.sync_all()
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
    File::open(path)?.sync_all()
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

/// Gives the staged file the creation date of the track it is about to replace. Windows only;
/// a date that cannot be read or set is left alone, it is not worth failing a save for.
#[cfg(windows)]
fn keep_creation_date(staged: &Path, track: &fs::Metadata) {
    use std::os::windows::fs::FileTimesExt;
    let Ok(created) = track.created() else { return };
    if let Ok(file) = OpenOptions::new().write(true).open(staged) {
        let _ = file.set_times(fs::FileTimes::new().set_created(created));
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

impl AtomicReplacer for RenameReplacer {
    fn replace(&self, key: &str, staged_name: &str) -> io::Result<Box<dyn TargetFile>> {
        let path = (self.resolve)(key).ok_or_else(|| io::Error::other("not a writable track"))?;
        let staged = self.store_root.join(staged_name);
        let track = fs::metadata(&path)
            .map_err(|_| io::Error::other("the track's attributes could not be read"))?;
        #[cfg(windows)]
        keep_creation_date(&staged, &track);
        fs::set_permissions(&staged, track.permissions())
            .map_err(|_| io::Error::other("the track's attributes could not be kept"))?;
        rename_over(&staged, &path)?;
        if let Some(parent) = path.parent() {
            sync_directory(parent)?;
        }
        sync_directory(&self.store_root)?;
        let replaced = FileTargetFile::open(&path)?;
        // The attributes set on the staged file are metadata a directory sync may not cover.
        replaced.force()?;
        Ok(Box::new(replaced))
    }
}
