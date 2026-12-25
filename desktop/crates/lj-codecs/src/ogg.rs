// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Ogg pages and packets (RFC 3533), codec-neutral so Vorbis or Opus can reuse it later.
//!
//! [`PageReader`] finds pages (resyncing on the capture pattern) and checks their CRC.
//! [`PacketReader`] follows one logical stream, picked from the beginning-of-stream pages by
//! the codec's own test of its first packet, and reassembles packets across pages. Other
//! multiplexed streams are ignored. It stays within one link of a chained file: the first, until
//! `start` takes it to another.

use std::collections::VecDeque;
use std::io::{Read, Seek};

use lj_core::{Error, Result};

use crate::crc::crc32_update;
use crate::source::Source;

/// Header bytes before the lacing table.
const HEADER: usize = 27;
/// Largest page: header, 255 lacing values, 255 * 255 body bytes.
pub const MAX_PAGE: usize = HEADER + 255 + 255 * 255;
/// Packets larger than this are dropped as damage rather than buffered.
pub const MAX_PACKET: usize = 16 << 20;

pub const FLAG_CONTINUED: u8 = 0x01;
pub const FLAG_BOS: u8 = 0x02;
pub const FLAG_EOS: u8 = 0x04;
/// Granule position meaning "no packet ends on this page".
pub const NO_GRANULE: u64 = u64::MAX;

/// Bytes buffered at a time while looking for a capture pattern.
const SCAN_CHUNK: usize = 256 * 1024;

/// Offset of the first "OggS" that lies wholly in `b`.
fn find_capture(b: &[u8]) -> Option<usize> {
    const ONES: u64 = 0x0101_0101_0101_0101;
    const HIGHS: u64 = 0x8080_8080_8080_8080;
    const OS: u64 = ONES * b'O' as u64;
    let last = b.len().checked_sub(4)?;
    let mut i = 0;
    while i <= last {
        // Eight candidate starts at once: skip the word when none of its bytes is an 'O'.
        if let Some(w) = b.get(i..i + 8) {
            let x = u64::from_le_bytes(w.try_into().unwrap_or([0; 8])) ^ OS;
            if x.wrapping_sub(ONES) & !x & HIGHS == 0 {
                i += 8;
                continue;
            }
        }
        let end = (i + 8).min(last + 1);
        while i < end {
            if b[i] == b'O' && &b[i + 1..i + 4] == b"ggS" {
                return Some(i);
            }
            i += 1;
        }
    }
    None
}

/// One page, with its body copied out of the file buffer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    /// File offset of the capture pattern.
    pub offset: u64,
    /// Bytes the page occupies in the file.
    pub size: usize,
    pub flags: u8,
    pub granule: u64,
    pub serial: u32,
    pub sequence: u32,
    pub lacing: Vec<u8>,
    pub body: Vec<u8>,
}

impl Page {
    pub fn continued(&self) -> bool {
        self.flags & FLAG_CONTINUED != 0
    }
    pub fn bos(&self) -> bool {
        self.flags & FLAG_BOS != 0
    }
    pub fn eos(&self) -> bool {
        self.flags & FLAG_EOS != 0
    }

    /// The bytes of the first packet that starts on this page, if it also ends here; used to
    /// identify the codec from a beginning-of-stream page.
    pub fn first_packet(&self) -> Option<&[u8]> {
        if self.continued() {
            return None;
        }
        let mut len = 0usize;
        for &l in &self.lacing {
            len += l as usize;
            if l < 255 {
                return self.body.get(..len);
            }
        }
        None
    }
}

/// Reads CRC-checked pages from a byte source.
pub struct PageReader<R> {
    src: Source<R>,
    bad_pages: u64,
}

impl<R: Read + Seek> PageReader<R> {
    pub fn new(r: R) -> Result<Self> {
        Ok(Self::from_source(Source::new(r)?))
    }

    pub(crate) fn from_source(src: Source<R>) -> Self {
        PageReader { src, bad_pages: 0 }
    }

    /// File length.
    pub fn len(&self) -> u64 {
        self.src.len()
    }

    /// True for an empty file.
    pub fn is_empty(&self) -> bool {
        self.src.len() == 0
    }

    /// Offset of the next byte to be examined.
    pub fn pos(&self) -> u64 {
        self.src.pos()
    }

    /// Pages skipped for a bad CRC or a bad header.
    pub fn bad_pages(&self) -> u64 {
        self.bad_pages
    }

    pub fn seek_to(&mut self, offset: u64) -> Result<()> {
        Ok(self.src.seek_to(offset)?)
    }

    /// Reads the next valid page into `page`. Returns `false` at the end of the file (a cut
    /// final page counts as the end).
    pub fn next_page(&mut self, page: &mut Page) -> Result<bool> {
        loop {
            if self.src.fill(HEADER)? < HEADER {
                return Ok(false);
            }
            let b = self.src.bytes();
            if !b.starts_with(b"OggS") {
                // Straight to the next capture pattern in the buffer (every position before it
                // would be skipped one 'O' at a time anyway), keeping a tail that may be the
                // start of one cut by the buffer's end.
                let skip = match find_capture(&b[1..]) {
                    Some(p) => p + 1,
                    None => b.len().saturating_sub(3).max(1),
                };
                self.src.consume(skip);
                if self.src.avail() < HEADER {
                    // Refill with a whole chunk: fewer reads over a file that is not Ogg.
                    self.src.fill(SCAN_CHUNK)?;
                }
                continue;
            }
            let Some(h) = b.get(..HEADER) else {
                return Ok(false);
            };
            if h[4] != 0 {
                // Unknown stream structure version: not a page we can read.
                self.bad_pages += 1;
                self.src.consume(1);
                continue;
            }
            let nseg = h[26] as usize;
            if self.src.fill(HEADER + nseg)? < HEADER + nseg {
                return Ok(false);
            }
            let b = self.src.bytes();
            let lacing = b.get(HEADER..HEADER + nseg).unwrap_or(&[]);
            let body_len: usize = lacing.iter().map(|&l| l as usize).sum();
            let total = HEADER + nseg + body_len;
            if self.src.fill(total)? < total {
                return Ok(false);
            }
            let b = self.src.bytes();
            let Some(all) = b.get(..total) else {
                return Ok(false);
            };
            let stored = u32::from_le_bytes([all[22], all[23], all[24], all[25]]);
            let mut c = crc32_update(0, &all[..22]);
            c = crc32_update(c, &[0, 0, 0, 0]);
            c = crc32_update(c, &all[26..]);
            if c != stored {
                self.bad_pages += 1;
                self.src.consume(1);
                continue;
            }
            page.offset = self.src.pos();
            page.size = total;
            page.flags = all[5];
            page.granule = u64::from_le_bytes([
                all[6], all[7], all[8], all[9], all[10], all[11], all[12], all[13],
            ]);
            page.serial = u32::from_le_bytes([all[14], all[15], all[16], all[17]]);
            page.sequence = u32::from_le_bytes([all[18], all[19], all[20], all[21]]);
            page.lacing.clear();
            page.lacing.extend_from_slice(&all[HEADER..HEADER + nseg]);
            page.body.clear();
            page.body.extend_from_slice(&all[HEADER + nseg..]);
            self.src.consume(total);
            return Ok(true);
        }
    }
}

/// One reassembled packet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Packet {
    pub data: Vec<u8>,
    /// The page's granule position when this is the last packet finished on its page.
    pub granule: Option<u64>,
    /// Offset of the page on which the packet ended.
    pub page_offset: u64,
    /// Packets were lost right before this one (missing pages or a dropped fragment).
    pub after_gap: bool,
}

/// Follows one logical stream and hands out its packets in order.
pub struct PacketReader<R> {
    pages: PageReader<R>,
    serial: u32,
    /// The link being read: pages at or past `end` belong to a later one.
    start: u64,
    end: u64,
    page: Page,
    partial: Vec<u8>,
    /// `partial` holds the start of a packet whose beginning we saw.
    in_packet: bool,
    expect_seq: Option<u32>,
    queue: VecDeque<Packet>,
    ended: bool,
    gap_pending: bool,
    lost: u64,
}

impl<R: Read + Seek> PacketReader<R> {
    /// Opens the first logical stream whose first packet `pick` accepts. Fails with
    /// `Error::Unsupported` when none does.
    pub fn open(r: R, pick: impl FnMut(&[u8]) -> bool) -> Result<Self> {
        Self::from_pages(PageReader::new(r)?, pick)
    }

    pub(crate) fn from_pages(
        mut pages: PageReader<R>,
        mut pick: impl FnMut(&[u8]) -> bool,
    ) -> Result<Self> {
        let mut page = Page::default();
        let mut chosen: Option<u32> = None;
        let mut first_pages: Vec<Page> = Vec::new();
        // Beginning-of-stream pages of all multiplexed streams come first. Look a little past
        // them too, in case a damaged page hid one.
        let mut extra = 0;
        while pages.next_page(&mut page)? {
            if page.bos() {
                if chosen.is_none() && page.first_packet().is_some_and(&mut pick) {
                    chosen = Some(page.serial);
                }
            } else {
                extra += 1;
            }
            if chosen.is_some_and(|s| s == page.serial) {
                first_pages.push(page.clone());
            }
            if extra > 16 || (chosen.is_some() && !page.bos()) {
                break;
            }
        }
        let serial = chosen.ok_or_else(|| Error::Unsupported("no matching Ogg stream".into()))?;
        let mut r = PacketReader {
            pages,
            serial,
            start: 0,
            end: u64::MAX,
            page,
            partial: Vec::new(),
            in_packet: false,
            expect_seq: None,
            queue: VecDeque::new(),
            ended: false,
            gap_pending: false,
            lost: 0,
        };
        for p in first_pages {
            r.page = p;
            r.process_page();
        }
        Ok(r)
    }

    /// Serial number of the stream being followed.
    pub fn serial(&self) -> u32 {
        self.serial
    }

    /// Times pages or packet pieces were found missing.
    pub fn lost(&self) -> u64 {
        self.lost
    }

    pub fn pages(&mut self) -> &mut PageReader<R> {
        &mut self.pages
    }

    fn push(&mut self, data: Vec<u8>) {
        let after_gap = std::mem::take(&mut self.gap_pending);
        self.queue.push_back(Packet {
            data,
            granule: None,
            page_offset: self.page.offset,
            after_gap,
        });
    }

    fn mark_lost(&mut self) {
        self.lost += 1;
        self.gap_pending = true;
    }

    fn process_page(&mut self) {
        let mid_stream = self.expect_seq.is_some();
        if let Some(seq) = self.expect_seq {
            if self.page.sequence != seq {
                self.mark_lost();
                self.partial.clear();
                self.in_packet = false;
            }
        }
        self.expect_seq = Some(self.page.sequence.wrapping_add(1));
        let queued_before = self.queue.len();
        if !self.page.continued() && self.in_packet {
            // The previous packet never finished.
            self.mark_lost();
            self.partial.clear();
            self.in_packet = false;
        }
        // A continued page without the packet's beginning: skip to the first packet start.
        // Right after a seek this is expected; mid-stream it means lost data.
        let mut skipping = self.page.continued() && !self.in_packet;
        if skipping && mid_stream && !self.gap_pending {
            self.mark_lost();
        }
        let body = std::mem::take(&mut self.page.body);
        let lacing = std::mem::take(&mut self.page.lacing);
        let mut pos = 0usize;
        for &l in &lacing {
            let seg = body.get(pos..pos + l as usize).unwrap_or(&[]);
            pos += l as usize;
            if !skipping {
                if self.partial.len() + seg.len() > MAX_PACKET {
                    self.mark_lost();
                    self.partial.clear();
                    self.in_packet = false;
                    skipping = true;
                } else {
                    self.partial.extend_from_slice(seg);
                    self.in_packet = true;
                }
            }
            if l < 255 {
                if !skipping {
                    let data = std::mem::take(&mut self.partial);
                    self.push(data);
                }
                skipping = false;
                self.in_packet = false;
            }
        }
        if self.page.granule != NO_GRANULE && self.queue.len() > queued_before {
            if let Some(last) = self.queue.back_mut() {
                last.granule = Some(self.page.granule);
            }
        }
        self.page.body = body;
        self.page.lacing = lacing;
        if self.page.eos() {
            self.ended = true;
        }
    }

    /// The next packet of the stream, or `None` at its end.
    pub fn next_packet(&mut self) -> Result<Option<Packet>> {
        loop {
            if let Some(p) = self.queue.pop_front() {
                return Ok(Some(p));
            }
            if self.ended {
                return Ok(None);
            }
            if !self.pages.next_page(&mut self.page)? || self.page.offset >= self.end {
                if self.in_packet {
                    self.mark_lost();
                }
                self.ended = true;
                continue;
            }
            if self.page.serial != self.serial {
                // Another multiplexed stream.
                continue;
            }
            if self.page.bos() && self.expect_seq.is_some() {
                // Our serial starting again mid-stream means a new chain link reused it.
                self.ended = true;
                continue;
            }
            self.process_page();
        }
    }

    /// Follows the stream `serial` of the link in the bytes `[start, end)`, from its start.
    pub(crate) fn start(&mut self, serial: u32, start: u64, end: u64) -> Result<()> {
        self.serial = serial;
        self.start = start;
        self.end = end;
        self.seek_bytes(start)
    }

    /// Restarts reading at a byte offset (normally a page start). The first packet fragment
    /// continued from an earlier page is dropped.
    pub fn seek_bytes(&mut self, offset: u64) -> Result<()> {
        self.pages.seek_to(offset)?;
        self.partial.clear();
        self.in_packet = false;
        self.queue.clear();
        self.expect_seq = None;
        self.ended = false;
        self.gap_pending = false;
        Ok(())
    }

    /// The first page of this stream with a granule position at or after `offset` and before
    /// `limit`: its offset and granule. Leaves the packet state to be reset by `seek_bytes`.
    pub fn granule_page_after(&mut self, offset: u64, limit: u64) -> Result<Option<(u64, u64)>> {
        self.pages.seek_to(offset)?;
        let mut page = Page::default();
        while self.pages.pos() < limit && self.pages.next_page(&mut page)? {
            if page.offset >= limit {
                break;
            }
            if page.serial == self.serial && page.granule != NO_GRANULE && !page.bos() {
                return Ok(Some((page.offset, page.granule)));
            }
        }
        Ok(None)
    }

    /// The granule position of the stream's last page, found by reading the tail of the link.
    pub fn last_granule(&mut self) -> Result<Option<u64>> {
        let end = self.end.min(self.pages.len());
        let mut window = (2 * MAX_PAGE) as u64;
        let mut page = Page::default();
        loop {
            let start = end.saturating_sub(window).max(self.start);
            self.pages.seek_to(start)?;
            let mut last = None;
            while self.pages.next_page(&mut page)? && page.offset < end {
                if page.serial == self.serial && page.granule != NO_GRANULE {
                    last = Some(page.granule);
                }
            }
            if last.is_some() || start == self.start || window >= 64 * MAX_PAGE as u64 {
                return Ok(last);
            }
            window *= 4;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::crc::crc32;
    use std::io::Cursor;

    /// Builds one page; `packets` are split into 255-byte lacing runs. A packet given as
    /// `(data, false)` is left unfinished on this page.
    pub(crate) fn page(
        flags: u8,
        granule: u64,
        serial: u32,
        seq: u32,
        packets: &[(&[u8], bool)],
    ) -> Vec<u8> {
        let mut lacing = Vec::new();
        let mut body = Vec::new();
        for (data, finished) in packets {
            let mut n = data.len();
            while n >= 255 {
                lacing.push(255);
                n -= 255;
            }
            if *finished {
                lacing.push(n as u8);
            } else {
                assert_eq!(n, 0, "unfinished packets must be a multiple of 255 here");
            }
            body.extend_from_slice(data);
        }
        let mut p = b"OggS".to_vec();
        p.push(0);
        p.push(flags);
        p.extend_from_slice(&granule.to_le_bytes());
        p.extend_from_slice(&serial.to_le_bytes());
        p.extend_from_slice(&seq.to_le_bytes());
        p.extend_from_slice(&[0; 4]);
        p.push(lacing.len() as u8);
        p.extend_from_slice(&lacing);
        p.extend_from_slice(&body);
        let c = crc32(&p);
        p[22..26].copy_from_slice(&c.to_le_bytes());
        p
    }

    #[test]
    fn reassembles_and_picks_stream() {
        let big: Vec<u8> = (0..600u32).map(|i| i as u8).collect();
        let mut file = Vec::new();
        file.extend(page(FLAG_BOS, 0, 7, 0, &[(b"other", true)]));
        file.extend(page(FLAG_BOS, 0, 9, 0, &[(b"mine", true)]));
        file.extend(page(0, 5, 7, 1, &[(b"x", true)]));
        // 510 bytes left unfinished, then 90 more on the next page.
        file.extend(page(
            0,
            NO_GRANULE,
            9,
            1,
            &[(b"a", true), (&big[..510], false)],
        ));
        file.extend(b"garbage between pages");
        file.extend(page(
            FLAG_CONTINUED,
            100,
            9,
            2,
            &[(&big[510..], true), (b"b", true)],
        ));
        file.extend(page(FLAG_EOS, 200, 9, 3, &[(b"c", true)]));
        let mut r = PacketReader::open(Cursor::new(file), |p| p == b"mine").unwrap();
        assert_eq!(r.serial(), 9);
        let mut got = Vec::new();
        while let Some(p) = r.next_packet().unwrap() {
            got.push((p.data, p.granule));
        }
        assert_eq!(got.len(), 5);
        assert_eq!(got[0].0, b"mine");
        assert_eq!(got[1], (b"a".to_vec(), None));
        assert_eq!(got[2], (big.clone(), None));
        assert_eq!(got[3], (b"b".to_vec(), Some(100)));
        assert_eq!(got[4], (b"c".to_vec(), Some(200)));
        assert_eq!(r.lost(), 0);
    }

    #[test]
    fn a_packet_too_long_to_keep_is_dropped_whole() {
        let long = vec![b'x'; 255 * 255];
        let mut file = page(FLAG_BOS, 0, 1, 0, &[(b"head", true)]);
        let pages = (MAX_PACKET / long.len() + 3) as u32;
        for k in 0..pages {
            let flags = if k == 0 { 0 } else { FLAG_CONTINUED };
            file.extend(page(flags, NO_GRANULE, 1, 1 + k, &[(&long, false)]));
        }
        let end: [(&[u8], bool); 2] = [(b"its end", true), (b"next", true)];
        file.extend(page(FLAG_CONTINUED, 1, 1, 1 + pages, &end));
        let mut r = PacketReader::open(Cursor::new(file), |_| true).unwrap();
        let mut got = Vec::new();
        while let Some(p) = r.next_packet().unwrap() {
            got.push((p.data.len(), p.after_gap));
        }
        assert_eq!(got, [(4, false), (4, true)]);
        assert_eq!(r.lost(), 1);
    }

    #[test]
    fn bad_crc_page_is_skipped_and_counted_lost() {
        let mut file = Vec::new();
        file.extend(page(FLAG_BOS, 0, 1, 0, &[(b"head", true)]));
        file.extend(page(0, 1, 1, 1, &[(b"p1", true)]));
        let mut broken = page(0, 2, 1, 2, &[(b"p2", true)]);
        let last = broken.len() - 1;
        broken[last] ^= 1;
        file.extend(broken);
        file.extend(page(0, 3, 1, 3, &[(b"p3", true)]));
        let mut r = PacketReader::open(Cursor::new(file), |_| true).unwrap();
        let mut got = Vec::new();
        while let Some(p) = r.next_packet().unwrap() {
            got.push((p.data, p.after_gap));
        }
        assert_eq!(
            got,
            [
                (b"head".to_vec(), false),
                (b"p1".to_vec(), false),
                (b"p3".to_vec(), true)
            ]
        );
        assert_eq!(r.pages().bad_pages(), 1);
    }

    /// The page search as it was before the capture pattern was looked for a word at a time:
    /// one 'O' at a time over the whole file in memory. Page offsets and bad pages.
    fn pages_one_o_at_a_time(file: &[u8]) -> (Vec<u64>, u64) {
        let mut at = 0usize;
        let mut found = Vec::new();
        let mut bad = 0;
        loop {
            let b = &file[at..];
            if b.len() < HEADER {
                return (found, bad);
            }
            if !b.starts_with(b"OggS") {
                at += b
                    .iter()
                    .skip(1)
                    .position(|&x| x == b'O')
                    .map_or(b.len(), |p| p + 1);
                continue;
            }
            if b[4] != 0 {
                bad += 1;
                at += 1;
                continue;
            }
            let nseg = b[26] as usize;
            if b.len() < HEADER + nseg {
                return (found, bad);
            }
            let total = HEADER
                + nseg
                + b[HEADER..HEADER + nseg]
                    .iter()
                    .map(|&l| l as usize)
                    .sum::<usize>();
            if b.len() < total {
                return (found, bad);
            }
            let stored = u32::from_le_bytes([b[22], b[23], b[24], b[25]]);
            let mut c = crc32_update(0, &b[..22]);
            c = crc32_update(c, &[0, 0, 0, 0]);
            c = crc32_update(c, &b[26..total]);
            if c != stored {
                bad += 1;
                at += 1;
                continue;
            }
            found.push(at as u64);
            at += total;
        }
    }

    fn pages_of(file: &[u8]) -> (Vec<u64>, u64) {
        let mut r = PageReader::new(Cursor::new(file.to_vec())).unwrap();
        let mut page = Page::default();
        let mut found = Vec::new();
        while r.next_page(&mut page).unwrap() {
            found.push(page.offset);
        }
        (found, r.bad_pages())
    }

    #[test]
    fn the_capture_search_finds_what_a_byte_by_byte_search_finds() {
        let mut z = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            z ^= z << 13;
            z ^= z >> 7;
            z ^= z << 17;
            z
        };
        let pg = |seq: u32, n: usize| page(0, 7, 3, seq, &[(&vec![b'O'; n], true)]);
        for round in 0..60 {
            let mut file = Vec::new();
            let pieces = 1 + next() as usize % 12;
            for k in 0..pieces {
                match next() % 9 {
                    // Junk rich in 'O' and pieces of the pattern.
                    0 | 1 => {
                        let n = next() as usize % 70_000;
                        for _ in 0..n {
                            let r = next();
                            file.push(match r % 7 {
                                0 => b'O',
                                1 => b'g',
                                2 => b'S',
                                _ => (r >> 8) as u8,
                            });
                        }
                    }
                    2 => file.extend_from_slice(b"OggSOgg"),
                    3 => file.extend_from_slice(b"Og"),
                    // A page with a broken CRC, or another version.
                    4 => {
                        let mut p = pg(k as u32, 40);
                        let at = 30 + next() as usize % 10;
                        p[at] ^= 0x10;
                        file.extend(p);
                    }
                    5 => {
                        let mut p = pg(k as u32, 10);
                        p[4] = 1;
                        file.extend(p);
                    }
                    // Padding that puts the next piece across the search's 256 KiB buffer.
                    6 => {
                        let to = (file.len() / SCAN_CHUNK + 1) * SCAN_CHUNK - next() as usize % 40;
                        file.resize(to.max(file.len()), 0x4F);
                    }
                    _ => file.extend(pg(k as u32, next() as usize % 3000)),
                }
            }
            if round % 5 == 0 {
                // A page cut by the end of the file.
                let p = pg(99, 500);
                file.extend_from_slice(&p[..p.len() / 2]);
            }
            assert_eq!(
                pages_of(&file),
                pages_one_o_at_a_time(&file),
                "round {round}"
            );
        }
        for &n in &[0usize, 3, 4, 26, 27, 28] {
            let file = b"OggS".iter().cycle().take(n).copied().collect::<Vec<_>>();
            assert_eq!(pages_of(&file), pages_one_o_at_a_time(&file));
        }
    }

    #[test]
    fn the_capture_pattern_is_found_anywhere_in_a_word() {
        for len in 4..40 {
            for at in 0..=len - 4 {
                let mut b = vec![b'O'; len];
                b.iter_mut().for_each(|x| *x = b'g');
                b[at..at + 4].copy_from_slice(b"OggS");
                assert_eq!(find_capture(&b), Some(at), "len {len} at {at}");
                b[at + 3] = b'X';
                assert_eq!(find_capture(&b), None, "len {len} at {at}");
            }
        }
        assert_eq!(find_capture(b"OggOggS"), Some(3));
        assert_eq!(find_capture(b"Ogg"), None);
    }

    #[test]
    fn no_matching_stream() {
        let file = page(FLAG_BOS, 0, 1, 0, &[(b"vorbis", true)]);
        assert!(matches!(
            PacketReader::open(Cursor::new(file), |p| p == b"flac"),
            Err(Error::Unsupported(_))
        ));
    }
}
