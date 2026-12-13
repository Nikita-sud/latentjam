// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: FlacTagCodec.kt (recognizes, identityComments, parse, parts, read, readCover; plan,
// rebuild, padding, serialize, audioDigest and inventory are write/verification path)

use crate::checksums::Crc32;
use crate::pictures::{CoverTarget, FlacPicture};
use crate::tag_io::Source;
use crate::tag_model::{CoverInfo, CoverPicture, TagFormat, TagRefusal, TagSnapshot};
use crate::vorbis_comments::{self, VorbisComments};

const MAGIC: &[u8; 4] = b"fLaC";
const STREAMINFO: u8 = 0;
const VORBIS_COMMENT: u8 = 4;
const PICTURE: u8 = 6;
const INVALID: u8 = 127;
const STREAMINFO_LENGTH: i64 = 34;
const MAX_BLOCKS: usize = 10_000;

struct Block {
    kind: u8,
    body: Vec<u8>,
}

struct Layout {
    blocks: Vec<Block>,
    #[allow(dead_code)] // where the audio starts: the write path's
    audio_start: i64,
}

/// The decoded comments and cover; `target_block` indexes `Layout::blocks`.
struct Parts {
    comments: Option<VorbisComments>,
    target: Option<FlacPicture>,
    #[allow(dead_code)] // which block an edit replaces: the write path's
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

pub fn read(source: &dyn Source) -> TagSnapshot {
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
    vorbis_comments::read_fields(&entries).to_snapshot(
        TagFormat::Flac,
        "FLAC",
        parts
            .target
            .as_ref()
            .map(|p| CoverInfo::of(&p.data, &p.mime)),
        picture_count - i32::from(parts.target.is_some()),
        parts.next.as_ref().map(|p| CoverInfo::of(&p.data, &p.mime)),
        pictures,
    )
}

pub fn read_cover(source: &dyn Source) -> Option<CoverPicture> {
    let layout = parse(source).ok()?;
    parts(&layout)?.target.map(|p| CoverPicture {
        bytes: p.data,
        mime: p.mime,
    })
}
