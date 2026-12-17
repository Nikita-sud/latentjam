// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A buffered window over any `Read + Seek`: element headers are a few bytes each, and reading
//! them one system call at a time would make walking a cluster's blocks slow.

use std::io::{self, ErrorKind, Read, Seek, SeekFrom};

/// Bytes read per refill when less is asked for.
const CHUNK: usize = 64 * 1024;

pub(crate) struct Src<R> {
    inner: R,
    len: u64,
    buf: Vec<u8>,
    /// File offset of `buf[0]`.
    base: u64,
    /// Valid bytes in `buf`.
    filled: usize,
    /// Where `inner` is, when known.
    inner_at: Option<u64>,
}

impl<R: Read + Seek> Src<R> {
    pub(crate) fn new(mut inner: R) -> io::Result<Self> {
        let len = inner.seek(SeekFrom::End(0))?;
        Ok(Src {
            inner,
            len,
            buf: Vec::new(),
            base: 0,
            filled: 0,
            inner_at: None,
        })
    }

    pub(crate) fn len(&self) -> u64 {
        self.len
    }

    pub(crate) fn into_inner(self) -> R {
        self.inner
    }

    /// Up to `n` bytes at `pos` (fewer only at the end of the file).
    pub(crate) fn peek(&mut self, pos: u64, n: usize) -> io::Result<&[u8]> {
        let n = n.min(usize::try_from(self.len.saturating_sub(pos)).unwrap_or(usize::MAX));
        let have = pos >= self.base && pos + n as u64 <= self.base + self.filled as u64;
        if !have {
            self.fill(pos, n)?;
        }
        let a = usize::try_from(pos - self.base).unwrap_or(usize::MAX);
        let b = a.saturating_add(n).min(self.filled);
        Ok(self.buf.get(a.min(b)..b).unwrap_or(&[]))
    }

    fn fill(&mut self, pos: u64, n: usize) -> io::Result<()> {
        let want = n.max(CHUNK);
        let want = want.min(usize::try_from(self.len.saturating_sub(pos)).unwrap_or(usize::MAX));
        if self.buf.len() < want {
            self.buf.resize(want, 0);
        }
        if self.inner_at != Some(pos) {
            self.inner.seek(SeekFrom::Start(pos))?;
        }
        self.inner_at = None;
        self.base = pos;
        self.filled = 0;
        while self.filled < want {
            match self.inner.read(&mut self.buf[self.filled..want]) {
                Ok(0) => break,
                Ok(k) => self.filled += k,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        self.inner_at = Some(pos + self.filled as u64);
        // A buffer grown for one large read is not kept.
        if self.buf.len() > 4 * CHUNK && want <= CHUNK {
            self.buf.truncate(CHUNK);
            self.buf.shrink_to(CHUNK);
        }
        Ok(())
    }

    /// Reads exactly `out.len()` bytes at `pos`; `UnexpectedEof` when the file is shorter.
    pub(crate) fn read_at(&mut self, pos: u64, out: &mut [u8]) -> io::Result<()> {
        if out.len() <= CHUNK {
            let got = self.peek(pos, out.len())?;
            if got.len() < out.len() {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            out.copy_from_slice(got);
            return Ok(());
        }
        // Large reads go straight to the reader, not through the buffer.
        if pos.saturating_add(out.len() as u64) > self.len {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        self.inner.seek(SeekFrom::Start(pos))?;
        self.inner_at = None;
        self.inner.read_exact(out)?;
        self.inner_at = Some(pos + out.len() as u64);
        Ok(())
    }
}
