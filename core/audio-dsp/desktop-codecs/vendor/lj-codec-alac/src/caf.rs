// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Core Audio Format (CAF) files holding ALAC, written from Apple's "Core Audio Format
//! Specification": the `desc`, `kuki` (magic cookie), `pakt` (packet table) and `data` chunks.
//! Gapless trims come from the packet table's priming and remainder frames.

use std::io::{ErrorKind, Read, Seek, SeekFrom};

use lj_core::{Error, Result};

/// More packets than this are refused (as in lj-mp4).
const MAX_PACKETS: u64 = 1 << 24;
/// Chunks read into memory (`desc`, `kuki`, `pakt`) larger than this are refused.
const MAX_CHUNK: u64 = 96 << 20;

fn corrupt(m: &str) -> Error {
    Error::Decode(format!("lj-codec-alac: CAF: {m}"))
}

/// True when `head` starts like a CAF file.
pub fn sniff_bytes(head: &[u8]) -> bool {
    head.len() >= 8 && &head[..4] == b"caff" && head[4..6] == [0, 1]
}

/// The audio description (`desc` chunk).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CafDesc {
    pub sample_rate: f64,
    pub format_id: [u8; 4],
    pub format_flags: u32,
    pub bytes_per_packet: u32,
    pub frames_per_packet: u32,
    pub channels: u32,
    pub bits_per_channel: u32,
}

pub struct CafDemuxer<R> {
    src: R,
    file_len: u64,
    pub desc: CafDesc,
    pub cookie: Vec<u8>,
    offsets: Vec<u64>,
    sizes: Vec<u32>,
    /// Start time of each packet, and one more entry: the end.
    times: Vec<u64>,
    pub priming: u64,
    pub remainder: u64,
    pub valid_frames: Option<u64>,
    at: Option<u64>,
}

fn read_full<R: Read>(r: &mut R, buf: &mut [u8]) -> Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(n)
}

/// A BER-style variable-length integer (7 bits per byte, high bit set on all but the last).
fn varint(data: &[u8], pos: &mut usize) -> Result<u64> {
    let mut v = 0u64;
    for _ in 0..10 {
        let b = *data
            .get(*pos)
            .ok_or_else(|| corrupt("packet table cut off"))?;
        *pos += 1;
        v = (v << 7) | (b & 0x7F) as u64;
        if b & 0x80 == 0 {
            return Ok(v);
        }
    }
    Err(corrupt("packet table entry too long"))
}

impl<R: Read + Seek> CafDemuxer<R> {
    pub fn new(mut src: R) -> Result<Self> {
        let file_len = src.seek(SeekFrom::End(0))?;
        src.seek(SeekFrom::Start(0))?;
        let mut head = [0u8; 8];
        if read_full(&mut src, &mut head)? < 8 || !sniff_bytes(&head) {
            return Err(Error::Unsupported(crate::NOT_OUR_FORMAT.into()));
        }
        let mut pos = 8u64;
        let mut desc = None;
        let mut cookie = Vec::new();
        let mut pakt: Option<Vec<u8>> = None;
        let mut data: Option<(u64, u64)> = None;
        while file_len - pos >= 12 {
            src.seek(SeekFrom::Start(pos))?;
            let mut h = [0u8; 12];
            read_full(&mut src, &mut h)?;
            let kind = [h[0], h[1], h[2], h[3]];
            let mut a = [0u8; 8];
            a.copy_from_slice(&h[4..12]);
            let size = i64::from_be_bytes(a);
            let body = pos + 12;
            let avail = file_len - body;
            let len = if size == -1 && &kind == b"data" {
                avail
            } else if size < 0 {
                return Err(corrupt("negative chunk size"));
            } else {
                size as u64
            };
            let read_chunk = |src: &mut R, len: u64| -> Result<Vec<u8>> {
                if len > MAX_CHUNK {
                    return Err(Error::Unsupported(
                        "lj-codec-alac: CAF chunk too large".into(),
                    ));
                }
                if len > avail {
                    return Err(corrupt("chunk runs past the end of the file"));
                }
                let mut v = vec![0u8; len as usize];
                src.seek(SeekFrom::Start(body))?;
                if read_full(src, &mut v)? != v.len() {
                    return Err(corrupt("file ended inside a chunk"));
                }
                Ok(v)
            };
            match &kind {
                b"desc" => {
                    let b = read_chunk(&mut src, len)?;
                    if b.len() < 32 {
                        return Err(corrupt("desc chunk too short"));
                    }
                    let u = |i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
                    let mut r = [0u8; 8];
                    r.copy_from_slice(&b[..8]);
                    desc = Some(CafDesc {
                        sample_rate: f64::from_be_bytes(r),
                        format_id: [b[8], b[9], b[10], b[11]],
                        format_flags: u(12),
                        bytes_per_packet: u(16),
                        frames_per_packet: u(20),
                        channels: u(24),
                        bits_per_channel: u(28),
                    });
                }
                b"kuki" => cookie = read_chunk(&mut src, len)?,
                b"pakt" => pakt = Some(read_chunk(&mut src, len)?),
                b"data" => {
                    if len < 4 {
                        return Err(corrupt("data chunk too short"));
                    }
                    // A cut-off file keeps what it has.
                    data = Some((body + 4, (len - 4).min(avail.saturating_sub(4))));
                }
                _ => {}
            }
            if len > avail {
                break;
            }
            pos = body + len;
        }
        let desc = desc.ok_or_else(|| corrupt("no desc chunk"))?;
        if &desc.format_id != b"alac" {
            return Err(Error::Unsupported(crate::NOT_OUR_FORMAT.into()));
        }
        let (data_start, data_len) = data.ok_or_else(|| corrupt("no data chunk"))?;
        let pakt = pakt.ok_or_else(|| corrupt("ALAC without a packet table"))?;
        if pakt.len() < 24 {
            return Err(corrupt("pakt chunk too short"));
        }
        let i64_at = |i: usize| {
            let mut a = [0u8; 8];
            a.copy_from_slice(&pakt[i..i + 8]);
            i64::from_be_bytes(a)
        };
        let packets = i64_at(0);
        let valid = i64_at(8);
        let priming = i32::from_be_bytes([pakt[16], pakt[17], pakt[18], pakt[19]]);
        let remainder = i32::from_be_bytes([pakt[20], pakt[21], pakt[22], pakt[23]]);
        if packets < 0 || packets as u64 > (pakt.len() as u64 - 24) || packets as u64 > MAX_PACKETS
        {
            return Err(corrupt("packet count larger than the packet table"));
        }
        let n = packets as usize;
        let fpp = desc.frames_per_packet as u64;
        let mut offsets = Vec::with_capacity(n);
        let mut sizes = Vec::with_capacity(n);
        let mut times = Vec::with_capacity(n + 1);
        let mut p = 24usize;
        let mut off = data_start;
        let mut t = 0u64;
        for _ in 0..n {
            let size = if desc.bytes_per_packet != 0 {
                desc.bytes_per_packet as u64
            } else {
                varint(&pakt, &mut p)?
            };
            let frames = if fpp != 0 {
                fpp
            } else {
                varint(&pakt, &mut p)?
            };
            if size > u32::MAX as u64 {
                return Err(corrupt("packet larger than 4 GB"));
            }
            offsets.push(off);
            sizes.push(size as u32);
            times.push(t);
            off = off
                .checked_add(size)
                .ok_or_else(|| corrupt("packets run past 2^64"))?;
            t = t
                .checked_add(frames)
                .ok_or_else(|| corrupt("frames run past 2^64"))?;
        }
        times.push(t);
        let file_end = data_start + data_len;
        Ok(CafDemuxer {
            src,
            file_len: file_end.min(file_len),
            desc,
            cookie,
            offsets,
            sizes,
            times,
            priming: priming.max(0) as u64,
            remainder: remainder.max(0) as u64,
            valid_frames: (valid >= 0).then_some(valid as u64),
            at: None,
        })
    }

    pub fn packet_count(&self) -> usize {
        self.offsets.len()
    }

    pub fn time(&self, i: usize) -> (u64, u64) {
        match (self.times.get(i), self.times.get(i + 1)) {
            (Some(&a), Some(&b)) => (a, b - a),
            _ => (0, 0),
        }
    }

    pub fn total_time(&self) -> u64 {
        *self.times.last().unwrap_or(&0)
    }

    /// Start and end trims (frames) from the packet table.
    pub fn trims(&self) -> (u64, u64) {
        let total = self.total_time();
        let start = self.priming.min(total);
        let end = match self.valid_frames {
            Some(v) if v > 0 => total.saturating_sub(start).saturating_sub(v),
            _ => self.remainder.min(total - start),
        };
        (start, end)
    }

    pub fn packet_in_file(&self, i: usize) -> bool {
        i < self.offsets.len()
            && self.offsets[i]
                .checked_add(self.sizes[i] as u64)
                .is_some_and(|e| e <= self.file_len)
    }

    pub fn packet_at(&self, t: u64) -> Option<usize> {
        if t >= self.total_time() {
            return None;
        }
        // The last packet whose start is at or before `t`, skipping empty ones.
        let k = self.times.partition_point(|&s| s <= t);
        let mut i = k.checked_sub(1)?;
        while i + 1 < self.times.len() && self.times[i + 1] <= t {
            i += 1;
        }
        (i < self.offsets.len()).then_some(i)
    }

    pub fn read_packet(&mut self, i: usize, buf: &mut Vec<u8>) -> Result<()> {
        if !self.packet_in_file(i) {
            return Err(corrupt(&format!(
                "packet {i} lies past the end of the data"
            )));
        }
        let off = self.offsets[i];
        if self.at != Some(off) {
            self.src.seek(SeekFrom::Start(off))?;
        }
        buf.clear();
        buf.resize(self.sizes[i] as usize, 0);
        self.at = None;
        if read_full(&mut self.src, buf)? != buf.len() {
            return Err(corrupt("file ended inside a packet"));
        }
        self.at = Some(off + self.sizes[i] as u64);
        Ok(())
    }
}
