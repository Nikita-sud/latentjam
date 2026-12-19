// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: write/WriteFiles.kt (TargetFile, RecoveryDirectory, AtomicReplacer,
// StorageFullException, FileOps, AppendingSink)
//
// Kotlin's `StorageFullException` is an `io::Error` of kind `StorageFull` (or `QuotaExceeded`,
// which std gives for EDQUOT); see [`is_storage_full`]. Kotlin's `AutoCloseable.close` is `Drop`.

use std::io;

use crate::checksums::Crc32;
use crate::tag_io::RandomAccessSource;
use crate::write_plan::{self, COPY_CHUNK};

/// A file the durable writer changes: the track being edited, or a file in the recovery store.
///
/// Implementations do not buffer: [`TargetFile::write_at`] hands bytes to the OS, and
/// [`TargetFile::force`] returns only once every earlier write and length change is on storage
/// (`fsync`, `F_FULLFSYNC` on Apple platforms). [`RandomAccessSource::len`] is the current length.
pub trait TargetFile: RandomAccessSource {
    /// Writes `bytes` at `offset`, extending the file when past its end.
    fn write_at(&self, offset: u64, bytes: &[u8]) -> io::Result<()>;

    /// Truncates, or extends with zeros, to exactly `length` bytes.
    fn set_len(&self, length: u64) -> io::Result<()>;

    fn force(&self) -> io::Result<()>;
}

/// App-private storage for the journal and the bytes a recovery needs. Never a cache directory.
pub trait RecoveryDirectory {
    /// A new, empty file named `name`, replacing any existing one.
    fn create(&self, name: &str) -> io::Result<Box<dyn TargetFile>>;

    /// The file named `name`, or `None` when there is none.
    fn open(&self, name: &str) -> io::Result<Option<Box<dyn TargetFile>>>;

    /// Deletes `name` if it is there. An error when it is still there afterwards.
    fn delete(&self, name: &str) -> io::Result<()>;

    /// Every file in the store. An error when the store cannot be listed; empty only when there
    /// truly is nothing (or no store yet).
    fn names(&self) -> io::Result<Vec<String>>;

    /// Makes every create and delete so far durable (an fsync of the directory itself).
    fn sync(&self) -> io::Result<()>;

    /// Free bytes on the store's volume; `i64::MAX` when unknown.
    fn free_bytes(&self) -> i64;
}

/// Replaces a track file with a staged one in one atomic step, where the track and the store share
/// a volume and a rename cannot leave a half-written file behind.
pub trait AtomicReplacer {
    /// Moves store file `staged_name` over the track `key`, durably, and opens the result. An
    /// error, with the track and the staged file as they were, when [`AtomicReplacer::way`] would
    /// not now answer [`ReplaceWay::Rename`].
    fn replace(&self, key: &str, staged_name: &str) -> io::Result<Box<dyn TargetFile>>;

    /// How a rewrite of `key` can be put in its place without changing what the track's path is,
    /// asked before the rewrite is staged. An error refuses the save before anything is written.
    /// Not a Kotlin port (the phones' tracks are never links); the default is the rename.
    fn way(&self, _key: &str) -> io::Result<ReplaceWay> {
        Ok(ReplaceWay::Rename)
    }
}

/// The answer of [`AtomicReplacer::way`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplaceWay {
    /// [`AtomicReplacer::replace`] can rename the staged file over the track.
    Rename,
    /// A rename would split the track from another of its names, or cannot reach its file's
    /// volume: the writer copies over the file itself, from a verified backup, as without a
    /// replacer.
    CopyOver,
}

/// Kotlin's `StorageFullException`: a write ran out of space.
pub fn storage_full(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::StorageFull, message.to_string())
}

pub fn is_storage_full(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    )
}

/// Kotlin's `RandomAccessSource.read`: `Ok(None)` for a range outside the file, an error for an
/// I/O failure.
pub fn read(
    source: &dyn RandomAccessSource,
    offset: i64,
    count: i64,
) -> io::Result<Option<Vec<u8>>> {
    let length = i64::try_from(source.len()).unwrap_or(i64::MAX);
    if offset < 0 || count < 0 || offset > length || count > length - offset {
        return Ok(None);
    }
    let Ok(size) = usize::try_from(count) else {
        return Ok(None);
    };
    let mut buf = vec![0u8; size];
    source.read_at(offset as u64, &mut buf)?;
    Ok(Some(buf))
}

/// The current length as Kotlin's `Long`.
pub(crate) fn length(source: &dyn RandomAccessSource) -> i64 {
    i64::try_from(source.len()).unwrap_or(i64::MAX)
}

pub struct FileOps;

impl FileOps {
    pub fn crc(source: &dyn RandomAccessSource) -> io::Result<Option<i64>> {
        let mut crc = Crc32::new();
        let mut position = 0i64;
        while position < length(source) {
            let count = i64::from(COPY_CHUNK).min(length(source) - position);
            match read(source, position, count)? {
                Some(chunk) => crc.update(&chunk),
                None => return Ok(None),
            }
            position += count;
        }
        Ok(Some(crc.value()))
    }

    pub fn read_all(source: &dyn RandomAccessSource) -> io::Result<Option<Vec<u8>>> {
        if length(source) > i64::from(i32::MAX) {
            return Ok(None);
        }
        read(source, 0, length(source))
    }

    /// Writes all of `from` over `to` from offset 0 and sets the length; the CRC of what was written.
    pub fn copy_over(from: &dyn RandomAccessSource, to: &dyn TargetFile) -> io::Result<i64> {
        let mut crc = Crc32::new();
        let mut position = 0i64;
        let total = length(from);
        while position < total {
            let count = i64::from(COPY_CHUNK).min(total - position);
            let chunk = read(from, position, count)?
                .ok_or_else(|| io::Error::other(format!("short read at {position}")))?;
            to.write_at(position as u64, &chunk)?;
            crc.update(&chunk);
            position += count;
        }
        to.set_len(total as u64)?;
        Ok(crc.value())
    }
}

/// A sink that appends to a [`TargetFile`] and keeps the CRC of what it wrote.
pub struct AppendingSink<'a> {
    file: &'a dyn TargetFile,
    position: i64,
    crc: Crc32,
}

impl<'a> AppendingSink<'a> {
    pub fn new(file: &'a dyn TargetFile) -> AppendingSink<'a> {
        AppendingSink {
            file,
            position: 0,
            crc: Crc32::new(),
        }
    }

    pub fn position(&self) -> i64 {
        self.position
    }

    pub fn crc_value(&self) -> i64 {
        self.crc.value()
    }
}

impl write_plan::ByteSink for AppendingSink<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.file.write_at(self.position as u64, bytes)?;
        self.crc.update(bytes);
        self.position += bytes.len() as i64;
        Ok(())
    }
}
