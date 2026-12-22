// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! An AAC decoder: a Rust port of the phone app's own Apache-2.0 C++ decoder
//! (core/audio-dsp/src/main/cpp/aac: lj_aac.cpp, lj_aac_sbr.cpp, lj_aac_ps.cpp), which was written
//! from ISO/IEC 14496-3, on top of the workspace's own MP4 demuxer (`lj-mp4`) and an ADTS reader.
//!
//! What it decodes: AAC-LC with 1024-sample frames, with spectral band replication (HE-AAC,
//! explicit, backward-compatible or implicit signalling; the usual doubled rate only) and
//! parametric stereo (HE-AAC v2); a mono stream with SBR always comes out as two channels. Mono
//! and stereo decode exactly as the phone does (bit for bit). Beyond the phone's decoder, which
//! takes mono and stereo only (Android and iOS hand everything else to the platform's decoder),
//! the multichannel channel configurations 3 to 7, 11 and 12 and channel configuration 0 with a
//! program config element (in the AudioSpecificConfig, or in band as in ADTS) are decoded, up to
//! eight channels: single, pair and LFE elements, with one SBR tool per element in HE-AAC. The
//! LFE element takes long windows only and sounds its lowest 12 spectral lines only (lines a
//! stream codes above them are dropped): the standard's restrictions on that element as
//! remembered, not read from it (no copy of ISO/IEC 14496-3 was at hand; see the decoder's
//! `limit_lfe`).
//! Coupling channel elements are applied, switched dependently (before or after the targets' TNS)
//! or independently (after their filterbank, before SBR): see [`FrameDecoder::decode`].
//! Every stream's channels come out in the desktop's canonical order (`lj_core::channel_layout`:
//! front left, front right, centre, LFE, back left, back right, ...), and
//! [`lj_core::Decoder::channel_layout`] names them.
//!
//! Refused with `Error::Unsupported` and a reason: other audio object types (Main, SSR, LTP,
//! Scalable, every ER type including LD/ELD, USAC), 960-sample frames, channel configurations 8
//! to 10 and 13 to 15, programmes of more than eight channels, SBR that keeps the core's rate
//! ("downsampled" SBR) or sits on a core above 48 kHz, and streams whose first four packets do
//! not decode (elements that do not match the configuration). LATM/LOAS is not read.
//!
//! [`open`] looks at the file's content (never its name): AAC in MP4/M4A/MOV (`mp4a` with an
//! MPEG-4 or MPEG-2 AAC `esds`), or an ADTS stream (after any ID3v2 tags). Everything else,
//! ALAC in MP4 included, is [`NOT_OUR_FORMAT`]. The [`lj_core::Decoder`] it returns gives
//! interleaved `f32`, not clipped. Gapless trims come from `iTunSMPB` or the edit list (MP4);
//! seeking lands on the exact sample. See [`reader`] for how the first packets, damaged packets
//! and the trims are handled.

#![deny(unsafe_code)]
// The decoder is a line-by-line port of the phone's C++: its index loops, element copies and
// float literals stay as the C++ has them, so that the two can be read side by side and give
// the same bits. `!(x < limit)` is deliberate: NaN must fail the test.
#![allow(
    clippy::needless_range_loop,
    clippy::manual_memcpy,
    clippy::excessive_precision,
    clippy::neg_cmp_op_on_partial_ord
)]

pub mod adts;
mod bits;
#[cfg(test)]
mod cctests;
pub mod config;
mod core;
#[cfg(test)]
mod fast_tests;
mod huffman;
mod imdct;
#[cfg(test)]
mod mctests;
mod program;
mod ps;
pub mod reader;
mod sbr;
mod tables;
#[cfg(any(test, feature = "testenc"))]
pub mod testenc;
#[cfg(test)]
mod tests;
#[allow(unsafe_code)]
mod v4;
#[allow(unsafe_code)]
mod wide;
#[cfg(test)]
mod wide_tests;

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use lj_core::{Decoder, DecoderFactory, Error, Result};
use lj_mp4::Mp4Demuxer;

pub use crate::adts::{AdtsFrame, AdtsHeader, AdtsIndex};
pub use crate::core::{FrameDecoder, FrameError, MAX_OUTPUT};
pub use crate::reader::{AacDecoder, AacReader, ContainerKind, Frames};

/// Text of the error [`open`] returns for content this crate does not decode.
pub const NOT_OUR_FORMAT: &str = "lj-codec-aac: not an AAC file";

/// True when `e` is the "not this crate's format" error from [`open`].
pub fn is_not_our_format(e: &Error) -> bool {
    matches!(e, Error::Unsupported(m) if m == NOT_OUR_FORMAT)
}

fn not_ours() -> Error {
    Error::Unsupported(NOT_OUR_FORMAT.into())
}

/// Opens an AAC reader over `r` (MP4/M4A/MOV or ADTS), or [`NOT_OUR_FORMAT`].
pub fn reader_from<R: Read + Seek>(mut r: R) -> Result<AacReader<R>> {
    r.seek(SeekFrom::Start(0))?;
    let mut head = [0u8; 16];
    let mut n = 0;
    while n < head.len() {
        match r.read(&mut head[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    r.seek(SeekFrom::Start(0))?;
    let head = &head[..n];
    if lj_mp4::sniff_bytes(head) {
        let d = match Mp4Demuxer::new(r) {
            Ok(d) => d,
            // A movie without sound is not ours either.
            Err(Error::Unsupported(m)) if m.contains("no audio track") || m == lj_mp4::NOT_MP4 => {
                return Err(not_ours())
            }
            Err(e) => return Err(e),
        };
        return AacReader::new_mp4(d);
    }
    match AdtsIndex::scan(&mut r)? {
        Some(index) => AacReader::new_adts(r, index),
        None => Err(not_ours()),
    }
}

/// Opens the file at `path` as an [`AacReader`].
pub fn open_reader(path: &Path) -> Result<AacReader<File>> {
    reader_from(File::open(path)?)
}

/// True when the file at `path` is AAC in MP4 or ADTS that this crate decodes. Errors for AAC
/// it refuses (with the reason) and for damaged files.
pub fn sniff(path: &Path) -> Result<bool> {
    match open_reader(path) {
        Ok(_) => Ok(true),
        Err(e) if is_not_our_format(&e) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Opens `path` as a decoder when its content is AAC in MP4/M4A/MOV or ADTS. Returns
/// `Error::Unsupported(NOT_OUR_FORMAT)` for other content (see [`is_not_our_format`]), and
/// `Error::Unsupported` with a reason for AAC this decoder does not take.
pub fn open(path: &Path) -> Result<Box<dyn Decoder>> {
    Ok(Box::new(AacDecoder::new(open_reader(path)?)))
}

/// [`DecoderFactory`] over [`open`].
#[derive(Debug, Default, Clone, Copy)]
pub struct AacFactory;

impl DecoderFactory for AacFactory {
    fn open(&self, path: &Path) -> Result<Box<dyn Decoder>> {
        open(path)
    }
}
