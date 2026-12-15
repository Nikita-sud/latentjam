// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The files on disk, with the phone's crash safety (port of `AtomicFile.android.kt` and the file
//! stores of `History.android.kt`).
//!
//! * A rewrite goes to a sibling `.<name>.tmp`, is flushed and synced, then renamed over the live
//!   file, and the directory is synced; the temporary is deleted whatever happens. A crash leaves
//!   either the old file or the new one, never a mix.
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

fn temporary_of(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!(".{name}.tmp"))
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
            let _ = directory.sync_all();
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
    create_parent(path)?;
    let temporary = temporary_of(path);
    let result = (|| {
        let file = File::create(&temporary)?;
        let mut writer = BufWriter::new(file);
        write(&mut writer)?;
        writer.flush()?;
        let file = writer.into_inner().map_err(|e| e.into_error())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)?;
        sync_directory_of(path);
        Ok(())
    })();
    if temporary.exists() {
        let _ = fs::remove_file(&temporary);
    }
    result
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
    file.sync_all()?;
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
    let mut reader = BufReader::with_capacity(64 * 1024, file);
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
#[derive(Clone, Debug)]
pub struct FileHistoryStore {
    path: PathBuf,
}

impl FileHistoryStore {
    /// The log at [path] (normally `<data dir>/listening_history.log`).
    pub fn new(path: impl Into<PathBuf>) -> Self {
        FileHistoryStore { path: path.into() }
    }

    /// The log inside [directory] under the phone's name.
    pub fn in_directory(directory: &Path) -> Self {
        Self::new(directory.join(names::LISTENING_HISTORY))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl HistoryStore for FileHistoryStore {
    fn append(&mut self, line: &str) -> io::Result<()> {
        // A torn tail is ended first, so the new listen is not glued to the fragment.
        let separator = if ends_inside_a_line(&self.path)? {
            "\n"
        } else {
            ""
        };
        durable_append(&self.path, &format!("{separator}{line}\n"))
    }

    fn read_each(&mut self, consume: &mut dyn FnMut(&str)) -> io::Result<()> {
        for_each_line(&self.path, consume)
    }

    fn replace_all(&mut self, lines: &mut dyn Iterator<Item = String>) -> io::Result<()> {
        atomic_replace(&self.path, |writer| {
            for line in lines {
                writer.write_all(line.as_bytes())?;
                writer.write_all(b"\n")?;
            }
            Ok(())
        })
    }

    fn clear(&mut self) -> io::Result<()> {
        delete_durably(&self.path)
    }
}

/// Whole-list storage, small enough that rewriting beats appending: the shape of the Kotlin
/// `FavoritesStore`, `FavoriteTimeStore`, `RecentSearchStore`, `SmartExclusionStore`,
/// `SmartPressStore` and `ForYouImpressionStore`. Called only under the owner's lock.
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
}

/// A small whole-file list rewritten at once: favourites, favourite times, SMART exclusions and
/// presses, For You impressions. Written as the lines joined by `\n` with no final line feed.
#[derive(Clone, Debug)]
pub struct LinesFile {
    path: PathBuf,
}

impl LinesFile {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        LinesFile { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl LinesStore for LinesFile {
    fn read(&mut self) -> io::Result<Vec<String>> {
        read_lines(&self.path)
    }

    fn write(&mut self, lines: &[String]) -> io::Result<()> {
        atomic_replace_text(&self.path, &lines.join("\n"))
    }

    /// Appends [lines] each on a line of its own (`FileForYouImpressionStore.append`): the rewrite
    /// leaves no final line feed, and neither may a torn append, so a separator comes first then.
    fn append(&mut self, lines: &[String]) -> io::Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        let separator = if ends_inside_a_line(&self.path)? {
            "\n"
        } else {
            ""
        };
        durable_append(&self.path, &format!("{separator}{}\n", lines.join("\n")))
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
