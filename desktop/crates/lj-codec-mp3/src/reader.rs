// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The stream reader: frames in order with their exact sample positions, silence for damage,
//! gapless trimming from the LAME tag, a sparse frame index and sample-accurate seeking.
//!
//! Two timelines. The raw one counts every decoded sample from the first audio frame: frame n
//! covers raw samples `n * spf .. (n + 1) * spf`. The output one is what `read` returns: with
//! a LAME tag it starts `encoder delay + 529` raw samples in (the encoder's delay plus the
//! decoder's own 528 + 1 samples of filterbank delay) and ends `padding` samples before the
//! last frame's end, so it holds exactly the samples the encoder was given. Without a tag the
//! output is the raw timeline unchanged: nothing is dropped, because nothing says what to drop.

use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use lj_core::{Error, Result};

use crate::container::{riff, skip_id3v2, strip_trailing_tags, Region, Wrapper};
use crate::header::{FrameHeader, Layer, Version};
use crate::layer12::Layer12;
use crate::layer3::{Damage, Layer3, Outcome, MAX_RESERVOIR};
use crate::source::Source;
use crate::stream::{Found, Walker};
use crate::xing::{self, TagInfo, TagKind};
use crate::NOT_OUR_FORMAT;

/// Layer III's filterbank delay: 528 samples, plus one more by the convention every gapless
/// encoder and player uses.
pub const DECODER_DELAY: u64 = 529;
/// Frames decoded and thrown away before a seek target, at least. Layer III needs the bit
/// reservoir (up to 511 bytes back) and one granule of overlap; more frames are added when the
/// reservoir is not full by then.
const WARMUP_FRAMES: u64 = 10;
/// One index entry per this many frames.
const INDEX_STEP: u64 = 16;
/// How much of a stream without a frame count is looked at frame by frame for another bitrate:
/// 17 minutes at 128 kbit/s, some milliseconds of reading.
const WALKED: u64 = 16 << 20;
/// Frames past the end a tag frame gives are looked for only when at least this many bytes are
/// left there, or a new file visibly starts: less is tags and what encoders miscount. As many
/// bytes without a frame of the stream are more than damage.
const PAST_TAG: u64 = 64 << 10;
/// In how many places of the rest a few frames are looked at.
const PROBES: u64 = 64;

/// What the stream is.
#[derive(Debug, Clone)]
pub struct StreamInfo {
    pub version: Version,
    pub layer: Layer,
    pub sample_rate: u32,
    /// The first frame's, in bit/s; 0 for a free-format stream.
    pub bitrate: u32,
    /// The first frame's, and the output's: where files of another count are joined on, mono is
    /// doubled and stereo averaged.
    pub channels: u16,
    pub samples_per_frame: u32,
    pub free_format: bool,
    /// The Xing/Info/VBRI frame, if there was one (it is not played). Without its counts when
    /// they are only those of the first of several files joined into one.
    pub tag: Option<TagInfo>,
    /// Encoder delay and padding from the LAME tag, when gapless trimming applies.
    pub gapless: Option<(u32, u32)>,
    /// Offset of the first audio frame.
    pub first_frame: u64,
    /// Where the frames end in the file: the tags after them are left out.
    pub audio_end: u64,
}

/// One decoded frame on the raw timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawFrame {
    /// Frame number, counting audio frames from 0 (lost frames included).
    pub index: u64,
    /// Raw position of the frame's first sample.
    pub first_sample: u64,
    /// Samples per channel.
    pub samples: usize,
    /// Where the frame starts in the file; `None` for a frame lost to damage.
    pub offset: Option<u64>,
    /// The frame was damaged (or lost) and its audio replaced by silence.
    pub damaged: bool,
}

pub struct Mp3Reader<R> {
    walker: Walker<R>,
    info: StreamInfo,
    l3: Layer3,
    l12: Layer12,
    pcm: Vec<f32>,
    // Decoding cursor.
    cur_no: u64,
    cur_off: u64,
    /// Silent frames still owed for a gap, and the frame found after it.
    owed: u64,
    held: Option<Found>,
    raw_end: bool,
    // The index: (frame number, offset) every INDEX_STEP frames and after every gap, and the
    // first frame number and offset not yet known.
    index: Vec<(u64, u64)>,
    frontier: (u64, u64),
    total_frames: Option<u64>,
    // Output timeline.
    skip: u64,
    total_out: Option<u64>,
    out: Vec<f32>,
    out_pos: u64,
    ended: bool,
    damaged: u64,
    last_damage: Option<&'static str>,
    /// A gap reset the decoder since the last seek's starting frame.
    gap_reset: bool,
    /// Channels of the frame decoded last; `None` with fresh decoders.
    decoded_channels: Option<usize>,
}

impl Mp3Reader<File> {
    pub fn open(path: &Path) -> Result<Self> {
        Self::new(File::open(path)?)
    }
}

/// Finds where the MPEG data is: inside a RIFF wrapper, or after ID3v2 tags and before the
/// trailing tags.
fn locate<R: Read + Seek>(src: &mut Source<R>) -> Result<Region> {
    let len = src.len();
    let mut region = match riff(src)? {
        Wrapper::Riff(r) => r,
        Wrapper::OtherRiff => return Err(Error::Unsupported(NOT_OUR_FORMAT.into())),
        Wrapper::None => Region { start: 0, end: len },
    };
    region.start = skip_id3v2(src, region.start, region.end)?;
    region.end = strip_trailing_tags(src, region.start, region.end)?;
    Ok(region)
}

/// Doubles mono samples when `channels` is 2, else averages stereo ones.
fn convert(pcm: &mut Vec<f32>, channels: usize) {
    if channels == 2 {
        let n = pcm.len();
        pcm.resize(2 * n, 0.0);
        for i in (0..n).rev() {
            let v = pcm[i];
            pcm[2 * i] = v;
            pcm[2 * i + 1] = v;
        }
    } else {
        let n = pcm.len() / 2;
        for i in 0..n {
            pcm[i] = (pcm[2 * i] + pcm[2 * i + 1]) * 0.5;
        }
        pcm.truncate(n);
    }
}

impl<R: Read + Seek> Mp3Reader<R> {
    pub fn new(r: R) -> Result<Self> {
        let mut src = Source::new(r)?;
        let region = locate(&mut src)?;
        let Some((mut walker, first)) = Walker::open(src, region)? else {
            return Err(Error::Unsupported(NOT_OUR_FORMAT.into()));
        };
        let h = walker.template;
        let first_len = walker
            .frame_at(first)?
            .map(|(_, l)| l)
            .ok_or_else(|| Error::Decode("MP3: first frame vanished".into()))?;
        let frame = walker.src.window(first, first_len)?.to_vec();
        let tag = xing::parse(&h, &frame);
        let first_audio = if tag.is_some() {
            first + first_len as u64
        } else {
            first
        };
        let spf = h.samples_per_frame() as u64;
        let gapless = tag.as_ref().and_then(|t| match (t.gapless, t.frames) {
            (Some((d, p)), Some(f)) if (d as u64 + p as u64) <= f as u64 * spf => Some((d, p)),
            _ => None,
        });
        let (skip, total_out) = match (gapless, tag.as_ref().and_then(|t| t.frames)) {
            (Some((d, p)), Some(f)) => (
                d as u64 + DECODER_DELAY,
                Some(f as u64 * spf - d as u64 - p as u64),
            ),
            _ => (0, None),
        };
        let info = StreamInfo {
            version: h.version,
            layer: h.layer,
            sample_rate: h.sample_rate,
            bitrate: h.bitrate,
            channels: h.channels() as u16,
            samples_per_frame: spf as u32,
            free_format: h.free_format(),
            tag,
            gapless,
            first_frame: first_audio,
            audio_end: region.end,
        };
        let mut r = Mp3Reader {
            walker,
            info,
            l3: Layer3::default(),
            l12: Layer12::default(),
            pcm: Vec::new(),
            cur_no: 0,
            cur_off: first_audio,
            owed: 0,
            held: None,
            raw_end: false,
            index: vec![(0, first_audio)],
            frontier: (0, first_audio),
            total_frames: None,
            skip,
            total_out,
            out: Vec::new(),
            out_pos: 0,
            ended: false,
            damaged: 0,
            last_damage: None,
            gap_reset: false,
            decoded_channels: None,
        };
        if r.is_cut(first)? {
            // The tag speaks of the whole that this is the beginning of.
            if let Some(t) = &mut r.info.tag {
                t.frames = None;
                t.bytes = None;
                t.toc = None;
            }
            if r.info.gapless.is_some() {
                let raw = r.total_frames.map(|n| n * spf);
                r.total_out = raw.map(|n| n.saturating_sub(r.skip));
            }
        } else if r.is_joined(first)? {
            // The tag speaks of the first part alone.
            if let Some(t) = &mut r.info.tag {
                t.frames = None;
                t.bytes = None;
                t.toc = None;
                t.gapless = None;
            }
            r.info.gapless = None;
            r.skip = 0;
            r.total_out = None;
        }
        // A stream without a frame count whose bitrate changes: only a scan gives its length.
        if r.total_frames.is_none()
            && r.info.tag.as_ref().and_then(|t| t.frames).is_none()
            && r.looks_vbr()?
        {
            r.scan_until(u64::MAX)?;
        }
        Ok(r)
    }

    /// Whether the end is missing (a download that stopped): the tag frame, at `first`, counts more
    /// bytes than the file has, and more frames. The stream has been walked when it says so.
    fn is_cut(&mut self, first: u64) -> Result<bool> {
        let tag = self.info.tag.as_ref();
        let Some((frames, bytes)) = tag.and_then(|t| t.frames.zip(t.bytes)) else {
            return Ok(false);
        };
        if first + u64::from(bytes) <= self.walker.src.len() {
            return Ok(false);
        }
        // The byte count may be wrong by itself.
        self.scan_until(u64::MAX)?;
        let cut = (self.total_frames).is_some_and(|n| n + 1 < u64::from(frames));
        if !cut {
            self.total_frames = None;
        }
        Ok(cut)
    }

    /// Whether these are files joined byte to byte (mixes, audiobooks): the tag frame, at `first`,
    /// counts only its own part. The whole stream has been walked when it says so.
    fn is_joined(&mut self, first: u64) -> Result<bool> {
        let Some(tag) = &self.info.tag else {
            return Ok(false);
        };
        let Some(frames) = tag.frames.map(u64::from) else {
            return Ok(false);
        };
        let bytes = tag.bytes.map_or(0, u64::from);
        let constant = tag.kind == TagKind::Info;
        let region_end = self.walker.region.end;
        let end = if bytes > 0 {
            first + bytes
        } else {
            // No byte count. At one bit rate the frame count gives the end near enough to see that
            // nothing follows; else the counted frames are walked through.
            if constant && self.constant_end(frames)? >= region_end {
                return Ok(false);
            }
            self.scan_until(frames - 1)?;
            if self.total_frames.take().is_some() {
                return Ok(false);
            }
            self.frontier.1
        };
        if end + 4 > region_end
            || (end + PAST_TAG > region_end && !self.walker.new_file_at(end)?)
            || self.walker.next_from(end)?.is_none()
        {
            return Ok(false);
        }
        // The byte count may be wrong by itself: only more frames than counted are more sound.
        self.scan_until(u64::MAX)?;
        let joined = self.total_frames.is_some_and(|n| n > frames + 1);
        if !joined {
            // The length stays what the tag says, here as in the library.
            self.total_frames = None;
        }
        Ok(joined)
    }

    /// Where `frames` frames of the first one's bit rate end, and two more for what rounding and
    /// padding make of it.
    fn constant_end(&mut self, frames: u64) -> Result<u64> {
        let start = self.info.first_frame;
        let Some((h, len)) = self.walker.frame_at(start)? else {
            return Ok(start);
        };
        let bits = (frames * h.samples_per_frame() as u64).saturating_mul(self.bit_rate(&h));
        Ok(start + bits / 8 / h.sample_rate as u64 + 2 * len as u64)
    }

    /// The bit rate of a frame, in free format too.
    fn bit_rate(&self, h: &FrameHeader) -> u64 {
        match (h.free_format(), self.walker.free_base) {
            (true, Some(b)) => h.free_bitrate(b) as u64,
            _ => h.bitrate as u64,
        }
    }

    pub fn info(&self) -> &StreamInfo {
        &self.info
    }

    /// Frames (lost ones included) once the whole stream has been walked.
    pub fn total_frames(&self) -> Option<u64> {
        self.total_frames
    }

    /// Exact length of the output timeline in samples per channel, when known: from the LAME
    /// tag, or once the stream has been walked to its end.
    pub fn total_samples(&self) -> Option<u64> {
        if let Some(t) = self.total_out {
            return Some(t);
        }
        self.total_frames
            .map(|f| f * self.info.samples_per_frame as u64)
    }

    /// Length estimate in samples: exact when known, else from the tag's frame count, else
    /// from the file size and the first frame's bitrate.
    pub fn estimated_samples(&self) -> u64 {
        if let Some(t) = self.total_samples() {
            return t;
        }
        let spf = self.info.samples_per_frame as u64;
        if let Some(f) = self.info.tag.as_ref().and_then(|t| t.frames) {
            return f as u64 * spf;
        }
        let h = self.walker.template;
        let bytes = self.walker.region.end.saturating_sub(self.info.first_frame);
        let bitrate = self.bit_rate(&h);
        if bitrate == 0 {
            return 0;
        }
        (bytes as u128 * 8 * h.sample_rate as u128 / bitrate as u128) as u64
    }

    /// Frames replaced by silence so far (damaged, CRC failures, lost to resync).
    pub fn damaged_frames(&self) -> u64 {
        self.damaged
    }

    pub fn last_damage(&self) -> Option<&'static str> {
        self.last_damage
    }

    /// Output position of the next sample `read` returns.
    pub fn position(&self) -> u64 {
        self.out_pos
    }

    /// Whether the size does not tell the length: the bitrate changes, or a long stretch holds no
    /// frames of this stream (a joined file of another sample rate, which is not played). Every
    /// header of the first [`WALKED`] bytes is read, and a few at [`PROBES`] places of what
    /// follows. Nothing is noted of it: the length of a stream of one bitrate is still told from
    /// its size.
    fn looks_vbr(&mut self) -> Result<bool> {
        let (start, end) = (self.info.first_frame, self.walker.region.end);
        let walked = start.saturating_add(WALKED).min(end);
        let mut first = None;
        let mut pos = start;
        while pos < walked {
            let Some(f) = self.walker.next_from(pos)? else {
                return Ok(end - pos > PAST_TAG);
            };
            if f.offset - pos > PAST_TAG || self.other_rate(&f, &mut first)? {
                return Ok(true);
            }
            pos = f.offset + f.len as u64;
        }
        for n in 0..PROBES {
            let at = walked + (end - walked) / PROBES * n;
            if at >= end {
                break;
            }
            let other = match self.walker.confirmed_near(at)? {
                Some(f) => self.other_rate(&f, &mut first)?,
                None => end - at > PAST_TAG,
            };
            if other {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether `f` has another bitrate than the `first` frame. One whose next header is not where
    /// its bitrate puts it is damaged, and says nothing.
    fn other_rate(&mut self, f: &Found, first: &mut Option<u8>) -> Result<bool> {
        let rate = *first.get_or_insert(f.header.bitrate_index);
        Ok(rate != f.header.bitrate_index && self.walker.chain(f.offset, 1)?)
    }

    /// Records a frame met while walking forward from a known frame.
    fn note(&mut self, no: u64, f: &Found) {
        if no < self.frontier.0 {
            return;
        }
        let last = self.index.last().map_or(0, |e| e.0);
        if (no.is_multiple_of(INDEX_STEP) || f.lost > 0 || no >= last + INDEX_STEP) && no > last {
            self.index.push((no, f.offset));
        }
        self.frontier = (no + 1, f.offset + f.len as u64);
    }

    /// Walks frame headers (no decoding) until frame `target` is indexed or the stream ends.
    fn scan_until(&mut self, target: u64) -> Result<()> {
        while self.total_frames.is_none() && self.frontier.0 <= target {
            let (no, off) = self.frontier;
            match self.walker.next_from(off)? {
                Some(f) => {
                    let n = no + f.lost;
                    self.note(n, &f);
                }
                None => self.total_frames = Some(no),
            }
        }
        Ok(())
    }

    /// The last frame (number, offset) at or before frame `target`. Index entries are frame
    /// starts, and walking from one repeats the original walk.
    fn locate_frame(&mut self, target: u64) -> Result<(u64, u64)> {
        self.scan_until(target)?;
        let i = self.index.partition_point(|e| e.0 <= target);
        let (mut no, mut off) = self.index[i.saturating_sub(1)];
        let Some(mut f) = self.walker.next_from(off)? else {
            return Ok((no, off));
        };
        while no < target {
            let Some(g) = self.walker.next_from(f.offset + f.len as u64)? else {
                break;
            };
            let next = no + 1 + g.lost;
            if next > target {
                break;
            }
            no = next;
            off = g.offset;
            f = g;
        }
        Ok((no, off))
    }

    fn reset_decoders(&mut self) {
        self.l3.reset();
        self.l12.reset();
    }

    /// Decodes the next frame of the raw timeline into `out` (interleaved, `samples *
    /// channels` values). `Ok(None)` at the end.
    pub fn next_raw_frame(&mut self, out: &mut Vec<f32>) -> Result<Option<RawFrame>> {
        let r = self.next_raw()?;
        out.clear();
        out.extend_from_slice(&self.pcm);
        Ok(r)
    }

    fn next_raw(&mut self) -> Result<Option<RawFrame>> {
        let spf = self.info.samples_per_frame as usize;
        let nch = self.info.channels as usize;
        if self.owed == 0 && self.held.is_none() {
            if self.raw_end {
                return Ok(None);
            }
            match self.walker.next_from(self.cur_off)? {
                None => {
                    self.raw_end = true;
                    self.total_frames.get_or_insert(self.cur_no);
                    self.pcm.clear();
                    return Ok(None);
                }
                Some(f) => {
                    self.note(self.cur_no + f.lost, &f);
                    if f.lost > 0 {
                        self.owed = f.lost;
                        self.damaged += f.lost;
                        self.last_damage = Some("frames lost to damage");
                    }
                    self.held = Some(f);
                }
            }
        }
        let no = self.cur_no;
        if self.owed > 0 {
            // Audio lost to damage: silence of the right length. The decoder starts over after
            // it, so what follows does not depend on what came before the gap.
            self.owed -= 1;
            self.cur_no += 1;
            self.reset_decoders();
            self.gap_reset = true;
            self.pcm.clear();
            self.pcm.resize(spf * nch, 0.0);
            return Ok(Some(RawFrame {
                index: no,
                first_sample: no * spf as u64,
                samples: spf,
                offset: None,
                damaged: true,
            }));
        }
        let Some(f) = self.held.take() else {
            return Ok(None);
        };
        self.cur_no += 1;
        self.cur_off = f.offset + f.len as u64;
        let channels = f.header.channels();
        if self.decoded_channels.is_some_and(|n| n != channels) {
            // Another file joined on: it starts afresh, as after a gap.
            self.reset_decoders();
            self.gap_reset = true;
        }
        self.decoded_channels = Some(channels);
        let bytes = self.walker.src.window(f.offset, f.len)?;
        let outcome = match f.header.layer {
            Layer::III => self.l3.decode(&f.header, bytes, &mut self.pcm),
            _ => self
                .l12
                .decode(&f.header, bytes, self.walker.free_base, &mut self.pcm),
        };
        if channels != nch {
            convert(&mut self.pcm, nch);
        }
        let damaged = matches!(outcome, Outcome::Damaged(_));
        if let Outcome::Damaged(d) = outcome {
            self.damaged += 1;
            self.last_damage = Some(match d {
                Damage::Truncated => "frame cut short",
                Damage::Crc => "CRC mismatch",
                Damage::SideInfo => "invalid side information",
                Damage::Granule => "granule data does not fit",
            });
        }
        Ok(Some(RawFrame {
            index: no,
            first_sample: no * spf as u64,
            samples: spf,
            offset: Some(f.offset),
            damaged,
        }))
    }

    /// Moves the raw decoding cursor to frame `k` (at `off`) with fresh decoders.
    fn restart_at(&mut self, k: u64, off: u64) {
        self.reset_decoders();
        self.cur_no = k;
        self.cur_off = off;
        self.owed = 0;
        self.held = None;
        self.raw_end = false;
        self.gap_reset = false;
        self.decoded_channels = None;
    }

    /// Replaces `out` with the next block of the output timeline and returns its length in
    /// samples per channel; 0 at the end.
    pub fn read_block(&mut self, out: &mut Vec<f32>) -> Result<usize> {
        let nch = self.info.channels as usize;
        out.clear();
        loop {
            if !self.out.is_empty() {
                // The block changes hands; `out`'s memory, now empty, takes the next one.
                std::mem::swap(out, &mut self.out);
                let n = out.len() / nch;
                self.out_pos += n as u64;
                return Ok(n);
            }
            if self.ended {
                return Ok(0);
            }
            match self.next_raw()? {
                None => {
                    self.ended = true;
                    return Ok(0);
                }
                Some(f) => self.take(&f, self.skip + self.out_pos),
            }
        }
    }

    /// Puts the part of a decoded raw frame from raw sample `from` on, and inside the output
    /// timeline, into the output buffer.
    fn take(&mut self, f: &RawFrame, from: u64) {
        let nch = self.info.channels as usize;
        let lo = from.max(f.first_sample).max(self.skip);
        let mut hi = f.first_sample + f.samples as u64;
        if let Some(t) = self.total_out {
            hi = hi.min(self.skip + t);
            if f.first_sample >= self.skip + t {
                self.ended = true;
            }
        }
        self.out.clear();
        if hi > lo {
            let a = ((lo - f.first_sample) as usize) * nch;
            let b = ((hi - f.first_sample) as usize) * nch;
            self.out.extend_from_slice(&self.pcm[a..b]);
        }
    }

    /// Moves so the next `read_block` starts at output sample `target` (clamped to the end) and
    /// returns where it landed. The audio from there is identical to decoding from the start.
    pub fn seek_sample(&mut self, target: u64) -> Result<u64> {
        self.out.clear();
        self.ended = false;
        let spf = self.info.samples_per_frame as u64;
        if let Some(total) = self.total_samples() {
            if target >= total {
                return Ok(self.park(total));
            }
        }
        let raw = target + self.skip;
        let n = raw / spf;
        let lsf = self.info.version != Version::Mpeg1;
        let need = if lsf { 255 } else { MAX_RESERVOIR };
        let mut back = WARMUP_FRAMES;
        loop {
            let m = n.saturating_sub(back);
            let (k, off) = self.locate_frame(m)?;
            self.restart_at(k, off);
            let mut full = self.info.layer != Layer::III || k == 0;
            let mut checked = false;
            let mut landed = None;
            loop {
                if !checked && self.cur_no + 2 >= n {
                    checked = true;
                    full |= self.l3.reservoir_len() >= need || self.gap_reset;
                }
                let Some(f) = self.next_raw()? else {
                    break;
                };
                if f.first_sample + f.samples as u64 > raw {
                    landed = Some(f);
                    break;
                }
            }
            if !full && k > 0 && back < n {
                back *= 2;
                continue;
            }
            let Some(f) = landed else {
                // The stream ends before the target.
                let end = self.total_samples().unwrap_or(target.min(self.out_pos));
                return Ok(self.park(end));
            };
            self.out_pos = target;
            self.take(&f, raw);
            if self.out.is_empty() && self.ended {
                let end = self.total_samples().unwrap_or(target);
                return Ok(self.park(end));
            }
            return Ok(target);
        }
    }

    fn park(&mut self, at: u64) -> u64 {
        self.out.clear();
        self.ended = true;
        self.out_pos = at;
        at
    }
}
