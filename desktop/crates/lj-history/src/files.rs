// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The files on disk, with the phone's crash safety (port of `AtomicFile.android.kt` and the file
//! stores of `History.android.kt`).
//!
//! * A rewrite goes to a temporary file of its own beside the live one (`lj_core::atomic_file`:
//!   `.<name>.<process>.<number>.ljtmp`, made only when no file has that name, so two writers
//!   never share one), is flushed and synced, then renamed over the live file, and the directory
//!   is synced; the temporary is deleted whatever happens. A crash leaves either the old file or
//!   the new one, never a mix.
//! * An append is synced before it returns; the first append, which creates the file, also syncs
//!   the directory. An append to a file whose last byte is not a line feed (a torn tail from a
//!   crash) first ends that fragment with a line feed, so the new record stays whole.
//! * Lines are read as `java.io.BufferedReader.readLine` reads them (the phone's `readLines` and
//!   `forEachLine`): split at `\n`, `\r` or `\r\n`, malformed UTF-8 replaced by U+FFFD. The iOS
//!   stores (`storedLines` in `StoredLines.kt`) read the same records from every file the app
//!   writes and from Windows line ends (`\r\n`); they differ only on a lone `\r` inside a line
//!   (kept there) and on empty lines at the very end (dropped there), which the app never writes.
//!
//! Directory syncs are best effort, as on the phone. They are done on Unix (Linux, macOS); on
//! Windows a directory cannot be synced through the standard library and NTFS journals the rename
//! itself, so the step is skipped there.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use lj_core::atomic_file;

use crate::history::HistoryStore;

/// The phone's file names inside the app's private files directory.
pub mod names {
    pub const LISTENING_HISTORY: &str = "listening_history.log";
    pub const FAVORITES: &str = "favorites.txt";
    pub const FAVORITE_TIMES: &str = "favorite_times.txt";
    pub const RECENT_SEARCHES: &str = "recent_searches.txt";
    pub const SMART_EXCLUSIONS: &str = "smart_exclusions.txt";
    pub const SMART_PRESSES: &str = "smart_presses.txt";
    pub const FORYOU_IMPRESSIONS: &str = "foryou_impressions.txt";
    pub const SMART_IMPRESSIONS: &str = "smart_impressions.log";
}

fn create_parent(path: &Path) -> io::Result<()> {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => fs::create_dir_all(parent),
        _ => Ok(()),
    }
}

/// fsync of the directory holding [path], so a rename, a new entry or a removal survives a power
/// cut. Best effort: the change itself already happened.
pub fn sync_directory_of(path: &Path) {
    #[cfg(unix)]
    {
        let parent = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        if let Ok(directory) = File::open(parent) {
            let _ = atomic_file::sync(&directory);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Writes [write]'s output to a synced sibling and renames it over [path] (`atomicReplace`).
pub fn atomic_replace(
    path: &Path,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    atomic_replace_checked(path, write, |_| Ok(()))
}

/// [atomic_replace], with [check] run on the finished, synced new file just before the rename:
/// an error from it leaves [path] as it was.
fn atomic_replace_checked(
    path: &Path,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    check: impl FnOnce(&File) -> io::Result<()>,
) -> io::Result<()> {
    create_parent(path)?;
    atomic_file::write_with_check(
        path,
        |file| {
            let mut writer = BufWriter::new(file);
            write(&mut writer)?;
            writer.flush()
        },
        check,
    )?;
    remove_leftover_temporaries(path);
    Ok(())
}

/// What rewrites that never finished left beside [path]: the temporary files of writers that died
/// (`lj_core::atomic_file::remove_stale_temps`), and the one name every rewrite of earlier builds
/// used, `.<name>.tmp`, which no rewrite uses any more. Only files no one has written to for
/// [atomic_file::STALE_TEMP_AGE] go: a writer still at it (a copy of an earlier build on a folder
/// whose lock the system cannot keep) writes to its file all along.
fn remove_leftover_temporaries(path: &Path) {
    let directory = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    atomic_file::remove_stale_temps(directory, 0, atomic_file::STALE_TEMP_AGE);
    if let Some(name) = path.file_name() {
        let earlier = format!(".{}.tmp", name.to_string_lossy());
        atomic_file::remove_old_temps(directory, &[earlier.as_str()], atomic_file::STALE_TEMP_AGE);
    }
}

/// `atomicReplaceText`.
pub fn atomic_replace_text(path: &Path, contents: &str) -> io::Result<()> {
    atomic_replace(path, |writer| writer.write_all(contents.as_bytes()))
}

/// Appends [contents] and syncs it (`durableAppendText`).
pub fn durable_append(path: &Path, contents: &str) -> io::Result<()> {
    create_parent(path)?;
    let created = !path.exists();
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(contents.as_bytes())?;
    file.flush()?;
    atomic_file::sync(&file)?;
    drop(file);
    if created {
        sync_directory_of(path);
    }
    Ok(())
}

/// True when the file's last byte is not a line feed. A missing or empty file ends on a boundary.
pub fn ends_inside_a_line(path: &Path) -> io::Result<bool> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let length = file.metadata()?.len();
    if length == 0 {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(length - 1))?;
    let mut last = [0u8; 1];
    file.read_exact(&mut last)?;
    Ok(last[0] != b'\n')
}

/// Removes [path] and syncs its directory; a missing file is already cleared.
pub fn delete_durably(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => {
            sync_directory_of(path);
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Streams the file's lines to [consume] (`forEachLine`); a missing file has none.
pub fn for_each_line(path: &Path, consume: &mut dyn FnMut(&str)) -> io::Result<()> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    each_line(BufReader::with_capacity(64 * 1024, file), consume)
}

/// The lines of [reader], as [for_each_line] reads them.
fn each_line(mut reader: impl BufRead, consume: &mut dyn FnMut(&str)) -> io::Result<()> {
    let mut segment: Vec<u8> = Vec::new();
    loop {
        segment.clear();
        let read = reader.read_until(b'\n', &mut segment)?;
        if read == 0 {
            return Ok(());
        }
        let had_newline = segment.last() == Some(&b'\n');
        if had_newline {
            segment.pop();
        }
        // `\r` also ends a line; `\r\n` is one terminator.
        let mut parts: Vec<&[u8]> = segment.split(|b| *b == b'\r').collect();
        let last_empty = parts.last().is_some_and(|p| p.is_empty());
        if parts.len() > 1 && last_empty {
            // "a\r\n" or "a\r" at the end of the file: the final `\r` terminated the line before it.
            parts.pop();
        } else if !had_newline && last_empty {
            parts.pop();
        }
        for part in parts {
            consume(&String::from_utf8_lossy(part));
        }
    }
}

/// Every line of the file (`readLines`); a missing file has none.
pub fn read_lines(path: &Path) -> io::Result<Vec<String>> {
    let mut lines = Vec::new();
    for_each_line(path, &mut |line| lines.push(line.to_owned()))?;
    Ok(lines)
}

/// The whole file as text, malformed UTF-8 replaced (`readText`); `None` when it does not exist.
pub fn read_text(path: &Path) -> io::Result<Option<String>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// `listening_history.log`: one serialized listen per line, each ended by a line feed
/// (`FileHistoryStore`).
///
/// The store remembers what the file is as far as it knows it: as it was last read, plus its own
/// appends, or as it last wrote it ([TrackedFile]).
/// [replace_all_if_unchanged](HistoryStore::replace_all_if_unchanged) renames its rewrite over the
/// log only when the log still is that; when another writer added to it or replaced it meanwhile
/// (a second copy of the program on a folder whose lock the system cannot keep, such as a network
/// share), it writes nothing and says so, and the history reads the log again and computes the
/// rewrite anew, so no line the other writer added is lost.
#[derive(Clone, Debug)]
pub struct FileHistoryStore {
    file: TrackedFile,
}

/// The last bytes of a file a [TrackedFile] remembers.
pub const TAIL_BYTES: usize = 4096;

/// A file as this handle last saw it: read whole, appended to or rewritten by it.
///
/// What it compares, at about the cost of opening the file: the length, which every append
/// changes; the file's identity (device and inode on Unix, the creation time elsewhere), which
/// every rewrite by rename changes; the time of the last change; and the last [TAIL_BYTES] bytes.
/// The time alone is too coarse on some file systems (FAT keeps two seconds, a share what its
/// server keeps), and a creation time can be carried over to a file renamed into a name just
/// freed (Windows), but no rewrite this program makes keeps the length, the identity, the time
/// and the end of the file all as they were. A false alarm only costs a second read.
#[derive(Clone, Debug)]
pub(crate) struct TrackedFile {
    path: PathBuf,
    known: Known,
    /// Where the last append began, when it failed ([read_failed_append](Self::read_failed_append)).
    failed_from: Option<u64>,
    /// Tests: an append is written whole and then fails, as at a sync the disk refuses.
    #[cfg(test)]
    sync_fails: bool,
}

/// What a [TrackedFile] knows the file to be.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Known {
    /// Nothing: not read yet, or another writer was seen at it since.
    Unsure,
    /// No file.
    Missing,
    File(Fingerprint),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Fingerprint {
    len: u64,
    identity: Option<(u64, u64)>,
    modified: Option<SystemTime>,
    /// The last `min(len, TAIL_BYTES)` bytes.
    tail: Vec<u8>,
}

impl Fingerprint {
    fn of(metadata: &fs::Metadata, tail: Vec<u8>) -> Self {
        Fingerprint {
            len: metadata.len(),
            identity: identity(metadata),
            modified: metadata.modified().ok(),
            tail,
        }
    }
}

/// Device and inode: a file renamed over the log is another file.
#[cfg(unix)]
fn identity(metadata: &fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((metadata.dev(), metadata.ino()))
}

/// The creation time, seconds and nanoseconds, where the system keeps one.
#[cfg(not(unix))]
fn identity(metadata: &fs::Metadata) -> Option<(u64, u64)> {
    let created = metadata.created().ok()?;
    let since = created.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some((since.as_secs(), u64::from(since.subsec_nanos())))
}

/// The last [TAIL_BYTES] of the bytes it was given, and how many it was given.
#[derive(Default)]
struct Tail {
    bytes: Vec<u8>,
    len: u64,
}

impl Tail {
    fn push(&mut self, data: &[u8]) {
        self.len += data.len() as u64;
        if data.len() >= TAIL_BYTES {
            self.bytes.clear();
            self.bytes
                .extend_from_slice(&data[data.len() - TAIL_BYTES..]);
            return;
        }
        self.bytes.extend_from_slice(data);
        if self.bytes.len() > 2 * TAIL_BYTES {
            self.bytes.drain(..self.bytes.len() - TAIL_BYTES);
        }
    }

    fn into_bytes(mut self) -> Vec<u8> {
        if self.bytes.len() > TAIL_BYTES {
            self.bytes.drain(..self.bytes.len() - TAIL_BYTES);
        }
        self.bytes
    }
}

/// A reader that keeps the [Tail] of what passed through it.
struct Tallied<R> {
    inner: R,
    tail: Tail,
}

impl<R: Read> Read for Tallied<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.tail.push(&buffer[..read]);
        Ok(read)
    }
}

/// A writer that keeps the [Tail] of what passed through it.
struct TalliedWriter<'a> {
    inner: &'a mut dyn Write,
    tail: &'a mut Tail,
}

impl Write for TalliedWriter<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(data)?;
        self.tail.push(&data[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// The marker a rewrite stops with when the file is no longer what the handle knew.
#[derive(Debug)]
struct ChangedMeanwhile;

impl std::fmt::Display for ChangedMeanwhile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the file was changed by another writer")
    }
}

impl std::error::Error for ChangedMeanwhile {}

impl TrackedFile {
    pub(crate) fn new(path: impl Into<PathBuf>) -> Self {
        TrackedFile {
            path: path.into(),
            known: Known::Unsure,
            failed_from: None,
            #[cfg(test)]
            sync_fails: false,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Whether the file still is what the handle knows it to be: one open and `stat`, and a read
    /// of at most [TAIL_BYTES] at its end. False while nothing is known.
    pub(crate) fn unchanged(&self) -> io::Result<bool> {
        let opened = File::open(&self.path);
        match (&self.known, opened) {
            (Known::Unsure, _) => Ok(false),
            (Known::Missing, Err(error)) if error.kind() == io::ErrorKind::NotFound => Ok(true),
            (_, Err(error)) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            (_, Err(error)) => Err(error),
            (Known::Missing, Ok(_)) => Ok(false),
            (Known::File(known), Ok(mut file)) => {
                let metadata = file.metadata()?;
                if metadata.len() != known.len
                    || identity(&metadata) != known.identity
                    || metadata.modified().ok() != known.modified
                {
                    return Ok(false);
                }
                let mut tail = vec![0u8; known.tail.len()];
                file.seek(SeekFrom::Start(known.len - tail.len() as u64))?;
                file.read_exact(&mut tail)?;
                Ok(tail == known.tail)
            }
        }
    }

    /// Streams the file's lines to [consume], as [for_each_line] does, and knows the file as read.
    pub(crate) fn read_each(&mut self, consume: &mut dyn FnMut(&str)) -> io::Result<()> {
        self.known = Known::Unsure;
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.known = Known::Missing;
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        let mut tallied = Tallied {
            inner: file,
            tail: Tail::default(),
        };
        each_line(BufReader::with_capacity(64 * 1024, &mut tallied), consume)?;
        self.know_read(tallied)
    }

    /// The whole file, `None` when there is none, and knows the file as read.
    pub(crate) fn read_all(&mut self) -> io::Result<Option<Vec<u8>>> {
        self.known = Known::Unsure;
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.known = Known::Missing;
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let mut tallied = Tallied {
            inner: file,
            tail: Tail::default(),
        };
        let mut bytes = Vec::new();
        tallied.read_to_end(&mut bytes)?;
        self.know_read(tallied)?;
        Ok(Some(bytes))
    }

    /// Known only when nothing was added after the read reached the end.
    fn know_read(&mut self, tallied: Tallied<File>) -> io::Result<()> {
        let metadata = tallied.inner.metadata()?;
        if metadata.len() == tallied.tail.len {
            self.known = Known::File(Fingerprint::of(&metadata, tallied.tail.into_bytes()));
        }
        Ok(())
    }

    /// Writes [write]'s output as the whole file (atomically, as [atomic_replace]); with
    /// [checked], only while the file is unchanged, checked just before the rename. False when
    /// it was not, and nothing was written.
    pub(crate) fn rewrite(
        &mut self,
        checked: bool,
        write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    ) -> io::Result<bool> {
        let mut tail = Tail::default();
        let mut written: Option<fs::Metadata> = None;
        let result = atomic_replace_checked(
            &self.path,
            |writer| {
                let mut writer = TalliedWriter {
                    inner: writer,
                    tail: &mut tail,
                };
                write(&mut writer)
            },
            |file| {
                if checked && !self.unchanged()? {
                    return Err(io::Error::other(ChangedMeanwhile));
                }
                written = Some(file.metadata()?);
                Ok(())
            },
        );
        match result {
            Ok(()) => {
                self.known = match written {
                    Some(metadata) if metadata.len() == tail.len => {
                        Known::File(Fingerprint::of(&metadata, tail.into_bytes()))
                    }
                    _ => Known::Unsure,
                };
                Ok(true)
            }
            Err(error)
                if error
                    .get_ref()
                    .is_some_and(|inner| inner.is::<ChangedMeanwhile>()) =>
            {
                Ok(false)
            }
            Err(error) => {
                // The rename may or may not have happened.
                self.known = Known::Unsure;
                Err(error)
            }
        }
    }

    /// Appends [record] and syncs it. The file stays known only when it held what was known and
    /// now holds that and [record], nothing more: an append to a file another writer replaced
    /// keeps what it wrote, and the next change reads the file again.
    pub(crate) fn append(&mut self, record: &[u8]) -> io::Result<()> {
        self.failed_from = None;
        create_parent(&self.path)?;
        let created = !self.path.exists();
        let known = std::mem::replace(&mut self.known, Known::Unsure);
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        self.failed_from = file.metadata().ok().map(|metadata| metadata.len());
        file.write_all(record)?;
        file.flush()?;
        #[cfg(test)]
        if self.sync_fails {
            return Err(io::Error::other("not synced (test)"));
        }
        atomic_file::sync(&file)?;
        self.failed_from = None;
        let added = record.len() as u64;
        self.known = match (known, file.metadata()) {
            (Known::File(mut known), Ok(metadata))
                if identity(&metadata) == known.identity && metadata.len() == known.len + added =>
            {
                let mut tail = Tail {
                    bytes: std::mem::take(&mut known.tail),
                    len: known.len,
                };
                tail.push(record);
                Known::File(Fingerprint::of(&metadata, tail.into_bytes()))
            }
            (Known::Missing, Ok(metadata)) if metadata.len() == added => {
                let mut tail = Tail::default();
                tail.push(record);
                Known::File(Fingerprint::of(&metadata, tail.into_bytes()))
            }
            _ => Known::Unsure,
        };
        drop(file);
        if created {
            sync_directory_of(&self.path);
        }
        Ok(())
    }

    /// The lines the file holds from where the last append began, when that append failed: all of
    /// its record (the write went through, the sync did not), a part of it, or nothing. Only the
    /// file's end is read, whatever its length. Told once.
    pub(crate) fn read_failed_append(&mut self, consume: &mut dyn FnMut(&str)) -> io::Result<()> {
        let Some(from) = self.failed_from.take() else {
            return Ok(());
        };
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(from))?;
        each_line(BufReader::new(file), consume)
    }

    /// Removes the file ([delete_durably]).
    pub(crate) fn delete(&mut self) -> io::Result<()> {
        self.known = Known::Unsure;
        delete_durably(&self.path)?;
        self.known = Known::Missing;
        Ok(())
    }
}

impl FileHistoryStore {
    /// The log at [path] (normally `<data dir>/listening_history.log`).
    pub fn new(path: impl Into<PathBuf>) -> Self {
        FileHistoryStore {
            file: TrackedFile::new(path),
        }
    }

    /// The log inside [directory] under the phone's name.
    pub fn in_directory(directory: &Path) -> Self {
        Self::new(directory.join(names::LISTENING_HISTORY))
    }

    pub fn path(&self) -> &Path {
        self.file.path()
    }

    /// Writes [lines] as the whole log; with [checked], only while the log is unchanged.
    fn rewrite(
        &mut self,
        lines: &mut dyn Iterator<Item = String>,
        checked: bool,
    ) -> io::Result<bool> {
        self.file.rewrite(checked, |writer| {
            for line in lines {
                writer.write_all(line.as_bytes())?;
                writer.write_all(b"\n")?;
            }
            Ok(())
        })
    }
}

impl HistoryStore for FileHistoryStore {
    fn append(&mut self, line: &str) -> io::Result<()> {
        // A torn tail is ended first, so the new listen is not glued to the fragment.
        let separator = if ends_inside_a_line(self.file.path())? {
            "\n"
        } else {
            ""
        };
        self.file.append(format!("{separator}{line}\n").as_bytes())
    }

    fn read_failed_append(&mut self, consume: &mut dyn FnMut(&str)) -> io::Result<()> {
        self.file.read_failed_append(consume)
    }

    fn read_each(&mut self, consume: &mut dyn FnMut(&str)) -> io::Result<()> {
        self.file.read_each(consume)
    }

    fn replace_all(&mut self, lines: &mut dyn Iterator<Item = String>) -> io::Result<()> {
        self.rewrite(lines, false).map(|_| ())
    }

    fn replace_all_if_unchanged(
        &mut self,
        lines: &mut dyn Iterator<Item = String>,
    ) -> io::Result<bool> {
        self.rewrite(lines, true)
    }

    fn clear(&mut self) -> io::Result<()> {
        self.file.delete()
    }
}

/// What a [LinesStore] can tell of its lines since it last read or wrote them
/// ([LinesStore::since_read]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SinceRead {
    /// The store holds what this handle last read or wrote.
    Unchanged,
    /// Another writer was at it (or nothing was read yet): read it again before a change.
    Changed,
    /// The store cannot tell.
    Unknown,
}

/// Whole-list storage, small enough that rewriting beats appending: the shape of the Kotlin
/// `FavoritesStore`, `FavoriteTimeStore`, `RecentSearchStore`, `SmartExclusionStore`,
/// `SmartPressStore` and `ForYouImpressionStore`. Called only under the owner's lock.
///
/// A list kept in memory between calls must not be written back over what someone else wrote
/// since it was read (a backup restore, a sync tool, another copy of the program on a folder whose
/// lock the system cannot keep). So every change asks [since_read](LinesStore::since_read) first
/// and starts from the store read again when it changed, and writes with
/// [write_if_unchanged](LinesStore::write_if_unchanged), which refuses when another writer came in
/// between; the change is then made again on what the store holds.
pub trait LinesStore: Send {
    fn read(&mut self) -> io::Result<Vec<String>>;

    fn write(&mut self, lines: &[String]) -> io::Result<()>;

    /// Adds [lines] after the existing ones. The default rewrites the whole list, which only a
    /// small or in-memory store may do; the file store appends in place.
    fn append(&mut self, lines: &[String]) -> io::Result<()> {
        let mut all = self.read()?;
        all.extend_from_slice(lines);
        self.write(&all)
    }

    /// Whether the lines are still what this handle last read or wrote. The default cannot tell.
    fn since_read(&mut self) -> io::Result<SinceRead> {
        Ok(SinceRead::Unknown)
    }

    /// [write](LinesStore::write), only while the lines are what this handle last read or wrote;
    /// false, with nothing written, when another writer changed them meanwhile. The default writes.
    fn write_if_unchanged(&mut self, lines: &[String]) -> io::Result<bool> {
        self.write(lines).map(|()| true)
    }
}

/// How many times a change is made again on lines another writer changed under it before it
/// gives up (each time means another writer rewrote the file within the few milliseconds between
/// a read and a rename).
pub const CHANGE_ATTEMPTS: usize = 4;

/// The error of a change given up after [CHANGE_ATTEMPTS] tries.
pub fn changed_meanwhile() -> io::Error {
    io::Error::new(
        io::ErrorKind::Interrupted,
        "the file kept being changed by another writer; this change was not saved",
    )
}

/// A small whole-file list rewritten at once: favourites, favourite times, SMART exclusions and
/// presses, For You impressions. Written as the lines joined by `\n` with no final line feed.
///
/// It knows the file as it last read, appended to or wrote it ([TrackedFile]):
/// [since_read](LinesStore::since_read) costs one open and `stat` and a read of the file's last
/// few kilobytes, and [write_if_unchanged](LinesStore::write_if_unchanged) checks again just
/// before its rename.
#[derive(Clone, Debug)]
pub struct LinesFile {
    file: TrackedFile,
}

impl LinesFile {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        LinesFile {
            file: TrackedFile::new(path),
        }
    }

    pub fn path(&self) -> &Path {
        self.file.path()
    }

    fn rewrite(&mut self, lines: &[String], checked: bool) -> io::Result<bool> {
        self.file.rewrite(checked, |writer| {
            writer.write_all(lines.join("\n").as_bytes())
        })
    }
}

impl LinesStore for LinesFile {
    fn read(&mut self) -> io::Result<Vec<String>> {
        let mut lines = Vec::new();
        self.file
            .read_each(&mut |line| lines.push(line.to_owned()))?;
        Ok(lines)
    }

    fn write(&mut self, lines: &[String]) -> io::Result<()> {
        self.rewrite(lines, false).map(|_| ())
    }

    /// Appends [lines] each on a line of its own (`FileForYouImpressionStore.append`): the rewrite
    /// leaves no final line feed, and neither may a torn append, so a separator comes first then.
    fn append(&mut self, lines: &[String]) -> io::Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        let separator = if ends_inside_a_line(self.file.path())? {
            "\n"
        } else {
            ""
        };
        self.file
            .append(format!("{separator}{}\n", lines.join("\n")).as_bytes())
    }

    fn since_read(&mut self) -> io::Result<SinceRead> {
        Ok(if self.file.unchanged()? {
            SinceRead::Unchanged
        } else {
            SinceRead::Changed
        })
    }

    fn write_if_unchanged(&mut self, lines: &[String]) -> io::Result<bool> {
        self.rewrite(lines, true)
    }
}

/// A [LinesStore] in memory, shared through its `Arc` so a test can look at what was written.
#[derive(Clone, Debug, Default)]
pub struct MemoryLinesStore {
    pub lines: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl MemoryLinesStore {
    pub fn new(lines: Vec<String>) -> Self {
        MemoryLinesStore {
            lines: std::sync::Arc::new(std::sync::Mutex::new(lines)),
        }
    }

    pub fn snapshot(&self) -> Vec<String> {
        self.lines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl LinesStore for MemoryLinesStore {
    fn read(&mut self) -> io::Result<Vec<String>> {
        Ok(self.snapshot())
    }

    fn write(&mut self, lines: &[String]) -> io::Result<()> {
        *self
            .lines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = lines.to_vec();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ListenEvent, ListeningHistory, TrackId};

    fn listen(id: &str, at: i64) -> ListenEvent {
        ListenEvent::new(id, at, 60_000, Some(200_000), false, false)
    }

    fn ids(history: &ListeningHistory<FileHistoryStore>) -> Vec<String> {
        let events = history.all_events().unwrap();
        events
            .iter()
            .map(|e| e.track_id.as_str().to_owned())
            .collect()
    }

    /// Each listen whose line was written but not synced is in memory as it is in the file, once,
    /// after a torn line as well, and a rewrite later keeps each once.
    #[test]
    fn a_listen_written_but_not_synced_is_in_memory_as_in_the_file() {
        let dir = std::env::temp_dir().join(format!("lj-history-unsynced-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(names::LISTENING_HISTORY);
        fs::write(&path, format!("{}\nv5|torn", listen("a", 1).serialize())).unwrap();
        let history = ListeningHistory::new(FileHistoryStore::new(&path));
        assert_eq!(ids(&history), ["a"]);

        history.with_store(|store| store.file.sync_fails = true);
        assert!(history.record(listen("b", 2)).is_err());
        assert!(history.record(listen("c", 3)).is_err());
        assert_eq!(ids(&history), ["a", "b", "c"]);
        history.with_store(|store| store.file.sync_fails = false);
        history.record(listen("d", 4)).unwrap();
        assert_eq!(ids(&history), ["a", "b", "c", "d"]);
        let read = ListeningHistory::new(FileHistoryStore::new(&path));
        assert_eq!(ids(&read), ["a", "b", "c", "d"]);

        let moved = history.move_listens(&[TrackId::new("b")].into(), &TrackId::new("a"));
        assert_eq!(moved.unwrap(), 1);
        assert_eq!(ids(&history), ["a", "a", "c", "d"]);
        let read = ListeningHistory::new(FileHistoryStore::new(&path));
        assert_eq!(ids(&read), ["a", "a", "c", "d"]);
        let _ = fs::remove_dir_all(&dir);
    }
}
