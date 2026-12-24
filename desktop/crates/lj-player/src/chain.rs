// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Decoded tracks converted to the output's format, with joins that stay continuous through the
//! resampler.
//!
//! A resampler is a filter: each output sample is made from input samples on both sides of it.
//! Converting every track on its own pads each one with silence at both ends, so a waveform that
//! runs on from one file into the next (an album recorded without gaps) loses the filter's tail on
//! one side of the seam and gets the other track's silence on the other: a click. Here tracks that
//! follow each other sample after sample, with the same source format, go through one resampler
//! as one stream, and its output is cut where the input changed track: output frame `k` belongs to
//! the track the input was in at `k * from / to`. Played back to back the result is exactly what
//! converting the joined files as one would give.
//!
//! A [`Chain`] holds the resampler and the tracks queued into it ([`Segment`]s); each track's
//! [`SegmentReader`] is the producer a session's decoder pump drains. The decoders are read on the
//! pump's thread (the player's), never on the audio thread.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use lj_audio::convert::{Remix, Resampler};
use lj_core::{ChannelLayout, Decoder, Error, PcmFormat, Result};
use lj_playback::source::{PcmProducer, Pull};

/// Frames handed over per pull, at most.
const PULL_FRAMES: usize = 4096;

/// One resampler and the tracks joined through it.
#[derive(Clone)]
pub struct Chain {
    state: Arc<Mutex<ChainState>>,
}

/// A weak handle: the chain lives as long as one of its readers does.
#[derive(Clone)]
pub struct WeakChain {
    state: Weak<Mutex<ChainState>>,
}

struct ChainState {
    src: PcmFormat,
    /// Where the source's channels play; the conversion to the device's channels follows it.
    layout: ChannelLayout,
    remix: Remix,
    dst: PcmFormat,
    resampler: Option<Resampler>,
    segments: VecDeque<Segment>,
    next_id: u64,
    /// Input frames fed through the resampler since its last reset.
    in_total: u64,
    /// Output frames handed out to segments (or dropped) since the last reset.
    out_total: u64,
    /// The resampler was emptied at the end of the last track: nothing more can join.
    flushed: bool,
    block: Vec<f32>,
    remixed: Vec<f32>,
    resampled: Vec<f32>,
}

struct Segment {
    id: u64,
    decoder: Option<Box<dyn Decoder>>,
    /// Input frames of this track fed so far.
    fed: u64,
    input_done: bool,
    /// Output frame (counted like `out_total`) where this track's output ends, once known.
    out_end: Option<u64>,
    /// Ends now whatever the counts say (its tail was given up when the chain was reset).
    cut: bool,
    buffer: VecDeque<f32>,
    /// Its reader still exists; output for a dropped one is thrown away.
    alive: bool,
    error: Option<Error>,
}

impl Segment {
    fn complete(&self, out_total: u64) -> bool {
        self.cut || (self.input_done && self.out_end.is_some_and(|end| out_total >= end))
    }
}

fn lock(state: &Mutex<ChainState>) -> MutexGuard<'_, ChainState> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Chain {
    /// A chain converting `src` (in the conventional layout for its channel count) into `dst`.
    /// Fails when no resampler can be built for the pair.
    pub fn new(src: PcmFormat, dst: PcmFormat) -> Result<Chain> {
        Self::with_layout(src, ChannelLayout::default_for(src.channels), dst)
    }

    /// A chain converting `src`, whose channels play from `layout` (the decoder's
    /// [`Decoder::channel_layout`]), into `dst`: the one downmix of `lj_audio::downmix` when the
    /// device has other channels.
    pub fn with_layout(src: PcmFormat, layout: ChannelLayout, dst: PcmFormat) -> Result<Chain> {
        let resampler = if src.sample_rate == dst.sample_rate {
            None
        } else {
            Some(
                Resampler::new(
                    src.sample_rate,
                    dst.sample_rate,
                    usize::from(dst.channels.max(1)),
                )
                .ok_or_else(|| {
                    Error::Unsupported(format!(
                        "cannot resample {} Hz to {} Hz",
                        src.sample_rate, dst.sample_rate
                    ))
                })?,
            )
        };
        Ok(Chain {
            state: Arc::new(Mutex::new(ChainState {
                src,
                layout,
                remix: Remix::new(&layout, usize::from(dst.channels.max(1))),
                dst,
                resampler,
                segments: VecDeque::new(),
                next_id: 1,
                in_total: 0,
                out_total: 0,
                flushed: false,
                block: Vec::new(),
                remixed: Vec::new(),
                resampled: Vec::new(),
            })),
        })
    }

    pub fn downgrade(&self) -> WeakChain {
        WeakChain {
            state: Arc::downgrade(&self.state),
        }
    }

    /// Queues `decoder` as the next track of the chain and returns its reader.
    pub fn attach(&self, decoder: Box<dyn Decoder>) -> SegmentReader {
        let mut s = lock(&self.state);
        let id = s.next_id;
        s.next_id += 1;
        s.segments.push_back(Segment {
            id,
            decoder: Some(decoder),
            fed: 0,
            input_done: false,
            out_end: None,
            cut: false,
            buffer: VecDeque::new(),
            alive: true,
            error: None,
        });
        SegmentReader {
            state: self.state.clone(),
            id,
            dst: s.dst,
        }
    }

    /// What a track has to be like to join this chain: its format and its channels' places.
    pub fn takes(&self) -> (PcmFormat, ChannelLayout) {
        let s = lock(&self.state);
        (s.src, s.layout)
    }

    /// Whether a track of `src` with `layout` can join this chain right after its segment
    /// `after`: the chain still takes input, `after` is its last track, and the formats and
    /// channel layouts match.
    pub fn can_join(&self, after: u64, src: PcmFormat, layout: ChannelLayout) -> bool {
        let s = lock(&self.state);
        !s.flushed
            && s.src == src
            && s.layout == layout
            && s.segments.back().is_some_and(|last| last.id == after)
    }
}

impl WeakChain {
    pub fn upgrade(&self) -> Option<Chain> {
        self.state.upgrade().map(|state| Chain { state })
    }
}

impl ChainState {
    fn ratio_out(&self, frames_in: u64) -> u64 {
        match &self.resampler {
            None => frames_in,
            Some(_) => (frames_in * u64::from(self.dst.sample_rate))
                .div_ceil(u64::from(self.src.sample_rate.max(1))),
        }
    }

    /// The segment whose decoder feeds the resampler now: the first one with input left.
    fn feeding(&self) -> Option<usize> {
        self.segments.iter().position(|s| !s.input_done)
    }

    /// Reads one block from the feeding track (or, when every track's input is in, empties the
    /// resampler) and hands the output to the segments it belongs to.
    fn advance(&mut self) {
        let Some(at) = self.feeding() else {
            self.flush();
            return;
        };
        let src_channels = usize::from(self.src.channels.max(1));
        let mut block = std::mem::take(&mut self.block);
        let read = match self.segments[at].decoder.as_mut() {
            Some(decoder) => decoder.read(&mut block),
            None => Ok(0),
        };
        match read {
            Ok(frames) if frames > 0 => {
                let samples = &block[..(frames * src_channels).min(block.len())];
                self.segments[at].fed += frames as u64;
                self.in_total += frames as u64;
                self.remixed.clear();
                self.remix.process(samples, &mut self.remixed);
                let remixed = std::mem::take(&mut self.remixed);
                match self.resampler.as_mut() {
                    Some(r) => {
                        let mut out = std::mem::take(&mut self.resampled);
                        out.clear();
                        r.process(&remixed, &mut out);
                        self.distribute(&out);
                        self.resampled = out;
                    }
                    None => self.distribute(&remixed),
                }
                self.remixed = remixed;
            }
            other => {
                // The track's input is over: at its end, or where its file broke.
                let segment = &mut self.segments[at];
                if let Err(e) = other {
                    segment.error = Some(e);
                }
                segment.decoder = None;
                segment.input_done = true;
                let end = self.ratio_out(self.in_total);
                self.segments[at].out_end = Some(end);
                if self.feeding().is_none() {
                    // No track follows (yet): what the resampler holds is this track's tail.
                    self.flush();
                }
            }
        }
        self.block = block;
    }

    /// Ends the input: the resampler's tail goes out padded with silence.
    fn flush(&mut self) {
        if self.flushed {
            return;
        }
        self.flushed = true;
        if let Some(r) = self.resampler.as_mut() {
            let mut out = std::mem::take(&mut self.resampled);
            out.clear();
            r.finish(&mut out);
            self.distribute(&out);
            self.resampled = out;
        }
        // Whatever the counts say, nothing more will come.
        let out_total = self.out_total;
        for segment in self.segments.iter_mut() {
            if segment.input_done && !segment.complete(out_total) {
                segment.out_end = Some(out_total);
            }
        }
    }

    /// Gives `samples` (interleaved, output format) to the segments in order, each up to its end.
    fn distribute(&mut self, samples: &[f32]) {
        let channels = usize::from(self.dst.channels.max(1));
        let mut rest = samples;
        let mut index = 0;
        while !rest.is_empty() {
            let out_total = self.out_total;
            let Some(segment) = self.segments.get_mut(index) else {
                // Past every track: the end of a flush, beyond the last one.
                self.out_total += (rest.len() / channels) as u64;
                return;
            };
            if segment.complete(out_total) {
                index += 1;
                continue;
            }
            let room = match segment.out_end {
                Some(end) => end.saturating_sub(out_total) as usize,
                None => usize::MAX,
            };
            let frames = (rest.len() / channels).min(room);
            if segment.alive {
                segment
                    .buffer
                    .extend(rest[..frames * channels].iter().copied());
            }
            self.out_total += frames as u64;
            rest = &rest[frames * channels..];
        }
    }

    fn position(&self, id: u64) -> Option<usize> {
        self.segments.iter().position(|s| s.id == id)
    }

    /// Drops the segments at the front that are over and read out.
    fn prune(&mut self) {
        let out_total = self.out_total;
        while self
            .segments
            .front()
            .is_some_and(|s| s.complete(out_total) && (s.buffer.is_empty() || !s.alive))
        {
            self.segments.pop_front();
        }
    }

    /// The reader of segment `id` is gone.
    fn release(&mut self, id: u64) {
        let Some(at) = self.position(id) else {
            return;
        };
        let segment = &mut self.segments[at];
        segment.alive = false;
        segment.buffer.clear();
        if segment.input_done {
            // Its output still passes through the resampler in order; it is thrown away.
            self.prune();
            return;
        }
        let fed = segment.fed;
        if fed > 0 && at + 1 == self.segments.len() {
            // Partly fed and last: its input stops here and the resampler is emptied, so the
            // tracks before it keep their whole tail; nothing joins this chain any more.
            let segment = &mut self.segments[at];
            segment.decoder = None;
            segment.input_done = true;
            let end = self.ratio_out(self.in_total);
            self.segments[at].out_end = Some(end);
            self.flush();
            self.prune();
            return;
        }
        self.segments.remove(at);
        if fed > 0 {
            // Partly fed with tracks after it: its input is inside the resampler and would sound
            // under the next track. Start the resampler afresh; the tracks before it end where
            // they are.
            if let Some(r) = self.resampler.as_mut() {
                r.reset();
            }
            let out_total = self.out_total;
            for (i, segment) in self.segments.iter_mut().enumerate() {
                if i < at && !segment.complete(out_total) {
                    segment.cut = true;
                }
            }
            self.in_total = 0;
            self.out_total = 0;
        }
        self.prune();
    }
}

/// One track's output from a [`Chain`].
pub struct SegmentReader {
    state: Arc<Mutex<ChainState>>,
    id: u64,
    dst: PcmFormat,
}

impl SegmentReader {
    /// The chain this track is in, and its name there (for joining the next track).
    pub fn chain(&self) -> (Chain, u64) {
        (
            Chain {
                state: self.state.clone(),
            },
            self.id,
        )
    }
}

impl PcmProducer for SegmentReader {
    fn format(&self) -> PcmFormat {
        self.dst
    }

    fn pull(&mut self, out: &mut Vec<f32>) -> Result<Pull> {
        out.clear();
        let mut s = lock(&self.state);
        let channels = usize::from(s.dst.channels.max(1));
        loop {
            let Some(at) = s.position(self.id) else {
                return Ok(Pull::End);
            };
            let out_total = s.out_total;
            let segment = &mut s.segments[at];
            if !segment.buffer.is_empty() {
                let frames = (segment.buffer.len() / channels).min(PULL_FRAMES);
                out.extend(segment.buffer.drain(..frames * channels));
                return Ok(Pull::Frames(frames));
            }
            if segment.complete(out_total) {
                let error = segment.error.take();
                s.segments.remove(at);
                s.prune();
                return match error {
                    Some(e) => Err(e),
                    None => Ok(Pull::End),
                };
            }
            // More output for this track needs more input. An earlier track is still being read:
            // this one's turn comes after it.
            if s.feeding().is_some_and(|feeding| feeding < at) {
                return Ok(Pull::Pending);
            }
            let flushed = s.flushed;
            if flushed && s.feeding().is_none() {
                // Nothing more can come (defensive: a flush completes every track).
                s.segments[at].cut = true;
                continue;
            }
            s.advance();
        }
    }
}

impl Drop for SegmentReader {
    fn drop(&mut self) {
        lock(&self.state).release(self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mono or stereo sine in blocks of 333 frames, `frames` long.
    struct Sine {
        format: PcmFormat,
        start: u64,
        frames: u64,
        at: u64,
        fail_at: Option<u64>,
    }

    fn wave(frame: u64, channel: usize) -> f32 {
        let t = frame as f32 / 44_100.0;
        (t * 2.0 * std::f32::consts::PI * (440.0 + 110.0 * channel as f32)).sin() * 0.5
    }

    impl Decoder for Sine {
        fn format(&self) -> PcmFormat {
            self.format
        }
        fn duration_ms(&self) -> Option<u64> {
            Some(self.frames * 1000 / u64::from(self.format.sample_rate))
        }
        fn read(&mut self, out: &mut Vec<f32>) -> Result<usize> {
            out.clear();
            if self.fail_at.is_some_and(|f| self.at >= f) {
                return Err(Error::Decode("broken frame".into()));
            }
            let n = (self.frames - self.at).min(333);
            for f in 0..n {
                for c in 0..usize::from(self.format.channels) {
                    out.push(wave(self.start + self.at + f, c));
                }
            }
            self.at += n;
            Ok(n as usize)
        }
        fn seek(&mut self, _ms: u64) -> Result<u64> {
            Err(Error::Unsupported("no".into()))
        }
    }

    const SRC: PcmFormat = PcmFormat {
        sample_rate: 44_100,
        channels: 2,
    };
    const DST: PcmFormat = PcmFormat {
        sample_rate: 48_000,
        channels: 2,
    };

    fn sine(start: u64, frames: u64) -> Box<dyn Decoder> {
        Box::new(Sine {
            format: SRC,
            start,
            frames,
            at: 0,
            fail_at: None,
        })
    }

    fn drain(reader: &mut SegmentReader) -> Vec<f32> {
        let mut all = Vec::new();
        let mut block = Vec::new();
        loop {
            match reader.pull(&mut block).unwrap() {
                Pull::Frames(_) => all.extend_from_slice(&block),
                Pull::End => return all,
                Pull::Pending => panic!("pending with nothing before it"),
            }
        }
    }

    /// Two files cut from one waveform, joined through the chain, give exactly the samples of the
    /// whole waveform converted in one piece; each track gets its own share.
    #[test]
    fn a_join_through_the_resampler_equals_the_joined_file() {
        let whole = Chain::new(SRC, DST).unwrap();
        let mut one = whole.attach(sine(0, 30_000));
        let reference = drain(&mut one);
        assert_eq!(
            reference.len() as u64,
            (30_000u64 * 48_000).div_ceil(44_100) * 2
        );

        let chain = Chain::new(SRC, DST).unwrap();
        let mut a = chain.attach(sine(0, 12_345));
        let (handle, a_id) = a.chain();
        assert!(handle.can_join(a_id, SRC, ChannelLayout::default_for(SRC.channels)));
        let mut b = chain.attach(sine(12_345, 30_000 - 12_345));
        // B waits for A.
        assert_eq!(b.pull(&mut Vec::new()).unwrap(), Pull::Pending);
        let mut joined = drain(&mut a);
        let a_frames = joined.len() / 2;
        assert_eq!(a_frames as u64, (12_345u64 * 48_000).div_ceil(44_100));
        joined.extend(drain(&mut b));
        assert_eq!(joined.len(), reference.len());
        assert_eq!(joined, reference, "the seam is the whole file's");
    }

    #[test]
    fn a_track_alone_is_as_long_as_its_input_and_starts_on_time() {
        let chain = Chain::new(SRC, DST).unwrap();
        let mut a = chain.attach(sine(0, 44_100));
        let out = drain(&mut a);
        assert_eq!(out.len(), 48_000 * 2);
        let (handle, id) = a.chain();
        assert!(
            !handle.can_join(id, SRC, ChannelLayout::default_for(SRC.channels)),
            "a flushed chain takes no more tracks"
        );
    }

    #[test]
    fn same_rate_passes_through_and_remixes() {
        let mono = PcmFormat {
            sample_rate: 44_100,
            channels: 1,
        };
        let chain = Chain::new(
            mono,
            PcmFormat {
                sample_rate: 44_100,
                channels: 2,
            },
        )
        .unwrap();
        let mut a = chain.attach(Box::new(Sine {
            format: mono,
            start: 0,
            frames: 1000,
            at: 0,
            fail_at: None,
        }));
        let out = drain(&mut a);
        assert_eq!(out.len(), 2000);
        for f in 0..1000 {
            assert_eq!(out[2 * f], wave(f as u64, 0));
            assert_eq!(out[2 * f + 1], wave(f as u64, 0));
        }
    }

    #[test]
    fn a_broken_file_ends_its_track_with_the_error_and_the_next_one_plays() {
        let chain = Chain::new(SRC, DST).unwrap();
        let mut a = chain.attach(Box::new(Sine {
            format: SRC,
            start: 0,
            frames: 20_000,
            at: 0,
            fail_at: Some(5_000),
        }));
        let mut b = chain.attach(sine(0, 4_410));
        let mut block = Vec::new();
        let mut got = 0;
        let error = loop {
            match a.pull(&mut block) {
                Ok(Pull::Frames(n)) => got += n,
                Ok(other) => panic!("{other:?}"),
                Err(e) => break e,
            }
        };
        assert!(error.to_string().contains("broken"));
        assert!(got >= 5_000, "{got}");
        let rest = drain(&mut b);
        assert!(rest.len() >= 4_800 * 2 - 2 * 2);
    }

    #[test]
    fn dropping_a_partly_read_track_starts_the_next_one_clean() {
        let chain = Chain::new(SRC, DST).unwrap();
        let mut a = chain.attach(sine(0, 20_000));
        let mut b = chain.attach(sine(0, 10_000));
        let mut block = Vec::new();
        assert!(matches!(a.pull(&mut block).unwrap(), Pull::Frames(_)));
        drop(a);
        let fresh = Chain::new(SRC, DST).unwrap();
        let mut alone = fresh.attach(sine(0, 10_000));
        assert_eq!(drain(&mut b), drain(&mut alone));
    }

    /// A six-channel decoder whose sound is all in one channel.
    struct OneChannel {
        layout: ChannelLayout,
        channel: usize,
        left: u64,
    }

    impl Decoder for OneChannel {
        fn format(&self) -> PcmFormat {
            PcmFormat {
                sample_rate: 48_000,
                channels: self.layout.channels,
            }
        }
        fn channel_layout(&self) -> ChannelLayout {
            self.layout
        }
        fn duration_ms(&self) -> Option<u64> {
            None
        }
        fn read(&mut self, out: &mut Vec<f32>) -> Result<usize> {
            out.clear();
            let n = self.left.min(100) as usize;
            for _ in 0..n {
                for c in 0..usize::from(self.layout.channels) {
                    out.push(if c == self.channel { 1.0 } else { 0.0 });
                }
            }
            self.left -= n as u64;
            Ok(n)
        }
        fn seek(&mut self, _ms: u64) -> Result<u64> {
            Ok(0)
        }
    }

    /// The chain converts channels with the decoder's layout: a 5.1 track on a stereo device is
    /// downmixed (the centre in both channels), not cut to its first two channels; a track with
    /// another layout does not join it.
    #[test]
    fn surround_is_downmixed_with_the_decoders_layout() {
        let src = PcmFormat {
            sample_rate: 48_000,
            channels: 6,
        };
        let dst = PcmFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let layout = ChannelLayout::default_for(6);
        let chain = Chain::with_layout(src, layout, dst).unwrap();
        let mut reader = chain.attach(Box::new(OneChannel {
            layout,
            channel: 2,
            left: 300,
        }));
        let out = drain(&mut reader);
        assert_eq!(out.len(), 600);
        let want = std::f32::consts::FRAC_1_SQRT_2 / (1.0 + std::f32::consts::SQRT_2);
        assert!(
            out.iter().all(|&x| (x - want).abs() < 1e-6),
            "{:?}",
            &out[..4]
        );
        let chain = Chain::with_layout(src, layout, dst).unwrap();
        let reader = chain.attach(Box::new(OneChannel {
            layout,
            channel: 0,
            left: 10,
        }));
        let mut other = layout;
        other.mask = 0x60F;
        let (handle, id) = reader.chain();
        assert!(handle.can_join(id, src, layout));
        assert!(!handle.can_join(id, src, other));
        drop(chain);
    }
}
