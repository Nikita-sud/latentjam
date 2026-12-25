// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Matroska and WebM audio (`.mka`, `.mkv`, `.webm`): the [`lj_mkv`] demuxer's blocks fed to
//! the app's own decoders: Opus, Vorbis, FLAC, AAC (with the legacy `A_AAC/MPEG2|4/...`
//! CodecIDs), MPEG Layer I/II/III, ALAC and integer and float PCM.
//!
//! Positions. From the start the output is counted sample by sample, so a whole-file decode
//! is exact; after a seek see below. CodecDelay (or the
//! OpusHead pre-skip when a file has no CodecDelay) is dropped from the start; DiscardPadding
//! trims a block's end (positive) or start (negative). Duration is the Segment's Duration
//! less CodecDelay (writers include the delay in it).
//!
//! Seeking. [`MkvDecoder::seek`] starts decoding before the target by the codec's pre-roll
//! (SeekPreRoll, 80 ms at least for Opus) plus warm-up packets (Vorbis 1, AAC 2 or 8 with SBR,
//! MPEG 10, as the crates' own readers do), drops everything before the target, and reports
//! where the output really starts: the Cues give the cluster, or without them a walk over the
//! cluster headers only (each cluster's Timestamp, never its blocks). HE-AAC needs headers that
//! come now and then (the high band's, the stereo image's): with [`SeekWarmup::Full`], which
//! playback asks for, a seek that met none before the target starts again further back, about
//! [`HEADER_REACH`] packets and a cluster at most; with `Frozen`, the default and what the
//! analysis has, the highs or the stereo image come in with the stream's next header.
//!
//! Where a seek lands on the decoded timeline. A decode from the start counts samples, so it
//! is exact; after a seek a block's position must come from timestamps, which are rounded to
//! the TimestampScale and set by the writer's own convention (rounded or truncated to the
//! tick; ffmpeg counts the samples of a first Vorbis packet, which decodes to nothing). So at
//! open the first blocks' packet lengths (read from the packets, nothing decoded) are counted
//! as the decode from the start counts them, which gives the writer's offset between
//! timestamp and position. After a seek every block start before the target narrows the
//! position (packets fall on the codec's grid: 2.5 ms for Opus, the frame for AAC, MPEG and
//! ALAC, a quarter of the short block for Vorbis); where one timestamp leaves more than one
//! grid point open (Vorbis with 128- or 256-sample short blocks at 1 ms ticks) the decode
//! starts further back, and again further back while the timestamps leave it open. FLAC
//! frames carry their own sample numbers, counted here from the first packet's; where they
//! start again (files joined without encoding again) the timestamps say so, to about a tick.
//! The output after a seek is then the decode from the start's, sample for sample for the
//! codecs whose decode carries no state past the warm-up (Vorbis, FLAC, PCM, MPEG, ALAC); Opus
//! and AAC restart from a pre-roll and converge.
#![forbid(unsafe_code)]

mod codecs;
#[cfg(test)]
mod tests;

use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use lj_codec_aac::reader::HEADER_REACH;
use lj_core::{ChannelLayout, Decoder, DecoderFactory, Error, PcmFormat, Result, SeekWarmup};
use lj_mkv::{BlockInfo, MkvDemuxer, MkvError};

use codecs::PacketCodec;

/// Text of the error [`open`] returns for content this crate does not decode.
pub const NOT_OUR_FORMAT: &str = "lj-codec-mkv: not a Matroska or WebM file";

/// True when `e` is the "not this crate's format" error from [`open`].
pub fn is_not_our_format(e: &Error) -> bool {
    matches!(e, Error::Unsupported(m) if m == NOT_OUR_FORMAT)
}

fn convert(e: MkvError) -> Error {
    match e {
        MkvError::NotMatroska => Error::Unsupported(NOT_OUR_FORMAT.into()),
        MkvError::Unsupported(m) => Error::Unsupported(format!("Matroska: {m}")),
        MkvError::Damaged(m) => Error::Decode(format!("Matroska: {m}")),
        MkvError::Io(e) => Error::Io(e),
    }
}

/// True when the content starts with an EBML header naming DocType "matroska" or "webm".
pub fn sniff_reader<R: Read>(r: R) -> Result<bool> {
    let mut head = Vec::with_capacity(4096);
    r.take(4096).read_to_end(&mut head)?;
    Ok(lj_mkv::sniff_bytes(&head))
}

pub fn sniff(path: &Path) -> Result<bool> {
    sniff_reader(File::open(path)?)
}

/// Opens `path` as a decoder when its content is Matroska or WebM. Returns
/// `Error::Unsupported(NOT_OUR_FORMAT)` otherwise (see [`is_not_our_format`]); a Matroska file
/// without a decodable audio track is `Error::Unsupported` with the reason.
pub fn open(path: &Path) -> Result<Box<dyn Decoder>> {
    let mut f = File::open(path)?;
    if !sniff_reader(&mut f)? {
        return Err(Error::Unsupported(NOT_OUR_FORMAT.into()));
    }
    f.rewind()?;
    Ok(Box::new(MkvDecoder::new(f)?))
}

/// The CodecID of the audio track the decoder would play (for callers that treat codecs
/// differently, such as the analysis' mixdown).
pub fn audio_codec_id(path: &Path) -> Result<String> {
    let d = MkvDemuxer::new(File::open(path)?).map_err(convert)?;
    Ok(d.track().codec_id.clone())
}

pub struct MkvFactory;

impl DecoderFactory for MkvFactory {
    fn open(&self, path: &Path) -> Result<Box<dyn Decoder>> {
        open(path)
    }
}

/// Packets read at open for codecs that must see audio to know their format.
const TRIAL: usize = 8;

/// `lj_core::Decoder` over a Matroska audio track.
pub struct MkvDecoder<R> {
    demux: MkvDemuxer<R>,
    codec: Box<dyn PacketCodec>,
    rate: u32,
    channels: usize,
    tick_ns: u64,
    /// Timestamp of the first block: sample 0 before the delay.
    origin: i64,
    grid: u64,
    /// CodecDelay in samples.
    delay: i64,
    /// Samples to decode and drop before a seek target.
    preroll: i64,
    /// Played-timeline position of the next sample the codec gives; `None` until a block start
    /// after a seek says it.
    pos: Option<i64>,
    /// Added to the positions the packets themselves say: not 0 in a part of the file whose
    /// numbers do not go on from the first packet's.
    shift: i64,
    /// Samples the current block has given so far; `None` after a damaged packet in it.
    into_block: Option<i64>,
    /// Output before this position is dropped (the delay, a seek's pre-roll).
    discard_before: i64,
    warmup_left: usize,
    /// Where the writer's timestamps sit on the decoded timeline: the samples `o` for which
    /// every block whose position is known exactly has `ticks(position + o)` equal to its
    /// timestamp, ticks counted by truncation. A writer that rounds to the nearest tick has
    /// `o` near half a tick; one that counts a first Vorbis packet's phantom samples (which
    /// decode to nothing) has them in `o` too.
    offset: Span,
    /// After a seek, until the first sample is given: the corrections to the provisional
    /// position that every block timestamp seen since agrees with.
    anchor: Option<Span>,
    seek_warmup: SeekWarmup,
    /// After a [`SeekWarmup::Full`] seek: the corrections the last block's timestamp asked for against all those
    /// before it.
    hole: Option<Span>,
    /// Packets decoded since the last seek.
    fed: usize,
    /// The codec was [waiting for a header](PacketCodec::waiting_for_header) when the packet that
    /// gave the first output after the last seek came.
    headerless: bool,
    /// The last settling left more than one grid point open.
    unsure: bool,
    block: Option<BlockInfo>,
    next_frame: usize,
    pkt: Vec<f32>,
    pending: Vec<f32>,
    pending_pos: i64,
    duration_ms: Option<u64>,
}

fn ns_to_samples(ns: u64, rate: u32) -> i64 {
    ((ns as u128 * rate as u128 + 500_000_000) / 1_000_000_000).min(i64::MAX as u128) as i64
}

/// An inclusive range of samples.
type Span = (i64, i64);

fn intersect(a: Span, b: Span) -> Option<Span> {
    let s = (a.0.max(b.0), a.1.min(b.1));
    (s.0 <= s.1).then_some(s)
}

/// Blocks read at open (their packets' lengths only, nothing decoded) to see where the
/// writer's timestamps sit on the decoded timeline.
const LEARN_BLOCKS: usize = 64;

/// Extra packets decoded before a seek target where one block timestamp leaves more than one
/// point of the packet grid open: each block start among them narrows the position.
const ANCHOR_PACKETS: i64 = 32;

/// Tries of a seek, each from four times further back than the last.
const SEEK_TRIES: usize = 4;

/// The corrections (multiples of the grid) a span of allowed corrections offers: the one
/// nearest zero, zero when there is none.
fn nearest_on_grid(span: Span, grid: i64) -> i64 {
    let g = grid.max(1);
    let (lo, hi) = span;
    if lo <= 0 && 0 <= hi {
        return 0;
    }
    let c = if hi < 0 {
        hi.div_euclid(g) * g
    } else {
        (lo + g - 1).div_euclid(g) * g
    };
    if lo <= c && c <= hi {
        c
    } else {
        0
    }
}

/// Where the samples of frame `i` of block `b`, `n` long, are kept: DiscardPadding trims the
/// block's start (negative) or end (positive).
fn kept_range(b: &BlockInfo, i: usize, n: usize, rate: u32) -> (usize, usize) {
    let mut a = 0;
    let mut e = n;
    if i == 0 && b.discard_padding_ns < 0 {
        a = (ns_to_samples(b.discard_padding_ns.unsigned_abs(), rate) as usize).min(n);
    }
    if i + 1 == b.frames && b.discard_padding_ns > 0 {
        let trim = ns_to_samples(b.discard_padding_ns as u64, rate) as usize;
        e = n - trim.min(n - a);
    }
    (a, e)
}

impl<R: Read + Seek + Send> MkvDecoder<R> {
    pub fn new(r: R) -> Result<Self> {
        let mut demux = MkvDemuxer::new(r).map_err(convert)?;
        let track = demux.track().clone();
        if let Some(why) = &track.unreadable {
            return Err(Error::Unsupported(format!("Matroska: {why}")));
        }
        // The first packets: AAC learns its output format from them, PCM its block grid.
        let mut first = Vec::new();
        let mut origin = None;
        while first.len() < TRIAL {
            match demux.next_block() {
                Ok(Some(b)) => {
                    origin.get_or_insert(b.timestamp);
                    for i in 0..b.frames {
                        first.push(demux.frame(i).to_vec());
                    }
                }
                Ok(None) => break,
                Err(MkvError::Io(e)) => return Err(Error::Io(e)),
                Err(_) => break,
            }
        }
        demux.rewind();
        let codec = codecs::codec_for(&track, &first)?;
        let rate = codec.rate();
        let channels = codec.channels();
        if rate == 0 || channels == 0 {
            return Err(Error::Unsupported("Matroska: no output format".into()));
        }
        let mut grid = codec.grid();
        if grid == 0 {
            grid = first
                .first()
                .and_then(|p| codec.frames_of(p))
                .unwrap_or(1)
                .max(1);
        }
        // A damaged CodecDelay or SeekPreRoll of years is kept from overflowing the position
        // arithmetic: the delay bounded far past any file, the pre-roll at ten seconds (real
        // ones are tens of milliseconds).
        let delay = if track.codec_delay_ns > 0 {
            ns_to_samples(track.codec_delay_ns, rate)
        } else {
            codecs::opus_pre_skip(&track) as i64
        }
        .min(i64::MAX / 16);
        let mut preroll_ns = track.seek_preroll_ns;
        if track.codec_id == "A_OPUS" {
            // RFC 7845: at least 80 ms of pre-roll for Opus.
            preroll_ns = preroll_ns.max(80_000_000);
        }
        let info = demux.info();
        let duration_ms = info
            .duration_ns()
            .map(|d| d.saturating_sub(track.codec_delay_ns) / 1_000_000);
        let mut d = MkvDecoder {
            tick_ns: info.timestamp_scale.max(1),
            demux,
            rate,
            channels,
            origin: origin.unwrap_or(0),
            grid,
            delay,
            preroll: ns_to_samples(preroll_ns, rate).min(10 * rate as i64),
            pos: None,
            shift: 0,
            into_block: None,
            discard_before: 0,
            warmup_left: 0,
            offset: (0, 0),
            anchor: None,
            seek_warmup: SeekWarmup::default(),
            hole: None,
            fed: 0,
            headerless: false,
            unsure: false,
            block: None,
            next_frame: 0,
            pkt: Vec::new(),
            pending: Vec::new(),
            pending_pos: 0,
            duration_ms,
            codec,
        };
        d.offset = d.learn_offset();
        Ok(d)
    }

    pub fn demuxer(&self) -> &MkvDemuxer<R> {
        &self.demux
    }

    /// Damaged stretches the demuxer skipped.
    pub fn damaged(&self) -> u64 {
        self.demux.damaged()
    }

    /// The samples, in the played timeline, whose position plus the writer's offset is in the
    /// tick `ts`: from `x - 1 ns` (half a nanosecond for a writer that rounded to the
    /// nanosecond first) up to, not including, `x + tick`.
    fn tick_window(&self, ts: i64) -> Span {
        let tick = self.tick_ns as i128;
        // Far past any position a file can reach (2^100 ns), and small enough that the
        // products below fit.
        let x = (ts as i128 - self.origin as i128)
            .saturating_mul(tick)
            .clamp(-(1 << 100), 1 << 100);
        let rate = self.rate as i128;
        let d = self.delay as i128;
        let clamp = |v: i128| (v - d).clamp(i64::MIN as i128 / 4, i64::MAX as i128 / 4) as i64;
        let ceil = |ns: i128| -(-ns * rate).div_euclid(1_000_000_000);
        (clamp(ceil(x - 1)), clamp(ceil(x + tick) - 1))
    }

    /// Where a block with timestamp `ts` can start on the decoded timeline.
    fn block_window(&self, ts: i64) -> Span {
        let w = self.tick_window(ts);
        (
            w.0.saturating_sub(self.offset.1),
            w.1.saturating_sub(self.offset.0),
        )
    }

    /// Where, without anything else to go by, a block with timestamp `ts` starts: the middle
    /// of the samples its timestamp allows, on the packet grid.
    fn block_pos(&self, ts: i64) -> i64 {
        let (lo, hi) = self.block_window(ts);
        let s = (lo as i128 + hi as i128).div_euclid(2) + self.delay as i128;
        let g = self.grid.max(1) as i128;
        let s = (s + g / 2).div_euclid(g) * g;
        s.clamp(i64::MIN as i128 / 4, i64::MAX as i128 / 4) as i64 - self.delay
    }

    /// Samples one block timestamp leaves open.
    fn window_width(&self) -> i64 {
        let tick = (self.tick_ns as u128 * self.rate as u128 / 1_000_000_000).min(1 << 40) as i64;
        tick + (self.offset.1 - self.offset.0) + 4
    }

    /// How far the correction [`settle`](Self::settle) applies can move a position.
    fn anchor_reach(&self) -> i64 {
        2 * (self.window_width() + self.grid as i64)
    }

    /// Reads the first blocks (packet lengths only, as the codec tells them without decoding)
    /// and counts their exact positions as a decode from the start does, for the offsets that
    /// agree with all their timestamps; then goes back to the start. Without lengths, or
    /// without a block to go by, the offsets of writers that round or truncate to the tick.
    fn learn_offset(&mut self) -> Span {
        let half = (self.tick_ns as u128 * self.rate as u128 / 2_000_000_000).min(1 << 40) as i64;
        let guess = (-1, half + 1);
        let mut o: Option<Span> = None;
        let mut pos = -self.delay;
        let mut state = 0u64;
        'blocks: for _ in 0..LEARN_BLOCKS {
            let b = match self.demux.next_block() {
                Ok(Some(b)) => b,
                _ => break,
            };
            for i in 0..b.frames {
                let Some(n) = self.codec.scan_len(self.demux.frame(i), &mut state) else {
                    break 'blocks;
                };
                let n = n.min(1 << 32) as usize;
                if i == 0 && n > 0 {
                    let w = self.tick_window(b.timestamp);
                    let here = (w.0.saturating_sub(pos), w.1.saturating_sub(pos));
                    match o.map_or(Some(here), |o| intersect(o, here)) {
                        Some(x) => o = Some(x),
                        // A timestamp that disagrees: what came before stands.
                        None => break 'blocks,
                    }
                }
                let (a, e) = kept_range(&b, i, n, self.rate);
                pos = pos.saturating_add((e - a) as i64);
            }
        }
        self.demux.rewind();
        // An offset of more than a second is no writer's rounding: timestamps then go unheeded
        // beyond the guess.
        o.filter(|o| o.0 > -(self.rate as i64) && o.1 < self.rate as i64)
            .unwrap_or(guess)
    }

    /// The corrections allowed after a block whose timestamp asks for the ones in `here`, none of
    /// those in `a` that the blocks before it left. Two such blocks in a row that agree, more
    /// than half a packet away, say that part of the stream is missing: it goes on from their
    /// timestamps.
    /// (`Frozen` counts on over the hole, and lands as much too late as is missing.)
    fn over_hole(&mut self, a: Span, here: Span) -> Span {
        let Some(h) = self.hole.and_then(|h| intersect(h, here)) else {
            self.hole = Some(here);
            return a;
        };
        // Whole packets when that fits (packets lost from a stream), else as the timestamps say.
        let by = match nearest_on_grid(h, self.grid as i64) {
            0 => h.0 + (h.1 - h.0) / 2,
            packets => packets,
        };
        if by.unsigned_abs() <= self.codec.max_packet() / 2 {
            return a;
        }
        self.hole = None;
        self.pos = self.pos.map(|p| p.saturating_add(by));
        (h.0 - by, h.1 - by)
    }

    /// Ends the narrowing after a seek: moves the provisional position by the correction
    /// nearest zero that all timestamps seen allow.
    fn settle(&mut self) {
        if let (Some(a), Some(p)) = (self.anchor.take(), self.pos) {
            let g = self.grid.max(1) as i64;
            let first = -(-a.0).div_euclid(g) * g;
            self.unsure = first.saturating_add(g) <= a.1;
            self.pos = Some(p + nearest_on_grid(a, g));
        }
    }

    /// The played-timeline position of a packet that says itself it is at `number`, `into`
    /// samples after the start of a block with timestamp `ts`. Lost packets move number and
    /// timestamp alike. A number that neither goes on from the packet before nor is near the
    /// timestamp belongs to another count (files joined, or a piece cut out, without encoding
    /// again): the packet is then where the one before ended, or where its timestamp says.
    fn numbered_pos(&mut self, number: i64, ts: i64, into: Option<i64>) -> i64 {
        let number = number - self.delay;
        let here = number + self.shift;
        let Some(into) = into else {
            return here;
        };
        if self.pos == Some(here) {
            return here;
        }
        let (lo, hi) = self.block_window(ts);
        let (lo, hi) = (lo.saturating_add(into), hi.saturating_add(into));
        // How far a place is from what the timestamp allows.
        let off = |at: i64| lo.saturating_sub(at).max(at.saturating_sub(hi)).max(0);
        let tick = self.window_width();
        // A second, as in `learn_offset`, and half a percent for timestamps that run slightly
        // fast or slow (a packet's length rounded to the tick, added up).
        let slack = self.rate as i64 + lo.saturating_abs() / 200;
        // The part the first packet's count holds for may be the one decoded now.
        let counted = if off(number) < off(here) {
            number
        } else {
            here
        };
        let at = match self.pos {
            // The timestamp goes on from the packet before and the number does not: a join, also
            // of parts shorter than the slack.
            Some(p) if off(p) <= tick && off(counted) > tick => p,
            _ if off(counted) <= slack => counted,
            _ => self.block_pos(ts).saturating_add(into),
        };
        self.shift = at - number;
        at
    }

    /// Decodes until some output is pending; `false` at the end.
    fn decode_next(&mut self) -> Result<bool> {
        let ch = self.channels;
        loop {
            let need_block = self
                .block
                .as_ref()
                .is_none_or(|b| self.next_frame >= b.frames);
            if need_block {
                match self.demux.next_block() {
                    Ok(Some(b)) => {
                        self.block = Some(b);
                        self.next_frame = 0;
                        self.into_block = Some(0);
                    }
                    Ok(None) => {
                        self.settle();
                        return Ok(false);
                    }
                    Err(MkvError::Io(e)) => return Err(Error::Io(e)),
                    // Damage the demuxer could not step over ends the stream.
                    Err(_) => {
                        self.settle();
                        return Ok(false);
                    }
                }
            }
            let Some(b) = self.block else {
                return Ok(false);
            };
            let i = self.next_frame;
            self.next_frame += 1;
            self.fed += 1;
            let waiting = self.codec.waiting_for_header();
            let n = self.codec.decode(self.demux.frame(i), &mut self.pkt);
            if self.pkt.len() < n * ch {
                self.pkt.resize(n * ch, 0.0);
            }
            let into = self.into_block;
            self.into_block = into.filter(|_| n > 0).map(|x| x + n as i64);
            if let Some(p) = self.codec.exact_position() {
                self.pos = Some(self.numbered_pos(p, b.timestamp, into));
                self.warmup_left = 0;
                self.anchor = None;
            } else if self.pos.is_none() {
                if self.warmup_left > 0 {
                    self.warmup_left -= 1;
                    continue;
                }
                if i != 0 {
                    continue;
                }
                // From the start the first block is at the start, exactly; after a seek a
                // first guess the timestamps that follow narrow.
                self.pos = Some(if self.anchor.is_some() {
                    self.block_pos(b.timestamp)
                } else {
                    -self.delay
                });
            }
            if i == 0 && n > 0 {
                if let (Some(a), Some(pos)) = (self.anchor, self.pos) {
                    let w = self.block_window(b.timestamp);
                    let here = (w.0.saturating_sub(pos), w.1.saturating_sub(pos));
                    // A timestamp that disagrees with those before is passed over.
                    self.anchor = Some(match intersect(a, here) {
                        Some(both) => {
                            self.hole = None;
                            both
                        }
                        None if self.seek_warmup == SeekWarmup::Full => self.over_hole(a, here),
                        None => a,
                    });
                }
            }
            let (a, e) = kept_range(&b, i, n, self.rate);
            let kept = (e - a) as i64;
            if self.anchor.is_some()
                && self.discard_before - self.pos.unwrap_or(0) < kept + self.anchor_reach()
            {
                // Near the first sample to give (as near as a correction can move it): the
                // position is as exact as the timestamps seen make it.
                self.settle();
            }
            let pos = self.pos.unwrap_or(0);
            let lo = (self.discard_before - pos).clamp(0, kept);
            if lo < kept {
                if self.pending.is_empty() {
                    self.pending_pos = pos + lo;
                    self.headerless = waiting;
                }
                let from = (a + lo as usize) * ch;
                self.pending.extend_from_slice(&self.pkt[from..e * ch]);
            }
            self.pos = Some(pos + kept);
            if !self.pending.is_empty() {
                return Ok(true);
            }
        }
    }

    /// Moves to sample `target` (played timeline) and returns where the output now starts.
    pub fn seek_sample(&mut self, target: u64) -> Result<u64> {
        let target = target.min(i64::MAX as u64 / 4) as i64;
        let packet = self.codec.max_packet() as i64;
        let mut margin = self.preroll + (self.codec.warmup() as i64 + 1) * packet;
        // The decode may start up to the anchor's reach later than the first guess says.
        margin += self.anchor_reach();
        if self.grid as i64 <= self.window_width() {
            margin += ANCHOR_PACKETS * packet;
        }
        let full = self.seek_warmup == SeekWarmup::Full;
        let mut reach = self.codec.warmup();
        let mut tries = 0;
        let landed = loop {
            tries += 1;
            let (landed, from_start) = self.seek_from(target, margin)?;
            // Started too late (the first block whose start counts came after the target: a
            // block of many laced packets, a sparse cluster), or the timestamps before the
            // target left the position open: again from further back.
            let late = landed.is_some_and(|l| l > target) || self.unsure;
            let late = late && tries < SEEK_TRIES;
            // Or the target's packet came before a header it needs: from twice as far back.
            let headerless = full && self.headerless && reach.max(self.fed) < HEADER_REACH;
            if from_start || !(late || headerless) {
                break landed;
            }
            if late {
                margin = margin.saturating_mul(4).max(1);
            }
            if headerless {
                // A decode starts with a cluster, often far before the margin: twice what was
                // decoded is an earlier cluster, not the same one again.
                reach = (2 * reach.max(self.fed)).min(HEADER_REACH);
                margin = margin.max(reach as i64 * packet);
            }
        };
        Ok(match landed {
            Some(l) => l.max(0),
            // Past the end: the end.
            None => self.pos.map_or(target, |p| p.clamp(0, target)),
        } as u64)
    }

    /// One try of [`seek_sample`](Self::seek_sample): decoding from `margin` samples before
    /// `target`. Returns where the output starts (`None` past the end) and whether the decode
    /// started at the stream's start.
    fn seek_from(&mut self, target: i64, margin: i64) -> Result<(Option<i64>, bool)> {
        self.pending.clear();
        self.block = None;
        self.next_frame = 0;
        self.pos = None;
        self.anchor = None;
        self.unsure = false;
        self.hole = None;
        self.fed = 0;
        self.headerless = false;
        self.discard_before = target;
        let from = target.saturating_add(self.delay).saturating_sub(margin);
        let from_start = if from <= 0 {
            self.demux.rewind();
            self.shift = 0;
            true
        } else {
            let ns = from as i128 * 1_000_000_000 / self.rate as i128;
            let ticks = self.origin as i128 + ns / self.tick_ns as i128;
            self.demux
                .seek(ticks.clamp(0, i64::MAX as i128) as i64)
                .map_err(convert)?
        };
        self.codec.reset();
        self.warmup_left = if from_start { 0 } else { self.codec.warmup() };
        if !from_start {
            self.anchor = Some((i64::MIN / 4, i64::MAX / 4));
        } else if self.seek_warmup == SeekWarmup::Full {
            // The start is where it is, but a hole may come before the target.
            self.pos = Some(-self.delay);
            self.anchor = Some((0, 0));
        }
        let landed = self.decode_next()?.then_some(self.pending_pos);
        Ok((landed, from_start))
    }
}

impl<R: Read + Seek + Send> Decoder for MkvDecoder<R> {
    fn channel_layout(&self) -> ChannelLayout {
        self.codec.layout()
    }

    fn format(&self) -> PcmFormat {
        PcmFormat {
            sample_rate: self.rate,
            channels: self.channels as u16,
        }
    }

    fn duration_ms(&self) -> Option<u64> {
        self.duration_ms
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Result<usize> {
        out.clear();
        if self.pending.is_empty() && !self.decode_next()? {
            return Ok(0);
        }
        std::mem::swap(out, &mut self.pending);
        self.pending.clear();
        Ok(out.len() / self.channels)
    }

    fn set_seek_warmup(&mut self, warmup: SeekWarmup) {
        self.seek_warmup = warmup;
    }

    fn seek(&mut self, ms: u64) -> Result<u64> {
        let target = (ms as u128 * self.rate as u128 / 1000).min(u64::MAX as u128) as u64;
        let landed = self.seek_sample(target)?;
        Ok((landed as u128 * 1000 / self.rate as u128) as u64)
    }
}
