// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TagIo.kt (RandomAccessSource, ByteArraySource)

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io;
use std::path::Path;

/// Random read access to a file. The codecs read only through this and never read a whole file
/// into memory.
pub trait RandomAccessSource {
    /// Bytes in the file.
    fn len(&self) -> u64;

    /// True when the file is empty.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Fills `buf` with the bytes at `offset`. The caller has checked that the range lies inside
    /// [`len`](Self::len); a short read or a failure is an error.
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()>;
}

/// A file read by position.
pub struct FileSource {
    file: File,
    len: u64,
}

impl FileSource {
    pub fn open(path: &Path) -> io::Result<FileSource> {
        FileSource::new(File::open(path)?)
    }

    pub fn new(file: File) -> io::Result<FileSource> {
        let len = file.metadata()?.len();
        Ok(FileSource { file, len })
    }
}

impl RandomAccessSource for FileSource {
    fn len(&self) -> u64 {
        self.len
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
            let rest = buf.get_mut(done..).unwrap_or_default();
            let at = offset
                .checked_add(done as u64)
                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
            let n = self.file.seek_read(rest, at)?;
            if n == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
            }
            done += n;
        }
        Ok(())
    }
}

/// Bytes in memory, for tests and small files.
pub struct ByteArraySource<'a> {
    bytes: &'a [u8],
}

impl<'a> ByteArraySource<'a> {
    pub fn new(bytes: &'a [u8]) -> ByteArraySource<'a> {
        ByteArraySource { bytes }
    }
}

impl RandomAccessSource for ByteArraySource<'_> {
    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let start =
            usize::try_from(offset).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        let end = start
            .checked_add(buf.len())
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let part = self
            .bytes
            .get(start..end)
            .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?;
        buf.copy_from_slice(part);
        Ok(())
    }
}

impl RandomAccessSource for [u8] {
    fn len(&self) -> u64 {
        <[u8]>::len(self) as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        ByteArraySource::new(self).read_at(offset, buf)
    }
}

/// The reads the ported code makes, shaped as Kotlin's `RandomAccessSource`: `read` gives exactly
/// `count` bytes at `offset`, or `None` when the range is negative or runs past the end.
pub trait Source {
    fn length(&self) -> i64;
    fn read(&self, offset: i64, count: i64) -> Option<Vec<u8>>;
}

/// A [`RandomAccessSource`] seen as a Kotlin source. Kotlin lets an I/O error unwind the whole
/// read; here the first error is kept, the read in progress sees `None`, and the public entry
/// points report the error instead of the result.
pub struct Reader<'a> {
    inner: &'a dyn RandomAccessSource,
    error: RefCell<Option<io::Error>>,
    failed: Cell<bool>,
}

impl<'a> Reader<'a> {
    pub fn new(inner: &'a dyn RandomAccessSource) -> Reader<'a> {
        Reader {
            inner,
            error: RefCell::new(None),
            failed: Cell::new(false),
        }
    }

    pub fn failed(&self) -> bool {
        self.failed.get()
    }

    /// The first I/O error met, if any.
    pub fn take_error(&self) -> Option<io::Error> {
        self.error.borrow_mut().take()
    }

    /// `value` unless a read failed on the way to it.
    pub fn finish<T>(&self, value: T) -> io::Result<T> {
        match self.take_error() {
            Some(e) => Err(e),
            None if self.failed() => Err(io::Error::other("read failed")),
            None => Ok(value),
        }
    }
}

impl Source for Reader<'_> {
    fn length(&self) -> i64 {
        i64::try_from(self.inner.len()).unwrap_or(i64::MAX)
    }

    fn read(&self, offset: i64, count: i64) -> Option<Vec<u8>> {
        if self.failed.get() {
            return None;
        }
        let length = self.length();
        if offset < 0 || offset > length || count < 0 || count > length - offset {
            return None;
        }
        let mut buf = vec![0u8; usize::try_from(count).ok()?];
        match self.inner.read_at(offset as u64, &mut buf) {
            Ok(()) => Some(buf),
            Err(e) => {
                self.failed.set(true);
                *self.error.borrow_mut() = Some(e);
                None
            }
        }
    }
}

/// Kotlin's `ByteArraySource`, for code and tests that hold the bytes.
pub struct Bytes<'a>(pub &'a [u8]);

impl Source for Bytes<'_> {
    fn length(&self) -> i64 {
        self.0.len() as i64
    }

    fn read(&self, offset: i64, count: i64) -> Option<Vec<u8>> {
        let size = self.0.len() as i64;
        if offset < 0 || offset > size || count < 0 || count > size - offset {
            return None;
        }
        self.0
            .get(offset as usize..(offset + count) as usize)
            .map(<[u8]>::to_vec)
    }
}

/// Kotlin's `ByteArraySink` reduced to what the read path uses.
#[derive(Default)]
pub struct ByteArraySink {
    buffer: Vec<u8>,
}

impl ByteArraySink {
    pub fn write(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    pub fn size(&self) -> usize {
        self.buffer.len()
    }

    pub fn to_byte_array(&self) -> Vec<u8> {
        self.buffer.clone()
    }

    pub fn reset(&mut self) {
        self.buffer.clear();
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.buffer
    }
}
