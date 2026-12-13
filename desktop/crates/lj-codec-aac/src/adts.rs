// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! ADTS (ISO/IEC 13818-7, 6.2 and 14496-3, 1.A.2): raw `.aac` files. The file is walked once
//! when opened: ID3v2 tags at the start are skipped, every frame header is checked against the
//! first one (sync word, layer 0, the same profile, sample rate and channel configuration, a
//! length that holds its header), and anything that is not a frame (junk, a damaged length,
//! trailing ID3v1/APE tags) is passed over byte by byte until the next header that is followed
//! by another one. A frame cut off by the end of the file is dropped, as the phone decoder's
//! host tool drops it.

use std::io::{ErrorKind, Read, Seek, SeekFrom};

use lj_core::Result;

/// The fields of an ADTS header this crate uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdtsHeader {
    /// MPEG-2 (ID bit 1) or MPEG-4.
    pub mpeg2: bool,
    pub protection_absent: bool,
    /// Audio object type - 1 (0 Main, 1 LC, 2 SSR, 3 LTP).
    pub profile: u8,
    pub rate_index: u8,
    pub channel_configuration: u8,
    /// Whole frame, header included.
    pub frame_length: usize,
    /// Raw data blocks in the frame (1 to 4).
    pub blocks: u8,
}

impl AdtsHeader {
    /// Parses the 7 bytes of a fixed + variable header; `None` when they are not one.
    pub fn parse(h: &[u8]) -> Option<AdtsHeader> {
        if h.len() < 7 || h[0] != 0xff || h[1] & 0xf0 != 0xf0 || h[1] & 0x06 != 0 {
            return None;
        }
        let a = AdtsHeader {
            mpeg2: h[1] & 0x08 != 0,
            protection_absent: h[1] & 1 != 0,
            profile: h[2] >> 6,
            rate_index: (h[2] >> 2) & 15,
            channel_configuration: ((h[2] & 1) << 2) | (h[3] >> 6),
            frame_length: ((h[3] as usize & 3) << 11)
                | ((h[4] as usize) << 3)
                | (h[5] as usize >> 5),
            blocks: (h[6] & 3) + 1,
        };
        if a.rate_index >= 13 || a.frame_length < a.header_length() {
            return None;
        }
        Some(a)
    }

    /// Bytes before the first raw data block: 7, plus the CRC and the block positions when the
    /// frame is protected.
    pub fn header_length(&self) -> usize {
        if self.protection_absent {
            7
        } else {
            7 + 2 * (self.blocks as usize - 1) + 2
        }
    }

    /// The two-byte AudioSpecificConfig this header stands for, as the phone decoder's host
    /// tool builds it: object type = profile + 1, the header's rate index and channels.
    pub fn audio_specific_config(&self) -> [u8; 2] {
        let object_type = self.profile + 1;
        [
            (object_type << 3) | (self.rate_index >> 1),
            ((self.rate_index & 1) << 7) | (self.channel_configuration << 3),
        ]
    }

    /// Whether `o` belongs to the same stream (the fields that may not change between frames).
    pub fn matches(&self, o: &AdtsHeader) -> bool {
        self.profile == o.profile
            && self.rate_index == o.rate_index
            && self.channel_configuration == o.channel_configuration
            && self.mpeg2 == o.mpeg2
    }
}

/// One frame of an ADTS file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdtsFrame {
    pub offset: u64,
    pub length: u32,
    pub header: u8,
    pub blocks: u8,
    pub protected: bool,
}

/// Length of the ID3v2 tag (header, body and footer) at the start of `b`, if there is one.
pub fn id3v2_len(b: &[u8]) -> Option<u64> {
    if b.len() < 10 || &b[..3] != b"ID3" || b[3] == 0xff || b[4] == 0xff {
        return None;
    }
    if b[6..10].iter().any(|&x| x >= 0x80) {
        return None;
    }
    let size = b[6..10].iter().fold(0u64, |acc, &x| (acc << 7) | x as u64);
    let footer = if b[5] & 0x10 != 0 { 10 } else { 0 };
    Some(10 + size + footer)
}

/// A read window over the file, for the walk.
struct Window<'a, R> {
    r: &'a mut R,
    buf: Vec<u8>,
    start: u64,
    len: u64,
}

impl<R: Read + Seek> Window<'_, R> {
    /// The bytes at `pos`, at least `n` of them unless the file ends first.
    fn get(&mut self, pos: u64, n: usize) -> Result<&[u8]> {
        let have = pos >= self.start && pos + n as u64 <= self.start + self.buf.len() as u64;
        if !have && pos < self.len {
            let want = (n.max(1 << 16) as u64).min(self.len - pos) as usize;
            self.r.seek(SeekFrom::Start(pos))?;
            self.buf.clear();
            self.buf.resize(want, 0);
            let mut got = 0;
            while got < want {
                match self.r.read(&mut self.buf[got..]) {
                    Ok(0) => break,
                    Ok(k) => got += k,
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(e) => return Err(e.into()),
                }
            }
            self.buf.truncate(got);
            self.start = pos;
        }
        if pos < self.start || pos >= self.start + self.buf.len() as u64 {
            return Ok(&[]);
        }
        let at = (pos - self.start) as usize;
        let end = (at + n).min(self.buf.len());
        Ok(&self.buf[at..end])
    }
}

/// The frames of an ADTS file and the header of its first frame.
#[derive(Clone, Debug)]
pub struct AdtsIndex {
    pub first: AdtsHeader,
    pub frames: Vec<AdtsFrame>,
    /// Bytes passed over that were not frames (ID3v2 tags excluded).
    pub skipped: u64,
}

/// How far into the file (after ID3v2 tags) the first frame may start.
const FIRST_FRAME_WITHIN: u64 = 64 << 10;

fn header_at<R: Read + Seek>(w: &mut Window<R>, pos: u64) -> Result<Option<AdtsHeader>> {
    Ok(AdtsHeader::parse(w.get(pos, 7)?))
}

/// True when a frame `h` at `pos` is followed by another frame of the same stream, or ends
/// where the file (or the region before a trailing tag) ends.
fn confirmed<R: Read + Seek>(w: &mut Window<R>, pos: u64, h: &AdtsHeader) -> Result<bool> {
    let next = pos + h.frame_length as u64;
    if next > w.len {
        return Ok(false);
    }
    if next == w.len {
        return Ok(true);
    }
    if let Some(n) = header_at(w, next)? {
        return Ok(n.matches(h));
    }
    let tail = w.get(next, 3)?;
    Ok(tail == b"TAG" || tail == b"APE" || tail == b"ID3" || tail == b"LYR")
}

impl AdtsIndex {
    /// Walks the file. `Ok(None)` when it does not start (after ID3v2 tags) like an ADTS
    /// stream: no confirmed frame header within the first 64 KiB.
    pub fn scan<R: Read + Seek>(r: &mut R) -> Result<Option<AdtsIndex>> {
        let len = r.seek(SeekFrom::End(0))?;
        let mut w = Window {
            r,
            buf: Vec::new(),
            start: 0,
            len,
        };
        let mut pos = 0u64;
        while let Some(n) = id3v2_len(w.get(pos, 10)?) {
            pos += n;
        }
        let limit = pos + FIRST_FRAME_WITHIN;
        let mut first = None;
        while pos < len && pos < limit {
            if let Some(h) = header_at(&mut w, pos)? {
                if confirmed(&mut w, pos, &h)? {
                    first = Some(h);
                    break;
                }
            }
            pos += 1;
        }
        let Some(first) = first else {
            return Ok(None);
        };
        let mut frames = Vec::new();
        let mut skipped = 0u64;
        while pos + 7 <= len {
            if let Some(h) = header_at(&mut w, pos)? {
                if h.matches(&first) {
                    // A frame in sequence is taken as it is; after a run of junk the next
                    // header must be confirmed by the one after it.
                    let in_step = frames
                        .last()
                        .is_none_or(|f: &AdtsFrame| f.offset + f.length as u64 == pos);
                    if pos + h.frame_length as u64 > len {
                        if in_step {
                            break; // cut off by the end of the file
                        }
                    } else if in_step || confirmed(&mut w, pos, &h)? {
                        frames.push(AdtsFrame {
                            offset: pos,
                            length: h.frame_length as u32,
                            header: h.header_length() as u8,
                            blocks: h.blocks,
                            protected: !h.protection_absent,
                        });
                        pos += h.frame_length as u64;
                        continue;
                    }
                }
            }
            pos += 1;
            skipped += 1;
        }
        Ok(Some(AdtsIndex {
            first,
            frames,
            skipped,
        }))
    }
}
