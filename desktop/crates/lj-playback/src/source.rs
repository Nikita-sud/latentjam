// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Where the session's samples come from.
//!
//! The audio thread only ever calls [`PcmSource::read`], which fills a slice it owns. A file is
//! decoded on another thread by a [`DecoderPump`] (an `lj_core::Decoder` may allocate while
//! decoding) into a lock-free ring that the matching [`RingSource`] reads.

use lj_core::{Decoder, PcmFormat, Result};

use crate::ring::{sample_ring, RingReader, RingWriter};

/// Interleaved `f32` samples in the session's output format, read on the audio thread.
/// `read` must not allocate, lock or block.
pub trait PcmSource: Send {
    /// Fills the start of `out` (a whole number of frames) and returns how many samples it wrote.
    /// Fewer than asked while not [`PcmSource::ended`] is an underrun, not the end.
    fn read(&mut self, out: &mut [f32]) -> usize;
    /// Every sample has been read.
    fn ended(&self) -> bool;
}

/// A synthetic source: `frames` frames of `sample(frame, channel)`. For tests and measurements.
pub struct FnSource<F: FnMut(u64, usize) -> f32 + Send> {
    channels: usize,
    frames: u64,
    position: u64,
    sample: F,
}

impl<F: FnMut(u64, usize) -> f32 + Send> FnSource<F> {
    pub fn new(channels: usize, frames: u64, sample: F) -> FnSource<F> {
        FnSource {
            channels: channels.max(1),
            frames,
            position: 0,
            sample,
        }
    }
}

impl<F: FnMut(u64, usize) -> f32 + Send> PcmSource for FnSource<F> {
    fn read(&mut self, out: &mut [f32]) -> usize {
        let wanted = (out.len() / self.channels) as u64;
        let frames = wanted.min(self.frames - self.position) as usize;
        for (index, frame) in out.chunks_exact_mut(self.channels).take(frames).enumerate() {
            let at = self.position + index as u64;
            for (channel, slot) in frame.iter_mut().enumerate() {
                *slot = (self.sample)(at, channel);
            }
        }
        self.position += frames as u64;
        frames * self.channels
    }

    fn ended(&self) -> bool {
        self.position >= self.frames
    }
}

/// The audio-thread end of a decoded file.
pub struct RingSource {
    reader: RingReader,
    channels: usize,
}

impl PcmSource for RingSource {
    fn read(&mut self, out: &mut [f32]) -> usize {
        let whole = out.len() / self.channels * self.channels;
        let ready = self.reader.available() / self.channels * self.channels;
        self.reader.pop(&mut out[..whole.min(ready)])
    }

    fn ended(&self) -> bool {
        self.reader.finished()
    }
}

/// What a [`PcmProducer`] gave on one call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pull {
    /// `out` holds this many frames.
    Frames(usize),
    /// Nothing now, more later: the producer waits on something else (the track before it in a
    /// resampling chain). Asked again at the next pump.
    Pending,
    /// Every sample has been given.
    End,
}

/// Decoded samples in the session's format, made on the control thread (it may allocate and read
/// the disk). An [`lj_core::Decoder`] whose format is the session's is one; a converter that
/// resamples a decoder is another.
pub trait PcmProducer: Send {
    /// The format of what [`pull`](Self::pull) gives.
    fn format(&self) -> PcmFormat;
    /// Replaces the content of `out` with the next block of interleaved samples.
    fn pull(&mut self, out: &mut Vec<f32>) -> Result<Pull>;
}

/// A decoder as a producer.
struct DecoderProducer(Box<dyn Decoder>);

impl PcmProducer for DecoderProducer {
    fn format(&self) -> PcmFormat {
        self.0.format()
    }

    fn pull(&mut self, out: &mut Vec<f32>) -> Result<Pull> {
        Ok(match self.0.read(out)? {
            0 => Pull::End,
            frames => Pull::Frames(frames),
        })
    }
}

/// The decoding end: owns the producer and keeps the ring full. Call [`DecoderPump::pump`] from a
/// thread that may allocate (the session's control thread does it in `poll`).
pub struct DecoderPump {
    producer: Box<dyn PcmProducer>,
    writer: RingWriter,
    block: Vec<f32>,
    offset: usize,
    done: bool,
    /// It gave audio.
    given: bool,
    /// The file was read to its end, or to where it broke.
    finished: bool,
    /// Why the track ended early, once: the session reports it.
    error: Option<lj_core::Error>,
}

impl DecoderPump {
    /// Wraps `decoder` with a ring of `ring_frames` frames. Fails when the decoder's format is not
    /// `format`: converting rate and channels is the opener's job.
    pub fn new(
        decoder: Box<dyn Decoder>,
        format: PcmFormat,
        ring_frames: usize,
    ) -> Result<(DecoderPump, RingSource)> {
        DecoderPump::with_producer(Box::new(DecoderProducer(decoder)), format, ring_frames)
    }

    /// Wraps any producer of the session's format with a ring of `ring_frames` frames.
    pub fn with_producer(
        producer: Box<dyn PcmProducer>,
        format: PcmFormat,
        ring_frames: usize,
    ) -> Result<(DecoderPump, RingSource)> {
        if producer.format() != format {
            return Err(lj_core::Error::Unsupported(format!(
                "decoder gives {:?}, the session plays {:?}",
                producer.format(),
                format
            )));
        }
        let channels = format.channels.max(1) as usize;
        let (writer, reader) = sample_ring(ring_frames.max(1) * channels);
        Ok((
            DecoderPump {
                producer,
                writer,
                block: Vec::new(),
                offset: 0,
                done: false,
                given: false,
                finished: false,
                error: None,
            },
            RingSource { reader, channels },
        ))
    }

    /// Decodes until the ring is full or the file ends. Returns false once there is nothing left
    /// to do (end of file, an error, or the reader was dropped). A decode error ends the track
    /// where it broke, as the phone's player skips a corrupt tail; [`take_error`](Self::take_error)
    /// then says why.
    pub fn pump(&mut self) -> bool {
        if self.done {
            return false;
        }
        if self.writer.abandoned() {
            self.done = true;
            return false;
        }
        loop {
            if self.offset < self.block.len() {
                let pushed = self.writer.push(&self.block[self.offset..]);
                self.offset += pushed;
                if self.offset < self.block.len() {
                    return true;
                }
            }
            match self.producer.pull(&mut self.block) {
                Ok(Pull::Frames(frames)) => {
                    self.given |= frames > 0;
                    self.offset = 0;
                }
                Ok(Pull::Pending) => {
                    self.block.clear();
                    self.offset = 0;
                    return true;
                }
                Ok(Pull::End) => {
                    self.finish();
                    return false;
                }
                Err(error) => {
                    self.error = Some(error);
                    self.finish();
                    return false;
                }
            }
        }
    }

    fn finish(&mut self) {
        self.block.clear();
        self.offset = 0;
        self.writer.close();
        self.done = true;
        self.finished = true;
    }

    /// Whether the file is fully decoded (or the pump stopped).
    pub fn done(&self) -> bool {
        self.done
    }

    /// Whether the file has given no audio so far.
    pub fn silent(&self) -> bool {
        !self.given
    }

    /// Whether the file is over and gave no audio at all.
    pub fn empty(&self) -> bool {
        self.finished && !self.given
    }

    /// The error that ended the track early, once.
    pub fn take_error(&mut self) -> Option<lj_core::Error> {
        self.error.take()
    }
}
