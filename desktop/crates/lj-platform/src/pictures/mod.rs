// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Cover pictures in the formats the window's own decoder (JPEG and PNG) does not read, which the
//! phone shows through Android's decoders: WebP, GIF (its first frame), BMP and HEIC/HEIF.
//!
//! - macOS: the system's ImageIO decodes all four.
//! - Windows: the system's Windows Imaging Component. BMP and GIF are always there; WebP and HEIC
//!   only where their codecs are installed (WebP comes with Windows 10 1809 and later, HEIC needs
//!   the HEIF and HEVC extensions), and a picture without a codec is `None`.
//! - Linux (and any other system): BMP and GIF by our own decoders ([`bmp`], [`gif`]), written
//!   from the formats' public descriptions. No WebP or HEIC there: a picture in them is `None`.
//!
//! Every way in is bounded the same: the caller passes the picture no larger than it reads
//! covers ([`decode`] refuses more than `max_input` bytes), and a picture whose decoded RGBA would
//! pass [`MAX_DECODED_BYTES`] is refused before its pixels are made. Damaged input is `None`,
//! never a panic. Decoding takes a while: call it off the window's thread.

pub mod bmp;
pub mod gif;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

/// The most decoded RGBA a picture may take: the 512 MiB the JPEG/PNG decoder (`image`'s default
/// limits) allows a cover.
pub const MAX_DECODED_BYTES: u64 = 512 << 20;

/// The most pixels a picture may have: [`MAX_DECODED_BYTES`] of four bytes each.
pub const MAX_PIXELS: u64 = MAX_DECODED_BYTES / 4;

/// A decoded picture: `width` × `height` pixels, RGBA, alpha not premultiplied, rows top first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The formats this module is for, told by their first bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    WebP,
    Gif,
    Bmp,
    /// HEIC or another HEIF picture (an ISO-BMFF `ftyp` with a HEIF brand).
    Heif,
}

/// Which of the formats `bytes` begins as, if any.
pub fn sniff(bytes: &[u8]) -> Option<Kind> {
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(Kind::WebP);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(Kind::Gif);
    }
    if bytes.len() >= 26 && bytes.starts_with(b"BM") {
        return Some(Kind::Bmp);
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
        let end = size.clamp(12, bytes.len().min(64));
        // The major brand, then the compatible brands after the minor version.
        let major: &[u8; 4] = bytes[8..12].try_into().ok()?;
        let compatible = bytes.get(16..end).unwrap_or(&[]).as_chunks::<4>().0;
        for brand in std::iter::once(major).chain(compatible) {
            if matches!(
                brand,
                b"heic" | b"heix" | b"heim" | b"heis" | b"hevc" | b"hevx" | b"mif1" | b"msf1"
            ) {
                return Some(Kind::Heif);
            }
        }
    }
    None
}

/// Whether a picture of `width` × `height` stays within [`MAX_PIXELS`] (and is not empty).
pub fn fits(width: u64, height: u64) -> bool {
    width > 0 && height > 0 && width.saturating_mul(height) <= MAX_PIXELS
}

/// The picture in `bytes`, when it is one of [`Kind`] that this system can decode; `None` for
/// any other format, a damaged picture, more than `max_input` bytes or more than [`MAX_PIXELS`].
pub fn decode(bytes: &[u8], max_input: usize) -> Option<Picture> {
    if bytes.len() > max_input {
        return None;
    }
    let kind = sniff(bytes)?;
    let picture = decode_kind(kind, bytes)?;
    // Whatever decoded it, the result is checked once more before anyone uses it.
    let fine = fits(picture.width.into(), picture.height.into())
        && picture.rgba.len() as u64 == u64::from(picture.width) * u64::from(picture.height) * 4;
    fine.then_some(picture)
}

#[cfg(target_os = "macos")]
fn decode_kind(_kind: Kind, bytes: &[u8]) -> Option<Picture> {
    macos::decode(bytes)
}

#[cfg(target_os = "windows")]
fn decode_kind(_kind: Kind, bytes: &[u8]) -> Option<Picture> {
    windows::decode(bytes)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn decode_kind(kind: Kind, bytes: &[u8]) -> Option<Picture> {
    match kind {
        Kind::Bmp => bmp::decode(bytes),
        Kind::Gif => gif::decode(bytes),
        // No decoder of ours for these, and nothing system-wide to ask.
        Kind::WebP | Kind::Heif => None,
    }
}
