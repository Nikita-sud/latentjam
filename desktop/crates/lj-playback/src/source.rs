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

/// The decoding end: owns the decoder and keeps the ring full. Call [`DecoderPump::pump`] from a
/// thread that may allocate (the session's control thread does it in `poll`).
pub struct DecoderPump {
    decoder: Box<dyn Decoder>,
    writer: RingWriter,
    block: Vec<f32>,
    offset: usize,
    done: bool,
}

impl DecoderPump {
    /// Wraps `decoder` with a ring of `ring_frames` frames. Fails when the decoder's format is not
    /// `format`: converting rate and channels is the opener's job (lj-audio's `Resampler`/`remix`).
    pub fn new(
        decoder: Box<dyn Decoder>,
        format: PcmFormat,
        ring_frames: usize,
    ) -> Result<(DecoderPump, RingSource)> {
        if decoder.format() != format {
            return Err(lj_core::Error::Unsupported(format!(
                "decoder gives {:?}, the session plays {:?}",
                decoder.format(),
                format
            )));
        }
        let channels = format.channels.max(1) as usize;
        let (writer, reader) = sample_ring(ring_frames.max(1) * channels);
        Ok((
            DecoderPump {
                decoder,
                writer,
                block: Vec::new(),
                offset: 0,
                done: false,
            },
            RingSource { reader, channels },
        ))
    }

    /// Decodes until the ring is full or the file ends. Returns false once there is nothing left
    /// to do (end of file, an error, or the reader was dropped). A decode error ends the track
    /// where it broke, as the phone's player skips a corrupt tail.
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
            match self.decoder.read(&mut self.block) {
                Ok(0) | Err(_) => {
                    self.writer.close();
                    self.done = true;
                    return false;
                }
                Ok(_) => self.offset = 0,
            }
        }
    }

    /// Whether the file is fully decoded (or the pump stopped).
    pub fn done(&self) -> bool {
        self.done
    }
}
