// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
// Android subset modified by LatentJam. See desktop-codecs/README.md.

//! Ogg Vorbis files: links of a chain, the sample timeline from granule positions, damage
//! handling and sample-accurate seeking.
//!
//! Timeline: a packet's granule position is the position just after the last sample its
//! decode finishes (spec A.2). After a reset (stream start, a gap, a seek) we gather packets up
//! to the first one carrying a granule, count block sizes back from it to the position at
//! which the first of them finishes, and let that first packet prime the overlap. Samples
//! before the stream's start (a negative start, spec A.2) are dropped, and the last packet is
//! cut to the end-of-stream page's granule.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use lj_codecs::ogg::{Page, PageReader, MAX_PAGE, NO_GRANULE};
use lj_core::{Decoder, Error, PcmFormat, Result};

use crate::codebook::bad;
use crate::header::{header_type, is_ident_packet, parse_ident, parse_setup, Ident, Setup};
use crate::oggin::{granule_of, OggIn, Pkt};
use crate::synth::{packet_blocksize, pair_up, BlockDecoder, Outcome};

/// Silence inserted for audio lost to damage is capped at this many seconds.
const MAX_GAP_SECONDS: u64 = 10;
/// Frames of silence per block handed out.
const GAP_BLOCK: u64 = 4096;
/// More links than this in one file is treated as damage.
const MAX_LINKS: usize = 2;

/// One link of a (possibly chained) file that we can play.
#[derive(Debug, Clone)]
struct Link {
    end: u64,
    serial: u32,
    ident: Ident,
    setup_packet: Vec<u8>,
    /// Page on which the first audio packet starts.
    audio_page: u64,
    /// Granule position of the link's frame 0.
    base: i64,
    frames: u64,
    /// Output frames before this link.
    offset: u64,
    /// The first audio page(s) were lost: the link starts at 0 with silence up to its first
    /// decodable packet.
    lost_start: bool,
}

/// A link as found by scanning pages, before its headers are read.
struct RawLink {
    start: u64,
    end: u64,
    vorbis: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyncMode {
    /// The first packets of a link: its start position comes from them.
    LinkStart,
    /// After lost data; the position we had reached.
    AfterGap(i64),
    /// After a seek: an end-of-stream granule cannot be trusted for counting back.
    Seek,
}

/// The first packet after a reset and the position at which its decode finishes.
struct SyncPoint {
    first_center: i64,
    trusted: bool,
}

/// Interleaved output order for 1..8 channels: the conventional (WAVE/SMPTE) order, from the
/// stream's Vorbis order (spec 4.3.9). Entry `o` is the stream channel written at output
/// position `o`. More than 8 channels keep the stream order.
pub fn output_channel_order(channels: usize) -> Vec<usize> {
    match channels {
        // L C R -> L R C
        3 => vec![0, 2, 1],
        // FL C FR RL RR -> FL FR C RL RR
        5 => vec![0, 2, 1, 3, 4],
        // FL C FR RL RR LFE -> FL FR C LFE RL RR
        6 => vec![0, 2, 1, 5, 3, 4],
        // FL C FR SL SR RC LFE -> FL FR C LFE RC SL SR
        7 => vec![0, 2, 1, 6, 5, 3, 4],
        // FL C FR SL SR RL RR LFE -> FL FR C LFE RL RR SL SR
        8 => vec![0, 2, 1, 7, 5, 6, 3, 4],
        n => (0..n).collect(),
    }
}

/// A block of output: interleaved frames starting at an exact sample position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frames {
    /// Position of the first frame, counted from the start of the file (frame 0 is the first
    /// sample the encoder meant to be heard).
    pub start: u64,
    pub frames: usize,
}

/// An Ogg Vorbis file yielding `f32` frames with exact positions.
pub struct VorbisReader<R> {
    ogg: OggIn<R>,
    links: Vec<Link>,
    /// Why playback stops after the last entry of `links` although the file goes on.
    stop: Option<String>,
    stop_reported: bool,
    total: u64,
    cur: usize,
    ident: Ident,
    setup: Setup,
    dec: BlockDecoder,
    order: Vec<usize>,
    pending: VecDeque<Pkt>,
    synced: bool,
    sync_mode: SyncMode,
    primed: bool,
    first_center: i64,
    /// Granule position at which the next decoded packet's output starts.
    pos_g: i64,
    /// Output before this granule position is dropped.
    emit_from: i64,
    /// Part of the decoder's last output still to hand out: start, end, position.
    ready: Option<(usize, usize, u64)>,
    gap: u64,
    gap_frame: u64,
    next_frame: u64,
    ended: bool,
    discarded: u64,
    gaps: u64,
}

impl VorbisReader<File> {
    pub fn open(path: &Path) -> Result<Self> {
        Self::new(File::open(path)?)
    }
}

impl<R: Read + Seek> VorbisReader<R> {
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
        let mut first_setup = None;
        let mut offset = 0u64;
        for (i, rl) in raw.iter().enumerate() {
            let link = match open_link(&mut ogg, rl) {
                Ok(l) => l,
                Err(e) if i == 0 => return Err(e),
                Err(e) => {
                    stop = Some(format!("chained Ogg link {} cannot be played: {e}", i + 1));
                    break;
                }
            };
            let (mut link, setup) = link;
            if let Some(first) = links.first() {
                if link.ident.sample_rate != first.ident.sample_rate
                    || link.ident.channels != first.ident.channels
                {
                    stop = Some(format!(
                        "chained Ogg link {} changes the format from {} Hz {} ch to {} Hz {} ch",
                        i + 1,
                        first.ident.sample_rate,
                        first.ident.channels,
                        link.ident.sample_rate,
                        link.ident.channels
                    ));
                    break;
                }
            }
            link.offset = offset;
            offset = offset.saturating_add(link.frames);
            if first_setup.is_none() {
                first_setup = Some(setup);
            }
            links.push(link);
        }
        let (Some(first), Some(setup)) = (links.first(), first_setup) else {
            return Err(Error::Unsupported("no Vorbis stream".into()));
        };
        let ident = first.ident;
        let mut r = VorbisReader {
            ogg,
            stop,
            stop_reported: false,
            total: offset,
            cur: 0,
            ident,
            dec: BlockDecoder::new(&ident),
            setup,
            order: output_channel_order(ident.channels as usize),
            pending: VecDeque::new(),
            synced: false,
            sync_mode: SyncMode::LinkStart,
            primed: false,
            first_center: 0,
            pos_g: 0,
            emit_from: 0,
            ready: None,
            gap: 0,
            gap_frame: 0,
            next_frame: 0,
            ended: false,
            discarded: 0,
            gaps: 0,
            links,
        };
        r.start_link(0)?;
        Ok(r)
    }

    /// The first link's identification header (every playable link has the same rate and
    /// channel count).
    pub fn info(&self) -> &Ident {
        &self.links[0].ident
    }

    /// Frames in the playable links: from each link's first to its last granule position.
    pub fn total_frames(&self) -> u64 {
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

    /// Position of the next frame [`Self::read_frames`] returns.
    pub fn position(&self) -> u64 {
        self.next_frame
    }

    /// Times pages or packet pieces were missing (damage); each one resynchronised decoding.
    pub fn gaps(&self) -> u64 {
        self.gaps
    }

    /// Audio packets dropped because their header bits were unreadable.
    pub fn discarded_packets(&self) -> u64 {
        self.discarded
    }

    /// Pages skipped for a bad CRC or header.
    pub fn bad_pages(&mut self) -> u64 {
        self.ogg.pages().bad_pages()
    }

    /// Positions the reader at the start of link `i`.
    fn start_link(&mut self, i: usize) -> Result<()> {
        let link = self.links[i].clone();
        if i != self.cur {
            self.setup = parse_setup(&link.setup_packet, &link.ident)?;
            if link.ident.blocksize != self.ident.blocksize {
                self.dec = BlockDecoder::new(&link.ident);
            }
            self.ident = link.ident;
            self.cur = i;
        }
        self.ogg.start(link.serial, link.audio_page, link.end)?;
        self.pending.clear();
        self.synced = false;
        self.sync_mode = if link.lost_start {
            SyncMode::AfterGap(link.base)
        } else {
            SyncMode::LinkStart
        };
        self.emit_from = link.base;
        self.primed = false;
        self.ended = false;
        Ok(())
    }

    fn frame_of(&self, g: i64) -> u64 {
        let l = &self.links[self.cur];
        let rel = g.saturating_sub(l.base).max(0) as u64;
        l.offset.saturating_add(rel)
    }

    /// Reads the next block. Returns `None` at the end. A chained link that cannot be played
    /// is reported once as an error when playback reaches it.
    pub fn read_frames(&mut self, out: &mut Vec<f32>) -> Result<Option<Frames>> {
        out.clear();
        let ch = self.ident.channels as usize;
        loop {
            if self.gap > 0 {
                let n = self.gap.min(GAP_BLOCK);
                out.resize(n as usize * ch, 0.0);
                let start = self.gap_frame;
                self.gap -= n;
                self.gap_frame += n;
                self.next_frame = self.gap_frame;
                return Ok(Some(Frames {
                    start,
                    frames: n as usize,
                }));
            }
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
        let ch = self.order.len();
        let pcm = &self.dec.pcm;
        if ch == 2 {
            out.resize((b - a) * 2, 0.0);
            pair_up(out, &pcm[0][a..b], &pcm[1][a..b]);
        } else {
            out.resize((b - a) * ch, 0.0);
            for (o, &c) in self.order.iter().enumerate() {
                for (frame, &v) in out.chunks_exact_mut(ch).zip(&pcm[c][a..b]) {
                    frame[o] = v;
                }
            }
        }
    }

    /// Takes one step: a resync, one packet, or the move to the next link.
    fn step(&mut self) -> Result<()> {
        if !self.synced {
            return self.resync();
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
            if self.primed {
                self.sync_mode = SyncMode::AfterGap(self.pos_g);
            }
            return Ok(());
        }
        let outcome = match self.unheard(&p) {
            Ok(Some(n)) => Outcome::Audio(self.dec.skip(n)),
            Ok(None) => self.dec.decode(&self.setup, &p.data),
            Err(e) => {
                // The packet after it could not be read; this one is still to be taken.
                self.pending.push_front(p);
                return Err(e);
            }
        };
        match outcome {
            Outcome::NotAudio => {}
            Outcome::Discarded => self.discarded += 1,
            Outcome::Audio(frames) => {
                if !self.primed {
                    self.primed = true;
                    self.pos_g = self.first_center;
                    return Ok(());
                }
                let start = self.pos_g;
                let mut end = start.saturating_add(frames as i64);
                self.pos_g = end;
                // Nothing past the link's last granule position, even on earlier packets of a
                // stream shorter than its first page.
                let l = &self.links[self.cur];
                end = end.min(l.base.saturating_add(l.frames as i64)).max(start);
                if p.eos {
                    if let Some(g) = p.granule {
                        if g < end {
                            end = g.max(start);
                        }
                    }
                }
                let lo = start.max(self.emit_from);
                if end > lo {
                    let frame = self.frame_of(lo);
                    self.ready = Some(((lo - start) as usize, (end - start) as usize, frame));
                }
            }
        }
        Ok(())
    }

    /// The block size of `p` when decoding it would change nothing we hand out: neither its own
    /// frames nor those of the packet after it, the only ones its overlap goes into, reach
    /// `emit_from`. After a seek that is all but the last two or three packets of the way from
    /// the page we started at.
    fn unheard(&mut self, p: &Pkt) -> Result<Option<usize>> {
        let start = if self.primed {
            self.pos_g
        } else {
            self.first_center
        };
        if start >= self.emit_from {
            return Ok(None);
        }
        let Some(n) = packet_blocksize(&self.setup, &self.ident, &p.data) else {
            return Ok(None);
        };
        // At most what this packet finishes: half the largest block and its own. When that may
        // be heard the next packet is not looked at: reading on is for whoever asks for more.
        let own = self.ident.blocksize[1] / 4 + n / 4;
        if start.saturating_add(own as i64) > self.emit_from {
            return Ok(None);
        }
        if self.pending.is_empty() {
            self.pending.extend(self.ogg.next_packet()?);
        }
        let Some(next) = self.pending.front() else {
            return Ok(None);
        };
        let Some(m) = packet_blocksize(&self.setup, &self.ident, &next.data) else {
            return Ok(None);
        };
        // And what the next one does.
        let frames = own + n / 4 + m / 4;
        Ok((start.saturating_add(frames as i64) <= self.emit_from).then_some(n))
    }

    fn resync(&mut self) -> Result<()> {
        self.dec.reset();
        self.primed = false;
        let mode = self.sync_mode;
        let Some(sp) = gather(
            &mut self.ogg,
            &self.setup,
            &self.ident,
            &mut self.pending,
            mode,
            &mut self.discarded,
        )?
        else {
            return self.end_of_link();
        };
        self.first_center = sp.first_center;
        match mode {
            SyncMode::LinkStart => self.emit_from = self.links[self.cur].base,
            SyncMode::AfterGap(was) => {
                let from = was.max(self.emit_from);
                let c = sp.first_center;
                if c > from
                    && ((c - from) as u64) <= MAX_GAP_SECONDS * self.ident.sample_rate as u64
                {
                    self.gap = (c - from) as u64;
                    self.gap_frame = self.frame_of(from);
                }
                // Never hand out a position twice.
                self.emit_from = from;
            }
            SyncMode::Seek => {}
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
        self.gap = 0;
        self.pending.clear();
        self.next_frame = self.total;
    }

    /// Moves to frame `target` and returns where it landed: `target` itself, or the end.
    /// Audio after a seek is bit for bit what decoding from the start gives there.
    pub fn seek_frame(&mut self, target: u64) -> Result<u64> {
        self.ready = None;
        self.gap = 0;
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
        let t = link.base.saturating_add((target - link.offset) as i64);
        let mut lo = link.audio_page;
        let mut hi = link.end.min(self.ogg.pages().len());
        while hi.saturating_sub(lo) > 2 * MAX_PAGE as u64 {
            let mid = lo + (hi - lo) / 2;
            match granule_page_after(self.ogg.pages(), link.serial, mid, hi)? {
                // Strictly before the target, so a packet finishing on or after this page
                // primes no later than the target.
                Some((off, g)) if g < t => lo = off,
                _ => hi = mid,
            }
        }
        let mut cand = lo;
        for _ in 0..16 {
            if cand <= link.audio_page {
                break;
            }
            if self.seek_from(&link, cand, SyncMode::Seek, t)? {
                return Ok(self.landed());
            }
            match granule_page_before(self.ogg.pages(), link.serial, link.audio_page, cand, t)? {
                Some(off) => cand = off,
                None => break,
            }
        }
        self.seek_from(&link, link.audio_page, SyncMode::LinkStart, t)?;
        Ok(self.landed())
    }

    fn landed(&mut self) -> u64 {
        if let Some((_, _, f)) = self.ready {
            f
        } else if self.gap > 0 {
            self.gap_frame
        } else {
            self.park_at_end();
            self.total
        }
    }

    /// Restarts decoding at page `off` and decodes up to the packet whose output holds `t`.
    /// `false` when that page turns out to start too late (or its position is unknown).
    fn seek_from(&mut self, link: &Link, off: u64, mode: SyncMode, t: i64) -> Result<bool> {
        self.ogg.start(link.serial, off, link.end)?;
        self.pending.clear();
        self.ready = None;
        self.gap = 0;
        self.ended = false;
        self.dec.reset();
        self.primed = false;
        self.sync_mode = mode;
        let sp = gather(
            &mut self.ogg,
            &self.setup,
            &self.ident,
            &mut self.pending,
            mode,
            &mut self.discarded,
        )?;
        let Some(sp) = sp else {
            if mode == SyncMode::Seek {
                return Ok(false);
            }
            self.end_of_link()?;
            self.emit_from = i64::MIN;
            return self.run_to_output();
        };
        if mode == SyncMode::Seek && (!sp.trusted || sp.first_center > t) {
            return Ok(false);
        }
        self.first_center = sp.first_center;
        self.synced = true;
        self.emit_from = t.max(link.base);
        if link.lost_start && mode == SyncMode::LinkStart && sp.first_center > t {
            // Inside the silence that stands for the lost first pages.
            self.gap = (sp.first_center - t) as u64;
            self.gap_frame = self.frame_of(t);
        }
        self.run_to_output()
    }

    fn run_to_output(&mut self) -> Result<bool> {
        while self.ready.is_none() && self.gap == 0 && !self.ended {
            self.step()?;
        }
        Ok(true)
    }
}

/// Gathers packets from `pending` and then the stream up to the first one carrying a granule
/// position, and works out where the first of them finishes. Packets that decode would ignore
/// are dropped; a gap inside drops everything before it. `None` when the link has no packets
/// left.
fn gather<R: Read + Seek>(
    ogg: &mut OggIn<R>,
    setup: &Setup,
    id: &Ident,
    pending: &mut VecDeque<Pkt>,
    mode: SyncMode,
    discarded: &mut u64,
) -> Result<Option<SyncPoint>> {
    let mut src = std::mem::take(pending);
    let mut list: Vec<(Pkt, usize)> = Vec::new();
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
        let Some(n) = packet_blocksize(setup, id, &p.data) else {
            if header_type(&p.data).is_none() {
                *discarded += 1;
            }
            continue;
        };
        let g = p.granule.map(|g| (g, p.eos));
        list.push((p, n));
        if g.is_some() {
            granule = g;
            break;
        }
    }
    if list.is_empty() {
        return Ok(None);
    }
    let sizes: Vec<i64> = list.iter().map(|x| x.1 as i64).collect();
    let after_first: i64 = sizes.windows(2).map(|w| w[0] / 4 + w[1] / 4).sum();
    let sp = match granule {
        Some((g, eos)) => {
            let c = g.saturating_sub(after_first);
            match (eos, mode) {
                (false, _) => SyncPoint {
                    first_center: c,
                    trusted: true,
                },
                // An end-of-stream granule may be cut short, so it says nothing about the start
                // unless that start would be positive. A link this short starts at 0.
                (true, SyncMode::LinkStart) => SyncPoint {
                    first_center: c.max(0),
                    trusted: true,
                },
                (true, SyncMode::AfterGap(was)) => SyncPoint {
                    first_center: c.max(was),
                    trusted: true,
                },
                (true, SyncMode::Seek) => SyncPoint {
                    first_center: c,
                    trusted: false,
                },
            }
        }
        None => match mode {
            SyncMode::LinkStart => SyncPoint {
                first_center: 0,
                trusted: true,
            },
            SyncMode::AfterGap(was) => SyncPoint {
                first_center: was,
                trusted: true,
            },
            SyncMode::Seek => SyncPoint {
                first_center: 0,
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

/// Finds the links of a chained file: each starts with a group of beginning-of-stream pages
/// and ends where a page of another stream (or a new beginning) appears.
fn find_links<R: Read + Seek>(pages: &mut PageReader<R>) -> Result<Vec<RawLink>> {
    let len = pages.len();
    let mut out = Vec::new();
    let mut off = 0u64;
    let mut page = Page::default();
    while out.len() < MAX_LINKS {
        pages.seek_to(off)?;
        let mut serials = Vec::new();
        let mut vorbis = None;
        let mut start = None;
        let mut group_end = off;
        while serials.len() < 256 && pages.next_page(&mut page)? {
            if !page.bos() {
                break;
            }
            start.get_or_insert(page.offset);
            if vorbis.is_none() && page.first_packet().is_some_and(is_ident_packet) {
                vorbis = Some(page.serial);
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
        out.push(RawLink { start, end, vorbis });
        if end >= len || end <= start {
            break;
        }
        off = end;
    }
    Ok(out)
}

/// Offset of the first page at or after `from` that is not a continuation of the streams in
/// `serials`, or the file length. This reads every page header: bisection would be faster but
/// goes wrong when a later link reuses a serial number (`cat a.ogg a.ogg`), which real files
/// made that way do.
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

/// Reads a link's headers and first packets: its format, setup and start position.
fn open_link<R: Read + Seek>(ogg: &mut OggIn<R>, rl: &RawLink) -> Result<(Link, Setup)> {
    let serial = rl
        .vorbis
        .ok_or_else(|| Error::Unsupported("no Vorbis stream in this link".into()))?;
    ogg.start(serial, rl.start, rl.end)?;
    let mut next = |what: &str| -> Result<Pkt> {
        ogg.next_packet()?
            .ok_or_else(|| bad(&format!("{what} header missing")))
    };
    let id_pkt = next("identification")?;
    let ident = parse_ident(&id_pkt.data)?;
    let second = next("comment")?;
    let setup_pkt = match header_type(&second.data) {
        Some(3) => next("setup")?,
        // The comment header was dropped: longer than a packet may be (a large cover), or
        // damaged. Nothing in it is needed here.
        Some(5) if second.after_gap => second,
        _ => return Err(bad("second packet is not a comment header")),
    };
    let setup = parse_setup(&setup_pkt.data, &ident)?;
    // The first audio packet starts on a fresh page (spec A.2).
    let first = ogg.next_packet()?;
    let audio_page = first.as_ref().map_or(rl.end, |p| p.start_page);
    let lost = first.as_ref().is_some_and(|p| p.after_gap);
    if lost {
        return Err(Error::Decode("mobile: gap in first Ogg packets".into()));
    }
    let mut pending: VecDeque<Pkt> = first.into_iter().collect();
    let mut dropped = 0;
    let sp = gather(
        ogg,
        &setup,
        &ident,
        &mut pending,
        SyncMode::LinkStart,
        &mut dropped,
    )?;
    if dropped != 0 {
        return Err(Error::Decode("mobile: invalid initial Ogg packet".into()));
    }
    let c = sp.map_or(0, |s| s.first_center);
    // Pages missing before the first audio packet: the stream most likely started at 0, so a
    // hole of up to the usual silence cap is kept; anything longer reads as a later start.
    let cap = MAX_GAP_SECONDS as i64 * ident.sample_rate as i64;
    let lost_start = lost && c > 0 && c <= cap;
    let base = if lost_start { 0 } else { c.max(0) };
    let last = last_granule(ogg.pages(), serial, rl.start, rl.end)?;
    let frames = last.map_or(0, |g| g.saturating_sub(base).max(0) as u64);
    Ok((
        Link {
            end: rl.end,
            serial,
            ident,
            setup_packet: setup_pkt.data,
            audio_page,
            base,
            frames,
            offset: 0,
            lost_start,
        },
        setup,
    ))
}

/// The granule position of the stream's last page in `[start, end)`, found by reading the tail.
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

/// The first page of `serial` with a granule position starting in `[from, limit)`.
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

/// The last page of `serial` starting in `[floor, before)` whose granule position is below `t`.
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

/// Frame index for a time in milliseconds, rounded down.
pub(crate) fn ms_to_frame(ms: u64, rate: u32) -> u64 {
    let v = ms as u128 * rate as u128 / 1000;
    u64::try_from(v).unwrap_or(u64::MAX)
}

/// Milliseconds for a frame index, rounded to the nearest.
pub(crate) fn landed_ms(frame: u64, rate: u32) -> u64 {
    if rate == 0 {
        return 0;
    }
    let v = (frame as u128 * 1000 + rate as u128 / 2) / rate as u128;
    u64::try_from(v).unwrap_or(u64::MAX)
}

/// `lj_core::Decoder` for Ogg Vorbis: interleaved `f32`, not clipped, channels in the order of
/// [`output_channel_order`].
pub struct VorbisDecoder<R> {
    reader: VorbisReader<R>,
}

impl<R: Read + Seek> VorbisDecoder<R> {
    pub fn new(reader: VorbisReader<R>) -> Self {
        VorbisDecoder { reader }
    }

    pub fn reader(&mut self) -> &mut VorbisReader<R> {
        &mut self.reader
    }
}

impl<R: Read + Seek + Send> Decoder for VorbisDecoder<R> {
    fn format(&self) -> PcmFormat {
        let id = self.reader.info();
        PcmFormat {
            sample_rate: id.sample_rate,
            channels: id.channels as u16,
        }
    }

    fn duration_ms(&self) -> Option<u64> {
        Some(landed_ms(self.reader.total, self.reader.info().sample_rate))
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Result<usize> {
        Ok(self.reader.read_frames(out)?.map_or(0, |f| f.frames))
    }

    fn seek(&mut self, ms: u64) -> Result<u64> {
        let rate = self.reader.info().sample_rate;
        let f = self.reader.seek_frame(ms_to_frame(ms, rate))?;
        Ok(landed_ms(f, rate))
    }
}
