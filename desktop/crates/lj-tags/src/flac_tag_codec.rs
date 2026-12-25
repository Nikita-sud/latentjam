// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: FlacTagCodec.kt

//! FLAC: `fLaC`, STREAMINFO, metadata blocks, audio frames.
//!
//! The whole metadata region is rebuilt to its current size whenever it fits (comments and the
//! cover rewritten, every other block byte for byte, the rest handed to PADDING), so the audio never
//! moves. Only a region that cannot hold the edit is laid out anew, with `SPARE_BYTES` spare.

use crate::checksums::{flac_crc8, Crc32};
use crate::genre_tags;
use crate::pictures::{CoverTarget, FlacPicture};
use crate::tag_io::Source;
use crate::tag_model::{
    CoverEdit, CoverInfo, CoverPicture, TagEdits, TagFormat, TagRefusal, TagSnapshot,
};
use crate::vorbis_comments::{self, VorbisComments, VorbisEntry, VorbisFieldValues};
use crate::write_plan::{self, OutputSegment, WritePlan, SPARE_BYTES};

const MAGIC: &[u8; 4] = b"fLaC";
const STREAMINFO: u8 = 0;
const PADDING: u8 = 1;
const MAX_BLOCK: usize = 0xFF_FFFF;
const NEW_VENDOR: &[u8] = b"LatentJam";
const VORBIS_COMMENT: u8 = 4;
const PICTURE: u8 = 6;
const INVALID: u8 = 127;
const STREAMINFO_LENGTH: i64 = 34;
const MAX_BLOCKS: usize = 10_000;
/// Sync, two coded bytes, a sample number of up to 7 bytes, a block size and a sample rate of up
/// to 2 bytes each, and the checksum.
const MAX_FRAME_HEADER: i64 = 16;

#[derive(Clone)]
struct Block {
    kind: u8,
    body: Vec<u8>,
}

struct Layout {
    blocks: Vec<Block>,
    audio_start: i64,
}

/// The decoded comments and cover; `target_block` indexes `Layout::blocks`.
struct Parts {
    comments: Option<VorbisComments>,
    target: Option<FlacPicture>,
    target_block: Option<usize>,
    /// The picture that would become the cover if `target` were removed.
    next: Option<FlacPicture>,
}

pub fn recognizes(head: &[u8]) -> bool {
    head.len() >= 4 && head.get(..4) == Some(MAGIC)
}

fn block_header(header: &[u8]) -> Option<(bool, u8, i64)> {
    let h = header.get(..4)?;
    let length = (i64::from(h[1]) << 16) | (i64::from(h[2]) << 8) | i64::from(h[3]);
    Some((h[0] & 0x80 != 0, h[0] & 0x7F, length))
}

/// Strict comment boundaries, skipping picture bodies instead of allocating them.
pub fn identity_comments(source: &dyn Source) -> Option<Vec<(String, String)>> {
    let mut position: i64 = 4;
    let mut comments: Option<Vec<(String, String)>> = None;
    for index in 0..MAX_BLOCKS {
        let header = source.read(position, 4)?;
        let (last, kind, length) = block_header(&header)?;
        if kind == INVALID
            || length > source.length() - position - 4
            || (index == 0 && (kind != STREAMINFO || length != STREAMINFO_LENGTH))
            || (index != 0 && kind == STREAMINFO)
        {
            return None;
        }
        if kind == VORBIS_COMMENT {
            if comments.is_some() {
                return None;
            }
            let bytes = source.read(position + 4, length)?;
            let (block, end) = VorbisComments::decode(&bytes, 0)?;
            if end != bytes.len() {
                return None;
            }
            comments = Some(block.entries.iter().map(|e| (e.key(), e.value())).collect());
        }
        position += 4 + length;
        if last {
            return Some(comments.unwrap_or_default());
        }
    }
    None
}

fn parse(source: &dyn Source) -> Result<Layout, TagRefusal> {
    let magic = source.read(0, 4).ok_or(TagRefusal::Truncated)?;
    if !recognizes(&magic) {
        return Err(TagRefusal::UnsupportedFormat);
    }
    let mut blocks: Vec<Block> = Vec::new();
    let mut position: i64 = 4;
    loop {
        let header = source.read(position, 4).ok_or(TagRefusal::Truncated)?;
        let (last, kind, length) = block_header(&header).ok_or(TagRefusal::Truncated)?;
        if kind == INVALID {
            return Err(TagRefusal::FlacMalformedMetadata);
        }
        if blocks.is_empty() && (kind != STREAMINFO || length != STREAMINFO_LENGTH) {
            return Err(TagRefusal::FlacStreaminfoNotFirst);
        }
        if !blocks.is_empty() && kind == STREAMINFO {
            return Err(TagRefusal::FlacMalformedMetadata);
        }
        let body = source
            .read(position + 4, length)
            .ok_or(TagRefusal::Truncated)?;
        blocks.push(Block { kind, body });
        position += 4 + length;
        if last {
            break;
        }
        if blocks.len() > MAX_BLOCKS {
            return Err(TagRefusal::FlacMalformedMetadata);
        }
    }
    if blocks.iter().filter(|b| b.kind == VORBIS_COMMENT).count() > 1 {
        return Err(TagRefusal::FlacMalformedMetadata);
    }
    Ok(Layout {
        blocks,
        audio_start: position,
    })
}

/// Whether a whole FLAC frame header, checksum included, stands at the start of `b`.
fn is_frame_header(b: &[u8]) -> bool {
    frame_header_length(b)
        .is_some_and(|n| b.get(..n).map(flac_crc8) == b.get(n).copied() && n < b.len())
}

/// The length of the frame header at the start of `b` without its checksum; `None` when a field
/// holds what the format forbids.
fn frame_header_length(b: &[u8]) -> Option<usize> {
    let h = b.get(..5)?;
    let (block_size, sample_rate) = (h[2] >> 4, h[2] & 0x0F);
    let (channels, bits) = (h[3] >> 4, (h[3] >> 1) & 0x07);
    if h[0] != 0xFF
        || h[1] & 0xFE != 0xF8
        || block_size == 0
        || sample_rate == 15
        || channels > 10
        || bits == 3
        || h[3] & 1 != 0
    {
        return None;
    }
    // The frame or sample number, coded as UTF-8 codes a character.
    let number = match h[4].leading_ones() {
        0 => 1,
        n @ 2..=7 => n as usize,
        _ => return None,
    };
    if b.get(5..4 + number)?.iter().any(|x| x & 0xC0 != 0x80) {
        return None;
    }
    let size_bytes = match block_size {
        6 => 1,
        7 => 2,
        _ => 0,
    };
    let rate_bytes = match sample_rate {
        12 => 1,
        13 | 14 => 2,
        _ => 0,
    };
    Some(4 + number + size_bytes + rate_bytes)
}

/// Whether the block lengths can be trusted to end where the sound begins. A damaged length puts
/// the end inside the sound or before it, and everything up to there is written over: so a frame
/// must begin there (or the file end), and none may lie in the padding.
fn sound_is_where_the_blocks_end(source: &dyn Source, layout: &Layout) -> bool {
    let left = source.length() - layout.audio_start;
    let at_the_end = left == 0
        || source
            .read(layout.audio_start, left.min(MAX_FRAME_HEADER))
            .is_some_and(|head| is_frame_header(&head));
    at_the_end
        && !layout
            .blocks
            .iter()
            .filter(|b| b.kind == PADDING)
            .any(|b| (0..b.body.len()).any(|i| b.body[i] == 0xFF && is_frame_header(&b.body[i..])))
}

/// [`parse`] for writing and for checking what was written.
fn parse_to_write(source: &dyn Source) -> Result<Layout, TagRefusal> {
    let layout = parse(source)?;
    if !sound_is_where_the_blocks_end(source, &layout) {
        return Err(TagRefusal::FlacMalformedMetadata);
    }
    Ok(layout)
}

/// `None` when the comment block does not decode to exactly its own length.
fn parts(layout: &Layout) -> Option<Parts> {
    let comments = match layout.blocks.iter().find(|b| b.kind == VORBIS_COMMENT) {
        None => None,
        Some(block) => {
            let (decoded, end) = VorbisComments::decode(&block.body, 0)?;
            if end != block.body.len() {
                return None;
            }
            Some(decoded)
        }
    };
    let mut pictures: Vec<(usize, FlacPicture)> = layout
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| b.kind == PICTURE)
        .filter_map(|(i, b)| FlacPicture::decode(&b.body).map(|p| (i, p)))
        .collect();
    let types: Vec<i32> = pictures.iter().map(|(_, p)| p.kind).collect();
    let chosen = CoverTarget::index(&types).map(|i| pictures.remove(i));
    let next = match &chosen {
        None => None,
        Some(_) => {
            let rest_types: Vec<i32> = pictures.iter().map(|(_, p)| p.kind).collect();
            CoverTarget::index(&rest_types).map(|i| pictures.swap_remove(i).1)
        }
    };
    Some(Parts {
        comments,
        target_block: chosen.as_ref().map(|(i, _)| *i),
        target: chosen.map(|(_, p)| p),
        next,
    })
}

/// The tags as the editor shows and keeps them: a list of values whole.
pub fn read(source: &dyn Source) -> TagSnapshot {
    read_with(source, vorbis_comments::read_fields)
}

/// The tags as the library takes them ([`vorbis_comments::read_first_values`]), of a file the
/// editor leaves alone what can be read, still refused.
pub fn read_first_values(source: &dyn Source) -> TagSnapshot {
    let tags = read_with(source, vorbis_comments::read_first_values);
    // Refused for where its sound begins alone, it has its fields already.
    let refused_whole = |reason| tags == TagSnapshot::refused(TagFormat::Flac, "FLAC", reason);
    if !tags.refusal.is_some_and(refused_whole) {
        return tags;
    }
    genre_tags::refused_comments(source, tags)
}

fn read_with(source: &dyn Source, fields: fn(&[VorbisEntry]) -> VorbisFieldValues) -> TagSnapshot {
    let layout = match parse(source) {
        Err(reason) => return TagSnapshot::refused(TagFormat::Flac, "FLAC", reason),
        Ok(layout) => layout,
    };
    let Some(parts) = parts(&layout) else {
        return TagSnapshot::refused(TagFormat::Flac, "FLAC", TagRefusal::FlacMalformedMetadata);
    };
    let picture_count = layout.blocks.iter().filter(|b| b.kind == PICTURE).count() as i32;
    let mut pictures: Vec<i64> = layout
        .blocks
        .iter()
        .filter(|b| b.kind == PICTURE)
        .map(|b| {
            FlacPicture::decode(&b.body).map_or_else(|| Crc32::of(&b.body), |p| Crc32::of(&p.data))
        })
        .collect();
    pictures.sort_unstable();
    let entries = parts.comments.map(|c| c.entries).unwrap_or_default();
    let refusal = (!sound_is_where_the_blocks_end(source, &layout))
        .then_some(TagRefusal::FlacMalformedMetadata);
    let snapshot = fields(&entries).to_snapshot(
        TagFormat::Flac,
        "FLAC",
        parts
            .target
            .as_ref()
            .map(|p| CoverInfo::of(&p.data, &p.mime)),
        picture_count - i32::from(parts.target.is_some()),
        parts.next.as_ref().map(|p| CoverInfo::of(&p.data, &p.mime)),
        pictures,
    );
    TagSnapshot {
        refusal,
        ..snapshot
    }
}

pub fn read_cover(source: &dyn Source) -> Option<CoverPicture> {
    let layout = parse(source).ok()?;
    parts(&layout)?.target.map(|p| CoverPicture {
        bytes: p.data,
        mime: p.mime,
    })
}

pub fn plan(source: &dyn Source, edits: &TagEdits) -> WritePlan {
    let normalized = edits.normalized();
    if normalized.is_empty() {
        return WritePlan::NoChange;
    }
    if let Some(refusal) = write_plan::edit_refusal(&normalized) {
        return WritePlan::Refused(refusal);
    }
    let layout = match parse_to_write(source) {
        Err(reason) => return WritePlan::Refused(reason),
        Ok(layout) => layout,
    };
    let Some(parts) = parts(&layout) else {
        return WritePlan::Refused(TagRefusal::FlacMalformedMetadata);
    };
    let blocks = rebuild(&layout, &parts, &normalized);
    if blocks.iter().any(|b| b.body.len() > MAX_BLOCK) {
        return WritePlan::Refused(TagRefusal::FlacBlockTooLarge);
    }

    let unchanged: Vec<&Block> = layout.blocks.iter().filter(|b| b.kind != PADDING).collect();
    if unchanged.len() == blocks.len()
        && unchanged
            .iter()
            .zip(&blocks)
            .all(|(a, b)| a.kind == b.kind && a.body == b.body)
    {
        return WritePlan::NoChange;
    }

    let region = layout.audio_start - 4;
    let remainder = region - blocks.iter().map(|b| 4 + b.body.len() as i64).sum::<i64>();
    if remainder == 0 || remainder >= 4 {
        let Some(old_region) = source.read(4, region) else {
            return WritePlan::Refused(TagRefusal::Truncated);
        };
        let new_region = if remainder == 0 {
            serialize(&blocks)
        } else {
            let mut all = blocks;
            all.extend(padding_blocks(remainder));
            serialize(&all)
        };
        return write_plan::patch_or_no_change(
            4,
            &old_region,
            &new_region,
            source.length(),
            source.length(),
        );
    }
    let mut all = blocks;
    all.extend(padding_blocks(4 + i64::from(SPARE_BYTES)));
    let mut head = MAGIC.to_vec();
    head.extend(serialize(&all));
    WritePlan::StreamingRewrite(vec![
        OutputSegment::Bytes(head),
        OutputSegment::Copy {
            source_offset: layout.audio_start,
            length: source.length() - layout.audio_start,
        },
    ])
}

/// Every non-padding block in order, with comments and the cover replaced as `edits` say.
fn rebuild(layout: &Layout, parts: &Parts, edits: &TagEdits) -> Vec<Block> {
    let old_entries = parts
        .comments
        .as_ref()
        .map(|c| c.entries.clone())
        .unwrap_or_default();
    let entries = vorbis_comments::apply_fields(&old_entries, edits);
    let comment_body = if parts.comments.is_some() || !entries.is_empty() {
        let vendor = parts
            .comments
            .as_ref()
            .map_or_else(|| NEW_VENDOR.to_vec(), |c| c.vendor.clone());
        Some(VorbisComments { vendor, entries }.encode())
    } else {
        None
    };
    let cover = &edits.cover;
    let new_picture = match cover {
        CoverEdit::Replace { bytes, mime } => {
            FlacPicture::front_cover(bytes, mime).map(|picture| FlacPicture {
                kind: FlacPicture::FRONT_COVER,
                mime: picture.mime,
                description: parts
                    .target
                    .as_ref()
                    .map(|t| t.description.clone())
                    .unwrap_or_default(),
                width: picture.width,
                height: picture.height,
                depth: picture.depth,
                colors: 0,
                data: picture.data,
            })
        }
        _ => None,
    };
    let mut out: Vec<Block> = Vec::with_capacity(layout.blocks.len() + 2);
    let mut comment_placed = false;
    let mut picture_placed = false;
    for (index, block) in layout.blocks.iter().enumerate() {
        if block.kind == PADDING {
            continue;
        } else if block.kind == VORBIS_COMMENT {
            if let Some(body) = &comment_body {
                out.push(Block {
                    kind: VORBIS_COMMENT,
                    body: body.clone(),
                });
            }
            comment_placed = true;
        } else if Some(index) == parts.target_block && *cover != CoverEdit::Keep {
            if let Some(p) = &new_picture {
                out.push(Block {
                    kind: PICTURE,
                    body: p.encode(),
                });
            }
            picture_placed = true;
        } else {
            out.push(block.clone());
        }
    }
    if !comment_placed {
        if let Some(body) = comment_body {
            // STREAMINFO is always first, so index 1 exists.
            out.insert(
                1.min(out.len()),
                Block {
                    kind: VORBIS_COMMENT,
                    body,
                },
            );
        }
    }
    if !picture_placed {
        if let Some(p) = new_picture {
            let after_comments = out
                .iter()
                .position(|b| b.kind == VORBIS_COMMENT)
                .map_or(1, |i| i + 1);
            out.insert(
                after_comments.min(out.len()),
                Block {
                    kind: PICTURE,
                    body: p.encode(),
                },
            );
        }
    }
    out
}

/// PADDING blocks occupying exactly `bytes` (headers included); `bytes` is 0 or at least 4.
fn padding_blocks(bytes: i64) -> Vec<Block> {
    let mut out = Vec::new();
    let mut left = bytes;
    let max = MAX_BLOCK as i64;
    while left > 0 {
        let body = if left - 4 <= max {
            left - 4
        } else {
            max.min(left - 8)
        };
        out.push(Block {
            kind: PADDING,
            body: vec![0; body as usize],
        });
        left -= 4 + body;
    }
    out
}

fn serialize(blocks: &[Block]) -> Vec<u8> {
    let mut out = Vec::with_capacity(blocks.iter().map(|b| 4 + b.body.len()).sum());
    for (i, block) in blocks.iter().enumerate() {
        let last = if i + 1 == blocks.len() { 0x80 } else { 0 };
        let size = block.body.len();
        out.push(last | block.kind);
        out.push((size >> 16) as u8);
        out.push((size >> 8) as u8);
        out.push(size as u8);
        out.extend_from_slice(&block.body);
    }
    out
}

/// CRC-32 over exactly the bytes no edit may change (the audio); `None` when unreadable.
pub fn audio_digest(source: &dyn Source) -> Option<i64> {
    let layout = parse_to_write(source).ok()?;
    write_plan::crc32_range(
        source,
        layout.audio_start,
        source.length() - layout.audio_start,
    )
}

/// An identity for everything the editor does not own, in file order.
pub fn inventory(source: &dyn Source) -> Vec<String> {
    let Ok(layout) = parse(source) else {
        return Vec::new();
    };
    let Some(parts) = parts(&layout) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    // The vendor string is checked by its own test: a file without comments gains one on its first edit.
    if let Some(comments) = &parts.comments {
        for entry in &comments.entries {
            if !vorbis_comments::is_managed(&entry.key()) {
                out.push(vorbis_comments::inventory_entry(entry));
            }
        }
    }
    // Pictures are pinned by TagSnapshot.pictures, which also knows which one an edit changes.
    for block in &layout.blocks {
        if block.kind != PADDING && block.kind != VORBIS_COMMENT && block.kind != PICTURE {
            out.push(format!("block{}:{}", block.kind, Crc32::of(&block.body)));
        }
    }
    out
}
