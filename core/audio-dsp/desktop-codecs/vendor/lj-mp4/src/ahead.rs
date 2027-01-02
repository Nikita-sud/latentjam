// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Packets read in order come from one larger read, not from a system call each.

use std::io::{ErrorKind, Read, Result, Seek, SeekFrom};

/// What is read at a time while packets follow each other.
const AHEAD: usize = 32 << 10;
/// Bytes read one after another before reads go ahead: the few packets a seek takes to warm up
/// cost what they are.
const RUN: usize = 16 << 10;

/// A source read at given places. Once [`RUN`] bytes were read one after another, reads take
/// [`AHEAD`] bytes from the source and serve the next ones from memory; before that, and after a
/// jump, each takes only what it asks for.
pub struct ReadAhead<R> {
    src: R,
    /// Where the source stands, when that is known.
    at: Option<u64>,
    /// The end of the last read.
    next: Option<u64>,
    /// Bytes read up to there without a jump.
    run: usize,
    ahead: Vec<u8>,
    /// The place of `ahead` in the source.
    start: u64,
}

/// Reads until `buf` is full or the source ends; the bytes read.
pub(crate) fn read_full<R: Read>(r: &mut R, buf: &mut [u8]) -> Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

impl<R: Read + Seek> ReadAhead<R> {
    pub fn new(src: R) -> Self {
        ReadAhead {
            src,
            at: None,
            next: None,
            run: 0,
            ahead: Vec::new(),
            start: 0,
        }
    }

    /// Fills `buf` from `offset` on; fewer bytes only where the source ends.
    pub fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        if self.next != Some(offset) {
            self.run = 0;
        }
        let far = self.run >= RUN;
        self.run = self.run.saturating_add(buf.len());
        self.next = offset.checked_add(buf.len() as u64);
        if self.copy(offset, buf) {
            return Ok(buf.len());
        }
        if far && buf.len() <= AHEAD / 2 {
            self.ahead.resize(AHEAD, 0);
            self.start = offset;
            // What fails here may lie past what is asked for: that is read by itself below.
            let n = Self::read(&mut self.src, &mut self.at, offset, &mut self.ahead).unwrap_or(0);
            self.ahead.truncate(n);
            if self.copy(offset, buf) {
                return Ok(buf.len());
            }
        }
        Self::read(&mut self.src, &mut self.at, offset, buf)
    }

    /// Copies `buf` from memory when all of it is there.
    fn copy(&self, offset: u64, buf: &mut [u8]) -> bool {
        let from = offset
            .checked_sub(self.start)
            .and_then(|from| usize::try_from(from).ok())
            .and_then(|from| self.ahead.get(from..)?.get(..buf.len()));
        if let Some(from) = from {
            buf.copy_from_slice(from);
        }
        from.is_some()
    }

    fn read(src: &mut R, at: &mut Option<u64>, offset: u64, buf: &mut [u8]) -> Result<usize> {
        if at.take() != Some(offset) {
            src.seek(SeekFrom::Start(offset))?;
        }
        let n = read_full(src, buf)?;
        *at = offset.checked_add(n as u64);
        Ok(n)
    }

    #[cfg(test)]
    pub(crate) fn position(&self) -> Option<u64> {
        self.at
    }

    /// Gives the source back.
    pub fn into_inner(self) -> R {
        self.src
    }
}
