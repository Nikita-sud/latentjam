// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/ListenBrainzExport.kt (ByteReader).

//! A refillable window over a byte stream with look-ahead, for headers that must be read before
//! deciding what follows, and the read's internal failures.

use std::fmt;
use std::io::{self, ErrorKind, Read};

/// Why a read stopped, inside the crate.
#[derive(Debug)]
pub(crate) enum Fail {
    /// Not an export, or one that breaks off or is corrupt (Kotlin's `ListenBrainzFormatException`
    /// and the other `IllegalArgumentException`s).
    Invalid(String),
    /// A JSON record that does not parse (`JsonSyntaxError`): a JSON Lines read skips it.
    Syntax(&'static str),
    /// The source could not be read.
    Io(io::Error),
    /// [`crate::reader::Limits::max_rows`] rows were handed over (`RowLimitReached`).
    RowLimit,
    /// The caller asked to stop.
    Cancelled,
}

/// An [`Fail::Invalid`] carried through [`Read`], which only speaks `io::Error`.
#[derive(Debug)]
struct InvalidData(String);

impl fmt::Display for InvalidData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InvalidData {}

/// `message` as an `io::Error` that [`Fail::from`] turns back into [`Fail::Invalid`].
pub(crate) fn invalid_io(message: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, InvalidData(message.to_string()))
}

pub(crate) fn invalid(message: &str) -> Fail {
    Fail::Invalid(message.to_string())
}

impl From<io::Error> for Fail {
    fn from(e: io::Error) -> Self {
        if let Some(InvalidData(message)) = e.get_ref().and_then(|inner| inner.downcast_ref()) {
            return Fail::Invalid(message.clone());
        }
        Fail::Io(e)
    }
}

/// The buffer [`ByteReader`] keeps by default.
pub(crate) const BUFFER_BYTES: usize = 64 * 1024;

/// A refillable window over a [`Read`] with look-ahead (`ByteReader`).
pub(crate) struct ByteReader<R> {
    input: R,
    pub buffer: Vec<u8>,
    pub position: usize,
    limit: usize,
    ended: bool,
    discarded: u64,
    /// Line feeds taken through [`ByteReader::next`]: a JSONL record that broke past its own line
    /// end must not skip the next line.
    pub newlines: u64,
}

impl<R: Read> ByteReader<R> {
    pub fn new(input: R, capacity: usize) -> Self {
        ByteReader {
            input,
            buffer: vec![0; capacity],
            position: 0,
            limit: 0,
            ended: false,
            discarded: 0,
            newlines: 0,
        }
    }

    pub fn into_inner(self) -> R {
        self.input
    }

    /// Bytes taken from the reader so far.
    pub fn consumed(&self) -> u64 {
        self.discarded + self.position as u64
    }

    pub fn available(&self) -> usize {
        self.limit - self.position
    }

    /// Reads more after compacting; false at the end of the input. One read of the source a call,
    /// as the Kotlin reader does, so a look-ahead sees what a slow source has delivered so far.
    pub fn fill(&mut self) -> io::Result<bool> {
        if self.ended {
            return Ok(false);
        }
        if self.position > 0 {
            self.buffer.copy_within(self.position..self.limit, 0);
            self.limit -= self.position;
            self.discarded += self.position as u64;
            self.position = 0;
        }
        if self.limit == self.buffer.len() {
            return Ok(true);
        }
        loop {
            match self.input.read(&mut self.buffer[self.limit..]) {
                Ok(0) => {
                    self.ended = true;
                    return Ok(false);
                }
                Ok(count) => {
                    self.limit += count;
                    return Ok(true);
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }

    /// Whether `count` bytes can be looked at from [`ByteReader::position`].
    pub fn ensure(&mut self, count: usize) -> io::Result<bool> {
        debug_assert!(count <= self.buffer.len());
        while self.available() < count {
            if !self.fill()? {
                return Ok(self.available() >= count);
            }
        }
        Ok(true)
    }

    /// The next byte without taking it, or -1 at the end.
    pub fn peek(&mut self) -> io::Result<i32> {
        Ok(if self.ensure(1)? {
            i32::from(self.buffer[self.position])
        } else {
            -1
        })
    }

    /// The next byte, or -1 at the end.
    pub fn next(&mut self) -> io::Result<i32> {
        if !self.ensure(1)? {
            return Ok(-1);
        }
        let c = self.buffer[self.position];
        self.position += 1;
        if c == b'\n' {
            self.newlines += 1;
        }
        Ok(i32::from(c))
    }

    pub fn at(&self, offset: usize) -> u32 {
        u32::from(self.buffer[self.position + offset])
    }

    /// Skips `count` bytes (none when it is not positive, as the Kotlin loop does).
    pub fn skip(&mut self, count: i64) -> Result<(), Fail> {
        let mut left = count;
        while left > 0 {
            if self.available() == 0 && !self.fill()? {
                return Err(invalid("Unexpected end of the export"));
            }
            let step = left.min(self.available() as i64) as usize;
            self.position += step;
            left -= step as i64;
        }
        Ok(())
    }

    pub fn le16(&self, offset: usize) -> u32 {
        self.at(offset) | (self.at(offset + 1) << 8)
    }

    pub fn le32(&self, offset: usize) -> u32 {
        self.le16(offset) | (self.le16(offset + 2) << 16)
    }

    /// Kotlin's `Long` of eight little-endian bytes (negative when the top bit is set).
    pub fn le64(&self, offset: usize) -> i64 {
        (u64::from(self.le32(offset)) | (u64::from(self.le32(offset + 4)) << 32)) as i64
    }
}
