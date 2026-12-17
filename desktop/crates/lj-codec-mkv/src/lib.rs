// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Matroska and WebM audio (`.mka`, `.mkv`, `.webm`): the [`lj_mkv`] demuxer's blocks fed to
//! the app's own decoders: Opus, Vorbis, FLAC, AAC (with the legacy `A_AAC/MPEG2|4/...`
//! CodecIDs), MPEG Layer I/II/III, ALAC and integer and float PCM.
//!
//! Positions. Block timestamps are rounded to the file's TimestampScale (usually 1 ms), so a
//! block's sample position is the timestamp in samples snapped to the codec's packet grid
//! (2.5 ms for Opus, the frame for AAC, MPEG and ALAC, the short block's hop for Vorbis, the
//! first block's length for PCM); FLAC frames carry their own sample numbers. From the start
//! the output is counted sample by sample, so a whole-file decode is exact. CodecDelay (or the
//! OpusHead pre-skip when a file has no CodecDelay) is dropped from the start; DiscardPadding
//! trims a block's end (positive) or start (negative). Duration is the Segment's Duration
//! less CodecDelay (writers include the delay in it).
//!
//! Seeking. [`MkvDecoder::seek`] starts decoding before the target by the codec's pre-roll
//! (SeekPreRoll, 80 ms at least for Opus) plus warm-up packets (Vorbis 1, AAC 2 or 8 with SBR,
//! MPEG 10, as the crates' own readers do), drops everything before the target, and reports
//! where the output really starts. Where the snapping grid is coarser than the TimestampScale
//! (every codec here at 1 ms, except Vorbis with 128-sample short blocks at high rates) the
//! landing is sample-exact.
#![forbid(unsafe_code)]

mod codecs;
#[cfg(test)]
mod tests;

use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use lj_core::{ChannelLayout, Decoder, DecoderFactory, Error, PcmFormat, Result};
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
    /// Output before this position is dropped (the delay, a seek's pre-roll).
    discard_before: i64,
    warmup_left: usize,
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
        let delay = if track.codec_delay_ns > 0 {
            ns_to_samples(track.codec_delay_ns, rate)
        } else {
            codecs::opus_pre_skip(&track) as i64
        };
        let mut preroll_ns = track.seek_preroll_ns;
        if track.codec_id == "A_OPUS" {
            // RFC 7845: at least 80 ms of pre-roll for Opus.
            preroll_ns = preroll_ns.max(80_000_000);
        }
        let info = demux.info();
        let duration_ms = info
            .duration_ns()
            .map(|d| d.saturating_sub(track.codec_delay_ns) / 1_000_000);
        Ok(MkvDecoder {
            tick_ns: info.timestamp_scale.max(1),
            demux,
            rate,
            channels,
            origin: origin.unwrap_or(0),
            grid,
            delay,
            preroll: ns_to_samples(preroll_ns, rate),
            pos: None,
            discard_before: 0,
            warmup_left: 0,
            block: None,
            next_frame: 0,
            pkt: Vec::new(),
            pending: Vec::new(),
            pending_pos: 0,
            duration_ms,
            codec,
        })
    }

    pub fn demuxer(&self) -> &MkvDemuxer<R> {
        &self.demux
    }

    /// Damaged stretches the demuxer skipped.
    pub fn damaged(&self) -> u64 {
        self.demux.damaged()
    }

    /// The played-timeline position of a block's first sample.
    fn block_pos(&self, ts: i64) -> i64 {
        let ns = (ts as i128 - self.origin as i128) * self.tick_ns as i128;
        let s = ns * self.rate as i128;
        let mut s = (s + s.signum() * 500_000_000) / 1_000_000_000;
        if self.grid > 1 {
            let g = self.grid as i128;
            s = (s + s.signum() * g / 2) / g * g;
        }
        s.clamp(i64::MIN as i128 / 2, i64::MAX as i128 / 2) as i64 - self.delay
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
                    }
                    Ok(None) => return Ok(false),
                    Err(MkvError::Io(e)) => return Err(Error::Io(e)),
                    // Damage the demuxer could not step over ends the stream.
                    Err(_) => return Ok(false),
                }
            }
            let Some(b) = self.block else {
                return Ok(false);
            };
            let i = self.next_frame;
            self.next_frame += 1;
            let n = self.codec.decode(self.demux.frame(i), &mut self.pkt);
            if self.pkt.len() < n * ch {
                self.pkt.resize(n * ch, 0.0);
            }
            if let Some(p) = self.codec.exact_position() {
                self.pos = Some(p as i64 - self.delay);
                self.warmup_left = 0;
            } else if self.pos.is_none() {
                if self.warmup_left > 0 {
                    self.warmup_left -= 1;
                    continue;
                }
                if i != 0 {
                    continue;
                }
                self.pos = Some(self.block_pos(b.timestamp));
            }
            let mut a = 0;
            let mut e = n;
            if i == 0 && b.discard_padding_ns < 0 {
                a = (ns_to_samples(b.discard_padding_ns.unsigned_abs(), self.rate) as usize).min(n);
            }
            if i + 1 == b.frames && b.discard_padding_ns > 0 {
                let trim = ns_to_samples(b.discard_padding_ns as u64, self.rate) as usize;
                e = n - trim.min(n - a);
            }
            let pos = self.pos.unwrap_or(0);
            let kept = (e - a) as i64;
            let lo = (self.discard_before - pos).clamp(0, kept);
            if lo < kept {
                if self.pending.is_empty() {
                    self.pending_pos = pos + lo;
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
        self.pending.clear();
        self.block = None;
        self.next_frame = 0;
        self.pos = None;
        self.discard_before = target;
        let margin =
            self.preroll + (self.codec.warmup() as i64 + 1) * self.codec.max_packet() as i64;
        let from = target + self.delay - margin;
        let from_start = if from <= 0 {
            self.demux.rewind();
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
        if self.decode_next()? {
            Ok(self.pending_pos.max(0) as u64)
        } else {
            // Past the end: the end.
            Ok(self.pos.map_or(target, |p| p.clamp(0, target)) as u64)
        }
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

    fn seek(&mut self, ms: u64) -> Result<u64> {
        let target = (ms as u128 * self.rate as u128 / 1000).min(u64::MAX as u128) as u64;
        let landed = self.seek_sample(target)?;
        Ok((landed as u128 * 1000 / self.rate as u128) as u64)
    }
}
