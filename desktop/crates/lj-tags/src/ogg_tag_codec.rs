// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: OggTagCodec.kt

//! Opus and Vorbis in Ogg: an identification page, then the comment packet (and, for Vorbis, the
//! setup packet), then audio pages.
//!
//! The comment packet is rebuilt and laced into the same pages with the same byte total whenever
//! its discardable padding allows: only those pages are rewritten and every audio page keeps its
//! sequence number. Otherwise the header is laid out anew and every later page is renumbered.
//!
//! Accepted deviation (as in Kotlin): a chained stream is not refused by `read` or `plan`. An
//! in-place edit changes only the first link's comments; a rewrite stops mid-stream on the next
//! link (`OggMultipleStreams`) before anything is replaced.

use std::rc::Rc;

use crate::checksums::Crc32;
use crate::genre_tags;
use crate::ogg_pages::{self, OggPage, OggRenumberer, PageContent};
use crate::pictures::{CoverTarget, FlacPicture};
use crate::tag_io::Source;
use crate::tag_model::{
    CoverEdit, CoverInfo, CoverPicture, TagEdits, TagFormat, TagRefusal, TagSnapshot,
};
use crate::vorbis_comments::{self, VorbisComments, VorbisEntry, VorbisFieldValues};
use crate::write_plan::{self, OutputSegment, WritePlan, SPARE_BYTES};

/// Separates the digest of bytes that are no page from the pages before them.
const NOT_A_PAGE: &[u8] = b"not a page";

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

struct Layout {
    kind: Kind,
    first: OggPage,
    header_pages: Vec<OggPage>,
    comment: Vec<u8>,
    setup: Option<Vec<u8>>,
    audio_start: i64,
}

/// The decoded comment packet: the block, and what follows it.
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
    parse_pages(source, true)
}

/// [`parse`]; without `checksums`, for a reader that changes nothing, a damaged page is taken as it is.
fn parse_pages(source: &dyn Source, checksums: bool) -> Result<Layout, TagRefusal> {
    let first = ogg_pages::read_at(source, 0).ok_or(TagRefusal::OggMalformedPages)?;
    if checksums && !first.crc_valid {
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
        if checksums && !page.crc_valid {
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

/// The tags as the editor shows and keeps them: a list of values whole.
pub fn read(source: &dyn Source) -> TagSnapshot {
    read_with(source, vorbis_comments::read_fields)
}

/// The tags as the library takes them ([`vorbis_comments::read_first_values`]), of a file the
/// editor leaves alone what can be read, still refused.
pub fn read_first_values(source: &dyn Source) -> TagSnapshot {
    let tags = read_with(source, vorbis_comments::read_first_values);
    if tags.editable() {
        return tags;
    }
    genre_tags::refused_comments(source, tags)
}

fn read_with(source: &dyn Source, fields: fn(&[VorbisEntry]) -> VorbisFieldValues) -> TagSnapshot {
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
    fields(entries).to_snapshot(
        kind.format(),
        kind.label(),
        cover.as_ref().map(|(_, p)| CoverInfo::of(&p.data, &p.mime)),
        picture_entries.len() as i32 - i32::from(cover.is_some()),
        next.as_ref().map(|(_, p)| CoverInfo::of(&p.data, &p.mime)),
        pictures,
    )
}

pub fn read_cover(source: &dyn Source) -> Option<CoverPicture> {
    cover_in(&parse(source).ok()?)
}

/// The cover of a file refused for the checksum of a page, for a reader that changes nothing.
pub fn read_refused_cover(source: &dyn Source) -> Option<CoverPicture> {
    cover_in(&parse_pages(source, false).ok()?)
}

fn cover_in(layout: &Layout) -> Option<CoverPicture> {
    let comment = comment(layout)?;
    let indexed: Vec<(usize, &VorbisEntry)> = comment.block.entries.iter().enumerate().collect();
    cover_entry(&indexed).map(|(_, p)| CoverPicture {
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
    let layout = match parse(source) {
        Err(reason) => return WritePlan::Refused(reason),
        Ok(layout) => layout,
    };
    let Some(comment) = comment(&layout) else {
        return WritePlan::Refused(TagRefusal::OggMalformedPages);
    };
    let before = &comment.block.entries;
    let Some(after) = apply_cover(
        vorbis_comments::apply_fields(before, &normalized),
        &normalized.cover,
    ) else {
        return WritePlan::Refused(TagRefusal::PlanInconsistent);
    };
    if before.len() == after.len() && before.iter().zip(&after).all(|(a, b)| a.raw == b.raw) {
        return WritePlan::NoChange;
    }

    let kind = layout.kind;
    let mut body = kind.prefix().to_vec();
    body.extend(
        VorbisComments {
            vendor: comment.block.vendor.clone(),
            entries: after,
        }
        .encode(),
    );
    if kind == Kind::Vorbis {
        body.push(1);
    }
    let preserved: Option<&[u8]> = if comment.tail_is_padding {
        None
    } else {
        Some(&comment.tail)
    };
    let minimum = body.len() + preserved.map_or(0, <[u8]>::len);
    let page_count = layout.header_pages.len();
    let header_bytes: i64 = layout.header_pages.iter().map(OggPage::size).sum();
    let setup_cost = layout.setup.as_ref().map_or(0, |s| cost(s.len()));
    let target = header_bytes - ogg_pages::HEADER_SIZE * page_count as i64 - setup_cost;

    let in_place_length = match preserved {
        None => packet_length_for(target, minimum),
        Some(_) => Some(minimum).filter(|&m| cost(m) == target),
    };
    if let Some(length) = in_place_length {
        let packet = match preserved {
            Some(tail) => [body.as_slice(), tail].concat(),
            None => {
                let mut p = body.clone();
                p.resize(length, 0);
                p
            }
        };
        let mut packets = vec![packet];
        packets.extend(layout.setup.iter().cloned());
        if let Some(pages) = ogg_pages::layout(&packets, page_count) {
            let Some(old) = source.read(layout.first.size(), header_bytes) else {
                return WritePlan::Refused(TagRefusal::Truncated);
            };
            return write_plan::patch_or_no_change(
                layout.first.size(),
                &old,
                &header_pages(&layout, &pages),
                source.length(),
                source.length(),
            );
        }
    }

    let packet = match preserved {
        Some(tail) => [body.as_slice(), tail].concat(),
        None => {
            let mut p = body;
            p.resize(p.len() + SPARE_BYTES as usize, 0);
            p
        }
    };
    let mut packets = vec![packet];
    packets.extend(layout.setup.iter().cloned());
    let count = ogg_pages::minimum_pages(&packets);
    let Some(pages) = ogg_pages::layout(&packets, count) else {
        return WritePlan::Refused(TagRefusal::OggMalformedPages);
    };
    let delta = count as i64 - page_count as i64;
    let rest = source.length() - layout.audio_start;
    let audio = if delta == 0 {
        OutputSegment::Copy {
            source_offset: layout.audio_start,
            length: rest,
        }
    } else {
        // Kotlin's Int arithmetic: the page counts are bounded far below 2^31.
        OutputSegment::Transformed {
            source_offset: layout.audio_start,
            length: rest,
            transform: Rc::new(OggRenumberer::new(layout.first.serial, delta as i32)),
        }
    };
    WritePlan::StreamingRewrite(vec![
        OutputSegment::Copy {
            source_offset: 0,
            length: layout.first.size(),
        },
        OutputSegment::Bytes(header_pages(&layout, &pages)),
        audio,
    ])
}

/// Bytes a packet of `length` occupies in pages: its payload plus its lacing values.
fn cost(length: usize) -> i64 {
    length as i64 + (length / 255) as i64 + 1
}

/// The packet length at least `minimum` whose [`cost`] is exactly `target`, or `None`.
fn packet_length_for(target: i64, minimum: usize) -> Option<usize> {
    if target < cost(minimum) {
        return None;
    }
    // Kotlin: (target * 255 / 256).toInt(); the header region is at most 64 MiB, so it fits.
    let estimate = (target * 255 / 256) as i32;
    let low = (minimum as i64).max(i64::from(estimate) - 3);
    let high = i64::from(estimate) + 3;
    (low..=high)
        .map(|l| l as usize)
        .find(|&length| cost(length) == target)
}

fn header_pages(layout: &Layout, pages: &[PageContent]) -> Vec<u8> {
    let mut out = Vec::new();
    let first_sequence = layout.header_pages.first().map_or(0, |p| p.sequence);
    for (i, content) in pages.iter().enumerate() {
        out.extend(ogg_pages::serialize(
            u8::from(content.continues),
            if content.completes_packet { 0 } else { -1 },
            layout.first.serial,
            first_sequence.wrapping_add(i as i32),
            &content.lacing,
            &content.payload,
        ));
    }
    out
}

/// The cover edit applied to the entries; `None` only for a replacement that does not probe,
/// which the edit checks rule out first (Kotlin's `checkNotNull` throws there).
fn apply_cover(entries: Vec<VorbisEntry>, cover: &CoverEdit) -> Option<Vec<VorbisEntry>> {
    if *cover == CoverEdit::Keep {
        return Some(entries);
    }
    let indexed: Vec<(usize, &VorbisEntry)> = entries.iter().enumerate().collect();
    let target = cover_entry(&indexed);
    match cover {
        CoverEdit::Keep => Some(entries),
        CoverEdit::Remove => Some(match target {
            None => entries,
            Some((index, _)) => entries
                .into_iter()
                .enumerate()
                .filter(|&(i, _)| i != index)
                .map(|(_, e)| e)
                .collect(),
        }),
        CoverEdit::Replace { bytes, mime } => {
            let base = FlacPicture::front_cover(bytes, mime)?;
            let picture = FlacPicture {
                kind: FlacPicture::FRONT_COVER,
                mime: base.mime,
                description: target
                    .as_ref()
                    .map(|(_, p)| p.description.clone())
                    .unwrap_or_default(),
                width: base.width,
                height: base.height,
                depth: base.depth,
                colors: 0,
                data: base.data,
            };
            let entry = VorbisEntry::of(PICTURE_KEY, &Base64Codec::encode(&picture.encode()));
            let mut out = entries;
            match target {
                None => out.push(entry),
                Some((index, _)) => out[index] = entry,
            }
            Some(out)
        }
    }
}

/// Every audio page as a renumbering rewrite must leave it: its fields and data, whether its
/// checksum holds, and its step from the previous page's sequence number. Bytes after the last
/// whole page are digested as they are, so an editable stream always has a digest.
pub fn audio_digest(source: &dyn Source) -> Option<i64> {
    let layout = parse(source).ok()?;
    let mut crc = Crc32::new();
    let mut fields = [0u8; 18];
    let mut previous = layout.header_pages.last()?.sequence;
    let mut offset = layout.audio_start;
    while offset < source.length() {
        let Some(page) = ogg_pages::read_at(source, offset) else {
            crc.update(NOT_A_PAGE);
            let rest = write_plan::crc32_range(source, offset, source.length() - offset)?;
            crc.update(&rest.to_le_bytes());
            break;
        };
        fields[0] = page.header_type;
        ogg_pages::put_le64(&mut fields, 1, page.granule);
        ogg_pages::put_le32(&mut fields, 9, page.serial);
        ogg_pages::put_le32(&mut fields, 13, page.sequence.wrapping_sub(previous));
        fields[17] = u8::from(page.crc_valid);
        previous = page.sequence;
        crc.update(&fields);
        crc.update(&page.lacing);
        crc.update(&page.payload);
        offset += page.size();
    }
    Some(crc.value())
}

/// An identity for everything the editor does not own, in file order.
pub fn inventory(source: &dyn Source) -> Vec<String> {
    let Ok(layout) = parse(source) else {
        return Vec::new();
    };
    let Some(comment) = comment(&layout) else {
        return Vec::new();
    };
    let mut out = vec![format!(
        "identification:{}",
        Crc32::of(&layout.first.payload)
    )];
    if let Some(setup) = &layout.setup {
        out.push(format!("setup:{}", Crc32::of(setup)));
    }
    out.push(format!("vendor:{}", Crc32::of(&comment.block.vendor)));
    // Pictures are pinned by TagSnapshot.pictures, which also knows which one an edit changes.
    for entry in &comment.block.entries {
        let key = entry.key();
        if !vorbis_comments::is_managed(&key) && key != PICTURE_KEY {
            out.push(vorbis_comments::inventory_entry(entry));
        }
    }
    if !comment.tail_is_padding {
        out.push(format!("tail:{}", Crc32::of(&comment.tail)));
    }
    out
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
