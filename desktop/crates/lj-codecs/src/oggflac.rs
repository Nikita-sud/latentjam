// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! FLAC in Ogg (the Ogg FLAC mapping, version 1.0): a first packet holding a mapping header
//! and STREAMINFO, metadata blocks as header packets, then one FLAC frame per packet.
//! Frames carry their own sample numbers, so seeking bisects on page granules only to get
//! close and then lands sample-accurately by decoding.
//!
//! The links of a chained file (files joined, a saved radio stream) play one after another as one
//! timeline. A file is searched for links only when its end, or a few places on the way there,
//! show that it has more than one.

use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use lj_core::{Decoder, Error, PcmFormat, Result};

use crate::flac::frame::{decode_frame, is_sync, FrameBuffers, FrameError};
use crate::flac::timeline::Timeline;
use crate::flac::{SeekOutcome, StreamInfo, StreamParams};
use crate::ogg::{Packet, PacketReader, Page, PageReader, MAX_PAGE, NO_GRANULE};
use crate::source::Source;
use crate::{landed_ms, ms_to_frame};

/// Mapping header (13 bytes), metadata block header (4), STREAMINFO (34).
const FIRST_PACKET_LEN: usize = 51;
/// More links than this in one file is treated as damage.
const MAX_LINKS: usize = 65_536;

/// True for the first packet of an Ogg FLAC stream.
pub fn is_flac_head(p: &[u8]) -> bool {
    p.len() >= FIRST_PACKET_LEN
        && p.first() == Some(&0x7F)
        && p.get(1..5) == Some(b"FLAC")
        && p.get(9..13) == Some(b"fLaC")
}

/// True when a beginning-of-stream page at the start of the file opens an Ogg FLAC stream.
pub(crate) fn sniff<R: Read + Seek>(src: &mut Source<R>) -> Result<bool> {
    src.seek_to(0)?;
    // Read pages through a borrowed copy of the logic: parse them straight from the buffer.
    let mut page = Page::default();
    let mut pages = PageReader::from_source(Source::new(BorrowedSource(src))?);
    for _ in 0..32 {
        if !pages.next_page(&mut page)? || !page.bos() {
            break;
        }
        if page.first_packet().is_some_and(is_flac_head) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `Read + Seek` over a borrowed [`Source`], so sniffing can reuse the page reader.
struct BorrowedSource<'a, R>(&'a mut Source<R>);

impl<R: Read + Seek> Read for BorrowedSource<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read_into(buf)
    }
}

impl<R: Read + Seek> Seek for BorrowedSource<'_, R> {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        let target = match pos {
            std::io::SeekFrom::Start(p) => p,
            std::io::SeekFrom::End(d) => self.0.len().saturating_add_signed(d),
            std::io::SeekFrom::Current(d) => self.0.pos().saturating_add_signed(d),
        };
        self.0.seek_to(target)?;
        Ok(self.0.pos())
    }
}

/// Reads the first packet: the mapping header and the STREAMINFO in it.
fn parse_head(d: &[u8]) -> Result<StreamInfo> {
    if d.get(5) != Some(&1) {
        return Err(Error::Unsupported(format!(
            "Ogg FLAC mapping version {} is not supported",
            d.get(5).copied().unwrap_or(0)
        )));
    }
    if d.get(13).map(|b| b & 0x7F) != Some(0) {
        return Err(Error::Decode(
            "Ogg FLAC: first block is not STREAMINFO".into(),
        ));
    }
    let mut si = [0u8; 34];
    si.copy_from_slice(d.get(17..51).unwrap_or(&[0; 34]));
    let info = StreamInfo::parse(&si)?;
    if info.channels > 8 {
        return Err(Error::Decode("Ogg FLAC: more than 8 channels".into()));
    }
    Ok(info)
}

/// One link of a (possibly chained) file.
#[derive(Debug, Clone, Copy)]
struct Link {
    serial: u32,
    start: u64,
    end: u64,
    info: StreamInfo,
    /// Page on which the first audio packet ended; lower bound for seeking.
    audio_page: u64,
    /// The first frame's own sample number, where positions count from: not 0 in a stream joined
    /// late.
    base: u64,
    /// Samples in the link, 0 when unknown.
    frames: u64,
    /// Samples before this link.
    offset: u64,
}

impl Link {
    fn new(serial: u32, start: u64, end: u64, info: StreamInfo) -> Self {
        Link {
            serial,
            start,
            end,
            info,
            audio_page: start,
            base: 0,
            frames: 0,
            offset: 0,
        }
    }
}

/// A link as found by scanning pages, before its headers are read.
struct RawLink {
    start: u64,
    end: u64,
    flac: Option<u32>,
}

/// Whether the file goes on after the link it starts with, as far as a look at its end and at a
/// few places before it tells: a page of another stream, page numbers or granule positions that
/// start over, or a length that is not the one STREAMINFO says. The places are the end, halfway
/// to it, halfway to that and so on: with pages of like size, any restart leaves one of these out
/// of order. `true` only asks for a search of the whole file.
fn may_be_chained<R: Read + Seek>(
    pages: &mut PageReader<R>,
    serial: u32,
    total: Option<u64>,
) -> Result<bool> {
    // Half of it is sure to hold the start of a page.
    const WINDOW: u64 = 2 * MAX_PAGE as u64;
    let mut page = Page::default();
    let len = pages.len();
    let (mut from, mut until) = (len.saturating_sub(WINDOW), len);
    // Number and granule position of the first page in the places looked at so far.
    let mut later: (Option<u32>, Option<u64>) = (None, None);
    loop {
        let mut first: (Option<u32>, Option<u64>) = (None, None);
        let mut last: (Option<u32>, Option<u64>) = (None, None);
        let mut seen = false;
        pages.seek_to(from)?;
        while pages.next_page(&mut page)? && page.offset < until {
            seen = true;
            if page.serial != serial {
                if page.bos() {
                    continue;
                }
                return Ok(true);
            }
            let number = Some(page.sequence);
            let granule = (page.granule != NO_GRANULE).then_some(page.granule);
            // `None` is less than any number.
            if number <= last.0 || (granule.is_some() && granule < last.1) {
                return Ok(true);
            }
            first = (first.0.or(number), first.1.or(granule));
            last = (number, granule.or(last.1));
        }
        let starts_over =
            (later.0.is_some() && last.0 >= later.0) || (later.1.is_some() && last.1 > later.1);
        let other_length = until == len && total.is_some() && last.1 != total;
        if !seen || starts_over || other_length {
            return Ok(true);
        }
        if from == 0 {
            return Ok(false);
        }
        later = (first.0.or(later.0), first.1.or(later.1));
        let before = from;
        from = if before <= WINDOW { 0 } else { before / 2 };
        until = before.min(from + WINDOW);
    }
}

/// Finds the links of a chained file by reading every page: each starts with a group of
/// beginning-of-stream pages and ends where the next group starts.
fn find_links<R: Read + Seek>(pages: &mut PageReader<R>) -> Result<Vec<RawLink>> {
    let len = pages.len();
    let mut out: Vec<RawLink> = Vec::new();
    let mut in_group = false;
    let mut page = Page::default();
    pages.seek_to(0)?;
    while pages.next_page(&mut page)? {
        if !page.bos() {
            in_group = false;
            continue;
        }
        let flac = page
            .first_packet()
            .is_some_and(is_flac_head)
            .then_some(page.serial);
        // The same stream again is a new link: the one before was cut after its first page.
        let again = out.last().is_some_and(|l| l.flac == Some(page.serial));
        if in_group && !again {
            if let Some(link) = out.last_mut() {
                link.flac = link.flac.or(flac);
            }
        } else {
            if let Some(link) = out.last_mut() {
                link.end = page.offset;
            }
            if out.len() >= MAX_LINKS {
                break;
            }
            out.push(RawLink {
                start: page.offset,
                end: len,
                flac,
            });
        }
        in_group = true;
    }
    Ok(out)
}

/// An Ogg FLAC stream yielding exact integer samples.
pub struct OggFlacReader<R> {
    packets: PacketReader<R>,
    /// The first link's; every link played has its rate and channel count.
    info: StreamInfo,
    links: Vec<Link>,
    /// Index of `link` in `links`.
    cur: usize,
    /// The link being read.
    link: Link,
    /// Why playback stops after the last entry of `links` although the file goes on.
    stop: Option<String>,
    stop_reported: bool,
    total: Option<u64>,
    bufs: FrameBuffers,
    /// First audio packet, read while looking for the end of the headers.
    pending: Option<Packet>,
    lost_seen: u64,
    /// The MD5 check of the links already played; `None` when one of them was not checked.
    earlier_md5: Option<bool>,
    tl: Timeline,
}

impl OggFlacReader<File> {
    pub fn open(path: &Path) -> Result<Self> {
        Self::new(File::open(path)?)
    }
}

impl<R: Read + Seek> OggFlacReader<R> {
    pub fn new(r: R) -> Result<Self> {
        let mut packets = PacketReader::open(r, is_flac_head)?;
        let head = packets
            .next_packet()?
            .ok_or_else(|| Error::Decode("Ogg FLAC: no first packet".into()))?;
        let info = parse_head(&head.data)?;
        let serial = packets.serial();
        let len = packets.pages().len();
        let mut raw = Vec::new();
        if may_be_chained(packets.pages(), serial, info.total_samples)? {
            raw = find_links(packets.pages())?;
            // The stream picked is where the sound starts.
            let first = raw.iter().position(|l| l.flac == Some(serial));
            raw.drain(..first.unwrap_or(raw.len()));
        }
        let link = Link::new(serial, 0, len, info);
        let mut r = OggFlacReader {
            packets,
            info,
            links: Vec::new(),
            cur: 0,
            link,
            stop: None,
            stop_reported: false,
            total: info.total_samples,
            bufs: FrameBuffers::default(),
            pending: None,
            lost_seen: 0,
            earlier_md5: Some(true),
            tl: Timeline::new(&info),
        };
        if raw.len() > 1 {
            r.open_links(&raw)?;
        } else {
            r.enter(link)?;
            if r.total.is_none() {
                r.total = r.measure()?;
            }
            r.links.push(r.link);
        }
        if let Some(&first) = r.links.first() {
            // Damage met while measuring is met again when it is played.
            r.tl = Timeline::new(&first.info);
            r.enter(first)?;
        }
        Ok(r)
    }

    /// Opens the links of a chain up to the first that cannot be played after the others.
    fn open_links(&mut self, raw: &[RawLink]) -> Result<()> {
        let mut offset = 0u64;
        for (i, rl) in raw.iter().enumerate() {
            let mut link = match self.open_link(rl) {
                Ok(l) => l,
                Err(e) if i == 0 => return Err(e),
                Err(e) => {
                    self.stop = Some(format!("chained Ogg link {} cannot be played: {e}", i + 1));
                    break;
                }
            };
            let (was, is) = (&self.info, &link.info);
            if is.sample_rate != was.sample_rate || is.channels != was.channels {
                self.stop = Some(format!(
                    "chained Ogg link {} changes the format from {} Hz {} ch to {} Hz {} ch",
                    i + 1,
                    was.sample_rate,
                    was.channels,
                    is.sample_rate,
                    is.channels
                ));
                break;
            }
            link.offset = offset;
            offset = offset.saturating_add(link.frames);
            self.links.push(link);
        }
        self.total = Some(offset);
        Ok(())
    }

    /// Reads a link's headers and measures it.
    fn open_link(&mut self, rl: &RawLink) -> Result<Link> {
        let serial = rl
            .flac
            .ok_or_else(|| Error::Unsupported("no FLAC stream in this link".into()))?;
        self.packets.start(serial, rl.start, rl.end)?;
        let head = self
            .packets
            .next_packet()?
            .ok_or_else(|| Error::Decode("Ogg FLAC: no first packet".into()))?;
        let info = parse_head(&head.data)?;
        self.enter(Link::new(serial, rl.start, rl.end, info))?;
        // What is there counts, not what STREAMINFO says: a recording may have only a part of
        // its first and last song, and the links after it start where its sound ends.
        let measured = self.measure()?;
        let mut link = self.link;
        link.frames = match (measured, info.total_samples) {
            (Some(m), Some(t)) => m.min(t),
            (Some(m), None) => m,
            (None, t) => t.unwrap_or(0),
        };
        Ok(link)
    }

    /// Finds where the current link's samples start to count and returns its length by its last
    /// granule position. Leaves the reader somewhere in the link.
    fn measure(&mut self) -> Result<Option<u64>> {
        let Some(g) = self.packets.last_granule()? else {
            return Ok(None);
        };
        self.rewind()?;
        self.lost_seen = self.packets.lost();
        if let Some((first, _)) = self.next_frame()? {
            if !self.tl.fills(first) {
                self.link.base = first;
            }
        }
        // The granule is the sample count at the end of the page's last packet.
        Ok(Some(g.saturating_sub(self.link.base)))
    }

    /// Goes to the start of `link`, with a timeline of its own.
    fn enter(&mut self, link: Link) -> Result<()> {
        let mut tl = Timeline::new(&link.info);
        tl.damaged = self.tl.damaged;
        tl.last_damage = self.tl.last_damage;
        if self.earlier_md5.is_none() {
            tl.disable_md5();
        }
        self.tl = tl;
        self.link = link;
        self.rewind()?;
        if let Some(p) = &self.pending {
            self.link.audio_page = p.page_offset;
        }
        self.lost_seen = self.packets.lost();
        Ok(())
    }

    /// Goes on to the next link; `false` when there is none.
    fn next_link(&mut self) -> Result<bool> {
        let Some(&link) = self.links.get(self.cur + 1) else {
            return Ok(false);
        };
        self.tl.finish();
        self.earlier_md5 = self.md5_ok();
        self.cur += 1;
        self.enter(link)?;
        Ok(true)
    }

    /// Reads past the metadata packets, keeping the first audio packet in `pending`.
    fn skip_headers(&mut self) -> Result<()> {
        while let Some(p) = self.packets.next_packet()? {
            if is_sync(&p.data) {
                self.pending = Some(p);
                break;
            }
            // Metadata blocks (and anything else that is not a frame) are skipped.
        }
        Ok(())
    }

    /// Back to the first audio packet of the link.
    fn rewind(&mut self) -> Result<()> {
        self.pending = None;
        self.packets
            .start(self.link.serial, self.link.start, self.link.end)?;
        // The first packet is the mapping header again.
        let _ = self.packets.next_packet()?;
        self.skip_headers()?;
        self.tl.next_sample = 0;
        Ok(())
    }

    /// Turns off MD5 verification (on by default); [`Self::md5_ok`] then stays `None`.
    pub fn disable_md5(&mut self) {
        self.earlier_md5 = None;
        self.tl.disable_md5();
    }

    /// The first link's STREAMINFO.
    pub fn info(&self) -> &StreamInfo {
        &self.info
    }

    /// Bit depth of the samples last read: the links of a chain may differ in it.
    pub fn bits_per_sample(&self) -> u32 {
        self.link.info.bits_per_sample
    }

    /// Samples per channel in all links that will be played.
    pub fn total_samples(&self) -> Option<u64> {
        self.total
    }

    /// Links that will be played.
    pub fn links(&self) -> usize {
        self.links.len()
    }

    /// Why playback stops before the end of the file, for a chain whose later link has another
    /// format or cannot be decoded.
    pub fn stop_reason(&self) -> Option<&str> {
        self.stop.as_deref()
    }

    pub fn damaged_frames(&self) -> u64 {
        self.tl.damaged
    }

    pub fn last_damage(&self) -> Option<&'static str> {
        self.tl.last_damage
    }

    /// See [`crate::flac::FlacReader::md5_ok`]. Of a chain, every link is checked.
    pub fn md5_ok(&self) -> Option<bool> {
        let this = self.tl.md5_result?;
        Some(this && self.earlier_md5?)
    }

    fn next_frame(&mut self) -> Result<Option<(u64, usize)>> {
        let params = self.link.info.params();
        loop {
            let p = match self.pending.take() {
                Some(p) => p,
                None => match self.packets.next_packet()? {
                    Some(p) => p,
                    None => return Ok(None),
                },
            };
            let lost = self.packets.lost();
            if lost != self.lost_seen {
                self.lost_seen = lost;
                self.tl.note_damage("Ogg page missing or damaged");
            }
            match decode_frame(&p.data, &params, &mut self.bufs) {
                Ok((h, _)) => {
                    let link = &self.link;
                    let first = link.info.first_sample(&h).saturating_sub(link.base);
                    return Ok(Some((first, h.block_size as usize)));
                }
                Err(FrameError::NeedMore) => self.tl.note_damage("frame cut short"),
                Err(FrameError::Invalid(why)) => {
                    if is_sync(&p.data) {
                        self.tl.note_damage(why);
                    }
                }
            }
        }
    }

    /// See [`crate::flac::FlacReader::read_block`]. A chained link that cannot be played is
    /// reported once as an error when playback reaches it.
    pub fn read_block(&mut self, out: &mut Vec<i32>) -> Result<usize> {
        out.clear();
        loop {
            if let Some(n) = self.tl.take_pending(out) {
                return Ok(n);
            }
            if self.tl.ended {
                return self.at_end();
            }
            let Some((fs, block)) = self.next_frame()? else {
                if self.next_link()? {
                    continue;
                }
                self.tl.finish();
                return self.at_end();
            };
            if let Some(n) = self.tl.accept(fs, block, &self.bufs, out) {
                return Ok(n);
            }
        }
    }

    fn at_end(&mut self) -> Result<usize> {
        if let Some(why) = &self.stop {
            if !self.stop_reported {
                self.stop_reported = true;
                return Err(Error::Unsupported(why.clone()));
            }
        }
        Ok(0)
    }

    /// See [`crate::flac::FlacReader::seek_sample`].
    pub fn seek_sample(&mut self, target: u64) -> Result<u64> {
        self.tl.reset_for_seek();
        self.earlier_md5 = None;
        self.stop_reported = false;
        if let Some(total) = self.total {
            if target >= total {
                let len = self.packets.pages().len();
                self.packets.seek_bytes(len)?;
                self.pending = None;
                self.tl.park_at_end(total);
                return Ok(total);
            }
        }
        let at = self
            .links
            .iter()
            .rposition(|l| l.offset <= target && l.frames > 0)
            .unwrap_or(0);
        if at != self.cur {
            if let Some(&link) = self.links.get(at) {
                self.cur = at;
                self.enter(link)?;
            }
        }
        let link = self.link;
        let target = target.saturating_sub(link.offset);
        let mut lo = link.audio_page;
        let mut hi = link.end;
        while hi.saturating_sub(lo) > 2 * MAX_PAGE as u64 {
            let mid = lo + (hi - lo) / 2;
            match self.packets.granule_page_after(mid, hi)? {
                // Strictly before the target, so no frame on or after this page can be the one
                // that holds it but start earlier.
                Some((off, g)) if g.saturating_sub(link.base) < target => lo = off,
                _ => hi = mid,
            }
        }
        if lo > link.audio_page {
            self.packets.seek_bytes(lo)?;
            self.pending = None;
            if let SeekOutcome::Landed(s) = self.seek_forward(target)? {
                return Ok(s);
            }
        }
        self.rewind()?;
        match self.seek_forward(target)? {
            SeekOutcome::Landed(s) => Ok(s),
            SeekOutcome::Overshoot => {
                self.rewind()?;
                Ok(link.offset)
            }
        }
    }

    /// Decodes up to the frame that holds the current link's sample `target`. The place landed on
    /// counts from the start of the file.
    fn seek_forward(&mut self, target: u64) -> Result<SeekOutcome> {
        let offset = self.link.offset;
        let mut first = true;
        loop {
            let Some((fs, block)) = self.next_frame()? else {
                if first {
                    return Ok(SeekOutcome::Overshoot);
                }
                // The link's last frames are lost.
                if self.next_link()? {
                    return Ok(SeekOutcome::Landed(self.link.offset));
                }
                let end = self.tl.next_sample;
                self.tl.park_at_end(end);
                return Ok(SeekOutcome::Landed(offset.saturating_add(end)));
            };
            if first && fs > target {
                return Ok(SeekOutcome::Overshoot);
            }
            first = false;
            self.tl.next_sample = fs + block as u64;
            if fs + block as u64 > target {
                let landed = self.tl.land(fs, block, target, &self.bufs);
                return Ok(SeekOutcome::Landed(offset.saturating_add(landed)));
            }
        }
    }
}

/// `lj_core::Decoder` for Ogg FLAC.
pub struct OggFlacDecoder<R> {
    reader: OggFlacReader<R>,
    ints: Vec<i32>,
}

impl<R: Read + Seek> OggFlacDecoder<R> {
    pub fn new(reader: OggFlacReader<R>) -> Self {
        OggFlacDecoder {
            reader,
            ints: Vec::new(),
        }
    }
}

impl<R: Read + Seek + Send> Decoder for OggFlacDecoder<R> {
    fn format(&self) -> PcmFormat {
        PcmFormat {
            sample_rate: self.reader.info.sample_rate,
            channels: self.reader.info.channels as u16,
        }
    }

    fn duration_ms(&self) -> Option<u64> {
        self.reader
            .total
            .map(|t| landed_ms(t, self.reader.info.sample_rate))
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Result<usize> {
        let n = self.reader.read_block(&mut self.ints)?;
        // The links of a chain may differ in depth.
        let scale = 1.0 / (1u64 << (self.reader.bits_per_sample() - 1)) as f32;
        out.clear();
        out.extend(self.ints.iter().map(|&s| s as f32 * scale));
        Ok(n)
    }

    fn seek(&mut self, ms: u64) -> Result<u64> {
        let rate = self.reader.info.sample_rate;
        let s = self.reader.seek_sample(ms_to_frame(ms, rate))?;
        Ok(landed_ms(s, rate))
    }
}

/// Opens an Ogg FLAC file as a `Decoder`.
pub fn open(path: &Path) -> Result<OggFlacDecoder<File>> {
    // Playback does not check the MD5; the reader API does by default.
    let mut reader = OggFlacReader::open(path)?;
    reader.disable_md5();
    Ok(OggFlacDecoder::new(reader))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flac::testenc::*;
    use crate::ogg::tests::page;
    use crate::ogg::{FLAG_BOS, FLAG_CONTINUED, FLAG_EOS};
    use std::io::Cursor;

    /// What a test file is made of besides its length.
    #[derive(Clone, Copy)]
    struct Spec {
        serial: u32,
        /// STREAMINFO says how long the stream is.
        total: bool,
        rate: u32,
        bits: u32,
        seed: u64,
    }

    const PLAIN: Spec = Spec {
        serial: 0x1234,
        total: true,
        rate: 32000,
        bits: 16,
        seed: 5,
    };

    fn build(n: usize) -> (Vec<u8>, Vec<i32>, Vec<(usize, usize)>) {
        build_as(n, PLAIN)
    }

    /// An Ogg FLAC file of `n` 1024-sample stereo frames, four frames per page, with frame 9
    /// split across two pages. Returns the file, the samples, and the page byte ranges.
    fn build_as(n: usize, spec: Spec) -> (Vec<u8>, Vec<i32>, Vec<(usize, usize)>) {
        let Spec {
            serial, rate, bits, ..
        } = spec;
        let mut rng = Rng(spec.seed);
        let mut frames = Vec::new();
        let mut all: Vec<Vec<i64>> = vec![Vec::new(), Vec::new()];
        for i in 0..n {
            let chans = vec![
                signal(&mut rng, 1024, bits, 0, i as f64),
                signal(&mut rng, 1024, bits, 0, i as f64 + 0.3),
            ];
            let s = Sub::new(Kind::Fixed(2));
            let h = Header {
                variable: false,
                number: i as u64,
                rate_code: 0,
                rate: 0,
                size_code: 0,
                block_code: None,
            };
            frames.push(frame(&h, Assign::LeftSide, bits, &chans, &[s.clone(), s]));
            for (a, c) in all.iter_mut().zip(&chans) {
                a.extend(c);
            }
        }
        let info = Info {
            rate,
            channels: 2,
            bits,
            total: if spec.total { (n * 1024) as u64 } else { 0 },
            min_block: 1024,
            max_block: 1024,
            md5: md5_of(&all, bits),
        };
        let mut head = vec![0x7F, b'F', b'L', b'A', b'C', 1, 0, 0, 1];
        head.extend(b"fLaC");
        head.extend([0x00, 0, 0, 34]);
        head.extend(streaminfo(&info));
        let comment = [0x84u8, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0];
        let mut file = Vec::new();
        let mut ranges = Vec::new();
        let mut push = |file: &mut Vec<u8>, p: Vec<u8>| {
            ranges.push((file.len(), file.len() + p.len()));
            file.extend(p);
        };
        // A second, unrelated stream multiplexed in, which must be ignored.
        push(
            &mut file,
            page(FLAG_BOS, 0, 99, 0, &[(b"\x01vorbis-ish", true)]),
        );
        push(&mut file, page(FLAG_BOS, 0, serial, 0, &[(&head, true)]));
        push(&mut file, page(0, 0, serial, 1, &[(&comment, true)]));
        let mut seq = 2;
        let mut i = 0;
        while i < n {
            let end = (i + 4).min(n);
            let flags = if end == n { FLAG_EOS } else { 0 };
            if i == 8 {
                // Frames 8 and the first part of 9 here, the rest of 9 on the next page.
                let cut = frames[9].len() / 255 * 255;
                push(
                    &mut file,
                    page(
                        0,
                        9 * 1024,
                        serial,
                        seq,
                        &[(&frames[8], true), (&frames[9][..cut], false)],
                    ),
                );
                seq += 1;
                push(
                    &mut file,
                    page(
                        FLAG_CONTINUED,
                        10 * 1024,
                        serial,
                        seq,
                        &[(&frames[9][cut..], true)],
                    ),
                );
                seq += 1;
                i = 10;
                continue;
            }
            let pk: Vec<(&[u8], bool)> = frames[i..end].iter().map(|f| (&f[..], true)).collect();
            push(
                &mut file,
                page(flags, (end * 1024) as u64, serial, seq, &pk),
            );
            seq += 1;
            i = end;
        }
        let mut inter = Vec::new();
        for k in 0..all[0].len() {
            inter.push(all[0][k] as i32);
            inter.push(all[1][k] as i32);
        }
        (file, inter, ranges)
    }

    fn decode(file: Vec<u8>) -> (Vec<i32>, OggFlacReader<Cursor<Vec<u8>>>) {
        let mut r = OggFlacReader::new(Cursor::new(file)).unwrap();
        let mut all = Vec::new();
        let mut buf = Vec::new();
        while r.read_block(&mut buf).unwrap() > 0 {
            all.extend_from_slice(&buf);
        }
        (all, r)
    }

    #[test]
    fn decodes_multiplexed_stream_with_split_packet() {
        let (file, want, _) = build(30);
        let (got, r) = decode(file);
        assert_eq!(r.damaged_frames(), 0, "{:?}", r.last_damage());
        assert_eq!(got, want);
        assert_eq!(r.md5_ok(), Some(true));
        assert_eq!(r.total_samples(), Some(30 * 1024));
    }

    #[test]
    fn seeks_sample_accurately() {
        let (file, want, _) = build(200);
        let total = (want.len() / 2) as u64;
        let mut r = OggFlacReader::new(Cursor::new(file)).unwrap();
        let mut rng = Rng(77);
        let mut buf = Vec::new();
        let mut targets: Vec<u64> = (0..50).map(|_| rng.below(total)).collect();
        targets.extend([0, 1, 1023, 1024, 9 * 1024 + 5, total - 1, total, total + 9]);
        for t in targets {
            assert_eq!(r.seek_sample(t).unwrap(), t.min(total), "seek {t}");
            let n = r.read_block(&mut buf).unwrap();
            if t >= total {
                assert_eq!(n, 0);
                continue;
            }
            let s = t as usize * 2;
            assert_eq!(&buf[..], &want[s..s + buf.len()], "seek {t}");
        }
    }

    #[test]
    fn missing_page_becomes_silence() {
        let (file, want, ranges) = build(30);
        // Drop the page with frames 10..14 (pages: other BOS, head, comment, 0..4, 4..8,
        // 8 + half of 9, rest of 9, 10..14, ...).
        let (a, b) = ranges[7];
        let mut cut = file[..a].to_vec();
        cut.extend(&file[b..]);
        let (got, r) = decode(cut);
        assert!(r.damaged_frames() >= 1);
        assert_eq!(got.len(), want.len());
        assert!(got[10 * 2048..14 * 2048].iter().all(|&s| s == 0));
        assert_eq!(&got[..10 * 2048], &want[..10 * 2048]);
        assert_eq!(&got[14 * 2048..], &want[14 * 2048..]);
    }

    #[test]
    fn damaged_ogg_never_panics() {
        let (one, _, _) = build(20);
        let other = Spec {
            serial: 7,
            total: false,
            ..PLAIN
        };
        let joined = [&one[..], &build_as(20, other).0, &one].concat();
        let mut rng = Rng(31);
        for k in 0..400 {
            let mut d = if k % 2 == 0 { &one } else { &joined }.clone();
            if k % 3 == 0 {
                d.truncate(rng.below(d.len() as u64) as usize);
            } else {
                for _ in 0..1 + rng.below(6) {
                    let i = rng.below(d.len() as u64) as usize;
                    d[i] ^= 1 << rng.below(8);
                }
            }
            if let Ok(mut r) = OggFlacReader::new(Cursor::new(d)) {
                let mut buf = Vec::new();
                let mut n = 0;
                while let Ok(k) = r.read_block(&mut buf) {
                    if k == 0 {
                        break;
                    }
                    n += k;
                    assert!(n < 10_000_000);
                }
                let _ = r.seek_sample(5000);
                let _ = r.read_block(&mut buf);
            }
        }
    }

    const SAME_SERIAL: Spec = Spec { seed: 6, ..PLAIN };
    const OTHER_SERIAL: Spec = Spec {
        serial: 0x99,
        ..SAME_SERIAL
    };

    #[test]
    fn joined_files_play_one_after_another() {
        for spec in [SAME_SERIAL, OTHER_SERIAL] {
            for total in [true, false] {
                for (a, b) in [(30, 30), (200, 30), (30, 200), (150, 150)] {
                    let (mut file, mut want, _) = build_as(a, Spec { total, ..PLAIN });
                    let (next, samples, _) = build_as(b, Spec { total, ..spec });
                    file.extend(next);
                    want.extend(samples);
                    let what = format!("{a} and {b} frames, serial {}, {total}", spec.serial);
                    let (got, r) = decode(file);
                    assert_eq!(r.links(), 2, "{what}");
                    assert_eq!(r.stop_reason(), None, "{what}");
                    assert_eq!(r.damaged_frames(), 0, "{what}: {:?}", r.last_damage());
                    assert_eq!(r.total_samples(), Some((a + b) as u64 * 1024), "{what}");
                    assert!(got == want, "{what}: other samples");
                    assert_eq!(r.md5_ok(), Some(true), "{what}");
                }
            }
        }
        // One file three times over: every link has the same length and page numbers.
        let (one, samples, _) = build(100);
        let (got, r) = decode([&one[..], &one, &one].concat());
        assert_eq!(r.links(), 3);
        assert_eq!(r.total_samples(), Some(300 * 1024));
        assert!(got == [&samples[..], &samples, &samples].concat());
    }

    #[test]
    fn seeks_into_every_link_of_a_chain() {
        for spec in [SAME_SERIAL, OTHER_SERIAL] {
            let (a, mut want, _) = build(150);
            let (b, samples, _) = build_as(
                120,
                Spec {
                    total: false,
                    ..spec
                },
            );
            want.extend(samples);
            want.extend_from_within(..150 * 2048);
            let mut r = OggFlacReader::new(Cursor::new([&a[..], &b, &a].concat())).unwrap();
            let total = (want.len() / 2) as u64;
            assert_eq!(r.total_samples(), Some(total));
            let (one, two) = (150 * 1024, 270 * 1024);
            let mut targets = vec![0, one - 1, one, one + 1, two - 1, two, two + 1, one, 5];
            targets.extend([total - 1, total, total + 9]);
            let mut rng = Rng(78);
            targets.extend((0..40).map(|_| rng.below(total)));
            let mut buf = Vec::new();
            for t in targets {
                assert_eq!(r.seek_sample(t).unwrap(), t.min(total), "seek {t}");
                // The next block too, which may be of the next link.
                let mut at = t.min(total) as usize * 2;
                for _ in 0..2 {
                    r.read_block(&mut buf).unwrap();
                    assert_eq!(buf.is_empty(), at == want.len(), "seek {t}");
                    assert!(buf[..] == want[at..at + buf.len()], "seek {t}");
                    at += buf.len();
                }
            }
        }
    }

    #[test]
    fn a_link_at_another_rate_ends_the_file_with_one_error() {
        let (mut file, want, _) = build(30);
        file.extend(
            build_as(
                30,
                Spec {
                    rate: 44100,
                    ..OTHER_SERIAL
                },
            )
            .0,
        );
        let mut r = OggFlacReader::new(Cursor::new(file)).unwrap();
        assert_eq!(r.links(), 1);
        assert_eq!(r.total_samples(), Some(30 * 1024));
        assert!(r.stop_reason().is_some());
        let mut got = Vec::new();
        let mut buf = Vec::new();
        let err = loop {
            match r.read_block(&mut buf) {
                Ok(0) => panic!("no error at the change of rate"),
                Ok(_) => got.extend_from_slice(&buf),
                Err(e) => break e,
            }
        };
        assert!(matches!(err, Error::Unsupported(_)), "{err}");
        assert!(got == want);
        assert_eq!(r.read_block(&mut buf).unwrap(), 0);
    }

    #[test]
    fn a_link_of_another_depth_is_as_loud_as_it_was() {
        let (mut file, a, _) = build(30);
        let deep = Spec {
            bits: 24,
            ..OTHER_SERIAL
        };
        let (next, b, _) = build_as(30, deep);
        file.extend(next);
        let mut want: Vec<f32> = a.iter().map(|&s| s as f32 / 32768.0).collect();
        want.extend(b.iter().map(|&s| s as f32 / 8_388_608.0));
        let mut d = OggFlacDecoder::new(OggFlacReader::new(Cursor::new(file)).unwrap());
        let mut got = Vec::new();
        let mut buf = Vec::new();
        while d.read(&mut buf).unwrap() > 0 {
            got.extend_from_slice(&buf);
        }
        assert!(got == want);
        // And back: 40 frames in, 20 frames in.
        for frame in [40usize, 20] {
            assert_eq!(d.seek(frame as u64 * 32).unwrap(), frame as u64 * 32);
            let n = d.read(&mut buf).unwrap() * 2;
            assert!(n > 0 && buf[..] == want[frame * 2048..frame * 2048 + n]);
        }
    }

    #[test]
    fn a_link_cut_short_is_followed_by_the_next() {
        for total in [true, false] {
            let (a, sa, _) = build_as(30, Spec { total, ..PLAIN });
            let (b, sb, ranges) = build_as(
                30,
                Spec {
                    total,
                    ..SAME_SERIAL
                },
            );
            // Into the page with frames 10..14.
            let b = &b[..ranges[7].0 + 100];
            let want = [&sa[..], &sb[..10 * 2048], &sa].concat();
            let mut r = OggFlacReader::new(Cursor::new([&a[..], b, &a].concat())).unwrap();
            assert_eq!(r.links(), 3);
            assert_eq!(r.total_samples(), Some(70 * 1024));
            let mut buf = Vec::new();
            for from in [0usize, 40 * 1024 - 1, 40 * 1024] {
                assert_eq!(r.seek_sample(from as u64).unwrap(), from as u64);
                let mut got = Vec::new();
                while r.read_block(&mut buf).unwrap() > 0 {
                    got.extend_from_slice(&buf);
                }
                assert!(got == want[from * 2..], "from {from}");
            }
            // At the end of the file.
            let (got, r) = decode([&a[..], b].concat());
            assert_eq!(r.total_samples(), Some(40 * 1024));
            assert!(got == want[..40 * 2048]);
        }
    }

    #[test]
    fn garbage_between_and_after_links_is_passed_over() {
        let mut rng = Rng(9);
        let mut junk: Vec<u8> = (0..300_000).map(|_| rng.next() as u8).collect();
        junk[1000..1004].copy_from_slice(b"OggS");
        let (mut file, mut want, _) = build(30);
        let (next, samples, _) = build_as(
            30,
            Spec {
                total: false,
                ..OTHER_SERIAL
            },
        );
        want.extend(samples);
        file.extend(&junk);
        file.extend(next);
        file.extend(&junk);
        let (got, r) = decode(file);
        assert_eq!(r.links(), 2);
        assert_eq!(r.total_samples(), Some(60 * 1024));
        assert!(got == want);
    }

    /// Counts the bytes read.
    struct Counting(Cursor<Vec<u8>>, std::rc::Rc<std::cell::Cell<usize>>);

    impl Read for Counting {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(buf)?;
            self.1.set(self.1.get() + n);
            Ok(n)
        }
    }

    impl Seek for Counting {
        fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
            self.0.seek(pos)
        }
    }

    #[test]
    fn a_file_of_one_link_is_not_read_whole_to_open_it() {
        for total in [true, false] {
            let (file, _, _) = build_as(2000, Spec { total, ..PLAIN });
            let len = file.len();
            let read = std::rc::Rc::new(std::cell::Cell::new(0));
            let r = OggFlacReader::new(Counting(Cursor::new(file), read.clone())).unwrap();
            assert_eq!(r.links(), 1);
            assert_eq!(r.total_samples(), Some(2000 * 1024));
            assert!(read.get() < len / 2, "{} of {len} bytes", read.get());
        }
    }
}
