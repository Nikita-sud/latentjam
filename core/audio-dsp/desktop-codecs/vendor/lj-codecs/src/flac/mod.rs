// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
// Android subset modified by LatentJam. See desktop-codecs/README.md.

//! Native FLAC streams (RFC 9639): metadata, frame-by-frame decoding with resync over damage,
//! MD5 verification and sample-accurate seeking (SEEKTABLE, else bisection on frame headers).

pub(crate) mod frame;
pub(crate) mod timeline;

use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use lj_core::{Decoder, Error, PcmFormat, Result};

use crate::source::Source;
use crate::{landed_ms, ms_to_frame, skip_id3v2};
use frame::{decode_frame, is_sync, parse_header, FrameBuffers, FrameError};
pub(crate) use frame::{FrameHeader, StreamParams};
use timeline::Timeline;

/// Longest frame we are willing to buffer. A valid frame is at most about 2.2 MB (65536 samples,
/// 8 channels, 33 bits, verbatim); the rest is headroom for unusual Rice coding.
pub(crate) const MAX_FRAME_BYTES: usize = 512 << 10;
/// Longest frame header: sync and codes (4), 7-byte number, 2+2 uncommon bytes, CRC-8.
const MAX_HEADER: usize = 16;
/// Bytes of failed frame candidates one search for the next frame may examine before giving
/// up. Damage in a real file costs a few frames' worth; this only stops a crafted file from
/// making every byte an expensive candidate.
const RESYNC_BUDGET: usize = 64 << 20;
/// More seek points than this and the table is ignored (bisection still seeks).
const MAX_SEEK_POINTS: usize = 8192;

/// The STREAMINFO block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamInfo {
    pub min_block: u16,
    pub max_block: u16,
    pub min_frame: u32,
    pub max_frame: u32,
    pub sample_rate: u32,
    pub channels: u32,
    pub bits_per_sample: u32,
    /// `None` when the encoder did not know (coded as zero).
    pub total_samples: Option<u64>,
    pub md5: [u8; 16],
}

impl StreamInfo {
    /// Parses the 34-byte STREAMINFO body.
    pub fn parse(b: &[u8; 34]) -> Result<StreamInfo> {
        let min_block = u16::from_be_bytes([b[0], b[1]]);
        let max_block = u16::from_be_bytes([b[2], b[3]]);
        let min_frame = u32::from_be_bytes([0, b[4], b[5], b[6]]);
        let max_frame = u32::from_be_bytes([0, b[7], b[8], b[9]]);
        let packed = u64::from_be_bytes([b[10], b[11], b[12], b[13], b[14], b[15], b[16], b[17]]);
        let sample_rate = (packed >> 44) as u32;
        let channels = ((packed >> 41) & 0x7) as u32 + 1;
        let bits_per_sample = ((packed >> 36) & 0x1F) as u32 + 1;
        let total = packed & 0xF_FFFF_FFFF;
        let mut md5 = [0u8; 16];
        md5.copy_from_slice(&b[18..34]);
        if channels > 2 || max_block > 8192 || !(8000..=48000).contains(&sample_rate) {
            return Err(Error::Decode("FLAC: unsupported mobile format".into()));
        }
        if bits_per_sample < 4 {
            return Err(Error::Decode(format!(
                "FLAC: {bits_per_sample} bits per sample in STREAMINFO"
            )));
        }
        Ok(StreamInfo {
            min_block,
            max_block,
            min_frame,
            max_frame,
            sample_rate,
            channels,
            bits_per_sample,
            total_samples: (total != 0).then_some(total),
            md5,
        })
    }

    pub(crate) fn params(&self) -> StreamParams {
        StreamParams {
            sample_rate: self.sample_rate,
            channels: self.channels,
            bits: self.bits_per_sample,
        }
    }

    /// Bytes a frame may need, for the first read-ahead.
    pub(crate) fn frame_bound(&self, h: &FrameHeader) -> usize {
        let raw = (h.block_size as u64 * h.channels as u64 * (h.bits as u64 + 1)).div_ceil(8);
        let extra = h.header_len as u64 + 2 + h.channels as u64 * 80;
        (raw + extra).min(MAX_FRAME_BYTES as u64) as usize
    }

    /// First sample of a frame. Fixed-size frames carry a frame number; every frame but the last
    /// has the nominal size, which STREAMINFO's maximum gives.
    pub(crate) fn first_sample(&self, h: &FrameHeader) -> u64 {
        if h.variable {
            h.number
        } else {
            let nominal = if self.max_block > 0 && h.block_size < self.max_block as u32 {
                self.max_block as u64
            } else {
                h.block_size as u64
            };
            h.number * nominal
        }
    }
}

/// One SEEKTABLE entry; `offset` counts from the first frame's first byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeekPoint {
    pub sample: u64,
    pub offset: u64,
    pub samples: u16,
}

/// Where a seek's first frame was decoded.
pub(crate) enum SeekOutcome {
    Landed(u64),
    /// The first frame found starts after the target: start earlier.
    Overshoot,
}

/// A native FLAC stream yielding exact integer samples.
pub struct FlacReader<R> {
    src: Source<R>,
    info: StreamInfo,
    params: StreamParams,
    seektable: Vec<SeekPoint>,
    first_frame: u64,
    /// Total length from STREAMINFO, or found by decoding the last frame when that says nothing or
    /// is of a longer file this one is a part of.
    total: Option<u64>,
    /// The first frame's own sample number, where positions count from: not 0 in a stream joined
    /// late.
    base: u64,
    bufs: FrameBuffers,
    /// Offset of the last frame `next_frame` returned.
    last_frame_offset: u64,
    /// Bytes examined by failed candidates during the current frame search.
    resync_work: usize,
    tl: Timeline,
}

impl FlacReader<File> {
    pub fn open(path: &Path) -> Result<Self> {
        Self::new(File::open(path)?)
    }
}

impl<R: Read + Seek> FlacReader<R> {
    pub fn new(r: R) -> Result<Self> {
        let mut src = Source::new(r)?;
        skip_id3v2(&mut src)?;
        let magic: [u8; 4] = src
            .read_array()
            .map_err(|_| Error::Unsupported("not a FLAC file".into()))?;
        if &magic != b"fLaC" {
            return Err(Error::Unsupported("not a FLAC file".into()));
        }
        let mut info: Option<StreamInfo> = None;
        let mut seektable = Vec::new();
        loop {
            // A writer that forgot the "last block" flag: 0xFF cannot start a block header
            // (type 127 is invalid), but it does start a frame.
            if info.is_some() && src.fill(2)? >= 2 && is_sync(src.bytes()) {
                break;
            }
            let h: [u8; 4] = src
                .read_array()
                .map_err(|_| Error::Decode("FLAC: metadata cut short".into()))?;
            let last = h[0] & 0x80 != 0;
            let kind = h[0] & 0x7F;
            let len = u32::from_be_bytes([0, h[1], h[2], h[3]]) as u64;
            let body = src.pos();
            if body + len > src.len() {
                return Err(Error::Decode(
                    "FLAC: metadata block runs past the end".into(),
                ));
            }
            match kind {
                0 if info.is_none() => {
                    if len < 34 {
                        return Err(Error::Decode("FLAC: STREAMINFO too short".into()));
                    }
                    let b: [u8; 34] = src.read_array()?;
                    info = Some(StreamInfo::parse(&b)?);
                }
                3 => seektable = read_seektable(&mut src, len)?,
                127 => return Err(Error::Decode("FLAC: invalid metadata block type".into())),
                _ => {}
            }
            if info.is_none() {
                return Err(Error::Decode(
                    "FLAC: STREAMINFO is not the first block".into(),
                ));
            }
            src.seek_to(body + len)?;
            if last {
                break;
            }
        }
        let info = info.ok_or_else(|| Error::Decode("FLAC: no STREAMINFO".into()))?;
        if info.channels > 8 {
            return Err(Error::Decode("FLAC: more than 8 channels".into()));
        }
        let first_frame = src.pos();
        let mut r = FlacReader {
            src,
            params: info.params(),
            info,
            seektable,
            first_frame,
            total: info.total_samples,
            base: 0,
            bufs: FrameBuffers::default(),
            last_frame_offset: first_frame,
            resync_work: 0,
            tl: Timeline::new(&info),
        };
        let first = match r.next_frame(false) {
            Ok(Some((first, _))) if !r.tl.fills(first) => first,
            Ok(_) | Err(Error::Decode(_)) => 0,
            Err(e) => return Err(e),
        };
        // A song cut out of a longer file without encoding it again keeps that file's frame
        // numbers, and may keep its total and its seek table too.
        // One whose end is missing keeps the total of the whole: the last frame has the word.
        let measured = r.scan_length()?.map(|end| end.saturating_sub(first));
        r.total = match (r.total, measured) {
            // Damage in the very last frame does not make the song shorter.
            (Some(stated), Some(measured))
                if first == 0 && measured + u64::from(info.max_block) >= stated =>
            {
                Some(stated)
            }
            // The last frame of a second song behind the first says nothing of the whole.
            (Some(stated), Some(measured)) if first == 0 && r.starts_again(measured)? => {
                Some(stated)
            }
            (Some(stated), Some(measured)) => Some(stated.min(measured)),
            (stated, measured) => measured.or(stated),
        };
        r.base = first;
        if first > 0 {
            r.seektable.clear();
        }
        r.src.seek_to(first_frame)?;
        r.last_frame_offset = first_frame;
        r.tl = Timeline::new(&info);
        Ok(r)
    }

    /// Turns off MD5 verification (on by default); [`Self::md5_ok`] then stays `None`.
    pub fn disable_md5(&mut self) {
        self.tl.disable_md5();
    }

    pub fn info(&self) -> &StreamInfo {
        &self.info
    }

    pub fn seektable(&self) -> &[SeekPoint] {
        &self.seektable
    }

    /// Total samples per channel: from STREAMINFO, or measured from the last frame.
    pub fn total_samples(&self) -> Option<u64> {
        self.total
    }

    /// Frames skipped because they were damaged (bad CRC, cut, unparseable).
    pub fn damaged_frames(&self) -> u64 {
        self.tl.damaged
    }

    /// What was wrong with the last damaged frame.
    pub fn last_damage(&self) -> Option<&'static str> {
        self.tl.last_damage
    }

    /// After the stream ended: whether the decoded audio matches STREAMINFO's MD5. `None` when
    /// it could not be checked (no MD5 stored, a seek happened, frames were damaged, or the end
    /// is not reached yet).
    pub fn md5_ok(&self) -> Option<bool> {
        self.tl.md5_result
    }

    /// Byte offset of the first frame.
    pub fn first_frame_offset(&self) -> u64 {
        self.first_frame
    }

    /// Tries to decode a frame at the cursor. `Err((header_ok, why))` when it is not one.
    #[allow(clippy::type_complexity)]
    fn try_frame(
        &mut self,
    ) -> Result<std::result::Result<(FrameHeader, usize), (bool, &'static str)>> {
        self.src.fill(MAX_HEADER)?;
        let h = match parse_header(self.src.bytes(), &self.params) {
            Ok(h) => h,
            Err(FrameError::NeedMore) => return Ok(Err((false, "frame header cut short"))),
            Err(FrameError::Invalid(m)) => return Ok(Err((false, m))),
        };
        let mut want = self.info.frame_bound(&h);
        loop {
            let avail = self.src.fill(want)?;
            match decode_frame(self.src.bytes(), &self.params, &mut self.bufs) {
                Ok(r) => return Ok(Ok(r)),
                Err(FrameError::NeedMore) => {
                    self.resync_work += avail;
                    if avail < want || want >= MAX_FRAME_BYTES {
                        return Ok(Err((true, "frame cut short")));
                    }
                    want = (want.max(avail) * 2).min(MAX_FRAME_BYTES);
                }
                Err(FrameError::Invalid(m)) => {
                    self.resync_work += want.min(avail);
                    return Ok(Err((true, m)));
                }
            }
        }
    }

    /// Finds and decodes the next good frame, skipping damage. Returns its first sample and
    /// block size; the samples are in `self.bufs`. With `quiet`, bytes skipped before the first
    /// good frame are not counted as damage (the cursor was put at an arbitrary offset).
    fn next_frame(&mut self, quiet: bool) -> Result<Option<(u64, usize)>> {
        let mut skipped = false;
        let mut failed: Option<&'static str> = None;
        self.resync_work = 0;
        loop {
            if self.resync_work > RESYNC_BUDGET {
                self.tl.note_damage("no valid frame in damaged data");
                return Err(Error::Decode(
                    "FLAC: gave up looking for a valid frame in damaged data".into(),
                ));
            }
            if self.src.fill(2)? < 2 {
                if let (Some(why), false) = (failed, quiet) {
                    self.tl.note_damage(why);
                }
                return Ok(None);
            }
            let b = self.src.bytes();
            if !is_sync(b) {
                let skip = b
                    .iter()
                    .skip(1)
                    .position(|&x| x == 0xFF)
                    .map_or(b.len(), |p| p + 1);
                self.src.consume(skip);
                skipped = true;
                continue;
            }
            let offset = self.src.pos();
            match self.try_frame()? {
                Ok((h, len)) => {
                    self.src.consume(len);
                    if (skipped || failed.is_some()) && !quiet {
                        self.tl
                            .note_damage(failed.unwrap_or("bytes between frames skipped"));
                    }
                    self.last_frame_offset = offset;
                    if !h.variable
                        && (self.info.max_block == 0 || self.info.min_block != self.info.max_block)
                    {
                        return Err(Error::Decode("mobile: unclear FLAC block size".into()));
                    }
                    let first = self.info.first_sample(&h).saturating_sub(self.base);
                    return Ok(Some((first, h.block_size as usize)));
                }
                Err((header_ok, why)) => {
                    if header_ok {
                        failed = Some(why);
                    }
                    self.src.consume(1);
                    skipped = true;
                }
            }
        }
    }

    /// Whether a frame ends past `end`, where the last one does, or comes before one that stands
    /// ahead of it: files joined without encoding them again, whose frames are counted anew in
    /// each. Looks at a few places.
    fn starts_again(&mut self, end: u64) -> Result<bool> {
        let sound = self.src.len() - self.first_frame;
        let mut before = 0;
        for k in 1..8 {
            self.src.seek_to(self.first_frame + sound / 8 * k)?;
            match self.next_frame(true) {
                Ok(Some((first, n))) => {
                    if first < before || first + n as u64 > end {
                        return Ok(true);
                    }
                    before = first;
                }
                Ok(None) | Err(Error::Decode(_)) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(false)
    }

    /// Decodes the last frames to learn where the stream ends.
    fn scan_length(&mut self) -> Result<Option<u64>> {
        let len = self.src.len();
        // Two frames of the largest size in the stream, when it says that.
        let mut window = match self.info.max_frame {
            0 => 256 * 1024,
            n => 2 * u64::from(n) + 1024,
        };
        loop {
            let start = len.saturating_sub(window).max(self.first_frame);
            self.src.seek_to(start)?;
            let mut end = None;
            loop {
                match self.next_frame(true) {
                    Ok(Some((fs, n))) => end = Some(fs + n as u64),
                    Ok(None) => break,
                    // Too damaged to say; the length stays unknown.
                    Err(Error::Decode(_)) => return Ok(end),
                    Err(e) => return Err(e),
                }
            }
            if end.is_some() || start == self.first_frame || window >= 4 * MAX_FRAME_BYTES as u64 {
                return Ok(end);
            }
            window *= 4;
        }
    }

    /// Replaces `out` with the next block of interleaved samples and returns the number of
    /// frames (samples per channel) in it; 0 at the end.
    pub fn read_block(&mut self, out: &mut Vec<i32>) -> Result<usize> {
        out.clear();
        loop {
            if let Some(n) = self.tl.take_pending(out) {
                return Ok(n);
            }
            if self.tl.ended {
                return Ok(0);
            }
            let Some((fs, block)) = self.next_frame(false)? else {
                self.tl.finish();
                return Ok(0);
            };
            if let Some(n) = self.tl.accept(fs, block, &self.bufs, out) {
                return Ok(n);
            }
        }
    }

    /// Moves so the next block starts at sample `target` (clamped to the end) and returns the
    /// sample it landed on.
    pub fn seek_sample(&mut self, target: u64) -> Result<u64> {
        self.tl.reset_for_seek();
        if let Some(total) = self.total {
            if target >= total {
                self.src.seek_to(self.src.len())?;
                self.tl.park_at_end(total);
                return Ok(total);
            }
        }
        let file_len = self.src.len();
        let mut tried: Vec<u64> = Vec::new();
        let point = self
            .seektable
            .iter()
            .rev()
            .find(|p| p.sample <= target && self.first_frame.saturating_add(p.offset) < file_len)
            .copied();
        if let Some(p) = point {
            let off = self.first_frame + p.offset;
            tried.push(off);
            if let SeekOutcome::Landed(s) = self.seek_from(off, target)? {
                return Ok(s);
            }
        }
        let off = self.bisect(target)?;
        if !tried.contains(&off) {
            tried.push(off);
            if let SeekOutcome::Landed(s) = self.seek_from(off, target)? {
                return Ok(s);
            }
        }
        // Both guesses started after the target (irregular frame numbering): go from the top.
        match self.seek_from(self.first_frame, target)? {
            SeekOutcome::Landed(s) => Ok(s),
            SeekOutcome::Overshoot => {
                // The stream itself starts after the target; play from its first frame.
                self.src.seek_to(self.first_frame)?;
                self.tl.next_sample = 0;
                Ok(0)
            }
        }
    }

    /// Decodes forward from `off` to the frame holding `target` and stashes its tail.
    fn seek_from(&mut self, off: u64, target: u64) -> Result<SeekOutcome> {
        self.src.seek_to(off)?;
        let mut first = true;
        loop {
            let Some((fs, block)) = self.next_frame(first)? else {
                if first {
                    // Nothing decodable after `off` (a bad seek point): try another start.
                    return Ok(SeekOutcome::Overshoot);
                }
                let end = self.tl.next_sample;
                self.tl.park_at_end(end);
                return Ok(SeekOutcome::Landed(end));
            };
            if first && fs > target {
                return Ok(SeekOutcome::Overshoot);
            }
            first = false;
            self.tl.next_sample = fs + block as u64;
            if fs + block as u64 > target {
                return Ok(SeekOutcome::Landed(
                    self.tl.land(fs, block, target, &self.bufs),
                ));
            }
        }
    }

    /// Bisection over byte offsets for the last frame starting at or before `target`.
    fn bisect(&mut self, target: u64) -> Result<u64> {
        let mut lo = self.first_frame;
        let mut hi = self.src.len();
        let max_frame = if self.info.max_frame > 0 {
            self.info.max_frame as u64
        } else {
            (self.info.max_block.max(4608) as u64
                * self.info.channels as u64
                * self.info.bits_per_sample as u64)
                .div_ceil(8)
        };
        let span = (2 * max_frame).max(64 * 1024);
        while hi.saturating_sub(lo) > span {
            let mid = lo + (hi - lo) / 2;
            self.src.seek_to(mid)?;
            match self.next_frame(true) {
                Ok(Some((fs, _))) if fs <= target => lo = self.last_frame_offset,
                // Past the target, nothing found, or hopeless damage: look lower.
                Ok(_) | Err(Error::Decode(_)) => hi = mid,
                Err(e) => return Err(e),
            }
        }
        Ok(lo)
    }
}

/// Reads the SEEKTABLE body without buffering it whole; drops placeholders.
fn read_seektable<R: Read + Seek>(src: &mut Source<R>, len: u64) -> Result<Vec<SeekPoint>> {
    let count = (len / 18) as usize;
    if count > MAX_SEEK_POINTS {
        return Ok(Vec::new());
    }
    let mut points = Vec::with_capacity(count);
    for _ in 0..count {
        let b: [u8; 18] = src.read_array()?;
        let sample = u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
        let offset = u64::from_be_bytes([b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]]);
        let samples = u16::from_be_bytes([b[16], b[17]]);
        if sample != u64::MAX {
            points.push(SeekPoint {
                sample,
                offset,
                samples,
            });
        }
    }
    // The format requires ascending order; sorting makes a damaged table harmless.
    points.sort_by_key(|p| p.sample);
    points.dedup_by_key(|p| p.sample);
    Ok(points)
}

/// Where a decoded frame belongs and how long it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodedFrame {
    /// The frame's first sample, from its header (frame number times the block size for a
    /// fixed-blocksize stream, the sample number for a variable one).
    pub first_sample: u64,
    /// Samples per channel.
    pub frames: usize,
    /// Bytes the frame took.
    pub len: usize,
}

/// One FLAC frame at a time, for containers that hand frames out one by one (FLAC in Matroska
/// and in MP4): the same frame decoding as [`FlacReader`], without the stream around it.
pub struct FrameDecoder {
    info: StreamInfo,
    params: StreamParams,
    bufs: FrameBuffers,
}

impl FrameDecoder {
    pub fn new(info: StreamInfo) -> Result<Self> {
        if info.channels > 8 {
            return Err(Error::Decode("FLAC: more than 8 channels".into()));
        }
        Ok(FrameDecoder {
            params: info.params(),
            info,
            bufs: FrameBuffers::default(),
        })
    }

    /// From a container's codec configuration: metadata blocks, STREAMINFO first, after an
    /// optional "fLaC" marker (Matroska's CodecPrivate has it, MP4's `dfLa` box does not).
    pub fn from_metadata(config: &[u8]) -> Result<Self> {
        let mut b = config.strip_prefix(b"fLaC").unwrap_or(config);
        while b.len() >= 4 {
            let kind = b[0] & 0x7F;
            let len = u32::from_be_bytes([0, b[1], b[2], b[3]]) as usize;
            let body = b
                .get(4..4 + len)
                .ok_or_else(|| Error::Decode("FLAC: metadata block runs past its end".into()))?;
            if kind == 0 {
                let si: &[u8; 34] = body
                    .get(..34)
                    .and_then(|s| s.try_into().ok())
                    .ok_or_else(|| Error::Decode("FLAC: STREAMINFO too short".into()))?;
                return Self::new(StreamInfo::parse(si)?);
            }
            if b[0] & 0x80 != 0 {
                break;
            }
            b = &b[4 + len..];
        }
        Err(Error::Decode("FLAC: no STREAMINFO".into()))
    }

    pub fn info(&self) -> &StreamInfo {
        &self.info
    }

    /// Decodes the frame at the start of `frame` (both CRCs checked) and replaces `out` with
    /// its samples, interleaved, as exact integers.
    pub fn decode(&mut self, frame: &[u8], out: &mut Vec<i32>) -> Result<DecodedFrame> {
        out.clear();
        let (h, len) = match decode_frame(frame, &self.params, &mut self.bufs) {
            Ok(r) => r,
            Err(FrameError::NeedMore) => {
                return Err(Error::Decode("FLAC: frame cut short".into()));
            }
            Err(FrameError::Invalid(m)) => return Err(Error::Decode(format!("FLAC: {m}"))),
        };
        if h.channels != self.info.channels {
            return Err(Error::Decode(
                "FLAC: frame has another channel count than STREAMINFO".into(),
            ));
        }
        frame::interleave(&self.bufs, h.channels as usize, h.block_size as usize, out);
        Ok(DecodedFrame {
            first_sample: self.info.first_sample(&h),
            frames: h.block_size as usize,
            len,
        })
    }
}

/// `lj_core::Decoder` for native FLAC.
pub struct FlacDecoder<R> {
    reader: FlacReader<R>,
    ints: Vec<i32>,
    scale: f32,
}

impl<R: Read + Seek> FlacDecoder<R> {
    pub fn new(reader: FlacReader<R>) -> Self {
        let scale = 1.0 / (1u64 << (reader.info.bits_per_sample - 1)) as f32;
        FlacDecoder {
            reader,
            ints: Vec::new(),
            scale,
        }
    }

    pub fn reader(&self) -> &FlacReader<R> {
        &self.reader
    }
}

impl<R: Read + Seek + Send> Decoder for FlacDecoder<R> {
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
        out.clear();
        out.extend(self.ints.iter().map(|&s| s as f32 * self.scale));
        Ok(n)
    }

    fn seek(&mut self, ms: u64) -> Result<u64> {
        let rate = self.reader.info.sample_rate;
        let s = self.reader.seek_sample(ms_to_frame(ms, rate))?;
        Ok(landed_ms(s, rate))
    }
}

/// Opens a native FLAC file as a `Decoder`.
pub fn open(path: &Path) -> Result<FlacDecoder<File>> {
    // Playback does not check the MD5; the reader API does by default.
    let mut reader = FlacReader::open(path)?;
    reader.disable_md5();
    Ok(FlacDecoder::new(reader))
}
