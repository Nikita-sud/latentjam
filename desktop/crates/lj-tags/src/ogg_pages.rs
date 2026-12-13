// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: OggPages.kt (OggPage, readAt, packets; serialize, layout, lacingOf, minimumPages and
// OggRenumberer are write path)

use crate::checksums::ogg_crc;
use crate::tag_io::{ByteArraySink, Source};

pub const HEADER_SIZE: i64 = 27;
const MAGIC: &[u8; 4] = b"OggS";

/// One Ogg page as found in a file. `crc_valid` says whether its stored checksum matches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OggPage {
    pub offset: i64,
    pub header_type: u8,
    pub granule: i64,
    pub serial: i32,
    pub sequence: i32,
    pub lacing: Vec<u8>,
    pub payload: Vec<u8>,
    pub crc_valid: bool,
}

impl OggPage {
    pub fn size(&self) -> i64 {
        HEADER_SIZE + self.lacing.len() as i64 + self.payload.len() as i64
    }

    pub fn is_beginning(&self) -> bool {
        self.header_type & 0x02 != 0
    }

    pub fn continues(&self) -> bool {
        self.header_type & 0x01 != 0
    }
}

/// The page at `offset`, or `None` when the bytes there are not a whole version-0 Ogg page.
pub fn read_at(source: &dyn Source, offset: i64) -> Option<OggPage> {
    let header = source.read(offset, HEADER_SIZE)?;
    if header.get(..4)? != MAGIC || *header.get(4)? != 0 {
        return None;
    }
    let segments = i64::from(*header.get(26)?);
    let lacing = source.read(offset + HEADER_SIZE, segments)?;
    let payload_size: i64 = lacing.iter().map(|&v| i64::from(v)).sum();
    let payload = source.read(offset + HEADER_SIZE + segments, payload_size)?;
    let mut whole = Vec::with_capacity(header.len() + lacing.len() + payload.len());
    whole.extend_from_slice(&header);
    whole.extend_from_slice(&lacing);
    whole.extend_from_slice(&payload);
    let stored = le32(&whole, 22)?;
    whole.get_mut(22..26)?.copy_from_slice(&[0, 0, 0, 0]);
    Some(OggPage {
        offset,
        header_type: *header.get(5)?,
        granule: le64(&header, 6)?,
        serial: le32(&header, 14)?,
        sequence: le32(&header, 18)?,
        lacing,
        payload,
        crc_valid: ogg_crc(&whole) as i32 == stored,
    })
}

/// The complete packets in `pages` and whether the last page closes its last packet; `None` when a
/// page's continuation flag disagrees with the packet state.
pub fn packets(pages: &[OggPage]) -> Option<(Vec<Vec<u8>>, bool)> {
    let mut packets = Vec::new();
    let mut current = ByteArraySink::default();
    let mut open = false;
    for page in pages {
        if page.continues() != open {
            return None;
        }
        let mut position = 0usize;
        for &value in &page.lacing {
            let end = position + usize::from(value);
            current.write(page.payload.get(position..end)?);
            position = end;
            open = true;
            if value < 255 {
                packets.push(current.to_byte_array());
                current.reset();
                open = false;
            }
        }
    }
    Some((packets, !open))
}

pub fn le32(b: &[u8], at: usize) -> Option<i32> {
    let x = b.get(at..at + 4)?;
    Some(i32::from_le_bytes([x[0], x[1], x[2], x[3]]))
}

pub fn le64(b: &[u8], at: usize) -> Option<i64> {
    let x = b.get(at..at + 8)?;
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(x);
    Some(i64::from_le_bytes(bytes))
}
