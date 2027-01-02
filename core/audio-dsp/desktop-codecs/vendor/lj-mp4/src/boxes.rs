// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Box headers and checked big-endian reads over bytes already in memory.
//!
//! A box (QuickTime: atom) is `size: u32, type: [u8; 4]`, then `largesize: u64` when `size` is 1,
//! then the body. `size` 0 means "to the end of the enclosing container (or file)".

use lj_core::{Error, Result};

pub(crate) fn corrupt(what: &str) -> Error {
    Error::Decode(format!("lj-mp4: {what}"))
}

/// Big-endian reader over a slice; every read is bounds-checked.
pub(crate) struct Bytes<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Bytes<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Bytes { data, pos: 0 }
    }

    pub(crate) fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    pub(crate) fn pos(&self) -> usize {
        self.pos
    }

    pub(crate) fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if n > self.remaining() {
            return Err(corrupt("box shorter than its fields"));
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    pub(crate) fn rest(&mut self) -> &'a [u8] {
        let s = &self.data[self.pos..];
        self.pos = self.data.len();
        s
    }

    pub(crate) fn skip(&mut self, n: usize) -> Result<()> {
        self.take(n).map(|_| ())
    }

    pub(crate) fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub(crate) fn u16(&mut self) -> Result<u16> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    pub(crate) fn u24(&mut self) -> Result<u32> {
        let b = self.take(3)?;
        Ok(u32::from_be_bytes([0, b[0], b[1], b[2]]))
    }

    pub(crate) fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub(crate) fn i32(&mut self) -> Result<i32> {
        Ok(self.u32()? as i32)
    }

    pub(crate) fn u64(&mut self) -> Result<u64> {
        let b = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(u64::from_be_bytes(a))
    }

    pub(crate) fn fourcc(&mut self) -> Result<[u8; 4]> {
        let b = self.take(4)?;
        Ok([b[0], b[1], b[2], b[3]])
    }

    /// Version and flags of a full box.
    pub(crate) fn full_header(&mut self) -> Result<(u8, u32)> {
        let v = self.u32()?;
        Ok(((v >> 24) as u8, v & 0x00FF_FFFF))
    }
}

/// One child box inside a slice.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BoxRef<'a> {
    pub kind: [u8; 4],
    pub body: &'a [u8],
}

/// Iterates the boxes of a container body. A child that claims more than its parent holds ends
/// the walk with an error; fewer than 8 bytes left over (QuickTime ends some lists with a 32-bit
/// zero) end it quietly, and so does a zero-size terminator atom.
pub(crate) struct BoxIter<'a> {
    data: &'a [u8],
    pos: usize,
    failed: bool,
}

pub(crate) fn children(data: &[u8]) -> BoxIter<'_> {
    BoxIter {
        data,
        pos: 0,
        failed: false,
    }
}

impl<'a> Iterator for BoxIter<'a> {
    type Item = Result<BoxRef<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        let left = self.data.len() - self.pos;
        if left < 8 {
            return None;
        }
        let d = &self.data[self.pos..];
        let size32 = u32::from_be_bytes([d[0], d[1], d[2], d[3]]);
        let kind = [d[4], d[5], d[6], d[7]];
        let (header, total) = match size32 {
            0 => {
                if kind == [0; 4] {
                    // A QuickTime terminator atom written as eight zero bytes.
                    return None;
                }
                (8usize, left as u64)
            }
            1 => {
                if left < 16 {
                    self.failed = true;
                    return Some(Err(corrupt("64-bit box size cut off")));
                }
                let mut a = [0u8; 8];
                a.copy_from_slice(&d[8..16]);
                (16usize, u64::from_be_bytes(a))
            }
            n => (8usize, n as u64),
        };
        if total < header as u64 || total > left as u64 {
            self.failed = true;
            return Some(Err(corrupt("box size outside its parent")));
        }
        let total = total as usize;
        let body = &d[header..total];
        self.pos += total;
        Some(Ok(BoxRef { kind, body }))
    }
}

/// The first child of type `kind`, if the walk reaches it without an error.
pub(crate) fn find<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    for b in children(data) {
        match b {
            Ok(b) if &b.kind == kind => return Some(b.body),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

/// Like [`find`], but a broken child list is an error.
pub(crate) fn find_strict<'a>(data: &'a [u8], kind: &[u8; 4]) -> Result<Option<&'a [u8]>> {
    for b in children(data) {
        let b = b?;
        if &b.kind == kind {
            return Ok(Some(b.body));
        }
    }
    Ok(None)
}

/// Prints a four-character code for error messages.
pub(crate) fn fourcc_str(k: &[u8; 4]) -> String {
    k.iter()
        .map(|&c| {
            if c.is_ascii_graphic() || c == b' ' {
                c as char
            } else {
                '?'
            }
        })
        .collect()
}
