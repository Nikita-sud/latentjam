// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: write/PatchBackup.kt

use std::io;

use super::write_files::{length, read, TargetFile};
use crate::checksums::Crc32;
use crate::tag_io::RandomAccessSource;
use crate::write_plan::{ByteWrite, InPlacePatch, COPY_CHUNK};

const MAGIC: &[u8] = b"LJPB1";
const HEAD_WINDOW: i64 = 256 * 1024;
const TAIL_WINDOW: i64 = 64 * 1024;

/// Everything needed to undo an in-place patch, and to tell "our half-finished patch" from "a file
/// someone else has since changed".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchBackup {
    pub original_length: i64,
    pub new_length: i64,
    /// The original bytes each write covers, clipped to `original_length`.
    pub ranges: Vec<ByteWrite>,
    /// What the patch writes.
    pub writes: Vec<ByteWrite>,
    /// The original bytes from `new_length` to `original_length` when the patch shrinks the file.
    pub tail: Option<ByteWrite>,
    pub rest_crc: i64,
}

fn same(source: &dyn RandomAccessSource, w: &ByteWrite) -> io::Result<bool> {
    Ok(read(source, w.offset, w.bytes.len() as i64)?.as_deref() == Some(&w.bytes[..]))
}

impl PatchBackup {
    pub fn restore(&self, target: &dyn TargetFile) -> io::Result<()> {
        for range in &self.ranges {
            target.write_at(range.offset as u64, &range.bytes)?;
        }
        if let Some(t) = &self.tail {
            target.write_at(t.offset as u64, &t.bytes)?;
        }
        target.set_len(self.original_length as u64)?;
        target.force()
    }

    pub fn matches(&self, target: &dyn RandomAccessSource) -> io::Result<bool> {
        if length(target) != self.original_length {
            return Ok(false);
        }
        for range in &self.ranges {
            if !same(target, range)? {
                return Ok(false);
            }
        }
        if let Some(t) = &self.tail {
            if !same(target, t)? {
                return Ok(false);
            }
        }
        Ok(rest_crc(
            target,
            &self.writes,
            self.original_length.min(self.new_length),
        )? == Some(self.rest_crc))
    }

    /// Whether `target` is the file this patch leaves when every write landed: the planned length,
    /// every write read back, what a growth adds and no write covers still zero, and the bytes
    /// outside the writes as [`PatchBackup::matches`] checks them. Not a Kotlin port: the desktop's
    /// Settings asks it before saying a file stays as it is.
    pub fn applied(&self, target: &dyn RandomAccessSource) -> io::Result<bool> {
        if length(target) != self.new_length {
            return Ok(false);
        }
        for write in &self.writes {
            if !same(target, write)? {
                return Ok(false);
            }
        }
        if self.new_length > self.original_length {
            let count = self.new_length - self.original_length;
            let Some(grown) = read(target, self.original_length, count)? else {
                return Ok(false);
            };
            for (i, byte) in grown.iter().enumerate() {
                let at = self.original_length + i as i64;
                let written = self
                    .writes
                    .iter()
                    .any(|w| at >= w.offset && at < w.offset + w.bytes.len() as i64);
                if !written && *byte != 0 {
                    return Ok(false);
                }
            }
        }
        Ok(rest_crc(
            target,
            &self.writes,
            self.original_length.min(self.new_length),
        )? == Some(self.rest_crc))
    }

    /// Whether `target` can be the file this patch left behind after a crash, so that restoring it
    /// undoes only our own writes. Every byte inside a written range counts as ours; someone else's
    /// change shows as a length outside the two lengths, a byte of the cut tail that is neither the
    /// original nor zero, or a change in the head and tail windows outside the written ranges.
    pub fn explains(&self, target: &dyn RandomAccessSource) -> io::Result<bool> {
        let low = self.original_length.min(self.new_length);
        let size = length(target);
        if size < low || size > self.original_length.max(self.new_length) {
            return Ok(false);
        }
        if let Some(t) = &self.tail {
            let count = (t.bytes.len() as i64).min((size - t.offset).max(0));
            if count != 0 {
                let Some(now) = read(target, t.offset, count)? else {
                    return Ok(false);
                };
                for i in 0..count as usize {
                    if now[i] != t.bytes[i] && now[i] != 0 {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(rest_crc(target, &self.writes, low)? == Some(self.rest_crc))
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Writer::default();
        out.bytes(MAGIC);
        out.long(self.original_length);
        out.long(self.new_length);
        out.long(self.rest_crc);
        out.ranges(&self.ranges);
        out.ranges(&self.writes);
        out.int(i32::from(self.tail.is_some()));
        if let Some(t) = &self.tail {
            out.range(t);
        }
        let mut body = out.0;
        let crc = Crc32::of(&body);
        body.extend_from_slice(&crc.to_be_bytes());
        body
    }

    /// `None` when a range cannot be read (Kotlin's `null`); an error for an I/O failure.
    pub fn capture(
        target: &dyn RandomAccessSource,
        plan: &InPlacePatch,
    ) -> io::Result<Option<PatchBackup>> {
        let size = length(target);
        let mut ranges = Vec::new();
        for write in plan.writes() {
            let end = (write.offset + write.bytes.len() as i64).min(size);
            if write.offset >= end {
                continue;
            }
            match read(target, write.offset, end - write.offset)? {
                Some(bytes) => ranges.push(ByteWrite::new(write.offset, bytes)),
                None => return Ok(None),
            }
        }
        // A tail that cannot be held in one array is a file this backup does not cover.
        if size - plan.new_length() > i64::from(i32::MAX) {
            return Ok(None);
        }
        let tail = if plan.new_length() < size {
            match read(target, plan.new_length(), size - plan.new_length())? {
                Some(bytes) => Some(ByteWrite::new(plan.new_length(), bytes)),
                None => return Ok(None),
            }
        } else {
            None
        };
        let Some(rest) = rest_crc(target, plan.writes(), size.min(plan.new_length()))? else {
            return Ok(None);
        };
        Ok(Some(PatchBackup {
            original_length: size,
            new_length: plan.new_length(),
            ranges,
            writes: plan.writes().to_vec(),
            tail,
            rest_crc: rest,
        }))
    }

    pub fn decode(bytes: &[u8]) -> Option<PatchBackup> {
        if bytes.len() <= 8 {
            return None;
        }
        let (body, trailer) = bytes.split_at(bytes.len() - 8);
        if Reader::new(trailer).long()? != Crc32::of(body) {
            return None;
        }
        let mut r = Reader::new(body);
        if r.bytes(MAGIC.len() as i64)? != MAGIC {
            return None;
        }
        let original_length = r.long()?;
        let new_length = r.long()?;
        let rest_crc = r.long()?;
        let ranges = r.ranges()?;
        let writes = r.ranges()?;
        let tail = match r.int()? {
            0 => None,
            1 => Some(r.range()?),
            _ => return None,
        };
        if !r.at_end() {
            return None;
        }
        Some(PatchBackup {
            original_length,
            new_length,
            ranges,
            writes,
            tail,
            rest_crc,
        })
    }
}

/// CRC of the bytes below `limit` that no write covers, within the first `HEAD_WINDOW` and the
/// last `TAIL_WINDOW` bytes: where every format keeps its tags. The audio in between is not read.
fn rest_crc(
    source: &dyn RandomAccessSource,
    writes: &[ByteWrite],
    limit: i64,
) -> io::Result<Option<i64>> {
    let head_end = limit.min(HEAD_WINDOW);
    let windows = [(0, head_end), (head_end.max(limit - TAIL_WINDOW), limit)];
    let covered: Vec<(i64, i64)> = writes
        .iter()
        .map(|w| (w.offset, w.offset + w.bytes.len() as i64))
        .collect();
    let mut crc = Crc32::new();
    for (first, end_exclusive) in windows {
        let mut position = first;
        while position < end_exclusive {
            if let Some(&(_, block_end)) = covered
                .iter()
                .find(|&&(s, e)| position >= s && position < e)
            {
                position = block_end;
                continue;
            }
            let next_covered = covered
                .iter()
                .filter(|&&(s, _)| s > position)
                .map(|&(s, _)| s)
                .min()
                .unwrap_or(i64::MAX);
            let end = end_exclusive.min(next_covered);
            let count = i64::from(COPY_CHUNK).min(end - position);
            match read(source, position, count)? {
                Some(chunk) => crc.update(&chunk),
                None => return Ok(None),
            }
            position += count;
        }
    }
    Ok(Some(crc.value()))
}

#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn bytes(&mut self, value: &[u8]) {
        self.0.extend_from_slice(value);
    }
    fn int(&mut self, value: i32) {
        self.0.extend_from_slice(&value.to_be_bytes());
    }
    fn long(&mut self, value: i64) {
        self.0.extend_from_slice(&value.to_be_bytes());
    }
    fn range(&mut self, range: &ByteWrite) {
        self.long(range.offset);
        // Kotlin writes the size as an Int.
        self.int(range.bytes.len() as i32);
        self.bytes(&range.bytes);
    }
    fn ranges(&mut self, list: &[ByteWrite]) {
        self.int(list.len() as i32);
        for r in list {
            self.range(r);
        }
    }
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Reader<'a> {
        Reader { data, at: 0 }
    }
    fn at_end(&self) -> bool {
        self.at == self.data.len()
    }
    fn bytes(&mut self, n: i64) -> Option<&'a [u8]> {
        if n < 0 || n > (self.data.len() - self.at) as i64 {
            return None;
        }
        let out = &self.data[self.at..self.at + n as usize];
        self.at += n as usize;
        Some(out)
    }
    fn int(&mut self) -> Option<i32> {
        let b = self.bytes(4)?;
        Some(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn long(&mut self) -> Option<i64> {
        let b = self.bytes(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Some(i64::from_be_bytes(a))
    }
    fn range(&mut self) -> Option<ByteWrite> {
        let offset = self.long()?;
        let n = self.int()?;
        Some(ByteWrite::new(offset, self.bytes(i64::from(n))?.to_vec()))
    }
    fn ranges(&mut self) -> Option<Vec<ByteWrite>> {
        let n = self.int()?;
        if n < 0 {
            return None;
        }
        // No capacity from the count: a damaged count must not allocate.
        let mut out = Vec::new();
        for _ in 0..n {
            out.push(self.range()?);
        }
        Some(out)
    }
}
