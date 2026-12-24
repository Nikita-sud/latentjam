// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! An ALAC track read from its container: packets in order, gapless trimming, exact seeking,
//! channels in the conventional order.

use std::io::{Read, Seek};

use lj_core::{ChannelLayout, Decoder, Error, PcmFormat, Result};
use lj_mp4::Mp4Demuxer;

use crate::caf::CafDemuxer;
use crate::config::AlacConfig;
use crate::frame::{Features, FrameDecoder};

/// A block of output: interleaved frames starting at an exact sample position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frames {
    /// Position of the first frame, counted from the first sample that is played (after the
    /// gapless start trim).
    pub start: u64,
    pub frames: usize,
}

/// Where packets come from.
pub(crate) enum Container<R> {
    Mp4(Mp4Demuxer<R>),
    Caf(CafDemuxer<R>),
}

impl<R: Read + Seek> Container<R> {
    fn packet_count(&self) -> usize {
        match self {
            Container::Mp4(d) => d.packet_count(),
            Container::Caf(d) => d.packet_count(),
        }
    }

    /// Start time and duration of packet `i` in the container's time units.
    fn time(&self, i: usize) -> (u64, u64) {
        match self {
            Container::Mp4(d) => d.packet(i).map_or((0, 0), |p| (p.time, p.duration as u64)),
            Container::Caf(d) => d.time(i),
        }
    }

    fn total_time(&self) -> u64 {
        match self {
            Container::Mp4(d) => d.total_duration(),
            Container::Caf(d) => d.total_time(),
        }
    }

    fn in_file(&self, i: usize) -> bool {
        match self {
            Container::Mp4(d) => d.packet_in_file(i),
            Container::Caf(d) => d.packet_in_file(i),
        }
    }

    fn packet_at(&self, t: u64) -> Option<usize> {
        match self {
            Container::Mp4(d) => d.packet_at(t),
            Container::Caf(d) => d.packet_at(t),
        }
    }

    fn read_packet(&mut self, i: usize, buf: &mut Vec<u8>) -> Result<()> {
        match self {
            Container::Mp4(d) => d.read_packet(i, buf).map(|_| ()),
            Container::Caf(d) => d.read_packet(i, buf),
        }
    }
}

/// Reads an ALAC track packet by packet.
pub struct AlacReader<R> {
    src: Container<R>,
    dec: FrameDecoder,
    /// `order[o]`: bitstream channel of output channel `o`.
    order: Vec<usize>,
    rate: u32,
    channels: usize,
    /// Container time units per second.
    timescale: u32,
    /// Leading packets that lie wholly in the file.
    usable: usize,
    /// Samples dropped at the start (gapless), in samples.
    start_trim: u64,
    /// Frames played (after both trims and any truncation).
    total: u64,
    next: usize,
    /// Raw sample position below which decoded samples are dropped (after a seek).
    skip_to: u64,
    /// A packet with sound in it has been read: the stream is one this decoder reads.
    proven: bool,
    buf: Vec<u8>,
    raw: Vec<i32>,
    trims: (u64, u64),
}

impl<R: Read + Seek> AlacReader<R> {
    /// `timescale`: container time units per second; `None` when packet times count samples.
    pub(crate) fn from_container(
        src: Container<R>,
        cookie: &[u8],
        timescale: Option<u32>,
        trims: (u64, u64),
    ) -> Result<Self> {
        let cfg = AlacConfig::parse(cookie)?;
        if cfg.sample_rate == 0 {
            return Err(Error::Unsupported("lj-codec-alac: sample rate 0".into()));
        }
        let timescale = timescale.unwrap_or(cfg.sample_rate);
        if timescale == 0 {
            return Err(Error::Decode("lj-codec-alac: timescale 0".into()));
        }
        let count = src.packet_count();
        let usable = (0..count).take_while(|&i| src.in_file(i)).count();
        let mut r = AlacReader {
            dec: FrameDecoder::new(cfg),
            order: cfg.output_order(),
            rate: cfg.sample_rate,
            channels: cfg.num_channels as usize,
            timescale,
            usable,
            start_trim: 0,
            total: 0,
            next: 0,
            skip_to: 0,
            proven: false,
            buf: Vec::new(),
            raw: Vec::new(),
            trims,
            src,
        };
        let full = r.to_samples(r.src.total_time());
        let start = r.to_samples(trims.0).min(full);
        let end = r.to_samples(trims.1);
        let mut stop = full.saturating_sub(end).max(start);
        if usable < count {
            stop = stop.min(r.to_samples(r.src.time(usable).0)).max(start);
        }
        // The last packet usually holds fewer samples than its container duration says (CAF
        // from ffmpeg counts it as full); its own partial-frame header is the authority.
        if usable > 0 {
            let last = usable - 1;
            let mut tmp = Vec::new();
            if let Ok(n) = r.decode_packet_raw(last, &mut tmp) {
                let end = r.to_samples(r.src.time(last).0).saturating_add(n as u64);
                stop = stop.min(end).max(start);
            }
        }
        r.start_trim = start;
        r.total = stop - start;
        Ok(r)
    }

    /// Opens an MP4/M4A/MOV whose audio track is ALAC.
    pub fn new_mp4(d: Mp4Demuxer<R>) -> Result<Self> {
        let t = d.track();
        let Some(cookie) = t.entry.alac_cookie() else {
            return Err(Error::Unsupported(crate::NOT_OUR_FORMAT.into()));
        };
        let cookie = cookie.to_vec();
        let ts = t.timescale;
        let trims = t.gapless.map_or((0, 0), |g| (g.start_trim, g.end_trim));
        Self::from_container(Container::Mp4(d), &cookie, Some(ts), trims)
    }

    /// Opens a CAF file holding ALAC.
    pub fn new_caf(d: CafDemuxer<R>) -> Result<Self> {
        let cookie = d.cookie.clone();
        let trims = d.trims();
        Self::from_container(Container::Caf(d), &cookie, None, trims)
    }

    fn to_samples(&self, t: u64) -> u64 {
        if self.timescale == self.rate {
            t
        } else {
            u64::try_from(t as u128 * self.rate as u128 / self.timescale as u128)
                .unwrap_or(u64::MAX)
        }
    }

    fn to_time(&self, s: u64) -> u64 {
        if self.timescale == self.rate {
            s
        } else {
            u64::try_from(s as u128 * self.timescale as u128 / self.rate as u128)
                .unwrap_or(u64::MAX)
        }
    }

    pub fn config(&self) -> &AlacConfig {
        self.dec.config()
    }

    pub fn sample_rate(&self) -> u32 {
        self.rate
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn bit_depth(&self) -> u32 {
        self.dec.config().bit_depth as u32
    }

    /// Frames this reader plays from start to end.
    pub fn total_frames(&self) -> u64 {
        self.total
    }

    /// Start and end trims as the container gave them (container time units).
    pub fn gapless_trims(&self) -> (u64, u64) {
        self.trims
    }

    /// Features of the last decoded packet.
    pub fn last_features(&self) -> Features {
        self.dec.features()
    }

    /// Packets in the container (also those a cut-off file lost).
    pub fn packet_count(&self) -> usize {
        self.src.packet_count()
    }

    /// Decodes packet `i` alone: exact integers, interleaved in bitstream channel order, no
    /// trimming. Leaves the read position alone.
    pub fn decode_packet_raw(&mut self, i: usize, out: &mut Vec<i32>) -> Result<usize> {
        self.src.read_packet(i, &mut self.buf)?;
        self.dec
            .decode(&self.buf, out)
            .map_err(|e| Error::Decode(format!("lj-codec-alac: packet {i}: {e}")))
    }

    /// The frames of packet `i`, which starts at sample `s` and cannot be decoded: as long as the
    /// container says, all silent, so that what follows stays in its place.
    ///
    /// The error itself when it is the first packet, or when that one cannot be read either:
    /// nothing shows then that this is a stream to be read at all.
    fn silence(&mut self, i: usize, s: u64, error: Error) -> Result<usize> {
        if i == 0 || !self.first_packet_reads() {
            return Err(error);
        }
        let (t, duration) = self.src.time(i);
        let long = self
            .to_samples(t.saturating_add(duration))
            .saturating_sub(s);
        let n = long.min(u64::from(self.dec.config().frame_length)) as usize;
        self.raw.clear();
        self.raw.resize(n * self.channels, 0);
        Ok(n)
    }

    fn first_packet_reads(&mut self) -> bool {
        if !self.proven {
            let mut raw = Vec::new();
            self.proven = self.decode_packet_raw(0, &mut raw).is_ok() && self.dec.found_sound();
        }
        self.proven
    }

    /// The next block as exact integers (sign-extended from the stream's bit depth), interleaved
    /// in the output channel order. `Ok(None)` at the end. A damaged packet behind a good one is
    /// silence.
    pub fn read_i32(&mut self, out: &mut Vec<i32>) -> Result<Option<Frames>> {
        let end = self.start_trim + self.total;
        let ch = self.channels;
        loop {
            if self.next >= self.usable {
                return Ok(None);
            }
            let i = self.next;
            let (t, _) = self.src.time(i);
            let s = self.to_samples(t);
            if s >= end {
                self.next = self.usable;
                return Ok(None);
            }
            self.src.read_packet(i, &mut self.buf)?;
            self.next += 1;
            let n = match self.dec.decode(&self.buf, &mut self.raw) {
                Ok(n) => {
                    self.proven |= self.dec.found_sound();
                    n
                }
                Err(e) => {
                    let error = Error::Decode(format!("lj-codec-alac: packet {i}: {e}"));
                    self.silence(i, s, error)?
                }
            };
            let lo = s.max(self.start_trim).max(self.skip_to);
            let hi = (s + n as u64).min(end);
            if lo >= hi {
                continue;
            }
            let a = (lo - s) as usize;
            let b = (hi - s) as usize;
            out.clear();
            out.reserve((b - a) * ch);
            for f in a..b {
                let frame = &self.raw[f * ch..(f + 1) * ch];
                out.extend(self.order.iter().map(|&c| frame[c]));
            }
            return Ok(Some(Frames {
                start: lo - self.start_trim,
                frames: b - a,
            }));
        }
    }

    /// Moves so that the next block starts exactly at frame `frame` (clamped to the end).
    /// Returns where it landed.
    pub fn seek_frame(&mut self, frame: u64) -> Result<u64> {
        let target = frame.min(self.total);
        let raw = target + self.start_trim;
        self.skip_to = raw;
        if target >= self.total {
            self.next = self.usable;
            return Ok(self.total);
        }
        match self.src.packet_at(self.to_time(raw)) {
            Some(i) => {
                // A timescale other than the sample rate can round the packet's start past
                // `raw`; step back until it starts at or before it.
                let mut i = i;
                while i > 0 && self.to_samples(self.src.time(i).0) > raw {
                    i -= 1;
                }
                self.next = i;
            }
            None => self.next = self.usable,
        }
        Ok(target)
    }
}

fn ms_to_frames(ms: u64, rate: u32) -> u64 {
    u64::try_from(ms as u128 * rate as u128 / 1000).unwrap_or(u64::MAX)
}

fn frames_to_ms(f: u64, rate: u32) -> u64 {
    if rate == 0 {
        return 0;
    }
    u64::try_from((f as u128 * 1000 + rate as u128 / 2) / rate as u128).unwrap_or(u64::MAX)
}

/// `lj_core::Decoder` over [`AlacReader`]: `f32` = integer / 2^(bits-1).
pub struct AlacDecoder<R> {
    reader: AlacReader<R>,
    ints: Vec<i32>,
    scale: f32,
}

impl<R: Read + Seek> AlacDecoder<R> {
    pub fn new(reader: AlacReader<R>) -> Self {
        let scale = 1.0 / (1u64 << (reader.bit_depth() - 1)) as f32;
        AlacDecoder {
            reader,
            ints: Vec::new(),
            scale,
        }
    }

    pub fn reader(&self) -> &AlacReader<R> {
        &self.reader
    }

    pub fn reader_mut(&mut self) -> &mut AlacReader<R> {
        &mut self.reader
    }
}

impl<R: Read + Seek + Send> Decoder for AlacDecoder<R> {
    fn format(&self) -> PcmFormat {
        PcmFormat {
            sample_rate: self.reader.sample_rate(),
            channels: self.reader.channels() as u16,
        }
    }

    fn channel_layout(&self) -> ChannelLayout {
        self.reader.config().channel_layout()
    }

    /// Exact: the frames that will be played, at the stream's sample rate.
    fn duration_ms(&self) -> Option<u64> {
        Some(frames_to_ms(
            self.reader.total_frames(),
            self.reader.sample_rate(),
        ))
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Result<usize> {
        match self.reader.read_i32(&mut self.ints)? {
            Some(f) => {
                let s = self.scale;
                out.clear();
                out.extend(self.ints.iter().map(|&v| v as f32 * s));
                Ok(f.frames)
            }
            None => {
                out.clear();
                Ok(0)
            }
        }
    }

    fn seek(&mut self, ms: u64) -> Result<u64> {
        let rate = self.reader.sample_rate();
        let f = self.reader.seek_frame(ms_to_frames(ms, rate))?;
        Ok(frames_to_ms(f, rate))
    }
}
