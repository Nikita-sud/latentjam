// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A buffered byte source over any `Read + Seek`. Decoders look ahead into a window of the file
//! (a whole FLAC frame, an Ogg page) without reading the file into memory.

use std::io::{self, Read, Seek, SeekFrom};

/// Bytes read from the file per refill when the caller asks for less.
pub(crate) const CHUNK: usize = 64 * 1024;

pub(crate) struct Source<R> {
    inner: R,
    buf: Vec<u8>,
    /// Cursor inside `buf`.
    start: usize,
    /// End of the valid bytes in `buf`.
    end: usize,
    /// File offset of `buf[0]`.
    base: u64,
    /// The inner reader returned 0 at `base + end`.
    eof: bool,
    len: u64,
}

impl<R: Read + Seek> Source<R> {
    pub(crate) fn new(mut inner: R) -> io::Result<Self> {
        let len = inner.seek(SeekFrom::End(0))?;
        inner.seek(SeekFrom::Start(0))?;
        Ok(Source {
            inner,
            buf: Vec::new(),
            start: 0,
            end: 0,
            base: 0,
            eof: false,
            len,
        })
    }

    /// Length of the whole file.
    pub(crate) fn len(&self) -> u64 {
        self.len
    }

    /// File offset of the cursor.
    pub(crate) fn pos(&self) -> u64 {
        self.base + self.start as u64
    }

    /// Bytes buffered after the cursor.
    pub(crate) fn avail(&self) -> usize {
        self.end - self.start
    }

    /// The buffered bytes after the cursor.
    pub(crate) fn bytes(&self) -> &[u8] {
        self.buf.get(self.start..self.end).unwrap_or(&[])
    }

    /// Makes at least `want` bytes available after the cursor unless the file ends first, and
    /// returns how many are available.
    pub(crate) fn fill(&mut self, want: usize) -> io::Result<usize> {
        if self.avail() >= want || self.eof {
            return Ok(self.avail());
        }
        // Move what is left to the front so the buffer does not grow with the file.
        if self.start > 0 {
            self.buf.copy_within(self.start..self.end, 0);
            self.base += self.start as u64;
            self.end -= self.start;
            self.start = 0;
        }
        let target = want.max(CHUNK);
        if self.buf.len() < target {
            self.buf.resize(target, 0);
        }
        while self.end < want {
            let Some(space) = self.buf.get_mut(self.end..) else {
                break;
            };
            if space.is_empty() {
                break;
            }
            match self.inner.read(space) {
                Ok(0) => {
                    self.eof = true;
                    break;
                }
                Ok(n) => self.end += n.min(space.len()),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(self.avail())
    }

    /// Moves the cursor forward by `n` buffered bytes (at most what is buffered).
    pub(crate) fn consume(&mut self, n: usize) {
        self.start += n.min(self.avail());
    }

    /// Moves the cursor to an absolute file offset.
    pub(crate) fn seek_to(&mut self, pos: u64) -> io::Result<()> {
        if pos >= self.base && pos <= self.base + self.end as u64 {
            self.start = (pos - self.base) as usize;
            return Ok(());
        }
        let pos = pos.min(self.len);
        self.inner.seek(SeekFrom::Start(pos))?;
        self.base = pos;
        self.start = 0;
        self.end = 0;
        self.eof = false;
        Ok(())
    }

    /// Skips `n` bytes, seeking when they are not buffered.
    pub(crate) fn skip(&mut self, n: u64) -> io::Result<()> {
        let target = self.pos().saturating_add(n);
        self.seek_to(target)
    }

    /// Reads exactly `N` bytes or fails with `UnexpectedEof`.
    pub(crate) fn read_array<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        self.fill(N)?;
        let mut out = [0u8; N];
        match self.bytes().get(..N) {
            Some(b) => out.copy_from_slice(b),
            None => return Err(io::ErrorKind::UnexpectedEof.into()),
        }
        self.consume(N);
        Ok(out)
    }

    /// Reads up to `out.len()` bytes; returns how many were read (fewer only at the end).
    pub(crate) fn read_into(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let mut done = 0;
        while done < out.len() {
            let want = (out.len() - done).min(CHUNK);
            let got = self.fill(want)?;
            if got == 0 {
                break;
            }
            let n = got.min(out.len() - done);
            if let (Some(dst), Some(src)) = (out.get_mut(done..done + n), self.bytes().get(..n)) {
                dst.copy_from_slice(src);
            }
            self.consume(n);
            done += n;
        }
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn fill_consume_seek() {
        let data: Vec<u8> = (0..200_000u32).map(|i| i as u8).collect();
        let mut s = Source::new(Cursor::new(data.clone())).unwrap();
        assert_eq!(s.len(), 200_000);
        assert!(s.fill(10).unwrap() >= 10);
        assert_eq!(&s.bytes()[..3], &[0, 1, 2]);
        s.consume(5);
        assert_eq!(s.pos(), 5);
        assert!(s.fill(100_000).unwrap() >= 100_000);
        assert_eq!(s.bytes()[0], 5);
        s.seek_to(150_000).unwrap();
        assert_eq!(s.read_array::<2>().unwrap(), [data[150_000], data[150_001]]);
        s.seek_to(199_999).unwrap();
        assert_eq!(s.fill(10).unwrap(), 1);
        assert!(s.read_array::<2>().is_err());
        s.seek_to(10).unwrap();
        let mut out = vec![0u8; 150_000];
        assert_eq!(s.read_into(&mut out).unwrap(), 150_000);
        assert_eq!(&out[..], &data[10..150_010]);
    }
}
