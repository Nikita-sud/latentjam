// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
// Android subset modified by LatentJam. See desktop-codecs/README.md.

//! Ogg Opus files (RFC 7845): links of a chain, the 48 kHz sample timeline from granule
//! positions, pre-skip and end trimming, lost pages and sample-accurate seeking.
//!
//! Timeline: a page's granule position counts every sample (at 48 kHz, pre-skip included) of
//! the packets finished on it (RFC 7845 section 4). Packet durations come from their TOC bytes.
//! After a reset (link start, a gap, a seek) we gather packets up to the first one carrying a
//! granule and count their durations back to the position at which the first of them starts.
//! A link's output runs from `start + pre_skip` (its start is non-zero for a stream that begins
//! mid-way) to the granule of its last page; decoded samples outside that range are dropped.
//!
//! Lost pages: the missing stretch is concealed with the decoder's packet loss concealment, its
//! last packet's worth from the in-band FEC of the packet after the hole when there is one (as
//! `opus_demo` does), so the output keeps its length.
//!
//! Seeking restarts the decoder at least 80 ms (RFC 7845 section 4.6) before the target and
//! decodes up to it. The output then converges to what a straight decode gives but is not bit
//! for bit the same: the decoder's state (energy prediction, filter memories) was built from
//! different history. Targets within the first 80 ms after a link's start decode from the
//! link's start and are exact.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use lj_codecs::ogg::{Page, PageReader, MAX_PAGE, NO_GRANULE};
use lj_core::{ChannelLayout, Decoder, Error, PcmFormat, Result};

use super::head::{is_head_packet, is_tags_packet, output_channel_order, parse_head, OpusHead};
use super::oggin::{granule_of, OggIn, Pkt};
use crate::multistream::MultistreamDecoder;
use crate::packet::packet_samples;

/// The output rate: Opus always decodes to 48 kHz here.
pub const RATE: u32 = 48000;
/// Seek pre-roll (RFC 7845 section 4.6).
pub const PREROLL: i64 = 3840;
/// Audio lost to damage is concealed for at most this many seconds.
const MAX_GAP_SECONDS: i64 = 10;
/// Largest packet: 120 ms.
const MAX_FRAME: usize = 5760;
/// Concealment is produced in pieces of at most this many samples.
const PLC_CHUNK: i64 = 960;
/// More links than this in one file is treated as damage.
const MAX_LINKS: usize = 2;

#[derive(Debug, Clone)]
struct Link {
    end: u64,
    serial: u32,
    head: OpusHead,
    /// Page on which the first audio packet starts.
    audio_page: u64,
    /// Granule position at which decoding the link starts (non-zero: started mid-way).
    start: i64,
    /// Granule position of the link's last page: output stops there.
    last: i64,
    frames: u64,
    /// Output frames before this link.
    offset: u64,
    /// The first audio page(s) were lost: the link starts at 0 with concealment.
    lost_start: bool,
}

impl Link {
    /// Granule of the link's output frame 0.
    fn base(&self) -> i64 {
        self.start.saturating_add(self.head.pre_skip as i64)
    }
}

struct RawLink {
    start: u64,
    end: u64,
    opus: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyncMode {
    LinkStart,
    AfterGap(i64),
    Seek,
}

struct SyncPoint {
    first_start: i64,
    trusted: bool,
}

/// A block of output: interleaved frames starting at an exact sample position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frames {
    /// Position of the first frame, counted from the start of the file (48 kHz frames).
    pub start: u64,
    pub frames: usize,
}

/// An Ogg Opus file yielding 48 kHz `f32` frames with exact positions.
pub struct OpusReader<R> {
    ogg: OggIn<R>,
    links: Vec<Link>,
    stop: Option<String>,
    stop_reported: bool,
    total: u64,
    cur: usize,
    channels: usize,
    dec: MultistreamDecoder,
    order: Vec<usize>,
    pending: VecDeque<Pkt>,
    synced: bool,
    sync_mode: SyncMode,
    /// Granule position at which the next decoded output starts.
    pos_g: i64,
    /// Output before this granule position is dropped.
    emit_from: i64,
    /// Concealment still owed before the next packet (samples).
    owed: i64,
    buf: Vec<f32>,
    /// Part of `buf` still to hand out: start, end (frames), output position.
    ready: Option<(usize, usize, u64)>,
    next_frame: u64,
    ended: bool,
    gaps: u64,
    bad_packets: u64,
}

impl OpusReader<File> {
    pub fn open(path: &Path) -> Result<Self> {
        Self::new(File::open(path)?)
    }
}

/// A 48 kHz decoder set up as `head` says: streams, coupling, channel mapping and output gain.
/// Its output is in stream order; [`output_channel_order`] gives the conventional order.
pub fn decoder_for_head(head: &OpusHead) -> Result<MultistreamDecoder> {
    let mut d = MultistreamDecoder::new(
        RATE as i32,
        head.channels,
        head.streams,
        head.coupled,
        &head.mapping,
    )
    .map_err(|e| Error::Decode(format!("Ogg Opus: decoder setup failed ({e})")))?;
    d.set_gain(head.output_gain as i32);
    Ok(d)
}

/// Duration of a packet in 48 kHz samples, or `None` when its TOC is unusable.
fn duration(p: &[u8]) -> Option<i64> {
    let n = packet_samples(p, RATE as i32);
    (n > 0).then_some(n as i64)
}

impl<R: Read + Seek> OpusReader<R> {
    pub fn new(r: R) -> Result<Self> {
        Self::from_pages(PageReader::new(r)?)
    }

    pub(crate) fn from_pages(pages: PageReader<R>) -> Result<Self> {
        let mut ogg = OggIn::new(pages);
        let raw = find_links(ogg.pages())?;
        if raw.len() != 1 {
            return Err(Error::Unsupported("mobile: expected one Ogg link".into()));
        }
        let mut links: Vec<Link> = Vec::new();
        let mut stop = None;
        let mut offset = 0u64;
        for (i, rl) in raw.iter().enumerate() {
            let mut link = match open_link(&mut ogg, rl) {
                Ok(l) => l,
                Err(e) if i == 0 => return Err(e),
                Err(e) => {
                    stop = Some(format!("chained Ogg link {} cannot be played: {e}", i + 1));
                    break;
                }
            };
            if let Some(first) = links.first() {
                if link.head.channels != first.head.channels {
                    stop = Some(format!(
                        "chained Ogg link {} changes the channel count from {} to {}",
                        i + 1,
                        first.head.channels,
                        link.head.channels
                    ));
                    break;
                }
            }
            link.offset = offset;
            offset = offset.saturating_add(link.frames);
            links.push(link);
        }
        let Some(first) = links.first() else {
            return Err(Error::Unsupported("no Opus stream".into()));
        };
        let head = first.head.clone();
        let channels = head.channels;
        let mut r = OpusReader {
            ogg,
            stop,
            stop_reported: false,
            total: offset,
            cur: 0,
            channels,
            dec: decoder_for_head(&head)?,
            order: output_channel_order(head.family, channels),
            pending: VecDeque::new(),
            synced: false,
            sync_mode: SyncMode::LinkStart,
            pos_g: 0,
            emit_from: 0,
            owed: 0,
            buf: vec![0.0; MAX_FRAME * channels],
            ready: None,
            next_frame: 0,
            ended: false,
            gaps: 0,
            bad_packets: 0,
            links,
        };
        r.start_link(0)?;
        Ok(r)
    }

    /// The first link's `OpusHead`.
    pub fn head(&self) -> &OpusHead {
        &self.links[0].head
    }

    /// Output channels.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// The channel mapping family of the link being played.
    pub fn mapping_family(&self) -> u8 {
        self.links
            .get(self.cur)
            .or(self.links.first())
            .map_or(0, |l| l.head.family)
    }

    /// Frames (48 kHz) in the playable links, pre-skip and end trimming applied.
    pub fn total_frames(&self) -> u64 {
        self.total
    }

    pub fn links(&self) -> usize {
        self.links.len()
    }

    pub fn stop_reason(&self) -> Option<&str> {
        self.stop.as_deref()
    }

    pub fn position(&self) -> u64 {
        self.next_frame
    }

    /// Times pages or packet pieces were missing (each one concealed or resynchronised).
    pub fn gaps(&self) -> u64 {
        self.gaps
    }

    /// Packets that could not be decoded (concealed instead).
    pub fn bad_packets(&self) -> u64 {
        self.bad_packets
    }

    pub fn bad_pages(&mut self) -> u64 {
        self.ogg.pages().bad_pages()
    }

    fn start_link(&mut self, i: usize) -> Result<()> {
        let link = self.links[i].clone();
        // A fresh decoder for every link: its own header, gain and mapping.
        self.dec = decoder_for_head(&link.head)?;
        self.order = output_channel_order(link.head.family, link.head.channels);
        self.cur = i;
        self.ogg.start(link.serial, link.audio_page, link.end)?;
        self.pending.clear();
        self.synced = false;
        self.owed = 0;
        self.sync_mode = if link.lost_start {
            SyncMode::AfterGap(link.start)
        } else {
            SyncMode::LinkStart
        };
        self.pos_g = link.start;
        self.emit_from = link.base();
        self.ended = false;
        Ok(())
    }

    fn frame_of(&self, g: i64) -> u64 {
        let l = &self.links[self.cur];
        let rel = g.saturating_sub(l.base()).max(0) as u64;
        l.offset.saturating_add(rel)
    }

    /// Reads the next block. `None` at the end. A chained link that cannot be played is
    /// reported once as an error when playback reaches it.
    pub fn read_frames(&mut self, out: &mut Vec<f32>) -> Result<Option<Frames>> {
        out.clear();
        loop {
            if let Some((a, b, frame)) = self.ready.take() {
                self.interleave(a, b, out);
                self.next_frame = frame + (b - a) as u64;
                return Ok(Some(Frames {
                    start: frame,
                    frames: b - a,
                }));
            }
            if self.ended {
                if let Some(why) = &self.stop {
                    if !self.stop_reported {
                        self.stop_reported = true;
                        return Err(Error::Unsupported(why.clone()));
                    }
                }
                return Ok(None);
            }
            self.step()?;
        }
    }

    fn interleave(&self, a: usize, b: usize, out: &mut Vec<f32>) {
        let ch = self.channels;
        reorder_frames(&self.buf[a * ch..b * ch], &self.order, out);
    }

    /// Hands out decoded samples `[start, start + n)` (granule positions) of `buf`, clipped to
    /// the link's end, `end_cap` and `emit_from`.
    fn emit(&mut self, start: i64, n: usize, end_cap: Option<i64>) {
        let l = &self.links[self.cur];
        let mut end = start.saturating_add(n as i64);
        end = end.min(l.last).max(start);
        if let Some(g) = end_cap {
            if g < end {
                end = g.max(start);
            }
        }
        let lo = start.max(self.emit_from);
        if end > lo {
            let frame = self.frame_of(lo);
            self.ready = Some(((lo - start) as usize, (end - start) as usize, frame));
        }
    }

    fn step(&mut self) -> Result<()> {
        if !self.synced {
            return self.resync();
        }
        if self.owed > 0 {
            return self.conceal();
        }
        let p = match self.pending.pop_front() {
            Some(p) => p,
            None => match self.ogg.next_packet()? {
                Some(p) => p,
                None => return self.end_of_link(),
            },
        };
        if p.after_gap {
            self.gaps += 1;
            self.pending.push_front(p);
            self.synced = false;
            self.sync_mode = SyncMode::AfterGap(self.pos_g);
            return Ok(());
        }
        if is_head_packet(&p.data) || is_tags_packet(&p.data) {
            return Ok(());
        }
        let Some(dur) = duration(&p.data) else {
            // No usable TOC: its length is unknown, so the timeline resumes from the next
            // granule position.
            self.bad_packets += 1;
            self.synced = false;
            self.sync_mode = SyncMode::AfterGap(self.pos_g);
            return Ok(());
        };
        let ch = self.channels;
        let mut n =
            self.dec
                .decode_float(Some(&p.data), &mut self.buf, MAX_FRAME as i32, false, false);
        if n < 0 {
            self.bad_packets += 1;
            n = self.plc(dur);
        }
        let n = n.max(0) as usize;
        debug_assert!(n * ch <= self.buf.len());
        let start = self.pos_g;
        self.pos_g = start.saturating_add(n as i64);
        let cap = if p.eos { p.granule } else { None };
        self.emit(start, n, cap);
        Ok(())
    }

    /// Conceals `n` samples into `buf` (n a multiple of 2.5 ms; at most 120 ms).
    fn plc(&mut self, n: i64) -> i32 {
        let n = n.clamp(0, MAX_FRAME as i64) as i32;
        let r = self.dec.decode_float(None, &mut self.buf, n, false, false);
        if r < 0 {
            let k = n as usize * self.channels;
            self.buf[..k].iter_mut().for_each(|v| *v = 0.0);
            n
        } else {
            r
        }
    }

    /// Produces the next piece of concealment owed for lost packets. The last packet's worth
    /// comes from the next packet's in-band FEC where the decoder finds one.
    fn conceal(&mut self) -> Result<()> {
        let next_dur = self.pending.front().and_then(|p| duration(&p.data));
        let unit = (RATE / 400) as i64;
        let start = self.pos_g;
        let n;
        if self.owed % unit != 0 {
            // Not a whole number of 2.5 ms units (odd granules): the remainder is silence.
            n = (self.owed % unit) as i32;
            let k = n as usize * self.channels;
            self.buf[..k].iter_mut().for_each(|v| *v = 0.0);
        } else if let Some(d) = next_dur.filter(|&d| d == self.owed) {
            let data = self
                .pending
                .front()
                .map(|p| p.data.clone())
                .unwrap_or_default();
            let r = self
                .dec
                .decode_float(Some(&data), &mut self.buf, d as i32, true, false);
            n = if r < 0 { self.plc(d) } else { r };
        } else {
            let mut want = self.owed.min(PLC_CHUNK);
            if let Some(d) = next_dur {
                // Leave exactly the next packet's length for its FEC.
                if self.owed > d {
                    want = want.min(self.owed - d);
                }
            }
            n = self.plc(want);
        }
        let n = (n.max(0) as i64).min(self.owed).max(1);
        self.owed -= n;
        self.pos_g = start.saturating_add(n);
        self.emit(start, n as usize, None);
        Ok(())
    }

    fn resync(&mut self) -> Result<()> {
        let mode = self.sync_mode;
        let link = self.links[self.cur].clone();
        let Some(sp) = gather(
            &mut self.ogg,
            &mut self.pending,
            mode,
            &mut self.bad_packets,
        )?
        else {
            return self.end_of_link();
        };
        match mode {
            SyncMode::LinkStart => {
                self.pos_g = sp.first_start;
                self.emit_from = link.base();
            }
            SyncMode::AfterGap(was) => {
                let c = sp.first_start;
                if c > was && c - was <= MAX_GAP_SECONDS * RATE as i64 {
                    self.owed = c - was;
                    self.pos_g = was;
                } else {
                    // Overlap, or a hole too long to conceal: carry on from the packets'
                    // own position and never hand out a position twice.
                    self.pos_g = c;
                    self.emit_from = self.emit_from.max(was);
                }
            }
            SyncMode::Seek => self.pos_g = sp.first_start,
        }
        self.synced = true;
        Ok(())
    }

    fn end_of_link(&mut self) -> Result<()> {
        if self.cur + 1 < self.links.len() {
            self.start_link(self.cur + 1)
        } else {
            self.ended = true;
            Ok(())
        }
    }

    fn park_at_end(&mut self) {
        self.ended = true;
        self.ready = None;
        self.owed = 0;
        self.pending.clear();
        self.next_frame = self.total;
    }

    /// Moves to frame `target` (48 kHz) and returns where it landed: `target` itself, or the
    /// end. See the module notes for how the output after a seek relates to a straight decode.
    pub fn seek_frame(&mut self, target: u64) -> Result<u64> {
        self.ready = None;
        self.owed = 0;
        self.stop_reported = false;
        if target >= self.total {
            self.park_at_end();
            return Ok(self.total);
        }
        let i = self
            .links
            .iter()
            .rposition(|l| l.offset <= target && l.frames > 0)
            .unwrap_or(0);
        if i != self.cur {
            self.start_link(i)?;
        }
        let link = self.links[i].clone();
        let t = link.base().saturating_add((target - link.offset) as i64);
        // Decoding must start at least the pre-roll before the target.
        let want = t - PREROLL;
        if want > link.start {
            let mut lo = link.audio_page;
            let mut hi = link.end.min(self.ogg.pages().len());
            while hi.saturating_sub(lo) > 2 * MAX_PAGE as u64 {
                let mid = lo + (hi - lo) / 2;
                match granule_page_after(self.ogg.pages(), link.serial, mid, hi)? {
                    Some((off, g)) if g < want => lo = off,
                    _ => hi = mid,
                }
            }
            let mut cand = lo;
            for _ in 0..16 {
                if cand <= link.audio_page {
                    break;
                }
                if self.seek_from(&link, cand, SyncMode::Seek, t, want)? {
                    return Ok(self.landed());
                }
                match granule_page_before(
                    self.ogg.pages(),
                    link.serial,
                    link.audio_page,
                    cand,
                    want,
                )? {
                    Some(off) => cand = off,
                    None => break,
                }
            }
        }
        self.seek_from(&link, link.audio_page, SyncMode::LinkStart, t, want)?;
        Ok(self.landed())
    }

    fn landed(&mut self) -> u64 {
        if let Some((_, _, f)) = self.ready {
            f
        } else {
            self.park_at_end();
            self.total
        }
    }

    /// Restarts decoding at page `off` and decodes up to the output that holds `t`. `false`
    /// when that page starts after `want` (or its position is unknown).
    fn seek_from(
        &mut self,
        link: &Link,
        off: u64,
        mode: SyncMode,
        t: i64,
        want: i64,
    ) -> Result<bool> {
        self.ogg.start(link.serial, off, link.end)?;
        self.pending.clear();
        self.ready = None;
        self.owed = 0;
        self.ended = false;
        self.dec = decoder_for_head(&link.head)?;
        self.sync_mode = mode;
        let sp = gather(
            &mut self.ogg,
            &mut self.pending,
            mode,
            &mut self.bad_packets,
        )?;
        let Some(sp) = sp else {
            if mode == SyncMode::Seek {
                return Ok(false);
            }
            self.end_of_link()?;
            self.emit_from = i64::MIN;
            return self.run_to_output();
        };
        if mode == SyncMode::Seek && (!sp.trusted || sp.first_start > want) {
            return Ok(false);
        }
        self.synced = true;
        self.pos_g = if mode == SyncMode::LinkStart && link.lost_start {
            link.start
        } else {
            sp.first_start
        };
        if mode == SyncMode::LinkStart && link.lost_start && sp.first_start > link.start {
            self.owed = sp.first_start - link.start;
        }
        self.emit_from = t.max(link.base());
        self.run_to_output()
    }

    fn run_to_output(&mut self) -> Result<bool> {
        while self.ready.is_none() && !self.ended {
            self.step()?;
        }
        Ok(true)
    }
}

/// Gathers packets from `pending` and then the stream up to the first one carrying a granule
/// position and works out where the first of them starts. A gap inside drops everything before
/// it; packets without a usable TOC are dropped. `None` when the link has no packets left.
fn gather<R: Read + Seek>(
    ogg: &mut OggIn<R>,
    pending: &mut VecDeque<Pkt>,
    mode: SyncMode,
    bad: &mut u64,
) -> Result<Option<SyncPoint>> {
    let mut src = std::mem::take(pending);
    let mut list: Vec<(Pkt, i64)> = Vec::new();
    let mut granule = None;
    // A single packet bound is insufficient for pages without a granule.
    let mut bytes_left: usize = 2 << 20;
    let mut packets_left: usize = 512;
    loop {
        let p = match src.pop_front() {
            Some(p) => p,
            None => match ogg.next_packet()? {
                Some(p) => p,
                None => break,
            },
        };
        if p.after_gap || packets_left == 0 || p.data.len() > bytes_left {
            return Err(Error::Decode(
                "mobile: damaged or oversized Ogg group".into(),
            ));
        }
        packets_left -= 1;
        bytes_left -= p.data.len();
        if is_head_packet(&p.data) || is_tags_packet(&p.data) {
            continue;
        }
        let Some(d) = duration(&p.data) else {
            *bad += 1;
            continue;
        };
        let g = p.granule.map(|g| (g, p.eos));
        list.push((p, d));
        if g.is_some() {
            granule = g;
            break;
        }
    }
    if list.is_empty() {
        return Ok(None);
    }
    let total: i64 = list.iter().map(|x| x.1).sum();
    let sp = match granule {
        Some((g, eos)) => {
            let c = g.saturating_sub(total);
            match (eos, mode) {
                (false, _) => SyncPoint {
                    first_start: c,
                    trusted: true,
                },
                // An end-of-stream granule may be cut short (end trimming), so it says nothing
                // about the start unless that would be positive. A link this short starts at 0.
                (true, SyncMode::LinkStart) => SyncPoint {
                    first_start: c.max(0),
                    trusted: true,
                },
                (true, SyncMode::AfterGap(was)) => SyncPoint {
                    first_start: c.max(was),
                    trusted: true,
                },
                (true, SyncMode::Seek) => SyncPoint {
                    first_start: c,
                    trusted: false,
                },
            }
        }
        None => match mode {
            SyncMode::LinkStart => SyncPoint {
                first_start: 0,
                trusted: true,
            },
            SyncMode::AfterGap(was) => SyncPoint {
                first_start: was,
                trusted: true,
            },
            SyncMode::Seek => SyncPoint {
                first_start: 0,
                trusted: false,
            },
        },
    };
    for (mut p, _) in list.into_iter().rev() {
        p.after_gap = false;
        src.push_front(p);
    }
    *pending = src;
    Ok(Some(sp))
}

fn find_links<R: Read + Seek>(pages: &mut PageReader<R>) -> Result<Vec<RawLink>> {
    let len = pages.len();
    let mut out = Vec::new();
    let mut off = 0u64;
    let mut page = Page::default();
    while out.len() < MAX_LINKS {
        pages.seek_to(off)?;
        let mut serials = Vec::new();
        let mut opus = None;
        let mut start = None;
        let mut group_end = off;
        while serials.len() < 256 && pages.next_page(&mut page)? {
            if !page.bos() {
                break;
            }
            start.get_or_insert(page.offset);
            if opus.is_none() && page.first_packet().is_some_and(is_head_packet) {
                opus = Some(page.serial);
            }
            serials.push(page.serial);
            group_end = page.offset + page.size as u64;
        }
        let Some(start) = start else {
            break;
        };
        if serials.len() != 1 {
            return Err(Error::Decode("mobile: multiplexed Ogg".into()));
        }
        let end = link_end(pages, group_end, &serials, len)?;
        out.push(RawLink { start, end, opus });
        if end >= len || end <= start {
            break;
        }
        off = end;
    }
    Ok(out)
}

/// Offset of the first page at or after `from` that is not a continuation of the streams in
/// `serials`, or the file length (every page header is read: a later link may reuse a serial).
fn link_end<R: Read + Seek>(
    pages: &mut PageReader<R>,
    from: u64,
    serials: &[u32],
    len: u64,
) -> Result<u64> {
    let mut page = Page::default();
    pages.seek_to(from)?;
    while pages.next_page(&mut page)? {
        if page.bos() || !serials.contains(&page.serial) {
            return Ok(page.offset);
        }
    }
    Ok(len)
}

fn open_link<R: Read + Seek>(ogg: &mut OggIn<R>, rl: &RawLink) -> Result<Link> {
    let serial = rl
        .opus
        .ok_or_else(|| Error::Unsupported("no Opus stream in this link".into()))?;
    ogg.start(serial, rl.start, rl.end)?;
    let head_pkt = ogg
        .next_packet()?
        .ok_or_else(|| Error::Decode("Ogg Opus: OpusHead missing".into()))?;
    let head = parse_head(&head_pkt.data)?;
    let mut second = ogg
        .next_packet()?
        .ok_or_else(|| Error::Decode("Ogg Opus: OpusTags missing".into()))?;
    // The first audio packet starts on a fresh page (RFC 7845 section 3).
    let first = if is_tags_packet(&second.data) {
        ogg.next_packet()?
    } else if std::mem::take(&mut second.after_gap) {
        // The tags were dropped: longer than a packet may be (a large cover), or damaged.
        // Nothing in them is needed here, and no audio is missing.
        Some(second)
    } else {
        return Err(Error::Decode(
            "Ogg Opus: second packet is not OpusTags".into(),
        ));
    };
    let audio_page = first.as_ref().map_or(rl.end, |p| p.start_page);
    let lost = first.as_ref().is_some_and(|p| p.after_gap);
    if lost {
        return Err(Error::Decode("mobile: gap in first Ogg packets".into()));
    }
    let mut pending: VecDeque<Pkt> = first.into_iter().collect();
    let mut bad = 0;
    let sp = gather(ogg, &mut pending, SyncMode::LinkStart, &mut bad)?;
    if bad != 0 {
        return Err(Error::Decode("mobile: invalid initial Ogg packet".into()));
    }
    let c = sp.map_or(0, |s| s.first_start);
    let cap = MAX_GAP_SECONDS * RATE as i64;
    let lost_start = lost && c > 0 && c <= cap;
    let start = if lost_start { 0 } else { c.max(0) };
    let last = last_granule(ogg.pages(), serial, rl.start, rl.end)?.unwrap_or(start);
    let base = start.saturating_add(head.pre_skip as i64);
    let frames = last.saturating_sub(base).max(0) as u64;
    Ok(Link {
        end: rl.end,
        serial,
        head,
        audio_page,
        start,
        last,
        frames,
        offset: 0,
        lost_start,
    })
}

fn last_granule<R: Read + Seek>(
    pages: &mut PageReader<R>,
    serial: u32,
    start: u64,
    end: u64,
) -> Result<Option<i64>> {
    let end = end.min(pages.len());
    let mut window = 2 * MAX_PAGE as u64;
    let mut page = Page::default();
    loop {
        let from = end.saturating_sub(window).max(start);
        pages.seek_to(from)?;
        let mut last = None;
        while pages.next_page(&mut page)? && page.offset < end {
            if page.serial == serial && !page.bos() {
                if let Some(g) = granule_of(page.granule) {
                    last = Some(g);
                }
            }
        }
        if last.is_some() || from == start {
            return Ok(last);
        }
        window = window.saturating_mul(4);
    }
}

fn granule_page_after<R: Read + Seek>(
    pages: &mut PageReader<R>,
    serial: u32,
    from: u64,
    limit: u64,
) -> Result<Option<(u64, i64)>> {
    pages.seek_to(from)?;
    let mut page = Page::default();
    while pages.pos() < limit && pages.next_page(&mut page)? {
        if page.offset >= limit {
            break;
        }
        if page.serial == serial && page.granule != NO_GRANULE && !page.bos() {
            if let Some(g) = granule_of(page.granule) {
                return Ok(Some((page.offset, g)));
            }
        }
    }
    Ok(None)
}

fn granule_page_before<R: Read + Seek>(
    pages: &mut PageReader<R>,
    serial: u32,
    floor: u64,
    before: u64,
    t: i64,
) -> Result<Option<u64>> {
    let mut window = 2 * MAX_PAGE as u64;
    let mut page = Page::default();
    loop {
        let from = before.saturating_sub(window).max(floor);
        pages.seek_to(from)?;
        let mut found = None;
        while pages.next_page(&mut page)? && page.offset < before {
            if page.serial == serial && !page.bos() {
                if let Some(g) = granule_of(page.granule) {
                    if g < t {
                        found = Some(page.offset);
                    }
                }
            }
        }
        if found.is_some() || from == floor {
            return Ok(found);
        }
        window = window.saturating_mul(4);
    }
}

/// Frame index (48 kHz) for a time in milliseconds, rounded down.
pub(crate) fn ms_to_frame(ms: u64) -> u64 {
    let v = ms as u128 * RATE as u128 / 1000;
    u64::try_from(v).unwrap_or(u64::MAX)
}

/// Milliseconds for a frame index, rounded to the nearest.
pub(crate) fn landed_ms(frame: u64) -> u64 {
    let v = (frame as u128 * 1000 + RATE as u128 / 2) / RATE as u128;
    u64::try_from(v).unwrap_or(u64::MAX)
}

/// Appends the interleaved frames of `src` to `out` with output channel `o` taken from decoded
/// channel `order[o]`.
fn reorder_frames(src: &[f32], order: &[usize], out: &mut Vec<f32>) {
    let ch = order.len();
    if order.iter().enumerate().all(|(i, &o)| i == o) {
        out.extend_from_slice(src);
    } else {
        out.reserve(src.len());
        for f in src.chunks_exact(ch) {
            for &c in order {
                out.push(f[c]);
            }
        }
    }
}

/// `lj_core::Decoder` for Ogg Opus: interleaved `f32` at 48 kHz, not clipped, channels in the
/// order of [`output_channel_order`].
pub struct OpusFileDecoder<R> {
    reader: OpusReader<R>,
}

impl<R: Read + Seek> OpusFileDecoder<R> {
    pub fn new(reader: OpusReader<R>) -> Self {
        OpusFileDecoder { reader }
    }

    pub fn reader(&mut self) -> &mut OpusReader<R> {
        &mut self.reader
    }
}

impl<R: Read + Seek + Send> Decoder for OpusFileDecoder<R> {
    /// Mapping families 0 and 1 (up to 8 channels) come out in the canonical order with the
    /// conventional layout for their count (RFC 7845 section 5.1.1.2 gives family 1 the Vorbis
    /// layouts); family 255 names no speakers.
    fn channel_layout(&self) -> ChannelLayout {
        let channels = self.reader.channels() as u16;
        if self.reader.mapping_family() <= 1 {
            ChannelLayout::default_for(channels)
        } else {
            ChannelLayout {
                channels,
                mask: 0,
                matrix_mixdown: None,
            }
        }
    }

    fn format(&self) -> PcmFormat {
        PcmFormat {
            sample_rate: RATE,
            channels: self.reader.channels() as u16,
        }
    }

    fn duration_ms(&self) -> Option<u64> {
        Some(landed_ms(self.reader.total))
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Result<usize> {
        Ok(self.reader.read_frames(out)?.map_or(0, |f| f.frames))
    }

    fn seek(&mut self, ms: u64) -> Result<u64> {
        let f = self.reader.seek_frame(ms_to_frame(ms))?;
        Ok(landed_ms(f))
    }
}

#[cfg(test)]
mod order_tests {
    use super::*;

    #[test]
    fn family_one_surround_comes_out_in_the_canonical_order() {
        // RFC 7845 5.1.1.2, six channels: FL C FR RL RR LFE (Vorbis order) as decoded; the
        // output is FL FR C LFE RL RR.
        let order = output_channel_order(1, 6);
        let decoded: Vec<f32> = [10.0, 20.0, 30.0, 40.0, 50.0, 60.0]
            .iter()
            .chain(&[11.0, 21.0, 31.0, 41.0, 51.0, 61.0])
            .copied()
            .collect();
        let mut out = Vec::new();
        reorder_frames(&decoded, &order, &mut out);
        assert_eq!(
            out,
            [10.0, 30.0, 20.0, 60.0, 40.0, 50.0, 11.0, 31.0, 21.0, 61.0, 41.0, 51.0]
        );
        // Eight: FL C FR SL SR RL RR LFE -> FL FR C LFE RL RR SL SR.
        let mut out = Vec::new();
        let frame: Vec<f32> = (0..8).map(|c| c as f32).collect();
        reorder_frames(&frame, &output_channel_order(1, 8), &mut out);
        assert_eq!(out, [0.0, 2.0, 1.0, 7.0, 5.0, 6.0, 3.0, 4.0]);
        // Family 255 keeps the decoded order.
        let mut out = Vec::new();
        reorder_frames(&frame[..6], &output_channel_order(255, 6), &mut out);
        assert_eq!(out, frame[..6]);
    }
}
