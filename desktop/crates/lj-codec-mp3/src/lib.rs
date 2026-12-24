// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! An MPEG audio decoder written from ISO/IEC 11172-3 and 13818-3, with no third-party code:
//! MPEG-1, MPEG-2 and MPEG-2.5, Layers I, II and III, every sample rate and bitrate including
//! free format, all stereo modes, CRC checking, the bit reservoir, ID3/APE/Lyrics3 tags and
//! RIFF-wrapped streams around the frames, Xing/Info/VBRI tag frames and the LAME tag's
//! gapless information.
//!
//! [`open`] looks at the file's content (never its name) and returns an [`lj_core::Decoder`]
//! with interleaved `f32` output, not clipped (decoded MP3 can exceed full scale). The
//! lower-level [`Mp3Reader`] also gives each frame with its exact sample position.
//!
//! Gapless: with a LAME tag the output holds exactly the samples the encoder was given (the
//! encoder delay plus the decoder's 529 samples are dropped at the start and the padding at
//! the end). Without one, every decoded sample is played.

// Index loops are kept where they follow the formulas of the specification or of the reference code.
#![allow(clippy::needless_range_loop)]
mod bits;
mod container;
mod crc;
pub mod header;
mod layer12;
mod layer3;
mod packets;
mod pair;
mod reader;
mod source;
mod stream;
mod synth;
#[cfg(any(test, feature = "testenc"))]
#[allow(clippy::should_implement_trait)]
pub mod testgen;
#[cfg(test)]
mod tests;
pub mod xing;

use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use lj_core::{Decoder, DecoderFactory, Error, PcmFormat, Result};

pub use packets::FrameDecoder;
pub use reader::{Mp3Reader, RawFrame, StreamInfo, DECODER_DELAY};

/// Text of the error [`open`] returns for content this crate does not decode.
pub const NOT_OUR_FORMAT: &str = "lj-codec-mp3: not an MPEG audio file";

/// True when `e` is the "not this crate's format" error from [`open`] or [`sniff`].
pub fn is_not_our_format(e: &Error) -> bool {
    matches!(e, Error::Unsupported(m) if m == NOT_OUR_FORMAT)
}

/// Magic numbers of formats that can never be MPEG audio, checked before looking for frames so
/// a large file of another kind is turned down at once.
fn other_format(head: &[u8]) -> bool {
    const MAGICS: [&[u8]; 9] = [
        b"fLaC",
        b"OggS",
        b"FORM",
        b"MThd",
        b"MAC ",
        b"wvpk",
        b"TTA1",
        b"%PDF",
        b"\x30\x26\xB2\x75",
    ];
    MAGICS.iter().any(|m| head.starts_with(m)) || head.get(4..8) == Some(b"ftyp")
}

/// Rejects other formats by their first bytes (also after an ID3v2 tag, which FLAC files
/// sometimes carry).
fn check_head<R: Read + Seek>(r: &mut R) -> Result<()> {
    let mut head = [0u8; 64];
    let mut n = 0;
    while n < head.len() {
        match r.read(&mut head[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    let head = &head[..n];
    if other_format(head) {
        return Err(Error::Unsupported(NOT_OUR_FORMAT.into()));
    }
    if let Some(len) = container::id3v2_len(head) {
        r.seek(std::io::SeekFrom::Start(len))?;
        let mut after = [0u8; 8];
        let mut m = 0;
        while m < after.len() {
            match r.read(&mut after[m..]) {
                Ok(0) => break,
                Ok(k) => m += k,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
        if other_format(&after[..m]) {
            return Err(Error::Unsupported(NOT_OUR_FORMAT.into()));
        }
    }
    r.seek(std::io::SeekFrom::Start(0))?;
    Ok(())
}

/// Opens a frame reader over `r`, or [`NOT_OUR_FORMAT`] when it holds no MPEG audio.
pub fn reader_from<R: Read + Seek>(mut r: R) -> Result<Mp3Reader<R>> {
    check_head(&mut r)?;
    Mp3Reader::new(r)
}

/// Checks that `r` holds MPEG audio frames.
pub fn sniff_reader<R: Read + Seek>(r: R) -> Result<()> {
    reader_from(r).map(|_| ())
}

/// Checks that the file at `path` holds MPEG audio frames.
pub fn sniff(path: &Path) -> Result<()> {
    sniff_reader(File::open(path)?)
}

/// `lj_core::Decoder` over [`Mp3Reader`].
pub struct Mp3Decoder<R> {
    reader: Mp3Reader<R>,
}

impl<R: Read + Seek> Mp3Decoder<R> {
    pub fn new(reader: Mp3Reader<R>) -> Self {
        Mp3Decoder { reader }
    }

    pub fn reader(&self) -> &Mp3Reader<R> {
        &self.reader
    }
}

fn ms_to_samples(ms: u64, rate: u32) -> u64 {
    u64::try_from(ms as u128 * rate as u128 / 1000).unwrap_or(u64::MAX)
}

fn samples_to_ms(s: u64, rate: u32) -> u64 {
    if rate == 0 {
        return 0;
    }
    u64::try_from((s as u128 * 1000 + rate as u128 / 2) / rate as u128).unwrap_or(u64::MAX)
}

impl<R: Read + Seek + Send> Decoder for Mp3Decoder<R> {
    fn format(&self) -> PcmFormat {
        let i = self.reader.info();
        PcmFormat {
            sample_rate: i.sample_rate,
            channels: i.channels,
        }
    }

    /// Exact with a LAME tag or once the stream was walked to its end (a VBR stream without a
    /// frame count is walked when opened); otherwise estimated from the file size.
    fn duration_ms(&self) -> Option<u64> {
        let rate = self.reader.info().sample_rate;
        Some(samples_to_ms(self.reader.estimated_samples(), rate))
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Result<usize> {
        self.reader.read_block(out)
    }

    fn seek(&mut self, ms: u64) -> Result<u64> {
        let rate = self.reader.info().sample_rate;
        let s = self.reader.seek_sample(ms_to_samples(ms, rate))?;
        Ok(samples_to_ms(s, rate))
    }
}

/// Opens `path` as a decoder if its content is MPEG audio. Returns
/// `Error::Unsupported(NOT_OUR_FORMAT)` otherwise (see [`is_not_our_format`]).
pub fn open(path: &Path) -> Result<Box<dyn Decoder>> {
    Ok(Box::new(Mp3Decoder::new(reader_from(File::open(path)?)?)))
}

/// [`DecoderFactory`] over [`open`].
#[derive(Debug, Default, Clone, Copy)]
pub struct Mp3Factory;

impl DecoderFactory for Mp3Factory {
    fn open(&self, path: &Path) -> Result<Box<dyn Decoder>> {
        open(path)
    }
}
