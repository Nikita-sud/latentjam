// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Mp4Boxes.kt (Mp4Atom, Mp4Box, Mp4Boxes)
//
// Kotlin keeps a box type as a four-character string, one char per byte (so 0xA9 is '©'); here it
// is the four bytes themselves.

use crate::tag_io::Source;

/// A top-level box as it sits in the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mp4Atom {
    pub kind: [u8; 4],
    pub offset: i64,
    pub header_size: i32,
    pub size: i64,
}

impl Mp4Atom {
    pub fn end(&self) -> i64 {
        self.offset + self.size
    }
}

/// A box held in memory: a leaf keeps its payload, a container its children (plus any bytes that
/// precede them, such as an ISO `meta` box's version and flags).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mp4Box {
    pub kind: [u8; 4],
    pub payload: Vec<u8>,
    pub children: Option<Vec<Mp4Box>>,
    pub prefix: Vec<u8>,
}

/// Where a box tree is written: a whole serialization, or a comparison with bytes already held.
pub trait ByteSink {
    fn write(&mut self, bytes: &[u8]);
}

impl ByteSink for Vec<u8> {
    fn write(&mut self, bytes: &[u8]) {
        self.extend_from_slice(bytes);
    }
}

impl Mp4Box {
    pub fn leaf(kind: [u8; 4], payload: Vec<u8>) -> Mp4Box {
        Mp4Box {
            kind,
            payload,
            children: None,
            prefix: Vec::new(),
        }
    }

    pub fn container(kind: [u8; 4], children: Vec<Mp4Box>, prefix: Vec<u8>) -> Mp4Box {
        Mp4Box {
            kind,
            payload: Vec::new(),
            children: Some(children),
            prefix,
        }
    }

    pub fn size(&self) -> i64 {
        8 + match &self.children {
            None => self.payload.len() as i64,
            Some(children) => {
                self.prefix.len() as i64 + children.iter().map(Mp4Box::size).sum::<i64>()
            }
        }
    }

    pub fn child(&self, kind: &[u8; 4]) -> Option<&Mp4Box> {
        self.children.as_ref()?.iter().find(|c| &c.kind == kind)
    }

    /// The children, none for a leaf.
    pub fn children(&self) -> &[Mp4Box] {
        self.children.as_deref().unwrap_or(&[])
    }

    /// The box as bytes, always with 32-bit sizes; `None` when a size does not fit 32 bits (Kotlin
    /// throws there).
    pub fn serialize(&self) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        self.write(&mut out).then_some(out)
    }

    /// Writes the box; false when a size does not fit 32 bits.
    pub fn write(&self, sink: &mut dyn ByteSink) -> bool {
        let total = self.size();
        let Ok(total32) = u32::try_from(total) else {
            return false;
        };
        let mut header = [0u8; 8];
        header[..4].copy_from_slice(&total32.to_be_bytes());
        header[4..].copy_from_slice(&self.kind);
        sink.write(&header);
        match &self.children {
            None => sink.write(&self.payload),
            Some(children) => {
                sink.write(&self.prefix);
                for child in children {
                    if !child.write(sink) {
                        return false;
                    }
                }
            }
        }
        true
    }
}

const CONTAINERS: [&[u8; 4]; 10] = [
    b"moov", b"trak", b"mdia", b"minf", b"stbl", b"udta", b"edts", b"dinf", b"meta", b"ilst",
];
const MAX_TOP_LEVEL: usize = 100_000;
const MAX_DEPTH: usize = 32;

pub fn type_of(b: &[u8], at: usize) -> Option<[u8; 4]> {
    let x = b.get(at..at + 4)?;
    Some([x[0], x[1], x[2], x[3]])
}

pub fn be16(b: &[u8], at: usize) -> Option<i32> {
    let x = b.get(at..at + 2)?;
    Some(i32::from(u16::from_be_bytes([x[0], x[1]])))
}

pub fn be24(b: &[u8], at: usize) -> Option<i32> {
    let x = b.get(at..at + 3)?;
    Some((i32::from(x[0]) << 16) | (i32::from(x[1]) << 8) | i32::from(x[2]))
}

pub fn be32(b: &[u8], at: usize) -> Option<i64> {
    let x = b.get(at..at + 4)?;
    Some(i64::from(u32::from_be_bytes([x[0], x[1], x[2], x[3]])))
}

/// Kotlin's `be64`: the eight bytes as a signed 64-bit value.
pub fn be64(b: &[u8], at: usize) -> Option<i64> {
    Some((be32(b, at)? << 32) | be32(b, at + 4)?)
}

/// The top-level boxes, which must tile the file exactly; `None` when they do not.
pub fn top_level(source: &dyn Source) -> Option<Vec<Mp4Atom>> {
    let mut atoms = Vec::new();
    let mut offset: i64 = 0;
    while offset < source.length() {
        let header = source.read(offset, 8)?;
        let size32 = be32(&header, 0)?;
        let (header_size, size) = match size32 {
            0 => (8, source.length() - offset),
            1 => (16, be64(&source.read(offset + 8, 8)?, 0)?),
            _ => (8, size32),
        };
        // Compare without adding offset + size: a huge largesize would overflow.
        if size < i64::from(header_size) || size > source.length() - offset {
            return None;
        }
        atoms.push(Mp4Atom {
            kind: type_of(&header, 4)?,
            offset,
            header_size,
            size,
        });
        offset += size;
        if atoms.len() > MAX_TOP_LEVEL {
            return None;
        }
    }
    Some(atoms)
}

/// One complete box as a tree, or `None` when any size does not add up. `for_reading` also takes
/// the zero bytes QuickTime ends a container with.
pub fn parse(bytes: &[u8], for_reading: bool) -> Option<Mp4Box> {
    let (b, end) = parse_at(bytes, 0, bytes.len(), None, 0, for_reading)?;
    (end == bytes.len()).then_some(b)
}

/// Every box of the tree, the root first, depth first.
pub fn walk(root: &Mp4Box) -> Vec<&Mp4Box> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(b) = stack.pop() {
        out.push(b);
        for child in b.children().iter().rev() {
            stack.push(child);
        }
    }
    out
}

fn parse_at(
    bytes: &[u8],
    offset: usize,
    end: usize,
    parent: Option<&[u8; 4]>,
    depth: usize,
    for_reading: bool,
) -> Option<(Mp4Box, usize)> {
    if depth > MAX_DEPTH {
        return None;
    }
    if offset + 8 > end {
        return None;
    }
    let size32 = be32(bytes, offset)?;
    let kind = type_of(bytes, offset + 4)?;
    let (header, size): (usize, i64) = match size32 {
        0 => (8, (end - offset) as i64),
        1 => {
            if offset + 16 > end {
                return None;
            }
            (16, be64(bytes, offset + 8)?)
        }
        _ => (8, size32),
    };
    if size < header as i64 || size > (end - offset) as i64 {
        return None;
    }
    let body_start = offset + header;
    let box_end = offset + size as usize;
    if !CONTAINERS.contains(&&kind) && parent != Some(b"ilst") {
        return Some((
            Mp4Box::leaf(kind, bytes.get(body_start..box_end)?.to_vec()),
            box_end,
        ));
    }
    let mut child_start = body_start;
    let mut prefix = Vec::new();
    if &kind == b"meta" && iso_meta(bytes, body_start, box_end) {
        prefix = bytes.get(body_start..body_start + 4)?.to_vec();
        child_start += 4;
    }
    let mut children = Vec::new();
    let mut p = child_start;
    while p < box_end {
        // Fewer bytes left than a header has, all of them zero: the container's terminator.
        if for_reading
            && box_end - p < 8
            && bytes
                .get(p..box_end)
                .is_some_and(|r| r.iter().all(|&b| b == 0))
        {
            break;
        }
        let (child, next) = parse_at(bytes, p, box_end, Some(&kind), depth + 1, for_reading)?;
        children.push(child);
        p = next;
    }
    Some((Mp4Box::container(kind, children, prefix), box_end))
}

/// ISO `meta` is a full box: 4 bytes of version and flags before its first child. QuickTime's is not.
fn iso_meta(bytes: &[u8], body_start: usize, end: usize) -> bool {
    if body_start + 8 <= end && type_of(bytes, body_start + 4).as_ref() == Some(b"hdlr") {
        return false;
    }
    body_start + 4 <= end
}
