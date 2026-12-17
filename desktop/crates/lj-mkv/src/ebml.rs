// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! EBML (RFC 8794): variable-size integers, element headers, element values, and the element
//! IDs of RFC 9559 this crate uses.

use std::io::{Read, Seek};

use crate::io::Src;
use crate::{damaged, Result};

// EBML header (RFC 8794 section 11.2).
pub const EBML: u32 = 0x1A45_DFA3;
pub const EBML_MAX_ID_LENGTH: u32 = 0x42F2;
pub const EBML_MAX_SIZE_LENGTH: u32 = 0x42F3;
pub const DOC_TYPE: u32 = 0x4282;
// Global elements.
pub const VOID: u32 = 0xEC;
pub const CRC32: u32 = 0xBF;

// Matroska (RFC 9559 section 5.1).
pub const SEGMENT: u32 = 0x1853_8067;
pub const SEEK_HEAD: u32 = 0x114D_9B74;
pub const SEEK: u32 = 0x4DBB;
pub const SEEK_ID: u32 = 0x53AB;
pub const SEEK_POSITION: u32 = 0x53AC;
pub const INFO: u32 = 0x1549_A966;
pub const TIMESTAMP_SCALE: u32 = 0x2A_D7B1;
pub const DURATION: u32 = 0x4489;
pub const TITLE: u32 = 0x7BA9;
pub const TRACKS: u32 = 0x1654_AE6B;
pub const TRACK_ENTRY: u32 = 0xAE;
pub const TRACK_NUMBER: u32 = 0xD7;
pub const TRACK_UID: u32 = 0x73C5;
pub const TRACK_TYPE: u32 = 0x83;
pub const FLAG_ENABLED: u32 = 0xB9;
pub const FLAG_DEFAULT: u32 = 0x88;
pub const CODEC_ID: u32 = 0x86;
pub const CODEC_PRIVATE: u32 = 0x63A2;
pub const CODEC_DELAY: u32 = 0x56AA;
pub const SEEK_PRE_ROLL: u32 = 0x56BB;
pub const DEFAULT_DURATION: u32 = 0x23_E383;
pub const NAME: u32 = 0x536E;
pub const AUDIO: u32 = 0xE1;
pub const SAMPLING_FREQUENCY: u32 = 0xB5;
pub const OUTPUT_SAMPLING_FREQUENCY: u32 = 0x78B5;
pub const CHANNELS: u32 = 0x9F;
pub const BIT_DEPTH: u32 = 0x6264;
pub const CONTENT_ENCODINGS: u32 = 0x6D80;
pub const CONTENT_ENCODING: u32 = 0x6240;
pub const CONTENT_ENCODING_SCOPE: u32 = 0x5032;
pub const CONTENT_COMPRESSION: u32 = 0x5034;
pub const CONTENT_COMP_ALGO: u32 = 0x4254;
pub const CONTENT_COMP_SETTINGS: u32 = 0x4255;
pub const CONTENT_ENCRYPTION: u32 = 0x5035;
pub const CLUSTER: u32 = 0x1F43_B675;
pub const TIMESTAMP: u32 = 0xE7;
pub const SIMPLE_BLOCK: u32 = 0xA3;
pub const BLOCK_GROUP: u32 = 0xA0;
pub const BLOCK: u32 = 0xA1;
pub const BLOCK_DURATION: u32 = 0x9B;
pub const DISCARD_PADDING: u32 = 0x75A2;
pub const CUES: u32 = 0x1C53_BB6B;
pub const CUE_POINT: u32 = 0xBB;
pub const CUE_TIME: u32 = 0xB3;
pub const CUE_TRACK_POSITIONS: u32 = 0xB7;
pub const CUE_TRACK: u32 = 0xF7;
pub const CUE_CLUSTER_POSITION: u32 = 0xF1;
pub const ATTACHMENTS: u32 = 0x1941_A469;
pub const ATTACHED_FILE: u32 = 0x61A7;
pub const FILE_DESCRIPTION: u32 = 0x467E;
pub const FILE_NAME: u32 = 0x466E;
pub const FILE_MEDIA_TYPE: u32 = 0x4660;
pub const FILE_DATA: u32 = 0x465C;
pub const FILE_UID: u32 = 0x46AE;
pub const CHAPTERS: u32 = 0x1043_A770;
pub const TAGS: u32 = 0x1254_C367;
pub const TAG: u32 = 0x7373;
pub const TARGETS: u32 = 0x63C0;
pub const TARGET_TYPE_VALUE: u32 = 0x68CA;
pub const TAG_TRACK_UID: u32 = 0x63C5;
pub const TAG_EDITION_UID: u32 = 0x63C9;
pub const TAG_CHAPTER_UID: u32 = 0x63C4;
pub const TAG_ATTACHMENT_UID: u32 = 0x63C6;
pub const SIMPLE_TAG: u32 = 0x67C8;
pub const TAG_NAME: u32 = 0x45A3;
pub const TAG_LANGUAGE: u32 = 0x447A;
pub const TAG_DEFAULT: u32 = 0x4484;
pub const TAG_STRING: u32 = 0x4487;
pub const TAG_BINARY: u32 = 0x4485;

/// The Segment's children (level 1): an unknown-size Cluster ends at any of these.
pub const LEVEL1: [u32; 8] = [
    SEEK_HEAD,
    INFO,
    TRACKS,
    CLUSTER,
    CUES,
    ATTACHMENTS,
    CHAPTERS,
    TAGS,
];

/// The longest element header: a 4-byte ID and an 8-byte size.
pub const MAX_HEADER: usize = 12;

/// An element header: ID (marker bits kept, as the specifications write IDs), data size
/// (`None` = unknown), where the element starts and where its data starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub id: u32,
    pub size: Option<u64>,
    pub start: u64,
    pub data: u64,
}

impl Header {
    /// End of the data, capped at `limit`; `limit` itself for an unknown size.
    pub fn end_within(&self, limit: u64) -> u64 {
        match self.size {
            Some(s) => self.data.saturating_add(s).min(limit),
            None => limit,
        }
    }

    /// True when the element's stated end lies past `limit` (cut off or lying).
    pub fn overruns(&self, limit: u64) -> bool {
        self.size
            .is_some_and(|s| self.data.checked_add(s).is_none_or(|e| e > limit))
    }
}

/// Why an element header could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderError {
    /// The bytes ended inside the header.
    Short,
    /// Not a valid header (a zero length descriptor, an ID longer than 4 bytes).
    Invalid,
}

/// Parses an element ID: 1 to 4 bytes, the marker kept. Returns the ID and its length.
pub fn parse_id(b: &[u8]) -> std::result::Result<(u32, usize), HeaderError> {
    let first = *b.first().ok_or(HeaderError::Short)?;
    let len = first.leading_zeros() as usize + 1;
    if len > 4 {
        return Err(HeaderError::Invalid);
    }
    let bytes = b.get(..len).ok_or(HeaderError::Short)?;
    let id = bytes.iter().fold(0u32, |a, &x| (a << 8) | x as u32);
    Ok((id, len))
}

/// Parses a data size: 1 to 8 bytes; all value bits set means "unknown" (`None`).
pub fn parse_size(b: &[u8]) -> std::result::Result<(Option<u64>, usize), HeaderError> {
    let first = *b.first().ok_or(HeaderError::Short)?;
    let len = first.leading_zeros() as usize + 1;
    if len > 8 {
        return Err(HeaderError::Invalid);
    }
    let bytes = b.get(..len).ok_or(HeaderError::Short)?;
    let mask = if len == 8 { 0 } else { 0xFFu8 >> len };
    let mut v = (first & mask) as u64;
    for &x in &bytes[1..] {
        v = (v << 8) | x as u64;
    }
    let all_ones = if len == 8 {
        v == (1u64 << 56) - 1
    } else {
        v == (1u64 << (7 * len)) - 1
    };
    Ok((if all_ones { None } else { Some(v) }, len))
}

/// A variable-size integer used inside block headers (track number, lace sizes): the same
/// coding as a size, where all ones is an ordinary value.
pub fn parse_vint(b: &[u8]) -> Option<(u64, usize)> {
    let first = *b.first()?;
    let len = first.leading_zeros() as usize + 1;
    if len > 8 {
        return None;
    }
    let bytes = b.get(..len)?;
    let mask = if len == 8 { 0 } else { 0xFFu8 >> len };
    let mut v = (first & mask) as u64;
    for &x in &bytes[1..] {
        v = (v << 8) | x as u64;
    }
    Some((v, len))
}

/// Parses a whole header from `b`, which starts at file offset `start`.
pub fn parse_header(b: &[u8], start: u64) -> std::result::Result<Header, HeaderError> {
    let (id, il) = parse_id(b)?;
    let (size, sl) = parse_size(b.get(il..).ok_or(HeaderError::Short)?)?;
    Ok(Header {
        id,
        size,
        start,
        data: start + (il + sl) as u64,
    })
}

/// Reads the header at `pos`. `Ok(None)` when the file ends inside it (or at `pos`).
pub(crate) fn read_header<R: Read + Seek>(src: &mut Src<R>, pos: u64) -> Result<Option<Header>> {
    let b = src.peek(pos, MAX_HEADER)?;
    match parse_header(b, pos) {
        Ok(h) => Ok(Some(h)),
        Err(HeaderError::Short) => Ok(None),
        Err(HeaderError::Invalid) => Err(damaged("invalid element header")),
    }
}

/// An unsigned integer value (0 to 8 bytes, big-endian; longer values keep their low bytes).
pub fn uint(b: &[u8]) -> u64 {
    b.iter().fold(0u64, |a, &x| (a << 8) | x as u64)
}

/// A signed integer value (two's complement, 0 to 8 bytes).
pub fn int(b: &[u8]) -> i64 {
    match b.len() {
        0 => 0,
        n if n >= 8 => uint(b) as i64,
        n => {
            let shift = 64 - 8 * n as u32;
            ((uint(b) << shift) as i64) >> shift
        }
    }
}

/// A float value (0, 4 or 8 bytes); `None` for other lengths.
pub fn float(b: &[u8]) -> Option<f64> {
    match b.len() {
        0 => Some(0.0),
        4 => Some(f32::from_be_bytes([b[0], b[1], b[2], b[3]]) as f64),
        8 => Some(f64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ])),
        _ => None,
    }
}

/// A string value: UTF-8 (ASCII strings are UTF-8 too), cut at the first NUL (padding).
pub fn string(b: &[u8]) -> String {
    let end = b.iter().position(|&x| x == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

/// The children of an element body held in memory: (id, data). Stops at the first header that
/// does not parse or whose size runs past the body (the rest is damaged), and at an
/// unknown-size child (not allowed below level 1).
pub fn children(body: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    let mut pos = 0usize;
    std::iter::from_fn(move || {
        let rest = body.get(pos..)?;
        let h = parse_header(rest, 0).ok()?;
        let size = usize::try_from(h.size?).ok()?;
        let data_at = h.data as usize;
        let data = rest.get(data_at..data_at.checked_add(size)?)?;
        pos += data_at + size;
        Some((h.id, data))
    })
}

/// The DocType of an EBML header at the start of `head`, when one is there in full.
pub fn doc_type_of(head: &[u8]) -> Option<String> {
    let h = parse_header(head, 0).ok()?;
    if h.id != EBML {
        return None;
    }
    let size = usize::try_from(h.size?).ok()?;
    let body = head.get(h.data as usize..(h.data as usize).checked_add(size)?)?;
    children(body)
        .find(|&(id, _)| id == DOC_TYPE)
        .map(|(_, v)| string(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vints_and_unknown_sizes() {
        assert_eq!(parse_id(&[0x1A, 0x45, 0xDF, 0xA3]), Ok((EBML, 4)));
        assert_eq!(parse_id(&[0xA3]), Ok((0xA3, 1)));
        assert_eq!(parse_id(&[0x08]), Err(HeaderError::Invalid));
        assert_eq!(parse_id(&[0x1A, 0x45]), Err(HeaderError::Short));
        assert_eq!(parse_size(&[0x81]), Ok((Some(1), 1)));
        assert_eq!(parse_size(&[0xFF]), Ok((None, 1)));
        assert_eq!(parse_size(&[0x40, 0x02]), Ok((Some(2), 2)));
        assert_eq!(parse_size(&[0x7F, 0xFF]), Ok((None, 2)));
        assert_eq!(
            parse_size(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]),
            Ok((None, 8))
        );
        assert_eq!(
            parse_size(&[0x01, 0, 0, 0, 1, 0, 0, 0]),
            Ok((Some(1 << 24), 8))
        );
        assert_eq!(parse_size(&[0x00, 1]), Err(HeaderError::Invalid));
        assert_eq!(parse_vint(&[0xFF]), Some((127, 1)));
    }

    #[test]
    fn values() {
        assert_eq!(uint(&[]), 0);
        assert_eq!(uint(&[1, 0]), 256);
        assert_eq!(int(&[0xFF]), -1);
        assert_eq!(int(&[0xFF, 0x38]), -200);
        assert_eq!(int(&[0x7F]), 127);
        assert_eq!(float(&48000f32.to_be_bytes()), Some(48000.0));
        assert_eq!(float(&44100f64.to_be_bytes()), Some(44100.0));
        assert_eq!(float(&[1, 2, 3]), None);
        assert_eq!(string(b"webm\0\0"), "webm");
    }
}
