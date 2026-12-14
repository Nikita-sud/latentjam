// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3Codec.kt

use crate::id3_model::{Id3Parse, Id3RawFrame, Id3RawTag, Id3Refusal, Id3Version};

pub const HEADER_SIZE: i32 = 10;
pub const FOOTER_SIZE: i32 = 10;
pub const FRAME_HEADER_SIZE: i32 = 10;

/// Largest value a syncsafe 32-bit field can carry: 28 usable bits.
pub const MAX_SYNCSAFE: i32 = 0x0FFF_FFFF;

pub const FLAG_UNSYNCHRONISED: u8 = 0x80;
pub const FLAG_EXTENDED_HEADER: u8 = 0x40;
pub const FLAG_EXPERIMENTAL: u8 = 0x20;
pub const FLAG_FOOTER: u8 = 0x10;

fn byte(data: &[u8], at: i32) -> Option<u8> {
    usize::try_from(at).ok().and_then(|i| data.get(i).copied())
}

/// True when `data` begins with the three-byte ID3v2 identifier.
pub fn looks_like_tag(data: &[u8]) -> bool {
    data.len() >= 3 && data.get(..3) == Some(b"ID3")
}

/// Total tag length read from the 10-byte header alone: 0 when there is no tag, `None` when
/// `data` is too short or the header is unusable.
pub fn tag_length(data: &[u8]) -> Option<i32> {
    if data.len() < 3 {
        return None;
    }
    if !looks_like_tag(data) {
        return Some(0);
    }
    if data.len() < HEADER_SIZE as usize {
        return None;
    }
    let major = byte(data, 3)?;
    let flags = byte(data, 5)?;
    let size = read_syncsafe(data, 6)?;
    // The footer flag only means anything from 2.4 onwards.
    let footer = if major >= 4 && flags & FLAG_FOOTER != 0 {
        FOOTER_SIZE
    } else {
        0
    };
    Some(HEADER_SIZE + size + footer)
}

/// The flags a version defines.
pub fn known_flags(version: Id3Version) -> u8 {
    match version {
        Id3Version::V2_3 => FLAG_UNSYNCHRONISED | FLAG_EXTENDED_HEADER | FLAG_EXPERIMENTAL,
        Id3Version::V2_4 => {
            FLAG_UNSYNCHRONISED | FLAG_EXTENDED_HEADER | FLAG_EXPERIMENTAL | FLAG_FOOTER
        }
    }
}

pub fn parse(data: &[u8]) -> Id3Parse {
    if !looks_like_tag(data) {
        return Id3Parse::Absent;
    }
    if data.len() < HEADER_SIZE as usize {
        return Id3Parse::Refused(Id3Refusal::Truncated);
    }
    let (Some(major), Some(revision), Some(flags)) = (byte(data, 3), byte(data, 4), byte(data, 5))
    else {
        return Id3Parse::Refused(Id3Refusal::Truncated);
    };
    // $FF is never a valid version byte.
    if major == 0xFF || revision == 0xFF {
        return Id3Parse::Refused(Id3Refusal::UnsupportedVersion);
    }
    let Some(version) = Id3Version::of(major) else {
        return Id3Parse::Refused(Id3Refusal::UnsupportedVersion);
    };
    let Some(size) = read_syncsafe(data, 6) else {
        return Id3Parse::Refused(Id3Refusal::Truncated);
    };
    if flags & FLAG_UNSYNCHRONISED != 0 {
        return Id3Parse::Refused(Id3Refusal::Unsynchronised);
    }
    if flags & !known_flags(version) != 0 {
        return Id3Parse::Refused(Id3Refusal::UnknownHeaderFlags);
    }
    let body_end = HEADER_SIZE + size;
    let footer_size = if version == Id3Version::V2_4 && flags & FLAG_FOOTER != 0 {
        FOOTER_SIZE
    } else {
        0
    };
    let total_length = body_end + footer_size;
    if (data.len() as i64) < i64::from(total_length) {
        return Id3Parse::Refused(Id3Refusal::Truncated);
    }
    if footer_size != 0 && !has_matching_footer(data, body_end) {
        return Id3Parse::Refused(Id3Refusal::BadFooter);
    }
    let mut pos = HEADER_SIZE;
    if flags & FLAG_EXTENDED_HEADER != 0 {
        match skip_extended_header(data, pos, body_end, version) {
            Some(next) => pos = next,
            None => return Id3Parse::Refused(Id3Refusal::BadExtendedHeader),
        }
    }
    match parse_frames(data, pos, body_end, version) {
        Some(frames) => Id3Parse::Parsed(Id3RawTag {
            version,
            header_flags: flags,
            total_length,
            frames,
        }),
        None => Id3Parse::Refused(Id3Refusal::MalformedFrames),
    }
}

/// v2.4's footer is the header reversed in name (`3DI`) and identical in all other fields.
fn has_matching_footer(data: &[u8], offset: i32) -> bool {
    if byte(data, offset) != Some(b'3')
        || byte(data, offset + 1) != Some(b'D')
        || byte(data, offset + 2) != Some(b'I')
    {
        return false;
    }
    (3..FOOTER_SIZE)
        .all(|i| byte(data, offset + i).is_some() && byte(data, offset + i) == byte(data, i))
}

/// The offset just past the extended header.
fn skip_extended_header(data: &[u8], start: i32, end: i32, version: Id3Version) -> Option<i32> {
    if end - start < 4 {
        return None;
    }
    let next = match version {
        Id3Version::V2_3 => {
            let ext_size = read_u32_be(data, start)?;
            if ext_size != 6 && ext_size != 10 {
                return None;
            }
            start + 4 + ext_size as i32
        }
        Id3Version::V2_4 => {
            let ext_size = read_syncsafe(data, start)?;
            if ext_size < 6 {
                return None;
            }
            start + ext_size
        }
    };
    (start..=end).contains(&next).then_some(next)
}

fn parse_frames(
    data: &[u8],
    start: i32,
    end: i32,
    version: Id3Version,
) -> Option<Vec<Id3RawFrame>> {
    let mut frames = Vec::new();
    let mut pos = start;
    while pos < end {
        // Padding begins at the first NUL and must run clean to the end of the tag.
        if end - pos < FRAME_HEADER_SIZE || byte(data, pos)? == 0 {
            return is_all_zero(data, pos, end).then_some(frames);
        }
        let id = read_frame_id(data, pos)?;
        let size = resolve_frame_size(data, pos, end, version)?;
        let body_start = pos + FRAME_HEADER_SIZE;
        let body = data
            .get(body_start as usize..(body_start + size) as usize)?
            .to_vec();
        frames.push(Id3RawFrame {
            id,
            flags: [byte(data, pos + 8)?, byte(data, pos + 9)?],
            body,
        });
        pos = body_start + size;
    }
    Some(frames)
}

/// A frame size: the version's encoding first, the other only when the first does not land on a
/// plausible next frame.
fn resolve_frame_size(data: &[u8], frame_pos: i32, end: i32, version: Id3Version) -> Option<i32> {
    let size_offset = frame_pos + 4;
    let syncsafe = read_syncsafe(data, size_offset);
    let plain = read_u32_be(data, size_offset).and_then(|v| i32::try_from(v).ok());
    let candidates = match version {
        Id3Version::V2_4 => [syncsafe, plain],
        Id3Version::V2_3 => [plain, syncsafe],
    };
    let max_size = end - (frame_pos + FRAME_HEADER_SIZE);
    for size in candidates.into_iter().flatten() {
        if size < 0 || size > max_size {
            continue;
        }
        if is_plausible_boundary(data, frame_pos + FRAME_HEADER_SIZE + size, end) {
            return Some(size);
        }
    }
    None
}

/// True when `next` is the end of the tag, the start of padding, or a frame.
fn is_plausible_boundary(data: &[u8], next: i32, end: i32) -> bool {
    if next > end {
        false
    } else if next == end {
        true
    } else if end - next < FRAME_HEADER_SIZE {
        is_all_zero(data, next, end)
    } else if byte(data, next) == Some(0) {
        is_all_zero(data, next, end)
    } else {
        read_frame_id(data, next).is_some()
    }
}

/// Frame IDs are four characters of `A-Z0-9`.
fn read_frame_id(data: &[u8], at: i32) -> Option<String> {
    let mut id = String::with_capacity(4);
    for i in 0..4 {
        let c = byte(data, at + i)?;
        if !c.is_ascii_uppercase() && !c.is_ascii_digit() {
            return None;
        }
        id.push(char::from(c));
    }
    Some(id)
}

fn is_all_zero(data: &[u8], from: i32, to: i32) -> bool {
    (from..to).all(|i| byte(data, i) == Some(0))
}

/// Total bytes `frames` occupy once serialized, excluding the tag header.
pub fn frame_bytes_length(frames: &[Id3RawFrame]) -> i64 {
    frames.iter().map(|f| f.encoded_size()).sum()
}

/// Writes a complete tag of exactly `total_length` bytes, padding whatever is left after the
/// frames with zeroes. The extended header and footer are not reproduced. `None` when
/// `total_length` cannot hold the frames or overflows the size field.
pub fn serialize(
    version: Id3Version,
    experimental: bool,
    frames: &[Id3RawFrame],
    total_length: i64,
) -> Option<Vec<u8>> {
    let declared_size = total_length - i64::from(HEADER_SIZE);
    if declared_size < frame_bytes_length(frames) {
        return None;
    }
    if declared_size > i64::from(MAX_SYNCSAFE) {
        return None;
    }
    let mut out = vec![0u8; usize::try_from(total_length).ok()?];
    out[..3].copy_from_slice(b"ID3");
    out[3] = version.major();
    out[4] = 0;
    out[5] = if experimental { FLAG_EXPERIMENTAL } else { 0 };
    write_syncsafe(declared_size as i32, &mut out, 6);
    let mut pos = HEADER_SIZE as usize;
    for frame in frames {
        let id = frame.id.as_bytes();
        out.get_mut(pos..pos + 4)?.copy_from_slice(id.get(..4)?);
        let size = frame.body.len();
        match version {
            // Always emit the version's correct encoding, even when the frame was read out of a
            // tag that used the wrong one.
            Id3Version::V2_4 => {
                if size > MAX_SYNCSAFE as usize {
                    return None;
                }
                write_syncsafe(size as i32, &mut out, pos + 4);
            }
            // Kotlin: writeUInt32BE(body.size): the size as an Int.
            Id3Version::V2_3 => write_u32_be(size as i32, &mut out, pos + 4),
        }
        out[pos + 8] = frame.flags[0];
        out[pos + 9] = frame.flags[1];
        let body_start = pos + FRAME_HEADER_SIZE as usize;
        out.get_mut(body_start..body_start + size)?
            .copy_from_slice(&frame.body);
        pos = body_start + size;
    }
    Some(out)
}

/// A syncsafe 32-bit integer; `None` if any high bit is set (or the bytes are not there).
pub fn read_syncsafe(data: &[u8], at: i32) -> Option<i32> {
    let mut value: i32 = 0;
    for i in 0..4 {
        let b = byte(data, at + i)?;
        if b & 0x80 != 0 {
            return None;
        }
        value = (value << 7) | i32::from(b);
    }
    Some(value)
}

pub fn write_syncsafe(value: i32, out: &mut [u8], at: usize) {
    let bytes = [
        ((value >> 21) & 0x7F) as u8,
        ((value >> 14) & 0x7F) as u8,
        ((value >> 7) & 0x7F) as u8,
        (value & 0x7F) as u8,
    ];
    if let Some(target) = out.get_mut(at..at + 4) {
        target.copy_from_slice(&bytes);
    }
}

/// A plain big-endian 32-bit integer, never negative; `None` when the bytes are not there.
pub fn read_u32_be(data: &[u8], at: i32) -> Option<i64> {
    let start = usize::try_from(at).ok()?;
    let b = data.get(start..start + 4)?;
    Some(i64::from(u32::from_be_bytes([b[0], b[1], b[2], b[3]])))
}

pub fn write_u32_be(value: i32, out: &mut [u8], at: usize) {
    if let Some(target) = out.get_mut(at..at + 4) {
        target.copy_from_slice(&value.to_be_bytes());
    }
}
