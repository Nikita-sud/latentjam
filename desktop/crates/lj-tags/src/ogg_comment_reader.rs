// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The comments of an Ogg stream (Opus or Vorbis) for readers that change nothing.
//!
//! An Ogg cover is one of the comments, as base64 text, and may stand before all others. So the
//! comment packet is followed page by page, and a picture is passed over by its length, its pages
//! unread. At any moment one page (64 KiB at most) and the comments kept are held.
//!
//! More forgiving than [`crate::ogg_tag_codec`], which must write the header back: checksums and
//! page numbers are not looked at, pages of other streams are passed over, and a header cut short
//! gives what came before the cut. Of several streams one after another only the first is read.

use crate::genre_tags::{ByteSource, INCOMPLETE, MAX_COMMENT_BLOCK, MAX_COMMENT_COUNT};
use crate::kt;

const MAGIC: &[u8; 4] = b"OggS";
const HEADER_SIZE: usize = 27;
/// How far into the file the comments may begin: the first pages of every stream come before.
const MAX_SEARCH_BYTES: i64 = 512 * 1024;
/// The tag codec's own bound of a header; no real cover comes near it.
const MAX_HEADER_BYTES: i64 = 64 << 20;
/// A header of [`MAX_HEADER_BYTES`] in full pages is a thousand of them; pages that hold next to
/// nothing must come to an end too.
const MAX_PAGES: usize = 1 << 16;
/// A name is looked for in this many bytes; no name known here is as long.
const MAX_KEY_BYTES: i64 = 256;
/// All comments kept together: twice the longest one.
const MAX_KEPT_BYTES: i64 = 2 * MAX_COMMENT_BLOCK;

/// What the comment packet of Opus and of Vorbis begins with.
const MARKERS: [&[u8]; 2] = [b"OpusTags", b"\x03vorbis"];
/// Embedded pictures: the standard field and the older ones some tools still write.
const PICTURES: [&str; 3] = ["METADATA_BLOCK_PICTURE", "COVERART", "COVERARTMIME"];

/// Every comment but the pictures, in file order; `None` when there is no comment header. A list
/// that is not whole ends in [`INCOMPLETE`]. `source` stands behind the "OggS" that opens the file.
pub fn read_after_magic(source: &mut dyn ByteSource) -> Option<Vec<(String, String)>> {
    let mut packet = find_comments(Pages::new(source))?;
    let vendor = packet.le32()?;
    if !packet.skip(vendor) {
        return None;
    }
    let count = packet.le32()?;
    if count > MAX_COMMENT_COUNT {
        return None;
    }
    let mut entries = Vec::new();
    let whole = read_entries(&mut packet, count, &mut entries);
    if whole.is_none() {
        entries.push((INCOMPLETE.to_string(), String::new()));
    }
    Some(entries)
}

/// `None` when the packet breaks off, or holds more than is kept.
fn read_entries(
    packet: &mut Packet<'_>,
    count: i64,
    entries: &mut Vec<(String, String)>,
) -> Option<()> {
    let mut room = MAX_KEPT_BYTES;
    let mut all_kept = true;
    for _ in 0..count {
        let length = packet.le32()?;
        let mut entry = packet.read(length.min(MAX_KEY_BYTES))?;
        let rest = length - entry.len() as i64;
        let equals = entry.iter().position(|&b| b == b'=').filter(|&e| e > 0);
        let key = equals.and_then(|e| entry.get(..e)).map(kt::decode_utf8);
        let Some(key) = key.filter(|k| !PICTURES.contains(&kt::uppercase(k).as_str())) else {
            packet.skip(rest).then_some(())?;
            continue;
        };
        if length > MAX_COMMENT_BLOCK || length > room {
            all_kept = false;
            packet.skip(rest).then_some(())?;
            continue;
        }
        entry.extend(packet.read(rest)?);
        room -= length;
        let value = entry.get(equals.unwrap_or(0) + 1..).unwrap_or(&[]);
        entries.push((key, kt::decode_utf8(value)));
    }
    all_kept.then_some(())
}

/// The first comment packet, just behind its marker.
fn find_comments(mut pages: Pages<'_>) -> Option<Packet<'_>> {
    while pages.passed < MAX_SEARCH_BYTES && pages.next() {
        pages.load();
        let mut segment = 0;
        let mut at = 0;
        // The page may open with the end of a packet from the page before.
        let mut begins = !pages.continues();
        while segment < pages.table.len() {
            let here = pages.payload.get(at..).unwrap_or(&[]);
            let marker = MARKERS.iter().find(|m| begins && here.starts_with(m));
            if let Some(marker) = marker {
                let mut packet = Packet::new(pages, segment, at);
                return packet.skip(marker.len() as i64).then_some(packet);
            }
            let (length, segments, _) = pages.packet_from(segment);
            at += length;
            segment += segments;
            begins = true;
        }
    }
    None
}

/// The pages one after another, a payload loaded only when it is asked for.
struct Pages<'a> {
    source: &'a mut dyn ByteSource,
    header: Vec<u8>,
    table: Vec<u8>,
    payload: Vec<u8>,
    loaded: bool,
    count: usize,
    /// Bytes of the file up to the end of this page.
    passed: i64,
}

impl<'a> Pages<'a> {
    fn new(source: &'a mut dyn ByteSource) -> Pages<'a> {
        Pages {
            source,
            header: Vec::new(),
            table: Vec::new(),
            payload: Vec::new(),
            loaded: true,
            count: 0,
            passed: 0,
        }
    }

    fn size(&self) -> i64 {
        self.table.iter().map(|&n| i64::from(n)).sum()
    }

    fn serial(&self) -> Option<&[u8]> {
        self.header.get(14..18)
    }

    fn continues(&self) -> bool {
        self.header.get(5).is_some_and(|f| f & 1 != 0)
    }

    /// The packet that goes on at `segment`: its bytes on this page, its segments, and whether it
    /// ends here.
    fn packet_from(&self, segment: usize) -> (usize, usize, bool) {
        let table = self.table.get(segment..).unwrap_or(&[]);
        let last = table.iter().position(|&n| n < 255);
        let segments = last.map_or(table.len(), |i| i + 1);
        let bytes = table.iter().take(segments).map(|&n| usize::from(n)).sum();
        (bytes, segments, last.is_some())
    }

    /// Moves to the next page; false when there is none, or the walk has gone on too long.
    fn next(&mut self) -> bool {
        if self.count >= MAX_PAGES || self.passed >= MAX_HEADER_BYTES {
            return false;
        }
        let size = self.size();
        if !self.loaded && !self.source.skip(size) {
            return false;
        }
        self.read_header().is_some()
    }

    fn read_header(&mut self) -> Option<()> {
        // The first page's magic is already read.
        let magic = if self.count == 0 { 4 } else { 0 };
        self.header = MAGIC[..magic].to_vec();
        self.header
            .extend(self.source.read((HEADER_SIZE - magic) as i64)?);
        if !self.header.starts_with(MAGIC) {
            return None;
        }
        self.table = self.source.read(i64::from(*self.header.get(26)?))?;
        self.loaded = false;
        self.count += 1;
        self.passed += (HEADER_SIZE + self.table.len()) as i64 + self.size();
        Some(())
    }

    /// The payload; shorter than the page says when the file ends inside it.
    fn load(&mut self) {
        if !self.loaded {
            self.payload = self.source.read_up_to(self.size());
            self.loaded = true;
        }
    }
}

/// One packet, front to back over the pages of its stream.
struct Packet<'a> {
    pages: Pages<'a>,
    serial: Vec<u8>,
    at: usize,
    /// Bytes of the packet ahead on this page, and whether it ends there.
    left: usize,
    ends: bool,
}

impl<'a> Packet<'a> {
    fn new(pages: Pages<'a>, segment: usize, at: usize) -> Packet<'a> {
        let (left, _, ends) = pages.packet_from(segment);
        let serial = pages.serial().unwrap_or(&[]).to_vec();
        Packet {
            pages,
            serial,
            at,
            left,
            ends,
        }
    }

    /// Makes sure a byte of the packet is ahead; `None` at its end, or where the stream breaks off.
    fn advance(&mut self) -> Option<()> {
        while self.left == 0 {
            if self.ends || !self.pages.next() {
                return None;
            }
            if self.pages.serial() != Some(&self.serial) {
                continue;
            }
            if !self.pages.continues() {
                self.ends = true;
                return None;
            }
            self.at = 0;
            (self.left, _, self.ends) = self.pages.packet_from(0);
        }
        Some(())
    }

    fn read(&mut self, count: i64) -> Option<Vec<u8>> {
        let count = usize::try_from(count).ok()?;
        let mut out = Vec::new();
        while out.len() < count {
            self.advance()?;
            let take = self.left.min(count - out.len());
            self.pages.load();
            out.extend_from_slice(self.pages.payload.get(self.at..self.at + take)?);
            self.at += take;
            self.left -= take;
        }
        Some(out)
    }

    fn skip(&mut self, count: i64) -> bool {
        let mut count = usize::try_from(count).unwrap_or(usize::MAX);
        while count > 0 {
            if self.advance().is_none() {
                return false;
            }
            let take = self.left.min(count);
            count -= take;
            self.at += take;
            self.left -= take;
        }
        true
    }

    fn le32(&mut self) -> Option<i64> {
        let b = self.read(4)?;
        Some(i64::from(u32::from_le_bytes(b.try_into().ok()?)))
    }
}
