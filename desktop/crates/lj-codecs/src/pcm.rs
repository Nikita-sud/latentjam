// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Uncompressed interleaved sample data, shared by WAV and AIFF once their headers are parsed.

use std::io::{Read, Seek};

use lj_core::{ChannelLayout, Decoder, Error, PcmFormat, Result};

use crate::source::Source;
use crate::{landed_ms, ms_to_frame};

/// Frames handed out per `Decoder::read`.
const BLOCK_FRAMES: usize = 4096;

/// How one sample is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    /// Two's complement or offset-binary integer in `bytes` bytes (1..=4). Values narrower than
    /// the container are left-justified, so reading the whole container scales them correctly.
    Int {
        bytes: u8,
        big_endian: bool,
        unsigned: bool,
    },
    F32 {
        big_endian: bool,
    },
    F64 {
        big_endian: bool,
    },
    /// ITU-T G.711 A-law, one byte, decoded to 16-bit linear.
    ALaw,
    /// ITU-T G.711 mu-law, one byte, decoded to 16-bit linear.
    MuLaw,
}

impl Encoding {
    pub fn bytes(self) -> usize {
        match self {
            Encoding::Int { bytes, .. } => bytes as usize,
            Encoding::F32 { .. } => 4,
            Encoding::F64 { .. } => 8,
            Encoding::ALaw | Encoding::MuLaw => 1,
        }
    }

    pub fn is_float(self) -> bool {
        matches!(self, Encoding::F32 { .. } | Encoding::F64 { .. })
    }

    /// Bits of the integer values `read_i32` yields (the container width; 16 for G.711).
    pub fn int_bits(self) -> u32 {
        match self {
            Encoding::Int { bytes, .. } => bytes as u32 * 8,
            Encoding::ALaw | Encoding::MuLaw => 16,
            Encoding::F32 { .. } => 32,
            Encoding::F64 { .. } => 64,
        }
    }
}

/// Where the samples are and what they look like, as a header parser found them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub sample_rate: u32,
    pub channels: u16,
    pub encoding: Encoding,
    /// Bits per sample the header declares as meaningful (may be below the container width).
    pub valid_bits: u16,
    pub data_start: u64,
    /// Whole frames of sample data. `None` when the header did not know (a streamed file); then
    /// samples run to the end of the file.
    pub frames: Option<u64>,
    /// WAVE_FORMAT_EXTENSIBLE's `dwChannelMask`; 0 when the header names no speakers (AIFF, a
    /// plain WAVE header): the conventional layout for the channel count holds.
    pub channel_mask: u32,
}

impl Layout {
    pub fn frame_bytes(&self) -> usize {
        self.encoding.bytes() * self.channels as usize
    }
}

/// Reads interleaved samples of one data chunk.
pub struct PcmReader<R> {
    src: Source<R>,
    layout: Layout,
    frame_bytes: usize,
    /// Next frame to read.
    frame: u64,
    raw: Vec<u8>,
}

impl<R: Read + Seek> PcmReader<R> {
    pub(crate) fn new(mut src: Source<R>, layout: Layout) -> Result<Self> {
        let frame_bytes = layout.frame_bytes();
        if frame_bytes == 0 {
            return Err(Error::Decode("zero-size sample frame".into()));
        }
        src.seek_to(layout.data_start)?;
        Ok(PcmReader {
            src,
            layout,
            frame_bytes,
            frame: 0,
            raw: Vec::new(),
        })
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Frames in the data, from the header or else from the file length.
    pub fn total_frames(&self) -> u64 {
        match self.layout.frames {
            Some(f) => f,
            None => self.src.len().saturating_sub(self.layout.data_start) / self.frame_bytes as u64,
        }
    }

    /// Next frame to be read.
    pub fn position(&self) -> u64 {
        self.frame
    }

    /// Reads up to `max_frames` raw frames into `self.raw`; returns the frame count.
    fn read_raw(&mut self, max_frames: usize) -> Result<usize> {
        let mut frames = max_frames as u64;
        if let Some(total) = self.layout.frames {
            frames = frames.min(total.saturating_sub(self.frame));
        }
        let want = frames as usize * self.frame_bytes;
        self.raw.resize(want, 0);
        let got = self.src.read_into(&mut self.raw)?;
        // A trailing partial frame (cut file) is dropped.
        let n = got / self.frame_bytes;
        self.raw.truncate(n * self.frame_bytes);
        self.frame += n as u64;
        Ok(n)
    }

    /// Reads up to `max_frames` frames of integer samples (container width, or 16-bit for
    /// G.711). Fails for float data.
    pub fn read_i32(&mut self, out: &mut Vec<i32>, max_frames: usize) -> Result<usize> {
        out.clear();
        if self.layout.encoding.is_float() {
            return Err(Error::Unsupported(
                "float samples have no integer form".into(),
            ));
        }
        let n = self.read_raw(max_frames)?;
        decode_ints(&self.raw, self.layout.encoding, out);
        Ok(n)
    }

    /// Reads up to `max_frames` frames of 64-bit float samples (float data only).
    pub fn read_f64(&mut self, out: &mut Vec<f64>, max_frames: usize) -> Result<usize> {
        out.clear();
        let n = self.read_raw(max_frames)?;
        match self.layout.encoding {
            Encoding::F64 { big_endian } => {
                out.extend(
                    self.raw
                        .as_chunks::<8>()
                        .0
                        .iter()
                        .map(|c| f64_of(c, big_endian)),
                );
            }
            Encoding::F32 { big_endian } => {
                let floats = self.raw.as_chunks::<4>().0.iter();
                out.extend(floats.map(|c| f32_of(c, big_endian) as f64));
            }
            _ => {
                return Err(Error::Unsupported(
                    "integer samples have no float64 form".into(),
                ))
            }
        }
        Ok(n)
    }

    /// Reads up to `max_frames` frames scaled to -1.0..1.0 (float data passes through, with
    /// NaN and infinities replaced by silence so they cannot reach the sound device).
    pub fn read_f32(&mut self, out: &mut Vec<f32>, max_frames: usize) -> Result<usize> {
        let n = self.read_raw(max_frames)?;
        samples_to_f32(&self.raw, self.layout.encoding, out);
        Ok(n)
    }

    /// Moves to `frame` (clamped to the end) and returns the frame it moved to.
    pub fn seek_frame(&mut self, frame: u64) -> Result<u64> {
        let frame = frame.min(self.total_frames());
        let pos = self
            .layout
            .data_start
            .saturating_add(frame.saturating_mul(self.frame_bytes as u64));
        self.src.seek_to(pos)?;
        self.frame = frame;
        Ok(frame)
    }
}

/// Replaces `out` with the samples of `raw` scaled to -1.0..1.0, as [`PcmReader::read_f32`]
/// gives them: integers divided by 2^(bits - 1) of their container, float passed through with
/// NaN and infinities made silence. A trailing partial sample is ignored. For containers that
/// hand PCM out in blocks (Matroska).
pub fn samples_to_f32(raw: &[u8], enc: Encoding, out: &mut Vec<f32>) {
    out.clear();
    match enc {
        Encoding::F32 { big_endian } => {
            let floats = raw.as_chunks::<4>().0.iter();
            out.extend(floats.map(|c| finite(f32_of(c, big_endian))));
        }
        Encoding::F64 { big_endian } => {
            let doubles = raw.as_chunks::<8>().0.iter();
            out.extend(doubles.map(|c| finite(f64_of(c, big_endian) as f32)));
        }
        _ => {
            let mut ints = Vec::with_capacity(raw.len() / enc.bytes().max(1));
            decode_ints(raw, enc, &mut ints);
            let scale = 1.0 / (1u64 << (enc.int_bits() - 1)) as f32;
            out.extend(ints.iter().map(|&s| s as f32 * scale));
        }
    }
}

fn finite(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

fn f32_of(c: &[u8; 4], big_endian: bool) -> f32 {
    if big_endian {
        f32::from_be_bytes(*c)
    } else {
        f32::from_le_bytes(*c)
    }
}

fn f64_of(c: &[u8; 8], big_endian: bool) -> f64 {
    if big_endian {
        f64::from_be_bytes(*c)
    } else {
        f64::from_le_bytes(*c)
    }
}

fn decode_ints(raw: &[u8], enc: Encoding, out: &mut Vec<i32>) {
    match enc {
        Encoding::Int {
            bytes,
            big_endian,
            unsigned,
        } => {
            let n = bytes as usize;
            let shift = 32 - 8 * bytes as u32;
            out.reserve(raw.len() / n.max(1));
            for c in raw.chunks_exact(n.max(1)) {
                let mut acc: u32 = 0;
                if big_endian {
                    for &b in c {
                        acc = (acc << 8) | b as u32;
                    }
                } else {
                    for &b in c.iter().rev() {
                        acc = (acc << 8) | b as u32;
                    }
                }
                // Move to the top, flip the sign bit for offset binary, then shift back down
                // with sign extension.
                let mut top = acc << shift;
                if unsigned {
                    top ^= 0x8000_0000;
                }
                out.push((top as i32) >> shift);
            }
        }
        Encoding::ALaw => out.extend(raw.iter().map(|&b| alaw_to_linear(b))),
        Encoding::MuLaw => out.extend(raw.iter().map(|&b| ulaw_to_linear(b))),
        Encoding::F32 { .. } | Encoding::F64 { .. } => {}
    }
}

/// G.711 A-law: even bits inverted, then sign, 3-bit segment, 4-bit step; 13-bit linear result
/// scaled to 16 bits.
pub(crate) fn alaw_to_linear(code: u8) -> i32 {
    let a = code ^ 0x55;
    let step = ((a & 0x0F) as i32) << 4;
    let seg = ((a >> 4) & 0x07) as u32;
    let mag = match seg {
        0 => step + 8,
        1 => step + 0x108,
        _ => (step + 0x108) << (seg - 1),
    };
    if a & 0x80 != 0 {
        mag
    } else {
        -mag
    }
}

/// G.711 mu-law: all bits inverted, then sign, 3-bit segment, 4-bit step, with the 0x84 bias.
pub(crate) fn ulaw_to_linear(code: u8) -> i32 {
    let u = !code;
    let t = ((((u & 0x0F) as i32) << 3) + 0x84) << ((u >> 4) & 0x07);
    if u & 0x80 != 0 {
        0x84 - t
    } else {
        t - 0x84
    }
}

/// `lj_core::Decoder` over a [`PcmReader`].
pub struct PcmDecoder<R> {
    reader: PcmReader<R>,
}

impl<R: Read + Seek> PcmDecoder<R> {
    pub fn new(reader: PcmReader<R>) -> Self {
        PcmDecoder { reader }
    }

    pub fn reader(&mut self) -> &mut PcmReader<R> {
        &mut self.reader
    }
}

impl<R: Read + Seek + Send> Decoder for PcmDecoder<R> {
    fn format(&self) -> PcmFormat {
        PcmFormat {
            sample_rate: self.reader.layout.sample_rate,
            channels: self.reader.layout.channels,
        }
    }

    /// The header's channel mask when it has one. WAVE (with or without a mask) and AIFF keep
    /// their channels in the canonical order already: a mask's speakers are in its bit order.
    fn channel_layout(&self) -> ChannelLayout {
        ChannelLayout::from_mask(self.reader.layout.channels, self.reader.layout.channel_mask)
    }

    fn duration_ms(&self) -> Option<u64> {
        Some(landed_ms(
            self.reader.total_frames(),
            self.reader.layout.sample_rate,
        ))
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Result<usize> {
        self.reader.read_f32(out, BLOCK_FRAMES)
    }

    fn seek(&mut self, ms: u64) -> Result<u64> {
        let rate = self.reader.layout.sample_rate;
        let f = self.reader.seek_frame(ms_to_frame(ms, rate))?;
        Ok(landed_ms(f, rate))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn int_decoding() {
        let mut out = Vec::new();
        let le16 = Encoding::Int {
            bytes: 2,
            big_endian: false,
            unsigned: false,
        };
        decode_ints(&[0x01, 0x80, 0xFF, 0x7F], le16, &mut out);
        assert_eq!(out, [-32767, 32767]);
        out.clear();
        let u8e = Encoding::Int {
            bytes: 1,
            big_endian: false,
            unsigned: true,
        };
        decode_ints(&[0, 128, 255], u8e, &mut out);
        assert_eq!(out, [-128, 0, 127]);
        out.clear();
        let be24 = Encoding::Int {
            bytes: 3,
            big_endian: true,
            unsigned: false,
        };
        decode_ints(&[0x80, 0, 0, 0x7F, 0xFF, 0xFF], be24, &mut out);
        assert_eq!(out, [-8_388_608, 8_388_607]);
        out.clear();
        let le32 = Encoding::Int {
            bytes: 4,
            big_endian: false,
            unsigned: false,
        };
        decode_ints(&[0, 0, 0, 0x80], le32, &mut out);
        assert_eq!(out, [i32::MIN]);
    }

    #[test]
    fn g711_reference_points() {
        // Values from the G.711 segment tables: smallest and largest magnitudes.
        assert_eq!(alaw_to_linear(0xD5), 8);
        assert_eq!(alaw_to_linear(0x55), -8);
        assert_eq!(alaw_to_linear(0xAA), 32256);
        assert_eq!(alaw_to_linear(0x2A), -32256);
        assert_eq!(ulaw_to_linear(0xFF), 0);
        assert_eq!(ulaw_to_linear(0x7F), 0);
        assert_eq!(ulaw_to_linear(0x80), 32124);
        assert_eq!(ulaw_to_linear(0x00), -32124);
    }
}

#[cfg(test)]
mod fuzz {
    use crate::flac::testenc::Rng;
    use crate::wav::tests::{chunk, fmt_body, wav};
    use std::io::Cursor;

    #[test]
    fn damaged_wav_never_panics() {
        let data: Vec<u8> = (0..4000u32).map(|i| (i * 37) as u8).collect();
        let file = wav(&[
            chunk(b"fmt ", &fmt_body(1, 2, 44100, 24)),
            chunk(b"LIST", b"INFOabc"),
            chunk(b"data", &data),
        ]);
        let mut rng = Rng(3);
        for k in 0..2000 {
            let mut d = file.clone();
            if k % 4 == 0 {
                d.truncate(rng.below(d.len() as u64) as usize);
            } else {
                for _ in 0..1 + rng.below(4) {
                    let i = rng.below(60.min(d.len() as u64)) as usize;
                    d[i] ^= 1 << rng.below(8);
                }
            }
            if let Ok(mut r) = crate::wav::reader_from(Cursor::new(d)) {
                let mut out = Vec::new();
                while let Ok(n) = r.read_f32(&mut out, 512) {
                    if n == 0 {
                        break;
                    }
                }
                let _ = r.seek_frame(10);
            }
        }
    }
}
