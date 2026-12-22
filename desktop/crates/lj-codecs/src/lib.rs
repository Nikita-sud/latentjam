// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Decoders written from the public format specifications, with no third-party code:
//! RIFF/WAVE (and RF64/BW64), AIFF/AIFF-C, native FLAC, FLAC in Ogg and FLAC in MP4.
//!
//! [`open`] looks at the file's content (never its name) and returns an [`lj_core::Decoder`]
//! with interleaved `f32` output. Each format also has a lower-level reader that yields the exact
//! integer samples ([`flac::FlacReader`], [`oggflac::OggFlacReader`], [`pcm::PcmReader`]).

// Index loops are kept where they follow the formulas of the specification or of the reference code.
#![allow(clippy::needless_range_loop)]
pub mod aiff;
mod bits;
mod crc;
pub mod flac;
pub mod md5;
pub mod mp4flac;
pub mod ogg;
pub mod oggflac;
pub mod pcm;
mod source;
pub mod wav;
#[doc(hidden)]
pub mod wide;

use std::fs::File;
use std::io::{self, Read, Seek};
use std::path::Path;

use lj_core::{Decoder, DecoderFactory, Error, Result};

use source::Source;

/// Text of the error [`open`] returns for content this crate does not decode.
pub const NOT_OUR_FORMAT: &str = "lj-codecs: not a WAV, AIFF, FLAC or Ogg FLAC file";

/// The formats this crate recognises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Wav,
    Aiff,
    Flac,
    OggFlac,
}

/// True when `e` is the "not this crate's format" error from [`open`] or [`sniff`].
pub fn is_not_our_format(e: &Error) -> bool {
    matches!(e, Error::Unsupported(m) if m == NOT_OUR_FORMAT)
}

/// Skips any ID3v2 tags at the cursor (some tools put one before a FLAC stream).
pub(crate) fn skip_id3v2<R: Read + Seek>(src: &mut Source<R>) -> io::Result<()> {
    loop {
        src.fill(10)?;
        let b = src.bytes();
        let Some(h) = b.get(..10) else {
            return Ok(());
        };
        let syncsafe = h[6..10].iter().all(|&x| x < 0x80);
        if &h[..3] != b"ID3" || h[3] == 0xFF || h[4] == 0xFF || !syncsafe {
            return Ok(());
        }
        let size = h[6..10].iter().fold(0u64, |acc, &x| (acc << 7) | x as u64);
        let footer = if h[5] & 0x10 != 0 { 10 } else { 0 };
        src.skip(10 + size + footer)?;
    }
}

/// Frame (sample per channel) index for a time in milliseconds, rounded down.
pub(crate) fn ms_to_frame(ms: u64, rate: u32) -> u64 {
    let v = ms as u128 * rate as u128 / 1000;
    u64::try_from(v).unwrap_or(u64::MAX)
}

/// Milliseconds for a frame index, rounded to the nearest.
pub(crate) fn landed_ms(frame: u64, rate: u32) -> u64 {
    if rate == 0 {
        return 0;
    }
    let v = (frame as u128 * 1000 + rate as u128 / 2) / rate as u128;
    u64::try_from(v).unwrap_or(u64::MAX)
}

/// Identifies the format from the first bytes of `r`.
pub fn sniff_reader<R: Read + Seek>(r: R) -> Result<Format> {
    let mut src = Source::new(r)?;
    src.fill(64)?;
    let head = src.bytes();
    if wav::sniff(head) {
        return Ok(Format::Wav);
    }
    if aiff::sniff(head) {
        return Ok(Format::Aiff);
    }
    if head.starts_with(b"OggS") {
        return if oggflac::sniff(&mut src)? {
            Ok(Format::OggFlac)
        } else {
            Err(Error::Unsupported(NOT_OUR_FORMAT.into()))
        };
    }
    src.seek_to(0)?;
    skip_id3v2(&mut src)?;
    src.fill(4)?;
    if src.bytes().starts_with(b"fLaC") {
        return Ok(Format::Flac);
    }
    Err(Error::Unsupported(NOT_OUR_FORMAT.into()))
}

/// Identifies the format of the file at `path` from its content.
pub fn sniff(path: &Path) -> Result<Format> {
    sniff_reader(File::open(path)?)
}

/// Opens `path` as a decoder chosen by its content. Returns `Error::Unsupported(NOT_OUR_FORMAT)`
/// when it is none of this crate's formats (see [`is_not_our_format`]).
pub fn open(path: &Path) -> Result<Box<dyn Decoder>> {
    let format = match sniff(path) {
        // FLAC in MP4: only an MP4 whose audio track is FLAC is ours.
        Err(e) if is_not_our_format(&e) => return Ok(Box::new(mp4flac::open(path)?)),
        other => other?,
    };
    Ok(match format {
        Format::Wav => Box::new(wav::open(path)?),
        Format::Aiff => Box::new(aiff::open(path)?),
        Format::Flac => Box::new(flac::open(path)?),
        Format::OggFlac => Box::new(oggflac::open(path)?),
    })
}

/// [`DecoderFactory`] over [`open`].
#[derive(Debug, Default, Clone, Copy)]
pub struct CodecFactory;

impl DecoderFactory for CodecFactory {
    fn open(&self, path: &Path) -> Result<Box<dyn Decoder>> {
        open(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn time_conversions() {
        assert_eq!(ms_to_frame(1000, 44100), 44100);
        assert_eq!(ms_to_frame(1, 44100), 44);
        assert_eq!(landed_ms(44, 44100), 1);
        assert_eq!(landed_ms(44100 * 3600, 44100), 3_600_000);
        assert_eq!(ms_to_frame(u64::MAX, 192_000), u64::MAX);
    }

    #[test]
    fn sniffs_content_not_names() {
        assert!(matches!(
            sniff_reader(Cursor::new(b"ID3\x04\0\0\0\0\0\x02xxfLaC".to_vec())),
            Ok(Format::Flac)
        ));
        assert!(matches!(
            sniff_reader(Cursor::new(b"RIFF\0\0\0\0WAVEfmt ".to_vec())),
            Ok(Format::Wav)
        ));
        assert!(matches!(
            sniff_reader(Cursor::new(b"FORM\0\0\0\0AIFC".to_vec())),
            Ok(Format::Aiff)
        ));
        let e = sniff_reader(Cursor::new(b"\xFF\xFB\x90\x00 mp3 frame".to_vec())).unwrap_err();
        assert!(is_not_our_format(&e));
        let e = sniff_reader(Cursor::new(Vec::new())).unwrap_err();
        assert!(is_not_our_format(&e));
    }
}
