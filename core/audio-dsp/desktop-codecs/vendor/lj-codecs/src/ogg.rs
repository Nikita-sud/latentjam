// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
// Android subset modified by LatentJam. See desktop-codecs/README.md.

//! Ogg pages and packets (RFC 3533), codec-neutral so Vorbis or Opus can reuse it later.
//!
//! [`PageReader`] finds pages (resyncing on the capture pattern) and checks their CRC.
use std::io::{Read, Seek};

use lj_core::Result;

use crate::crc::crc32_update;
use crate::source::Source;

/// Header bytes before the lacing table.
const HEADER: usize = 27;
/// Largest page: header, 255 lacing values, 255 * 255 body bytes.
pub const MAX_PAGE: usize = HEADER + 255 + 255 * 255;
/// Packets larger than this are dropped as damage rather than buffered.
pub const MAX_PACKET: usize = 1 << 20;

pub const FLAG_CONTINUED: u8 = 0x01;
pub const FLAG_BOS: u8 = 0x02;
pub const FLAG_EOS: u8 = 0x04;
/// Granule position meaning "no packet ends on this page".
pub const NO_GRANULE: u64 = u64::MAX;

/// Bytes buffered at a time while looking for a capture pattern.
const SCAN_CHUNK: usize = 256 * 1024;

/// Offset of the first "OggS" that lies wholly in `b`.
fn find_capture(b: &[u8]) -> Option<usize> {
    const ONES: u64 = 0x0101_0101_0101_0101;
    const HIGHS: u64 = 0x8080_8080_8080_8080;
    const OS: u64 = ONES * b'O' as u64;
    let last = b.len().checked_sub(4)?;
    let mut i = 0;
    while i <= last {
        // Eight candidate starts at once: skip the word when none of its bytes is an 'O'.
        if let Some(w) = b.get(i..i + 8) {
            let x = u64::from_le_bytes(w.try_into().unwrap_or([0; 8])) ^ OS;
            if x.wrapping_sub(ONES) & !x & HIGHS == 0 {
                i += 8;
                continue;
            }
        }
        let end = (i + 8).min(last + 1);
        while i < end {
            if b[i] == b'O' && &b[i + 1..i + 4] == b"ggS" {
                return Some(i);
            }
            i += 1;
        }
    }
    None
}

/// One page, with its body copied out of the file buffer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    /// File offset of the capture pattern.
    pub offset: u64,
    /// Bytes the page occupies in the file.
    pub size: usize,
    pub flags: u8,
    pub granule: u64,
    pub serial: u32,
    pub sequence: u32,
    pub lacing: Vec<u8>,
    pub body: Vec<u8>,
}

impl Page {
    pub fn continued(&self) -> bool {
        self.flags & FLAG_CONTINUED != 0
    }
    pub fn bos(&self) -> bool {
        self.flags & FLAG_BOS != 0
    }
    pub fn eos(&self) -> bool {
        self.flags & FLAG_EOS != 0
    }

    /// The bytes of the first packet that starts on this page, if it also ends here; used to
    /// identify the codec from a beginning-of-stream page.
    pub fn first_packet(&self) -> Option<&[u8]> {
        if self.continued() {
            return None;
        }
        let mut len = 0usize;
        for &l in &self.lacing {
            len += l as usize;
            if l < 255 {
                return self.body.get(..len);
            }
        }
        None
    }
}

/// Reads CRC-checked pages from a byte source.
pub struct PageReader<R> {
    src: Source<R>,
    bad_pages: u64,
}

impl<R: Read + Seek> PageReader<R> {
    pub fn new(r: R) -> Result<Self> {
        Ok(Self::from_source(Source::new(r)?))
    }

    pub(crate) fn from_source(src: Source<R>) -> Self {
        PageReader { src, bad_pages: 0 }
    }

    /// File length.
    pub fn len(&self) -> u64 {
        self.src.len()
    }

    /// True for an empty file.
    pub fn is_empty(&self) -> bool {
        self.src.len() == 0
    }

    /// Offset of the next byte to be examined.
    pub fn pos(&self) -> u64 {
        self.src.pos()
    }

    /// Pages skipped for a bad CRC or a bad header.
    pub fn bad_pages(&self) -> u64 {
        self.bad_pages
    }

    pub fn seek_to(&mut self, offset: u64) -> Result<()> {
        Ok(self.src.seek_to(offset)?)
    }

    /// Reads the next valid page into `page`. Returns `false` at the end of the file (a cut
    /// final page counts as the end).
    pub fn next_page(&mut self, page: &mut Page) -> Result<bool> {
        loop {
            if self.src.fill(HEADER)? < HEADER {
                return Ok(false);
            }
            let b = self.src.bytes();
            if !b.starts_with(b"OggS") {
                // Straight to the next capture pattern in the buffer (every position before it
                // would be skipped one 'O' at a time anyway), keeping a tail that may be the
                // start of one cut by the buffer's end.
                let skip = match find_capture(&b[1..]) {
                    Some(p) => p + 1,
                    None => b.len().saturating_sub(3).max(1),
                };
                self.src.consume(skip);
                if self.src.avail() < HEADER {
                    // Refill with a whole chunk: fewer reads over a file that is not Ogg.
                    self.src.fill(SCAN_CHUNK)?;
                }
                continue;
            }
            let Some(h) = b.get(..HEADER) else {
                return Ok(false);
            };
            if h[4] != 0 {
                // Unknown stream structure version: not a page we can read.
                self.bad_pages += 1;
                self.src.consume(1);
                continue;
            }
            let nseg = h[26] as usize;
            if self.src.fill(HEADER + nseg)? < HEADER + nseg {
                return Ok(false);
            }
            let b = self.src.bytes();
            let lacing = b.get(HEADER..HEADER + nseg).unwrap_or(&[]);
            let body_len: usize = lacing.iter().map(|&l| l as usize).sum();
            let total = HEADER + nseg + body_len;
            if self.src.fill(total)? < total {
                return Ok(false);
            }
            let b = self.src.bytes();
            let Some(all) = b.get(..total) else {
                return Ok(false);
            };
            let stored = u32::from_le_bytes([all[22], all[23], all[24], all[25]]);
            let mut c = crc32_update(0, &all[..22]);
            c = crc32_update(c, &[0, 0, 0, 0]);
            c = crc32_update(c, &all[26..]);
            if c != stored {
                self.bad_pages += 1;
                self.src.consume(1);
                continue;
            }
            page.offset = self.src.pos();
            page.size = total;
            page.flags = all[5];
            page.granule = u64::from_le_bytes([
                all[6], all[7], all[8], all[9], all[10], all[11], all[12], all[13],
            ]);
            page.serial = u32::from_le_bytes([all[14], all[15], all[16], all[17]]);
            page.sequence = u32::from_le_bytes([all[18], all[19], all[20], all[21]]);
            page.lacing.clear();
            page.lacing.extend_from_slice(&all[HEADER..HEADER + nseg]);
            page.body.clear();
            page.body.extend_from_slice(&all[HEADER + nseg..]);
            self.src.consume(total);
            return Ok(true);
        }
    }
}
