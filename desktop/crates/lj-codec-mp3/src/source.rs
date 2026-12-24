// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A buffered window over any `Read + Seek`. The frame walker asks for "the bytes at offset X"
//! (a header, a whole frame, the next header after it) and the window slides forward through
//! the file without holding more than a chunk or a frame in memory.

use std::io::{self, Read, Seek, SeekFrom};

/// Bytes read per refill when less is asked for.
const CHUNK: usize = 64 * 1024;

pub(crate) struct Source<R> {
    inner: R,
    buf: Vec<u8>,
    /// File offset of `buf[0]`.
    base: u64,
    /// Valid bytes in `buf`.
    filled: usize,
    /// Where the inner reader's cursor is.
    inner_pos: u64,
    len: u64,
}

impl<R: Read + Seek> Source<R> {
    pub(crate) fn new(mut inner: R) -> io::Result<Self> {
        let len = inner.seek(SeekFrom::End(0))?;
        inner.seek(SeekFrom::Start(0))?;
        Ok(Source {
            inner,
            buf: Vec::new(),
            base: 0,
            filled: 0,
            inner_pos: 0,
            len,
        })
    }

    pub(crate) fn len(&self) -> u64 {
        self.len
    }

    /// Up to `n` bytes starting at file offset `pos`; fewer only where the file ends.
    pub(crate) fn window(&mut self, pos: u64, n: usize) -> io::Result<&[u8]> {
        let pos = pos.min(self.len);
        let want_end = pos.saturating_add(n as u64).min(self.len);
        let have_end = self.base + self.filled as u64;
        if pos < self.base || want_end > have_end {
            self.load(pos, (want_end - pos) as usize)?;
        }
        let start = (pos - self.base) as usize;
        let end = (want_end - self.base) as usize;
        Ok(self.buf.get(start..end.min(self.filled)).unwrap_or(&[]))
    }

    /// Every byte in memory from file offset `pos` on: at least `n`, fewer only where the file
    /// ends. For searches, which take what is there instead of asking for a fixed length anew
    /// at every step.
    pub(crate) fn resident(&mut self, pos: u64, n: usize) -> io::Result<&[u8]> {
        self.window(pos, n)?;
        let start = pos.min(self.len).saturating_sub(self.base) as usize;
        Ok(self.buf.get(start..self.filled).unwrap_or(&[]))
    }

    /// Makes `[pos, pos + n)` resident, keeping already buffered bytes after `pos`.
    fn load(&mut self, pos: u64, n: usize) -> io::Result<()> {
        let have_end = self.base + self.filled as u64;
        let target = n.max(CHUNK);
        if pos >= self.base && pos <= have_end {
            // Keep the overlap: move it to the front.
            let keep_from = (pos - self.base) as usize;
            self.buf.copy_within(keep_from..self.filled, 0);
            self.filled -= keep_from;
            self.base = pos;
        } else {
            self.base = pos;
            self.filled = 0;
        }
        if self.buf.len() < target {
            self.buf.resize(target, 0);
        }
        let read_from = self.base + self.filled as u64;
        if self.inner_pos != read_from {
            self.inner.seek(SeekFrom::Start(read_from))?;
            self.inner_pos = read_from;
        }
        let limit = (self.len - self.base).min(target as u64) as usize;
        while self.filled < limit {
            let Some(space) = self.buf.get_mut(self.filled..limit) else {
                break;
            };
            match self.inner.read(space) {
                Ok(0) => {
                    // The file is shorter than it said: believe what we can read.
                    self.len = self.base + self.filled as u64;
                    break;
                }
                Ok(k) => {
                    let k = k.min(space.len());
                    self.filled += k;
                    self.inner_pos += k as u64;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        // Do not keep a large buffer around after one big request.
        if self.buf.len() > 4 * CHUNK && self.filled <= CHUNK {
            self.buf.truncate(CHUNK.max(self.filled));
            self.buf.shrink_to_fit();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn windows_slide_and_seek() {
        let data: Vec<u8> = (0..300_000u32).map(|i| (i * 7) as u8).collect();
        let mut s = Source::new(Cursor::new(data.clone())).unwrap();
        assert_eq!(s.len(), 300_000);
        assert_eq!(s.window(0, 4).unwrap(), &data[0..4]);
        assert_eq!(s.window(65_530, 100).unwrap(), &data[65_530..65_630]);
        assert_eq!(s.window(10, 3).unwrap(), &data[10..13]);
        assert_eq!(s.window(200_000, 150_000).unwrap(), &data[200_000..]);
        assert_eq!(s.window(299_999, 10).unwrap(), &data[299_999..]);
        assert!(s.window(400_000, 10).unwrap().is_empty());
        assert_eq!(s.window(1, 200_000).unwrap(), &data[1..200_001]);
    }
}
