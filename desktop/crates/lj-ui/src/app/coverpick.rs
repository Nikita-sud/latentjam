// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A picture picked for a cover, made into what is stored, by the phone's rules
//! (TagCoverPicker.kt, PlaylistCoverPicker.kt, CoverImport.android.kt `importCoverImage`):
//!
//! - a file that is empty or larger than 64 MiB is refused;
//! - for a track's tags, a PNG within 1000 × 1000 and under 500 KB keeps its picture byte for
//!   byte, without the chunks that are notes about it (`pngWithoutItsNotes`);
//! - every other picture is turned upright (its EXIF orientation), scaled so its longer side is
//!   at most 1000 (tags) or 768 (a playlist), laid on white and written as JPEG at quality 90
//!   (tags) or 88 (a playlist), which also drops its EXIF, the place where it was taken included.
//!
//! The phone decodes whatever its system decoder reads; the desktop reads JPEG and PNG (the image
//! codecs it carries), so any other kind of picture is refused here. A picked picture is decoded
//! as an embedded cover is (`covers::decode_within`), within the same limits: a side past 100 000
//! (PlaylistCoverPicker.kt `coverDecodeSample`) or a picture cut short is refused, and one larger
//! than 2048 is decoded scaled down to it (where the system cannot, only up to twice that).
//!
//! A playlist's cover is a JPEG of its own in the app's data folder, `playlist-covers/<uuid>.jpg`,
//! and the playlist names it; a backup carries no cover (lj-backup), as on the phone.

use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::hash::{BuildHasher as _, Hasher as _};
use std::io::{self, Cursor, Write as _};
use std::path::{Path, PathBuf};

use image::ImageDecoder as _;

/// TagCoverPicker.kt `TAG_COVER_MAX_EDGE`.
pub const TAG_COVER_MAX_EDGE: u32 = 1000;
/// TagCoverPicker.kt `TAG_COVER_JPEG_QUALITY`.
pub const TAG_COVER_JPEG_QUALITY: u8 = 90;
/// TagCoverPicker.kt `TAG_COVER_PNG_KEEP_BYTES`: a PNG under this keeps its picture.
pub const TAG_COVER_PNG_KEEP_BYTES: u64 = 500 * 1024;
/// PlaylistCoverPicker.kt `PLAYLIST_COVER_MAX_EDGE`.
pub const PLAYLIST_COVER_MAX_EDGE: u32 = 768;
/// CoverImport.android.kt `PLAYLIST_COVER_RULE`.
pub const PLAYLIST_COVER_JPEG_QUALITY: u8 = 88;
/// CoverImport.android.kt: a picked file larger than this is refused.
pub const MAX_PICKED_BYTES: u64 = 64 * 1024 * 1024;
/// PlaylistCoverPicker.kt `PLAYLIST_COVER_DIRECTORY`.
pub const PLAYLIST_COVER_DIRECTORY: &str = "playlist-covers";
/// PlaylistCoverPicker.kt `PLAYLIST_COVER_ORPHAN_AGE_MS`.
pub const PLAYLIST_COVER_ORPHAN_AGE_MS: i64 = 24 * 60 * 60 * 1000;
/// What the chooser offers: the kinds of picture the desktop can read.
pub const EXTENSIONS: [&str; 3] = ["jpg", "jpeg", "png"];

pub const JPEG: &str = "image/jpeg";
pub const PNG: &str = "image/png";

/// How a picked picture becomes a stored cover (CoverImport.android.kt `CoverImportRule`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rule {
    pub max_edge: u32,
    pub jpeg_quality: u8,
    pub keep_small_png: bool,
}

/// `TAG_COVER_RULE`.
pub const TAG_RULE: Rule = Rule {
    max_edge: TAG_COVER_MAX_EDGE,
    jpeg_quality: TAG_COVER_JPEG_QUALITY,
    keep_small_png: true,
};

/// `PLAYLIST_COVER_RULE`.
pub const PLAYLIST_RULE: Rule = Rule {
    max_edge: PLAYLIST_COVER_MAX_EDGE,
    jpeg_quality: PLAYLIST_COVER_JPEG_QUALITY,
    keep_small_png: false,
};

/// A cover ready to be stored: its bytes and what they are.
#[derive(Clone, PartialEq, Eq)]
pub struct Prepared {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
}

impl fmt::Debug for Prepared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Prepared({}, {} bytes)", self.mime, self.bytes.len())
    }
}

/// The picture in the file at `path` as `rule` stores it; `None` when it cannot be.
pub fn prepare_file(path: &Path, rule: &Rule) -> Option<Prepared> {
    let length = fs::metadata(path).ok()?.len();
    if length == 0 || length > MAX_PICKED_BYTES {
        return None;
    }
    prepare(&fs::read(path).ok()?, rule)
}

/// The picture `bytes` as `rule` stores it; `None` when it cannot be.
pub fn prepare(bytes: &[u8], rule: &Rule) -> Option<Prepared> {
    let length = bytes.len() as u64;
    if length == 0 || length > MAX_PICKED_BYTES {
        return None;
    }
    if rule.keep_small_png {
        if let Some((w, h)) = png_size(bytes) {
            if keeps_picked_png(w, h, length) {
                // One that cannot be walked takes the other path, like any larger picture.
                if let Some(clean) = png_without_its_notes(bytes) {
                    return Some(Prepared {
                        bytes: clean,
                        mime: PNG,
                    });
                }
            }
        }
    }
    let img = decode_upright(bytes)?;
    let (w, h) = img.dimensions();
    let edge = w.max(h);
    let img = if edge > rule.max_edge {
        let s = f64::from(rule.max_edge) / f64::from(edge);
        let side = |v: u32| ((f64::from(v) * s).round() as u32).clamp(1, rule.max_edge);
        image::imageops::resize(
            &img,
            side(w),
            side(h),
            image::imageops::FilterType::Triangle,
        )
    } else {
        img
    };
    let white = on_white(&img);
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, rule.jpeg_quality)
        .encode_image(&white)
        .ok()?;
    Some(Prepared {
        bytes: out,
        mime: JPEG,
    })
}

/// A JPEG or PNG decoded as every cover the window shows is decoded (`covers::decode_within`:
/// kept at most 2048 on its longer side, a larger one scaled down while it is decoded where the
/// system can, a side past 100 000 or a picture cut short refused), then turned as its EXIF says.
/// `None` for anything else. The turn is read from the header and done on the decoded picture,
/// which no system decoder has turned (ImageIO's and WIC's are asked for the pixels as stored).
fn decode_upright(bytes: &[u8]) -> Option<image::RgbaImage> {
    let format = image::guess_format(bytes).ok()?;
    if !matches!(format, image::ImageFormat::Jpeg | image::ImageFormat::Png) {
        return None;
    }
    let orientation = image::ImageReader::with_format(Cursor::new(bytes), format)
        .into_decoder()
        .ok()?
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let img = crate::covers::decode_within(bytes, MAX_PICKED_BYTES as usize)?;
    let mut img = image::DynamicImage::ImageRgba8(img);
    img.apply_orientation(orientation);
    Some(img.into_rgba8())
}

/// The picture laid on white (the phone draws it over `Color.WHITE` before the JPEG).
fn on_white(img: &image::RgbaImage) -> image::RgbImage {
    let (w, h) = img.dimensions();
    let mut out = image::RgbImage::new(w, h);
    for (o, i) in out.pixels_mut().zip(img.pixels()) {
        let a = u32::from(i[3]);
        let mix = |c: u8| ((u32::from(c) * a + 255 * (255 - a) + 127) / 255) as u8;
        *o = image::Rgb([mix(i[0]), mix(i[1]), mix(i[2])]);
    }
    out
}

/// A square preview of a stored cover, `px` a side with corners rounded at `radius` (device
/// pixels), as the window's covers are drawn.
pub fn preview(bytes: &[u8], px: u32, radius: f32) -> Option<Vec<u8>> {
    let img = decode_upright(bytes)?;
    Some(crate::covers::square(&img, px.max(1), radius))
}

/// Enough of a file to hold a PNG's signature and its IHDR width and height.
const PNG_HEAD_BYTES: usize = 24;
const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// The width and height a PNG's IHDR chunk states, or `None` when `head` is not the start of a
/// PNG (`pngSize`).
pub fn png_size(head: &[u8]) -> Option<(i32, i32)> {
    if head.len() < PNG_HEAD_BYTES || head[..8] != PNG_SIGNATURE || &head[12..16] != b"IHDR" {
        return None;
    }
    Some((be32(&head[16..20]) as i32, be32(&head[20..24]) as i32))
}

/// A PNG already within 1000 × 1000 and under 500 KB keeps its picture (`keepsPickedPng`).
pub fn keeps_picked_png(width: i32, height: i32, byte_size: u64) -> bool {
    let edge = 1..=TAG_COVER_MAX_EDGE as i32;
    edge.contains(&width)
        && edge.contains(&height)
        && (1..TAG_COVER_PNG_KEEP_BYTES).contains(&byte_size)
}

/// The chunks of a PNG that make its picture and its colours; every other one is a note about it.
const PNG_PICTURE_CHUNKS: [&[u8; 4]; 16] = [
    b"IHDR", b"PLTE", b"IDAT", b"IEND", b"tRNS", b"gAMA", b"cHRM", b"sRGB", b"iCCP", b"sBIT",
    b"bKGD", b"pHYs", b"cICP", b"acTL", b"fcTL", b"fdAT",
];

/// `png` without the chunks that are not its picture: text (tEXt, zTXt, iTXt), the time it was
/// saved, and whatever else an editor left (`pngWithoutItsNotes`). `None` for bytes that cannot
/// be walked chunk by chunk to their end, and for a PNG whose EXIF turns the picture: that one
/// is decoded and turned instead.
pub fn png_without_its_notes(png: &[u8]) -> Option<Vec<u8>> {
    png_size(png)?;
    let mut at = 8usize;
    let mut picture = false;
    let mut ended = false;
    let mut kept: Vec<(usize, usize)> = Vec::new();
    while at < png.len() {
        if ended || png.len() - at < 12 {
            return None;
        }
        let length = be32(&png[at..at + 4]) as usize;
        let next = at.checked_add(12)?.checked_add(length)?;
        if next > png.len() {
            return None;
        }
        let kind = &png[at + 4..at + 8];
        if kind == b"eXIf" && !exif_chunk_is_upright(png, at + 8, at + 8 + length) {
            return None;
        }
        if PNG_PICTURE_CHUNKS.iter().any(|c| c.as_slice() == kind) {
            kept.push((at, next));
        }
        if kind == b"IDAT" {
            picture = true;
        }
        if kind == b"IEND" {
            ended = true;
        }
        at = next;
    }
    if !ended || !picture {
        return None;
    }
    let size: usize = kept.iter().map(|(a, b)| b - a).sum();
    if size + 8 == png.len() {
        return Some(png.to_vec());
    }
    let mut out = Vec::with_capacity(8 + size);
    out.extend_from_slice(&png[..8]);
    for (a, b) in kept {
        out.extend_from_slice(&png[a..b]);
    }
    Some(out)
}

/// True when the `eXIf` payload at `[start, end)` is a well-formed TIFF header and IFD0 whose
/// Orientation (0x0112) is absent or 1 (`exifChunkIsUpright`).
fn exif_chunk_is_upright(bytes: &[u8], start: usize, end: usize) -> bool {
    if end > bytes.len() || end < start || end - start < 8 {
        return false;
    }
    let has_prefix = end - start >= 14 && &bytes[start..start + 6] == b"Exif\0\0";
    let tiff = if has_prefix { start + 6 } else { start };
    if end - tiff < 8 {
        return false;
    }
    let little = match &bytes[tiff..tiff + 4] {
        [b'I', b'I', 0x2A, 0x00] => true,
        [b'M', b'M', 0x00, 0x2A] => false,
        _ => return false,
    };
    let u16_at = |p: usize| {
        let (b0, b1) = (u32::from(bytes[p]), u32::from(bytes[p + 1]));
        if little {
            b0 | (b1 << 8)
        } else {
            (b0 << 8) | b1
        }
    };
    let u32_at = |p: usize| {
        let v = [bytes[p], bytes[p + 1], bytes[p + 2], bytes[p + 3]];
        u64::from(if little {
            u32::from_le_bytes(v)
        } else {
            u32::from_be_bytes(v)
        })
    };
    let ifd_offset = u32_at(tiff + 4);
    if ifd_offset < 8 || ifd_offset > (end - tiff - 2) as u64 {
        return false;
    }
    let ifd = tiff + ifd_offset as usize;
    let count = u16_at(ifd) as usize;
    if (ifd + 2 + count * 12 + 4) as u64 > end as u64 {
        return false;
    }
    for i in 0..count {
        let entry = ifd + 2 + i * 12;
        if u16_at(entry) == 0x0112 {
            let kind = u16_at(entry + 2);
            let n = u32_at(entry + 4);
            let orientation = match (kind, n) {
                (3, 1) => u64::from(u16_at(entry + 8)),
                (4, 1) => u32_at(entry + 8),
                _ => return false,
            };
            if orientation != 1 {
                return false;
            }
        }
    }
    true
}

// ----- playlist covers -----

/// A stored playlist cover's name: a random UUID and `.jpg` (`isPlaylistCoverReference`).
pub fn is_playlist_cover_reference(reference: &str) -> bool {
    let b = reference.as_bytes();
    b.len() == 40
        && reference.ends_with(".jpg")
        && b[..36].iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => matches!(c, b'0'..=b'9' | b'a'..=b'f'),
        })
}

pub fn playlist_cover_dir(data: &Path) -> PathBuf {
    data.join(PLAYLIST_COVER_DIRECTORY)
}

/// Where the cover a playlist names is, when it names one.
pub fn playlist_cover_path(data: &Path, reference: Option<&str>) -> Option<PathBuf> {
    reference
        .filter(|r| is_playlist_cover_reference(r))
        .map(|r| playlist_cover_dir(data).join(r))
}

/// A random version-4 UUID's text: the hashers std seeds from the system's randomness.
fn random_uuid() -> String {
    let word = |salt: u64| {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(salt);
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
        );
        h.finish()
    };
    let mut b = [0u8; 16];
    b[..8].copy_from_slice(&word(1).to_le_bytes());
    b[8..].copy_from_slice(&word(2).to_le_bytes());
    b[6] = (b[6] & 0x0F) | 0x40;
    b[8] = (b[8] & 0x3F) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// Writes `cover` into the playlist cover folder through a temporary file and a rename, so a
/// torn write never sits under a cover's name (`storeCover`); its reference.
pub fn store_playlist_cover(data: &Path, cover: &Prepared) -> io::Result<String> {
    let dir = playlist_cover_dir(data);
    fs::create_dir_all(&dir)?;
    for _ in 0..8 {
        let reference = format!("{}.jpg", random_uuid());
        let target = dir.join(&reference);
        if target.exists() {
            continue;
        }
        let pending = dir.join(format!(".{reference}.tmp"));
        let written = (|| {
            let mut f = fs::File::create(&pending)?;
            f.write_all(&cover.bytes)?;
            lj_core::atomic_file::sync(&f)?;
            fs::rename(&pending, &target)
        })();
        if written.is_err() {
            let _ = fs::remove_file(&pending);
        }
        written?;
        return Ok(reference);
    }
    Err(io::Error::other("no free cover name"))
}

/// Deletes a stored playlist cover; true when it is gone (`deletePlaylistCover`).
pub fn delete_playlist_cover(data: &Path, reference: &str) -> bool {
    let Some(path) = playlist_cover_path(data, Some(reference)) else {
        return false;
    };
    match fs::remove_file(&path) {
        Ok(()) => true,
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    }
}

/// One file of the playlist cover folder: its name and when it was written (0 when unknown).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredCover {
    pub reference: String,
    pub modified_ms: i64,
}

/// Every file in the playlist cover folder; empty when there is no folder yet.
pub fn stored_playlist_covers(data: &Path) -> Vec<StoredCover> {
    let Ok(entries) = fs::read_dir(playlist_cover_dir(data)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| StoredCover {
            reference: e.file_name().to_string_lossy().into_owned(),
            modified_ms: e
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as i64),
        })
        .collect()
}

/// The covers among `stored` that are left over: named by no playlist and written at least a day
/// before `now_ms`. A file that is not a cover, or whose age is unknown, is never one
/// (`orphanPlaylistCovers`).
pub fn orphan_playlist_covers(
    stored: &[StoredCover],
    referenced: &HashSet<String>,
    now_ms: i64,
) -> Vec<String> {
    stored
        .iter()
        .filter(|c| {
            is_playlist_cover_reference(&c.reference)
                && !referenced.contains(&c.reference)
                && c.modified_ms > 0
                && now_ms - c.modified_ms >= PLAYLIST_COVER_ORPHAN_AGE_MS
        })
        .map(|c| c.reference.clone())
        .collect()
}

/// Removes the covers no playlist names any more, once per start (`sweepOrphanPlaylistCovers`):
/// a delete that Undo could still take back, or a restore that left a playlist out, leaves its
/// picture behind. `referenced` is `None` when the playlists could not all be read: then nothing
/// is nobody's.
pub fn sweep_orphan_playlist_covers(data: &Path, referenced: Option<HashSet<String>>, now_ms: i64) {
    let Some(referenced) = referenced else {
        return;
    };
    for r in orphan_playlist_covers(&stored_playlist_covers(data), &referenced, now_ms) {
        delete_playlist_cover(data, &r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = (body.len() as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        // The CRC is not checked by the walk; the decoder below checks real files.
        out.extend_from_slice(&[0; 4]);
        out
    }

    fn png_encoded(w: u32, h: u32, alpha: u8) -> Vec<u8> {
        let mut img = image::RgbaImage::new(w, h);
        for (x, y, p) in img.enumerate_pixels_mut() {
            *p = image::Rgba([(x % 256) as u8, (y % 256) as u8, 90, alpha]);
        }
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    /// A real PNG with a text chunk put before its pixels.
    fn png_with_text(w: u32, h: u32) -> Vec<u8> {
        let png = png_encoded(w, h, 255);
        // Signature, then IHDR (8 + 13 + 4 bytes).
        let at = 8 + 25;
        let mut out = png[..at].to_vec();
        out.extend(chunk(b"tEXt", b"Author\0Somebody at home"));
        out.extend_from_slice(&png[at..]);
        out
    }

    fn jpeg_encoded(w: u32, h: u32) -> Vec<u8> {
        let mut img = image::RgbImage::new(w, h);
        for (x, _, p) in img.enumerate_pixels_mut() {
            *p = if x < w / 2 {
                image::Rgb([220, 20, 20])
            } else {
                image::Rgb([20, 20, 220])
            };
        }
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95)
            .encode_image(&img)
            .unwrap();
        out
    }

    /// `jpeg` with an EXIF APP1 segment saying `orientation`, right after its SOI.
    fn with_orientation(jpeg: &[u8], orientation: u16) -> Vec<u8> {
        let mut tiff = b"MM\0\x2A\0\0\0\x08".to_vec();
        tiff.extend_from_slice(&1u16.to_be_bytes());
        tiff.extend_from_slice(&0x0112u16.to_be_bytes());
        tiff.extend_from_slice(&3u16.to_be_bytes());
        tiff.extend_from_slice(&1u32.to_be_bytes());
        tiff.extend_from_slice(&orientation.to_be_bytes());
        tiff.extend_from_slice(&[0, 0]);
        tiff.extend_from_slice(&[0; 4]);
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend(tiff);
        let mut out = jpeg[..2].to_vec();
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
        out.extend(app1);
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    fn dims(bytes: &[u8]) -> (u32, u32) {
        image::load_from_memory(bytes)
            .unwrap()
            .into_rgb8()
            .dimensions()
    }

    #[test]
    fn a_small_png_keeps_its_picture_without_its_notes() {
        let png = png_with_text(40, 30);
        let out = prepare(&png, &TAG_RULE).unwrap();
        assert_eq!(out.mime, PNG);
        assert!(out.bytes.len() < png.len());
        assert!(!out.bytes.windows(4).any(|w| w == b"tEXt"));
        // The pixels are the picked file's, untouched.
        assert_eq!(
            image::load_from_memory(&out.bytes).unwrap().into_rgba8(),
            image::load_from_memory(&png_encoded(40, 30, 255))
                .unwrap()
                .into_rgba8()
        );
        // A PNG with nothing to drop is kept byte for byte.
        let plain = png_encoded(40, 30, 255);
        assert_eq!(prepare(&plain, &TAG_RULE).unwrap().bytes, plain);
    }

    #[test]
    fn the_phones_png_limits() {
        assert!(keeps_picked_png(1000, 1000, TAG_COVER_PNG_KEEP_BYTES - 1));
        assert!(!keeps_picked_png(1001, 10, 100));
        assert!(!keeps_picked_png(10, 1001, 100));
        assert!(!keeps_picked_png(0, 10, 100));
        assert!(!keeps_picked_png(10, 10, TAG_COVER_PNG_KEEP_BYTES));
        assert!(!keeps_picked_png(10, 10, 0));
    }

    #[test]
    fn a_large_png_becomes_a_jpeg_of_at_most_a_thousand() {
        let png = png_encoded(1200, 600, 255);
        let out = prepare(&png, &TAG_RULE).unwrap();
        assert_eq!(out.mime, JPEG);
        assert_eq!(dims(&out.bytes), (1000, 500));
        // The playlist's rule: 768, and never the PNG itself.
        let small = png_encoded(40, 30, 255);
        let pl = prepare(&small, &PLAYLIST_RULE).unwrap();
        assert_eq!(pl.mime, JPEG);
        assert_eq!(dims(&pl.bytes), (40, 30));
        assert_eq!(
            dims(&prepare(&png, &PLAYLIST_RULE).unwrap().bytes),
            (768, 384)
        );
    }

    #[test]
    fn a_transparent_picture_is_laid_on_white() {
        let png = png_encoded(1100, 20, 0);
        let out = prepare(&png, &TAG_RULE).unwrap();
        let img = image::load_from_memory(&out.bytes).unwrap().into_rgb8();
        assert!(img.pixels().all(|p| p.0.iter().all(|&c| c > 245)), "white");
    }

    #[test]
    fn a_turned_photo_is_stood_upright_and_loses_its_exif() {
        let jpeg = with_orientation(&jpeg_encoded(60, 20), 6);
        let out = prepare(&jpeg, &TAG_RULE).unwrap();
        assert_eq!(out.mime, JPEG);
        // Orientation 6: turned 90° clockwise, so 60 × 20 shows as 20 × 60.
        assert_eq!(dims(&out.bytes), (20, 60));
        assert!(!out.bytes.windows(6).any(|w| w == b"Exif\0\0"));
        let upright = prepare(&with_orientation(&jpeg_encoded(60, 20), 1), &TAG_RULE).unwrap();
        assert_eq!(dims(&upright.bytes), (60, 20));
    }

    #[test]
    fn a_png_whose_exif_turns_it_is_decoded_instead() {
        let mut exif = b"MM\0\x2A\0\0\0\x08".to_vec();
        exif.extend_from_slice(&1u16.to_be_bytes());
        exif.extend_from_slice(&0x0112u16.to_be_bytes());
        exif.extend_from_slice(&3u16.to_be_bytes());
        exif.extend_from_slice(&1u32.to_be_bytes());
        exif.extend_from_slice(&[0, 3, 0, 0]);
        exif.extend_from_slice(&[0; 4]);
        let png = png_encoded(10, 10, 255);
        let at = 8 + 25;
        let mut turned = png[..at].to_vec();
        turned.extend(chunk(b"eXIf", &exif));
        turned.extend_from_slice(&png[at..]);
        assert_eq!(png_without_its_notes(&turned), None);
        // Upright EXIF is a note like any other.
        let upright_exif = [&exif[..18], &[0, 1, 0, 0], &exif[22..]].concat();
        let mut upright = png[..at].to_vec();
        upright.extend(chunk(b"eXIf", &upright_exif));
        upright.extend_from_slice(&png[at..]);
        assert_eq!(png_without_its_notes(&upright).unwrap(), png);
    }

    #[test]
    fn what_is_not_a_jpeg_or_png_is_refused() {
        assert_eq!(prepare(b"", &TAG_RULE), None);
        assert_eq!(prepare(b"GIF89a not really", &TAG_RULE), None);
        assert_eq!(prepare(&[0x89, b'P', b'N', b'G'], &TAG_RULE), None);
        // A PNG cut short is neither kept nor decoded.
        let png = png_encoded(20, 20, 255);
        assert_eq!(prepare(&png[..png.len() - 30], &TAG_RULE), None);
    }

    #[test]
    fn a_picked_picture_is_bounded_as_an_embedded_cover_is() {
        // Past 100 000 on a side: refused on its header alone, as a cover in a file is.
        let mut huge = png_encoded(1, 1, 255);
        huge[16..20].copy_from_slice(&120_000u32.to_be_bytes());
        huge[20..24].copy_from_slice(&120_000u32.to_be_bytes());
        assert_eq!(prepare(&huge, &TAG_RULE), None);
        assert_eq!(prepare(&huge, &PLAYLIST_RULE), None);
        // Larger than the window keeps (2048): decoded scaled down, then to the rule's edge.
        let wide = png_encoded(2500, 100, 255);
        assert_eq!(dims(&prepare(&wide, &TAG_RULE).unwrap().bytes), (1000, 40));
        // Turned as its EXIF says after the decode that scaled it (2500 x 100 kept as 2048 x 82,
        // stood up as 82 x 2048, then 1000 on its longer side), on every decoder: no system
        // decoder turns it first.
        let turned = with_orientation(&jpeg_encoded(2500, 100), 6);
        assert_eq!(
            dims(&prepare(&turned, &TAG_RULE).unwrap().bytes),
            (40, 1000)
        );
    }

    #[test]
    fn a_picked_picture_cut_short_is_refused() {
        // A JPEG decodes cut short (the decoder gives the missing rows grey): refused instead,
        // small or large, for either rule.
        for (w, h) in [(300, 200), (2500, 100)] {
            let jpeg = jpeg_encoded(w, h);
            assert!(prepare(&jpeg, &TAG_RULE).is_some());
            let cut = &jpeg[..jpeg.len() * 2 / 3];
            assert_eq!(prepare(cut, &TAG_RULE), None, "{w} x {h}");
            assert_eq!(prepare(cut, &PLAYLIST_RULE), None, "{w} x {h}");
            assert_eq!(preview(cut, 24, 4.0), None);
        }
        // A large PNG cut by a few bytes, far less than its data could ever be shrunk.
        let png = png_encoded(2500, 100, 255);
        assert_eq!(prepare(&png[..png.len() - 20], &PLAYLIST_RULE), None);
        // A whole JPEG with bytes after its end is whole.
        let mut trailing = jpeg_encoded(300, 200);
        trailing.extend_from_slice(b"\0\0 left by an editor");
        assert_eq!(
            dims(&prepare(&trailing, &TAG_RULE).unwrap().bytes),
            (300, 200)
        );
    }

    #[test]
    fn playlist_cover_references_are_the_phones() {
        let r = format!("{}.jpg", random_uuid());
        assert!(is_playlist_cover_reference(&r), "{r}");
        assert_ne!(random_uuid(), random_uuid());
        assert!(!is_playlist_cover_reference("../../etc/passwd"));
        assert!(!is_playlist_cover_reference(
            "0123456789ab-cdef-0123-4567-89abcdef0123.jpg"
        ));
        assert!(!is_playlist_cover_reference(
            "01234567-89AB-cdef-0123-456789abcdef.jpg"
        ));
        assert!(!is_playlist_cover_reference(
            "01234567-89ab-cdef-0123-456789abcdef.png"
        ));
    }

    #[test]
    fn covers_are_stored_deleted_and_swept_by_age() {
        let data = std::env::temp_dir().join(format!("lj-coverpick-{}", std::process::id()));
        let _ = fs::remove_dir_all(&data);
        let cover = prepare(&png_encoded(30, 30, 255), &PLAYLIST_RULE).unwrap();
        let a = store_playlist_cover(&data, &cover).unwrap();
        let b = store_playlist_cover(&data, &cover).unwrap();
        assert_ne!(a, b);
        let path = playlist_cover_path(&data, Some(&a)).unwrap();
        assert_eq!(fs::read(&path).unwrap(), cover.bytes);
        let stored = stored_playlist_covers(&data);
        assert_eq!(stored.len(), 2, "no temporary file stays: {stored:?}");
        let now = stored.iter().map(|c| c.modified_ms).max().unwrap();
        let named: HashSet<String> = [a.clone()].into_iter().collect();
        // Young covers stay; a day later the one nobody names goes.
        assert!(orphan_playlist_covers(&stored, &named, now).is_empty());
        let later = now + PLAYLIST_COVER_ORPHAN_AGE_MS;
        assert_eq!(
            orphan_playlist_covers(&stored, &named, later),
            std::slice::from_ref(&b)
        );
        // Unknown age, or not a cover's name: never.
        let odd = [
            StoredCover {
                reference: b.clone(),
                modified_ms: 0,
            },
            StoredCover {
                reference: "notes.txt".into(),
                modified_ms: 1,
            },
        ];
        assert!(orphan_playlist_covers(&odd, &HashSet::new(), later).is_empty());
        // Playlists that could not be read: nothing is swept.
        sweep_orphan_playlist_covers(&data, None, later);
        assert_eq!(stored_playlist_covers(&data).len(), 2);
        sweep_orphan_playlist_covers(&data, Some(named), later);
        assert_eq!(
            stored_playlist_covers(&data)
                .into_iter()
                .map(|c| c.reference)
                .collect::<Vec<_>>(),
            std::slice::from_ref(&a)
        );
        assert!(delete_playlist_cover(&data, &a));
        assert!(delete_playlist_cover(&data, &a), "already gone");
        assert!(!delete_playlist_cover(&data, "x.jpg"));
        fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn a_preview_is_square() {
        let cover = prepare(&png_encoded(50, 30, 255), &TAG_RULE).unwrap();
        assert_eq!(preview(&cover.bytes, 24, 4.0).unwrap().len(), 24 * 24 * 4);
        assert_eq!(preview(b"nothing", 24, 4.0), None);
    }
}
