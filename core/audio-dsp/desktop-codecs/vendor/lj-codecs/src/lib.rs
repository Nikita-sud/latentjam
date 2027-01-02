// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
// Android subset modified by LatentJam. See desktop-codecs/README.md.

// Index loops are kept where they follow the formulas of the specification or of the reference code.
#![allow(clippy::needless_range_loop)]
mod bits;
mod crc;
pub mod flac;
pub mod md5;
pub mod ogg;
pub mod pcm;
mod source;
pub mod wav;
#[doc(hidden)]
pub mod wide;

use source::Source;
use std::io::{self, Read, Seek};
pub const NOT_OUR_FORMAT: &str = "lj-codecs: not a WAV, AIFF, FLAC or Ogg FLAC file";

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
