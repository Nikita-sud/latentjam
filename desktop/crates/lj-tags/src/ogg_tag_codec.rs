// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: OggTagCodec.kt (recognizes, identityComments, parse, comment, coverEntry, read,
// readCover, Base64Codec; plan, audioDigest and inventory are write/verification path)

use crate::checksums::Crc32;
use crate::ogg_pages::{self, OggPage};
use crate::pictures::{CoverTarget, FlacPicture};
use crate::tag_io::Source;
use crate::tag_model::{CoverInfo, CoverPicture, TagFormat, TagRefusal, TagSnapshot};
use crate::vorbis_comments::{self, VorbisComments, VorbisEntry};

const MAGIC: &[u8; 4] = b"OggS";
const OPUS_HEAD: &[u8] = b"OpusHead";
const VORBIS_IDENTIFICATION: &[u8] = b"\x01vorbis";
const PICTURE_KEY: &str = "METADATA_BLOCK_PICTURE";
const MAX_HEADER_PAGES: usize = 4096;
const MAX_HEADER_BYTES: i64 = 64 << 20;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Opus,
    Vorbis,
}

impl Kind {
    fn format(self) -> TagFormat {
        match self {
            Kind::Opus => TagFormat::Opus,
            Kind::Vorbis => TagFormat::Vorbis,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Kind::Opus => "Opus",
            Kind::Vorbis => "Vorbis",
        }
    }

    fn prefix(self) -> &'static [u8] {
        match self {
            Kind::Opus => b"OpusTags",
            Kind::Vorbis => b"\x03vorbis",
        }
    }

    fn header_packets(self) -> usize {
        match self {
            Kind::Opus => 1,
            Kind::Vorbis => 2,
        }
    }
}

#[allow(dead_code)] // the page layout and setup packet serve the write path
struct Layout {
    kind: Kind,
    first: OggPage,
    header_pages: Vec<OggPage>,
    comment: Vec<u8>,
    setup: Option<Vec<u8>>,
    audio_start: i64,
}

/// The decoded comment packet: the block, and what follows it.
#[allow(dead_code)] // the tail serves the write path
struct Comment {
    block: VorbisComments,
    tail: Vec<u8>,
    tail_is_padding: bool,
}

/// The complete packets of the header pages read so far, one page at a time.
#[derive(Default)]
struct HeaderPackets {
    packets: Vec<Vec<u8>>,
    current: Vec<u8>,
    open: bool,
}

impl HeaderPackets {
    fn count(&self) -> usize {
        self.packets.len()
    }

    fn closed(&self) -> bool {
        !self.open
    }

    /// Appends `page`; false when its continuation flag disagrees with the packets so far.
    fn add(&mut self, page: &OggPage) -> bool {
        if page.continues() != self.open {
            return false;
        }
        let mut position = 0usize;
        for &value in &page.lacing {
            let end = position + usize::from(value);
            let Some(part) = page.payload.get(position..end) else {
                return false;
            };
            self.current.extend_from_slice(part);
            position = end;
            self.open = true;
            if value < 255 {
                self.packets.push(std::mem::take(&mut self.current));
                self.open = false;
            }
        }
        true
    }
}

pub fn recognizes(head: &[u8]) -> bool {
    head.len() >= 4 && head.get(..4) == Some(MAGIC)
}

pub fn identity_comments(source: &dyn Source) -> Option<Vec<(String, String)>> {
    let layout = parse(source).ok()?;
    comment(&layout).map(|c| {
        c.block
            .entries
            .iter()
            .map(|e| (e.key(), e.value()))
            .collect()
    })
}

fn parse(source: &dyn Source) -> Result<Layout, TagRefusal> {
    let first = ogg_pages::read_at(source, 0).ok_or(TagRefusal::OggMalformedPages)?;
    if !first.crc_valid {
        return Err(TagRefusal::OggBadPageCrc);
    }
    if !first.is_beginning() || first.continues() {
        return Err(TagRefusal::OggMalformedPages);
    }
    let (identification, closed) =
        ogg_pages::packets(std::slice::from_ref(&first)).ok_or(TagRefusal::OggMalformedPages)?;
    if !closed || identification.len() != 1 {
        return Err(TagRefusal::OggMalformedPages);
    }
    let id_packet = identification
        .first()
        .ok_or(TagRefusal::OggMalformedPages)?;
    let kind = if id_packet.starts_with(OPUS_HEAD) {
        Kind::Opus
    } else if id_packet.starts_with(VORBIS_IDENTIFICATION) {
        Kind::Vorbis
    } else {
        return Err(TagRefusal::OggUnknownCodec);
    };
    let mut pages: Vec<OggPage> = Vec::new();
    let mut header = HeaderPackets::default();
    let mut offset = first.size();
    loop {
        let Some(page) = ogg_pages::read_at(source, offset) else {
            let magic = source.read(offset, 4);
            let cut = offset + ogg_pages::HEADER_SIZE > source.length()
                || magic.as_deref() == Some(MAGIC.as_slice());
            return Err(if cut {
                TagRefusal::Truncated
            } else {
                TagRefusal::OggMalformedPages
            });
        };
        if page.serial != first.serial || page.is_beginning() {
            return Err(TagRefusal::OggMultipleStreams);
        }
        if !page.crc_valid {
            return Err(TagRefusal::OggBadPageCrc);
        }
        offset += page.size();
        let added = header.add(&page);
        pages.push(page);
        if !added {
            return Err(TagRefusal::OggMalformedPages);
        }
        if header.count() > kind.header_packets() {
            return Err(TagRefusal::OggMalformedPages);
        }
        if header.count() == kind.header_packets() {
            // Audio must start on a fresh page.
            if !header.closed() {
                return Err(TagRefusal::OggMalformedPages);
            }
            // A rewrite numbers header pages on from the first one; a gap among them would move.
            if pages
                .windows(2)
                .any(|w| w[1].sequence != w[0].sequence.wrapping_add(1))
            {
                return Err(TagRefusal::OggMalformedPages);
            }
            let mut packets = header.packets.into_iter();
            let comment = packets.next().unwrap_or_default();
            let setup = packets.next();
            return Ok(Layout {
                kind,
                first,
                header_pages: pages,
                comment,
                setup,
                audio_start: offset,
            });
        }
        if pages.len() > MAX_HEADER_PAGES || offset > MAX_HEADER_BYTES {
            return Err(TagRefusal::OggMalformedPages);
        }
    }
}

fn comment(layout: &Layout) -> Option<Comment> {
    let packet = &layout.comment;
    let prefix = layout.kind.prefix();
    if !packet.starts_with(prefix) {
        return None;
    }
    let (block, end) = VorbisComments::decode(packet, prefix.len())?;
    match layout.kind {
        // RFC 7845 §5.2: data after the comments whose first byte has its low bit set must be kept.
        Kind::Opus => {
            let tail = packet.get(end..).unwrap_or(&[]).to_vec();
            let tail_is_padding = tail.first().is_none_or(|&b| b & 1 == 0);
            Some(Comment {
                block,
                tail,
                tail_is_padding,
            })
        }
        // Vorbis ends with a framing bit; anything after it is undefined, so only zeros are padding.
        Kind::Vorbis => {
            let framing = *packet.get(end)?;
            if framing & 1 == 0 {
                return None;
            }
            let tail = packet.get(end + 1..).unwrap_or(&[]).to_vec();
            let tail_is_padding = tail.iter().all(|&b| b == 0);
            Some(Comment {
                block,
                tail,
                tail_is_padding,
            })
        }
    }
}

/// (entry index, picture) of the cover among the METADATA_BLOCK_PICTURE entries.
fn cover_entry(entries: &[(usize, &VorbisEntry)]) -> Option<(usize, FlacPicture)> {
    let mut pictures: Vec<(usize, FlacPicture)> = entries
        .iter()
        .filter(|(_, e)| e.key() == PICTURE_KEY)
        .filter_map(|(i, e)| {
            Base64Codec::decode(&e.value())
                .and_then(|b| FlacPicture::decode(&b))
                .map(|p| (*i, p))
        })
        .collect();
    let types: Vec<i32> = pictures.iter().map(|(_, p)| p.kind).collect();
    CoverTarget::index(&types).map(|i| pictures.swap_remove(i))
}

fn refused(source: &dyn Source, reason: TagRefusal) -> TagSnapshot {
    let opus = ogg_pages::read_at(source, 0).is_none_or(|p| p.payload.starts_with(OPUS_HEAD));
    if opus {
        TagSnapshot::refused(TagFormat::Opus, "Opus", reason)
    } else {
        TagSnapshot::refused(TagFormat::Vorbis, "Vorbis", reason)
    }
}

pub fn read(source: &dyn Source) -> TagSnapshot {
    let layout = match parse(source) {
        Err(reason) => return refused(source, reason),
        Ok(layout) => layout,
    };
    let Some(comment) = comment(&layout) else {
        return refused(source, TagRefusal::OggMalformedPages);
    };
    let entries = &comment.block.entries;
    let indexed: Vec<(usize, &VorbisEntry)> = entries.iter().enumerate().collect();
    let cover = cover_entry(&indexed);
    let next = cover.as_ref().and_then(|(chosen, _)| {
        // Kotlin filters by index, so the remaining entries are numbered afresh.
        let rest: Vec<(usize, &VorbisEntry)> = entries
            .iter()
            .enumerate()
            .filter(|&(i, _)| i != *chosen)
            .map(|(_, e)| e)
            .enumerate()
            .collect();
        cover_entry(&rest)
    });
    let picture_entries: Vec<&VorbisEntry> =
        entries.iter().filter(|e| e.key() == PICTURE_KEY).collect();
    let mut pictures: Vec<i64> = picture_entries
        .iter()
        .map(|e| {
            Base64Codec::decode(&e.value())
                .and_then(|b| FlacPicture::decode(&b))
                .map_or_else(|| Crc32::of(&e.raw), |p| Crc32::of(&p.data))
        })
        .collect();
    pictures.sort_unstable();
    let kind = layout.kind;
    vorbis_comments::read_fields(entries).to_snapshot(
        kind.format(),
        kind.label(),
        cover.as_ref().map(|(_, p)| CoverInfo::of(&p.data, &p.mime)),
        picture_entries.len() as i32 - i32::from(cover.is_some()),
        next.as_ref().map(|(_, p)| CoverInfo::of(&p.data, &p.mime)),
        pictures,
    )
}

pub fn read_cover(source: &dyn Source) -> Option<CoverPicture> {
    let layout = parse(source).ok()?;
    let comment = comment(&layout)?;
    let indexed: Vec<(usize, &VorbisEntry)> = comment.block.entries.iter().enumerate().collect();
    cover_entry(&indexed).map(|(_, p)| CoverPicture {
        bytes: p.data,
        mime: p.mime,
    })
}

/// RFC 4648 base64 (standard alphabet), for METADATA_BLOCK_PICTURE. Padding optional on input.
pub struct Base64Codec;

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

impl Base64Codec {
    pub fn encode(bytes: &[u8]) -> String {
        let symbol = |n: u32| char::from(ALPHABET[(n & 63) as usize]);
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        let mut chunks = bytes.chunks_exact(3);
        for c in &mut chunks {
            let n = (u32::from(c[0]) << 16) | (u32::from(c[1]) << 8) | u32::from(c[2]);
            out.push(symbol(n >> 18));
            out.push(symbol(n >> 12));
            out.push(symbol(n >> 6));
            out.push(symbol(n));
        }
        match chunks.remainder() {
            [a] => {
                let n = u32::from(*a) << 16;
                out.push(symbol(n >> 18));
                out.push(symbol(n >> 12));
                out.push_str("==");
            }
            [a, b] => {
                let n = (u32::from(*a) << 16) | (u32::from(*b) << 8);
                out.push(symbol(n >> 18));
                out.push(symbol(n >> 12));
                out.push(symbol(n >> 6));
                out.push('=');
            }
            _ => {}
        }
        out
    }

    /// The decoded bytes, or `None` for any character outside the alphabet or an impossible length.
    pub fn decode(text: &str) -> Option<Vec<u8>> {
        let clean = text.trim_end_matches('=');
        // Kotlin counts UTF-16 units; any non-ASCII unit fails below whatever the count.
        if crate::kt::len16(clean) % 4 == 1 {
            return None;
        }
        let mut out = Vec::with_capacity(clean.len() * 3 / 4);
        let mut buffer: u32 = 0;
        let mut bits = 0;
        for c in clean.chars() {
            let value = ALPHABET.iter().position(|&a| u32::from(a) == c as u32)? as u32;
            buffer = (buffer << 6) | value;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((buffer >> bits) as u8);
                buffer &= (1 << bits) - 1;
            }
        }
        Some(out)
    }
}
