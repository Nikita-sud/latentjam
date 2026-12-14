// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: OggPages.kt (OggPage, OggPages, OggRenumberer)

use crate::checksums::ogg_crc;
use crate::tag_io::{ByteArraySink, Source};
use crate::tag_model::TagRefusal;
use crate::write_plan::{ByteSink, StreamError, StreamPass, StreamTransform};

pub const HEADER_SIZE: i64 = 27;
pub const MAX_SEGMENTS: usize = 255;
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

pub fn put_le32(b: &mut [u8], at: usize, value: i32) {
    if let Some(x) = b.get_mut(at..at + 4) {
        x.copy_from_slice(&value.to_le_bytes());
    }
}

pub fn put_le64(b: &mut [u8], at: usize, value: i64) {
    if let Some(x) = b.get_mut(at..at + 8) {
        x.copy_from_slice(&value.to_le_bytes());
    }
}

/// One whole page, its checksum computed.
pub fn serialize(
    header_type: u8,
    granule: i64,
    serial: i32,
    sequence: i32,
    lacing: &[u8],
    payload: &[u8],
) -> Vec<u8> {
    let mut out = vec![0u8; HEADER_SIZE as usize + lacing.len() + payload.len()];
    out[..4].copy_from_slice(MAGIC);
    out[4] = 0;
    out[5] = header_type;
    put_le64(&mut out, 6, granule);
    put_le32(&mut out, 14, serial);
    put_le32(&mut out, 18, sequence);
    // Kotlin: lacing.size.toByte(); a laid-out page never holds more than 255 segments.
    out[26] = lacing.len() as u8;
    let lacing_end = HEADER_SIZE as usize + lacing.len();
    out[HEADER_SIZE as usize..lacing_end].copy_from_slice(lacing);
    out[lacing_end..].copy_from_slice(payload);
    let crc = ogg_crc(&out) as i32;
    put_le32(&mut out, 22, crc);
    out
}

/// Lacing for one packet: a 255 per full segment, then the remainder (0 for an exact multiple).
pub fn lacing_of(length: usize) -> Vec<u8> {
    let full = length / 255;
    let mut out = vec![255u8; full];
    out.push((length % 255) as u8);
    out
}

/// One laid-out page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageContent {
    pub lacing: Vec<u8>,
    pub payload: Vec<u8>,
    /// The page begins in the middle of a packet.
    pub continues: bool,
    /// At least one packet ends on this page.
    pub completes_packet: bool,
}

/// `packets` laced into exactly `page_count` pages of 1-255 segments each, split as evenly as
/// possible with any extra segment going to the earlier pages; `None` when that many pages
/// cannot hold them.
pub fn layout(packets: &[Vec<u8>], page_count: usize) -> Option<Vec<PageContent>> {
    // Each segment: which packet, where in it, how long, and whether it closes the packet.
    let mut packet_of = Vec::new();
    let mut offset_of = Vec::new();
    let mut length_of = Vec::new();
    let mut closes = Vec::new();
    for (index, packet) in packets.iter().enumerate() {
        let lacing = lacing_of(packet.len());
        let mut offset = 0usize;
        for (i, &value) in lacing.iter().enumerate() {
            packet_of.push(index);
            offset_of.push(offset);
            length_of.push(usize::from(value));
            closes.push(i + 1 == lacing.len());
            offset += usize::from(value);
        }
    }
    let total = length_of.len();
    if page_count == 0
        || total < page_count
        || total as u64 > page_count as u64 * MAX_SEGMENTS as u64
    {
        return None;
    }
    // Balanced, front-loaded: the first (total % page_count) pages carry one extra segment.
    let base = total / page_count;
    let remainder = total % page_count;
    let mut pages = Vec::with_capacity(page_count);
    let mut index = 0usize;
    for page in 0..page_count {
        let take = base + usize::from(page < remainder);
        let mut payload = Vec::with_capacity((index..index + take).map(|s| length_of[s]).sum());
        for s in index..index + take {
            let packet = packets.get(packet_of[s])?;
            payload.extend_from_slice(packet.get(offset_of[s]..offset_of[s] + length_of[s])?);
        }
        pages.push(PageContent {
            lacing: (0..take).map(|i| length_of[index + i] as u8).collect(),
            payload,
            continues: index > 0 && !closes[index - 1],
            completes_packet: (index..index + take).any(|s| closes[s]),
        });
        index += take;
    }
    Some(pages)
}

pub fn minimum_pages(packets: &[Vec<u8>]) -> usize {
    let segments: usize = packets.iter().map(|p| p.len() / 255 + 1).sum();
    segments.div_ceil(MAX_SEGMENTS)
}

/// Streams pages through with sequence numbers shifted by `sequence_delta` and checksums
/// recomputed: what every page after the header needs when the header gains or loses pages.
pub struct OggRenumberer {
    serial: i32,
    sequence_delta: i32,
}

impl OggRenumberer {
    pub fn new(serial: i32, sequence_delta: i32) -> OggRenumberer {
        OggRenumberer {
            serial,
            sequence_delta,
        }
    }
}

impl StreamTransform for OggRenumberer {
    fn start(&self) -> Box<dyn StreamPass> {
        Box::new(RenumberPass {
            serial: self.serial,
            sequence_delta: self.sequence_delta,
            buffer: Vec::with_capacity(1 << 16),
        })
    }
}

struct RenumberPass {
    serial: i32,
    sequence_delta: i32,
    buffer: Vec<u8>,
}

impl RenumberPass {
    fn drain(&mut self, sink: &mut dyn ByteSink) -> Result<(), StreamError> {
        let header = HEADER_SIZE as usize;
        let mut start = 0usize;
        let size = self.buffer.len();
        while size - start >= header {
            let b = &self.buffer;
            if &b[start..start + 4] != MAGIC || b[start + 4] != 0 {
                return Err(StreamError::Refused(TagRefusal::OggMalformedPages));
            }
            let segments = usize::from(b[start + 26]);
            if size - start < header + segments {
                break;
            }
            let payload: usize = b[start + header..start + header + segments]
                .iter()
                .map(|&v| usize::from(v))
                .sum();
            let page_size = header + segments + payload;
            if size - start < page_size {
                break;
            }
            let mut page = b[start..start + page_size].to_vec();
            let stored = le32(&page, 22).unwrap_or(0);
            put_le32(&mut page, 22, 0);
            if ogg_crc(&page) as i32 != stored {
                return Err(StreamError::Refused(TagRefusal::OggBadPageCrc));
            }
            if le32(&page, 14) != Some(self.serial) {
                return Err(StreamError::Refused(TagRefusal::OggMultipleStreams));
            }
            let sequence = le32(&page, 18)
                .unwrap_or(0)
                .wrapping_add(self.sequence_delta);
            put_le32(&mut page, 18, sequence);
            let crc = ogg_crc(&page) as i32;
            put_le32(&mut page, 22, crc);
            sink.write(&page)?;
            start += page_size;
        }
        if start > 0 {
            self.buffer.drain(..start);
        }
        Ok(())
    }
}

impl StreamPass for RenumberPass {
    fn process(&mut self, chunk: &[u8], sink: &mut dyn ByteSink) -> Result<(), StreamError> {
        self.buffer.extend_from_slice(chunk);
        self.drain(sink)
    }

    fn finish(&mut self, sink: &mut dyn ByteSink) -> Result<(), StreamError> {
        self.drain(sink)?;
        if !self.buffer.is_empty() {
            return Err(StreamError::Refused(TagRefusal::OggMalformedPages));
        }
        Ok(())
    }
}
