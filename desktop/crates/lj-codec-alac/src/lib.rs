// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// The decoding core (bits, config, rice, predictor, frame) is derived from Apple Lossless Audio
// Codec sources, Copyright (c) 2011 Apple Inc., Apache License 2.0.

//! An Apple Lossless (ALAC) decoder: a Rust port of Apple's Apache-2.0 reference decoder, on top
//! of the crate's own MP4 demuxer (`lj-mp4`) and a CAF reader.
//!
//! Everything ALAC defines: bit depths 16, 20, 24 and 32; 1 to 8 channels (SCE, CPE and LFE
//! elements in any order; DSE and FIL skipped); any sample rate; any frame length up to
//! [`config::MAX_FRAME_LENGTH`]; partial frames; uncompressed ("escape") frames; shifted-off low
//! bytes; the adaptive Golomb-Rice coder with its zero runs and escapes; both prediction modes
//! (including order 31); stereo matrixing with any `mixBits`/`mixRes`; the cookie's
//! `pb`/`mb`/`kb`/`maxRun`.
//!
//! [`open`] looks at the file's content (never its name) and returns an [`lj_core::Decoder`]
//! with interleaved `f32` output (integer / 2^(bits-1)). [`AlacReader`] gives the exact integers
//! as well, for lossless checks. Output channels are in the conventional (WAV) order, see
//! [`AlacConfig::output_order`]. Gapless trims come from `iTunSMPB` or the edit list (MP4) or the
//! packet table (CAF); seeking lands on the exact sample.

// Only `neon` has any; it says why.
#![deny(unsafe_code)]

mod bits;
pub mod caf;
pub mod config;
mod frame;
#[cfg(target_arch = "aarch64")]
mod neon;
mod predictor;
mod reader;
mod rice;
#[cfg(any(test, feature = "testenc"))]
#[allow(clippy::should_implement_trait, clippy::new_without_default)]
pub mod testenc;
#[cfg(test)]
mod tests;

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use lj_core::{Decoder, DecoderFactory, Error, Result};
use lj_mp4::Mp4Demuxer;

pub use caf::CafDemuxer;
pub use config::AlacConfig;
pub use frame::{Features, FrameDecoder, FrameError};
pub use reader::{AlacDecoder, AlacReader, Frames};

/// Text of the error [`open`] returns for content this crate does not decode.
pub const NOT_OUR_FORMAT: &str = "lj-codec-alac: not an ALAC file";

/// True when `e` is the "not this crate's format" error from [`open`].
pub fn is_not_our_format(e: &Error) -> bool {
    matches!(e, Error::Unsupported(m) if m == NOT_OUR_FORMAT)
}

fn not_ours() -> Error {
    Error::Unsupported(NOT_OUR_FORMAT.into())
}

/// Opens an ALAC reader over `r` (MP4/M4A/MOV or CAF), or [`NOT_OUR_FORMAT`].
pub fn reader_from<R: Read + Seek>(mut r: R) -> Result<AlacReader<R>> {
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
    if caf::sniff_bytes(head) {
        return AlacReader::new_caf(CafDemuxer::new(r)?);
    }
    if !lj_mp4::sniff_bytes(head) {
        return Err(not_ours());
    }
    let d = match Mp4Demuxer::new(r) {
        Ok(d) => d,
        // A movie without sound is not ours either.
        Err(Error::Unsupported(m)) if m.contains("no audio track") || m == lj_mp4::NOT_MP4 => {
            return Err(not_ours())
        }
        Err(e) => return Err(e),
    };
    if d.track().entry.codec() != *b"alac" {
        return Err(not_ours());
    }
    AlacReader::new_mp4(d)
}

/// Opens the file at `path` as an [`AlacReader`].
pub fn open_reader(path: &Path) -> Result<AlacReader<File>> {
    reader_from(File::open(path)?)
}

/// True when the file at `path` is an MP4/CAF file whose audio is ALAC.
pub fn sniff(path: &Path) -> Result<bool> {
    match open_reader(path) {
        Ok(_) => Ok(true),
        Err(e) if is_not_our_format(&e) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Opens `path` as a decoder when its content is ALAC in MP4/M4A/MOV or CAF. Returns
/// `Error::Unsupported(NOT_OUR_FORMAT)` otherwise (see [`is_not_our_format`]).
pub fn open(path: &Path) -> Result<Box<dyn Decoder>> {
    Ok(Box::new(AlacDecoder::new(open_reader(path)?)))
}

/// [`DecoderFactory`] over [`open`].
#[derive(Debug, Default, Clone, Copy)]
pub struct AlacFactory;

impl DecoderFactory for AlacFactory {
    fn open(&self, path: &Path) -> Result<Box<dyn Decoder>> {
        open(path)
    }
}
