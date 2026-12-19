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
//! covers ([`decode`] refuses more than `max_input` bytes), and no picture comes out larger than
//! [`MAX_DECODED_BYTES`]. The systems' decoders (macOS, Windows) decode a larger picture scaled
//! down, its longer side to [`MAX_EDGE`], as the phone does: the full-size pixels are never made
//! here. Our own decoders refuse it before its pixels are made. Damaged input is `None`, never a
//! panic; a JPEG or PNG cut short is `None` too, never a picture with blank rows ([`whole`]).
//! Decoding takes a while: call it off the window's thread.

pub mod bmp;
pub mod gif;
#[cfg(target_os = "macos")]
mod macos;
pub mod png;
pub mod whole;
#[cfg(target_os = "windows")]
mod windows;

/// The longest side a decoded cover keeps: the phone's ceiling for every cover it decodes
/// (`AndroidTrackArtwork.MAX_DIMENSION`, AndroidTrackArtwork.kt:39), larger pictures being
/// decoded scaled down to it. It is also the window's largest drawn cover: the big player's
/// 380 points at any scale are asked for at most 2048 pixels (lj-ui `App::thumb_key`).
pub const MAX_EDGE: u32 = 2048;

/// The longest side of a picture the systems' decoders are asked to scale down: the phone's
/// (`artworkSampleSize`, AndroidTrackArtwork.kt:225). Past it a picture is refused unread.
pub const MAX_SOURCE_EDGE: u32 = 100_000;

/// The most pixels a decoded picture may have: a square of [`MAX_EDGE`].
pub const MAX_PIXELS: u64 = MAX_EDGE as u64 * MAX_EDGE as u64;

/// The most decoded RGBA a picture may take: [`MAX_PIXELS`] of four bytes each, 16 MiB.
pub const MAX_DECODED_BYTES: u64 = MAX_PIXELS * 4;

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

/// The size a picture of `width` × `height` is decoded at: as it is when its longer side is at
/// most [`MAX_EDGE`], else scaled down so that it is (never up, never below one pixel). `None`
/// for an empty picture or one past [`MAX_SOURCE_EDGE`].
pub fn scaled_size(width: u64, height: u64) -> Option<(u32, u32)> {
    let limit = u64::from(MAX_SOURCE_EDGE);
    if width == 0 || height == 0 || width > limit || height > limit {
        return None;
    }
    let long = width.max(height);
    let edge = u64::from(MAX_EDGE);
    if long <= edge {
        return Some((width as u32, height as u32));
    }
    let side = |s: u64| ((s * edge + long / 2) / long).clamp(1, edge) as u32;
    Some((side(width), side(height)))
}

/// The picture in `bytes`, when it is one of [`Kind`] that this system can decode; `None` for
/// any other format, a damaged picture or more than `max_input` bytes. The systems' decoders give
/// a large picture at [`scaled_size`]; our own refuse one past [`MAX_PIXELS`].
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

/// Any picture the system's decoder reads (JPEG and PNG too), at [`scaled_size`]: for a cover
/// larger than the window's own decoder keeps. `None` where the system has no decoder to ask
/// (Linux and the rest), for more than `max_input` bytes, or a picture that does not decode.
pub fn decode_scaled(bytes: &[u8], max_input: usize) -> Option<Picture> {
    if bytes.len() > max_input {
        return None;
    }
    // A PNG whose data cannot hold what its header declares, or a PNG or JPEG cut short: a
    // system decoder may give the missing rows as blank ones instead of refusing (see [`png`],
    // [`whole`]).
    if png::too_little_data(bytes) || whole::cut_short(bytes) {
        return None;
    }
    let picture = decode_system(bytes)?;
    let fine = fits(picture.width.into(), picture.height.into())
        && picture.rgba.len() as u64 == u64::from(picture.width) * u64::from(picture.height) * 4;
    fine.then_some(picture)
}

/// A cover as the system media controls take it (`lj_core::Artwork`: JPEG or PNG). A JPEG or
/// PNG is handed on as it is, the system's panel decoding it itself. WebP, GIF, BMP and HEIC,
/// which not every panel reads (MPRIS clients on Linux take a file of a kind they know), are
/// decoded here, bounded as [`decode`] is (so never larger than [`MAX_DECODED_BYTES`]), and
/// written as a PNG ([`png::encode`]). `None` for anything else, for a picture this system cannot
/// decode (WebP and HEIC on Linux), and for more than `max_input` bytes.
pub fn media_artwork(bytes: Vec<u8>, max_input: usize) -> Option<lj_core::Artwork> {
    if bytes.len() > max_input {
        return None;
    }
    let artwork = |bytes: Vec<u8>, mime: &str| lj_core::Artwork {
        bytes: std::sync::Arc::from(bytes),
        mime: mime.to_string(),
    };
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(artwork(bytes, "image/jpeg"));
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(artwork(bytes, "image/png"));
    }
    let picture = decode(&bytes, max_input)?;
    drop(bytes);
    Some(artwork(png::encode(&picture)?, "image/png"))
}

#[cfg(target_os = "macos")]
fn decode_system(bytes: &[u8]) -> Option<Picture> {
    macos::decode(bytes)
}

#[cfg(target_os = "windows")]
fn decode_system(bytes: &[u8]) -> Option<Picture> {
    windows::decode(bytes)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn decode_system(_bytes: &[u8]) -> Option<Picture> {
    None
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2 × 1 BMP, 24-bit, bottom-up: a red pixel and a blue one, the row padded to 8 bytes.
    fn bmp() -> Vec<u8> {
        let mut bmp = b"BM".to_vec();
        bmp.extend_from_slice(&(14u32 + 40 + 8).to_le_bytes());
        bmp.extend_from_slice(&[0; 4]);
        bmp.extend_from_slice(&(14u32 + 40).to_le_bytes());
        let mut info = [0u8; 40];
        info[0] = 40;
        info[4] = 2;
        info[8] = 1;
        info[12] = 1;
        info[14] = 24;
        bmp.extend_from_slice(&info);
        bmp.extend_from_slice(&[0, 0, 255, 255, 0, 0, 0, 0]);
        bmp
    }

    #[test]
    fn a_cover_the_panels_may_not_read_is_handed_on_as_a_png() {
        // BMP decodes on every system (our own decoder on Linux, the system's elsewhere).
        let art = media_artwork(bmp(), 1 << 20).expect("a cover");
        assert_eq!(art.mime, "image/png");
        let picture = png::tests::read_written(&art.bytes);
        assert_eq!((picture.width, picture.height), (2, 1));
        assert_eq!(picture.rgba, [255, 0, 0, 255, 0, 0, 255, 255]);
        // Bounded as any decode: more than the caller reads is refused.
        assert_eq!(media_artwork(bmp(), bmp().len() - 1), None);
    }

    #[test]
    fn a_jpeg_or_png_cover_is_handed_on_as_it_is() {
        let jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3, 0xFF, 0xD9];
        let art = media_artwork(jpeg.clone(), 1 << 20).unwrap();
        assert_eq!((&*art.bytes, art.mime.as_str()), (&jpeg[..], "image/jpeg"));
        let png = b"\x89PNG\r\n\x1a\n and the rest".to_vec();
        let art = media_artwork(png.clone(), 1 << 20).unwrap();
        assert_eq!((&*art.bytes, art.mime.as_str()), (&png[..], "image/png"));
        assert_eq!(media_artwork(jpeg, 4), None);
        // Not a picture, or one that does not decode.
        assert_eq!(media_artwork(b"not a picture".to_vec(), 1 << 20), None);
        assert_eq!(media_artwork(b"BM".to_vec(), 1 << 20), None);
    }
}
