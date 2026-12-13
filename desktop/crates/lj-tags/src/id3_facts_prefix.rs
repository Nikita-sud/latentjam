// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3FactsPrefix.kt

use crate::id3_codec::{self, FLAG_EXTENDED_HEADER, FLAG_FOOTER, FLAG_UNSYNCHRONISED, FOOTER_SIZE};
use crate::id3_model::Id3Version;
use crate::tag_io::{ByteArraySink, Source};

/// Every frame the facts mapping reads; nothing else is loaded.
const KEPT: [&str; 10] = [
    "TALB", "TCON", "TPE1", "TPE2", "TDOR", "TORY", "TDRC", "TYER", "TLAN", "TXXX",
];

const HEADER: i32 = id3_codec::HEADER_SIZE;
const FRAME_HEADER: i32 = id3_codec::FRAME_HEADER_SIZE;
const ZERO_CHUNK: i32 = 64 * 1024;

/// The tag at the head of the file reduced to the text frames the facts read, re-serialized
/// unchanged; `None` when the parser would not accept the tag or it is longer than `max_tag_length`.
pub fn read(source: &dyn Source, max_tag_length: i32) -> Option<Vec<u8>> {
    let header = source.read(0, i64::from(HEADER))?;
    if !id3_codec::looks_like_tag(&header) {
        return None;
    }
    let tag_length = id3_codec::tag_length(&header)?;
    if tag_length <= HEADER
        || tag_length > max_tag_length
        || source.length() < i64::from(tag_length)
    {
        return None;
    }
    let major = *header.get(3)?;
    let revision = *header.get(4)?;
    if major == 0xFF || revision == 0xFF {
        return None;
    }
    let version = Id3Version::of(major)?;
    let flags = *header.get(5)?;
    if flags & FLAG_UNSYNCHRONISED != 0 {
        return None;
    }
    if flags & !id3_codec::known_flags(version) != 0 {
        return None;
    }
    let size = id3_codec::read_syncsafe(&header, 6)?;
    let end = HEADER + size;
    if version == Id3Version::V2_4 && flags & FLAG_FOOTER != 0 {
        let footer = source.read(i64::from(end), i64::from(FOOTER_SIZE))?;
        if footer.get(..3)? != b"3DI" {
            return None;
        }
        if footer.get(3..10)? != header.get(3..10)? {
            return None;
        }
    }
    let mut pos = HEADER;
    if flags & FLAG_EXTENDED_HEADER != 0 {
        if end - pos < 4 {
            return None;
        }
        let field = source.read(i64::from(pos), 4)?;
        let next = match version {
            Id3Version::V2_3 => {
                let ext_size = id3_codec::read_u32_be(&field, 0)?;
                if ext_size != 6 && ext_size != 10 {
                    return None;
                }
                pos + 4 + ext_size as i32
            }
            Id3Version::V2_4 => {
                let ext_size = id3_codec::read_syncsafe(&field, 0)?;
                if ext_size < 6 {
                    return None;
                }
                pos + ext_size
            }
        };
        if !(pos..=end).contains(&next) {
            return None;
        }
        pos = next;
    }
    let mut kept = ByteArraySink::default();
    while pos < end {
        if end - pos < FRAME_HEADER {
            if !all_zero(source, pos, end) {
                return None;
            }
            break;
        }
        let frame = source.read(i64::from(pos), i64::from(FRAME_HEADER))?;
        if *frame.first()? == 0 {
            if !all_zero(source, pos, end) {
                return None;
            }
            break;
        }
        let id = frame_id(&frame)?;
        let frame_size = resolve_frame_size(source, &frame, pos, end, version)?;
        if KEPT.contains(&id.as_str()) {
            let body = source.read(i64::from(pos + FRAME_HEADER), i64::from(frame_size))?;
            let mut out = [0u8; FRAME_HEADER as usize];
            out[..4].copy_from_slice(frame.get(..4)?);
            match version {
                Id3Version::V2_4 => id3_codec::write_syncsafe(frame_size, &mut out, 4),
                Id3Version::V2_3 => id3_codec::write_u32_be(frame_size, &mut out, 4),
            }
            out[8] = *frame.get(8)?;
            out[9] = *frame.get(9)?;
            kept.write(&out);
            kept.write(&body);
        }
        pos += FRAME_HEADER + frame_size;
    }
    let kept_size = i32::try_from(kept.size()).ok()?;
    let mut reduced = vec![0u8; HEADER as usize];
    reduced[..6].copy_from_slice(header.get(..6)?);
    // No extended header and no footer: the reduced tag is header and frames alone.
    reduced[5] = flags & !(FLAG_EXTENDED_HEADER | FLAG_FOOTER);
    id3_codec::write_syncsafe(kept_size, &mut reduced, 6);
    reduced.extend_from_slice(&kept.into_bytes());
    Some(reduced)
}

/// The version's size encoding first, the other only if it lands.
fn resolve_frame_size(
    source: &dyn Source,
    frame: &[u8],
    frame_pos: i32,
    end: i32,
    version: Id3Version,
) -> Option<i32> {
    let syncsafe = id3_codec::read_syncsafe(frame, 4);
    let plain = id3_codec::read_u32_be(frame, 4).and_then(|v| i32::try_from(v).ok());
    let candidates = match version {
        Id3Version::V2_4 => [syncsafe, plain],
        Id3Version::V2_3 => [plain, syncsafe],
    };
    let max_size = end - (frame_pos + FRAME_HEADER);
    for size in candidates.into_iter().flatten() {
        if size < 0 || size > max_size {
            continue;
        }
        if is_plausible_boundary(source, frame_pos + FRAME_HEADER + size, end) {
            return Some(size);
        }
    }
    None
}

fn is_plausible_boundary(source: &dyn Source, next: i32, end: i32) -> bool {
    if next > end {
        return false;
    }
    if next == end {
        return true;
    }
    if end - next < FRAME_HEADER {
        return all_zero(source, next, end);
    }
    let Some(head) = source.read(i64::from(next), i64::from(FRAME_HEADER)) else {
        return false;
    };
    if head.first() == Some(&0) {
        return all_zero(source, next, end);
    }
    frame_id(&head).is_some()
}

fn frame_id(data: &[u8]) -> Option<String> {
    let id = data.get(..4)?;
    id.iter()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        .then(|| id.iter().map(|&c| char::from(c)).collect())
}

/// Padding check over `[from, to)`, a bounded chunk at a time.
fn all_zero(source: &dyn Source, from: i32, to: i32) -> bool {
    let mut at = from;
    while at < to {
        let count = ZERO_CHUNK.min(to - at);
        let Some(chunk) = source.read(i64::from(at), i64::from(count)) else {
            return false;
        };
        if chunk.iter().any(|&b| b != 0) {
            return false;
        }
        at += count;
    }
    true
}
