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
//! panic; a picture cut short (JPEG, PNG, GIF, BMP or WebP) is `None` too, never one with blank
//! rows ([`whole`]), whichever decoder would have read it.
//! Decoding takes a while: call it off the window's thread.

pub mod bmp;
pub mod gif;
#[cfg(target_os = "macos")]
mod macos;
pub mod png;
pub mod shrink;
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

/// The longest side of a cover made for the system media controls ([`media_artwork`]), which
/// draw it small: a panel's thumbnail, a notification, a lock screen. None of the three systems
/// gives a size it draws at: Windows' `SystemMediaTransportControlsDisplayUpdater.Thumbnail`
/// takes a stream of any size, MPRIS' `mpris:artUrl` names a file of any size, and macOS'
/// `MPMediaItemArtwork` asks its handler for an image at whatever size the panel wants. 512 is
/// what Chromium asks of a page's artwork for its media notification
/// (`kMediaSessionNotificationArtworkDesiredSize`, components/media_message_center/
/// media_notification_constants.cc) and Chrome on Android's notification target (512 × 512,
/// web.dev's Media Session article). At it the PNG written ([`png::encode`], stored, not
/// compressed) is at most about 1 MiB, not the 16 MiB of a full-size cover.
pub const MEDIA_EDGE: u32 = 512;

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
    decode_with(bytes, max_input, decode_kind)
}

/// [`decode`] through `decoder`: this system's ([`decode_kind`]), or in the tests our own
/// decoders as Linux has them ([`decode_own`]), which then run on every system.
fn decode_with(
    bytes: &[u8],
    max_input: usize,
    decoder: fn(Kind, &[u8]) -> Option<Picture>,
) -> Option<Picture> {
    if bytes.len() > max_input {
        return None;
    }
    let kind = sniff(bytes)?;
    // A picture cut short: the system's decoders may give its missing rows blank, ours leaves a
    // GIF's transparent (see [`whole`]).
    if whole::cut_short(bytes) {
        return None;
    }
    let picture = decoder(kind, bytes)?;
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
/// PNG is handed on as it is, the system's panel decoding it itself, once its structure shows it
/// whole (a cut one, whose missing rows a panel's decoder may draw blank, is no cover: [`whole`],
/// [`png::too_little_data`]). WebP, GIF, BMP and HEIC, which not every panel reads (MPRIS
/// clients on Linux take a file of a kind they know), are decoded here, bounded as [`decode`] is,
/// made no larger than [`MEDIA_EDGE`] on their longer side ([`shrink`]) and written as a PNG
/// ([`png::encode`]). `None` for anything else, for a picture this system cannot decode (WebP and
/// HEIC on Linux), and for more than `max_input` bytes.
pub fn media_artwork(bytes: Vec<u8>, max_input: usize) -> Option<lj_core::Artwork> {
    if bytes.len() > max_input {
        return None;
    }
    let artwork = |bytes: Vec<u8>, mime: &str| lj_core::Artwork {
        bytes: std::sync::Arc::from(bytes),
        mime: mime.to_string(),
    };
    let jpeg = bytes.starts_with(&[0xFF, 0xD8, 0xFF]);
    let png = bytes.starts_with(b"\x89PNG\r\n\x1a\n");
    if jpeg || png {
        if png::too_little_data(&bytes) || whole::cut_short(&bytes) {
            return None;
        }
        let mime = if jpeg { "image/jpeg" } else { "image/png" };
        return Some(artwork(bytes, mime));
    }
    let picture = decode(&bytes, max_input)?;
    drop(bytes);
    let picture = shrink::within(picture, MEDIA_EDGE)?;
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
    decode_own(kind, bytes)
}

/// Our own decoders: Linux's (and any other system's) only ones.
#[cfg(any(test, not(any(target_os = "macos", target_os = "windows"))))]
fn decode_own(kind: Kind, bytes: &[u8]) -> Option<Picture> {
    match kind {
        Kind::Bmp => bmp::decode(bytes),
        Kind::Gif => gif::decode(bytes),
        // No decoder of ours for these, and nothing system-wide to ask.
        Kind::WebP | Kind::Heif => None,
    }
}

/// The synthetic BMPs, GIFs and WebPs the integration tests build, shared with the tests here.
#[cfg(test)]
#[path = "../../tests/pictures_support/mod.rs"]
mod test_pictures;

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

    /// A JPEG in structure only (SOI, APP0, a scan of two bytes, EOI): the panel gets its bytes,
    /// nothing here decodes them.
    const JPEG: &[u8] = &[
        0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 1, 2, 0xFF, 0xDA, 0, 2, 0x12, 0x34, 0xFF, 0xD9,
    ];

    fn small_png() -> Vec<u8> {
        png::encode(&Picture {
            width: 3,
            height: 2,
            rgba: [10, 20, 30, 255].repeat(6),
        })
        .unwrap()
    }

    #[test]
    fn a_jpeg_or_png_cover_is_handed_on_as_it_is() {
        let art = media_artwork(JPEG.to_vec(), 1 << 20).unwrap();
        assert_eq!((&*art.bytes, art.mime.as_str()), (JPEG, "image/jpeg"));
        let png = small_png();
        let art = media_artwork(png.clone(), 1 << 20).unwrap();
        assert_eq!((&*art.bytes, art.mime.as_str()), (&png[..], "image/png"));
        assert_eq!(media_artwork(JPEG.to_vec(), 4), None);
        // Bytes after the end are the file's own business.
        let mut more = JPEG.to_vec();
        more.extend_from_slice(b"leftovers");
        assert!(media_artwork(more, 1 << 20).is_some());
        // Not a picture, or one that does not decode.
        assert_eq!(media_artwork(b"not a picture".to_vec(), 1 << 20), None);
        assert_eq!(media_artwork(b"BM".to_vec(), 1 << 20), None);
    }

    #[test]
    fn a_cut_jpeg_or_png_cover_is_no_cover() {
        // Cut anywhere past its first three bytes (what tells it is a JPEG at all).
        for len in 3..JPEG.len() {
            assert_eq!(media_artwork(JPEG[..len].to_vec(), 1 << 20), None, "{len}");
        }
        let png = small_png();
        for len in [9, 20, png.len() / 2, png.len() - 12, png.len() - 1] {
            assert_eq!(media_artwork(png[..len].to_vec(), 1 << 20), None, "{len}");
        }
        // Whole in its chunks, but its data cannot hold the rows its header declares.
        let mut big = png.clone();
        big[16..24].copy_from_slice(&[0, 0, 0x10, 0, 0, 0, 0x10, 0]);
        let crc = png::crc32(&big[12..29]);
        big[29..33].copy_from_slice(&crc.to_be_bytes());
        assert!(png::too_little_data(&big) && !whole::cut_short(&big));
        assert_eq!(media_artwork(big, 1 << 20), None);
    }

    use test_pictures as support;

    /// A GIF, BMP or WebP of the tests, with the cuts it is tried at (each inside what a cover
    /// needs: a GIF's first image, a BMP's rows before the last one's padding, a WebP's chunks).
    struct Case {
        name: &'static str,
        file: Vec<u8>,
        cuts: Vec<usize>,
        kind: Kind,
    }

    fn cases() -> Vec<Case> {
        let (w, h) = (13usize, 7usize);
        let rgba = support::pattern(w, h, 3);
        let table: Vec<[u8; 3]> = (0..16u8).map(|i| [i * 16, 255 - i * 9, i]).collect();
        let indices: Vec<u8> = (0..w * h).map(|i| (i * 5 % 16) as u8).collect();
        let noise: Vec<u8> = {
            let mut r = support::Rng(7);
            (0..90 * 60).map(|_| (r.next() % 16) as u8).collect()
        };
        let image = |indices, w, h| support::GifImage {
            left: 0,
            top: 0,
            w,
            h,
            indices,
            local: None,
            interlaced: false,
            transparent: None,
        };
        let files = [
            (
                "bmp 24-bit",
                support::bmp(w, h, support::BmpPixels::Rgb24(&rgba), false),
                Kind::Bmp,
                // Rows of 39 bytes padded to 40: the last byte may go.
                2,
            ),
            (
                "bmp 8-bit",
                support::bmp(
                    w,
                    h,
                    support::BmpPixels::Indexed {
                        bits: 8,
                        palette: &table,
                        indices: &indices,
                    },
                    true,
                ),
                Kind::Bmp,
                // Rows of 13 bytes padded to 16.
                4,
            ),
            (
                "gif",
                support::gif((13, 7), Some(&table), &[image(&indices, 13, 7)]),
                Kind::Gif,
                // The trailer is not needed; the empty sub-block before it is.
                2,
            ),
            (
                "gif of noise",
                support::gif((90, 60), Some(&table), &[image(&noise, 90, 60)]),
                Kind::Gif,
                2,
            ),
            (
                "webp",
                support::webp_solid(5, 3, [200, 30, 90, 255]),
                Kind::WebP,
                2,
            ),
        ];
        files
            .into_iter()
            .map(|(name, file, kind, last)| {
                let len = file.len();
                // Past the twelve bytes that tell the kind (a WebP's RIFF header).
                let mut cuts: Vec<usize> = [20, len / 3, len / 2, len - last]
                    .into_iter()
                    .filter(|&c| c >= 12)
                    .collect();
                cuts.dedup();
                Case {
                    name,
                    cuts,
                    file,
                    kind,
                }
            })
            .collect()
    }

    /// Whether this system's decoder reads `kind`: BMP and GIF everywhere, WebP on macOS, and on
    /// Windows where its codec is installed (`None`: maybe).
    fn system_reads(kind: Kind) -> Option<bool> {
        match kind {
            Kind::Bmp | Kind::Gif => Some(true),
            _ if cfg!(target_os = "macos") => Some(true),
            _ if cfg!(target_os = "windows") => None,
            _ => Some(false),
        }
    }

    #[test]
    fn a_whole_gif_bmp_or_webp_is_read_on_every_decoder() {
        for case in cases() {
            let Case {
                name, file, kind, ..
            } = case;
            assert_eq!(sniff(&file), Some(kind), "{name}");
            assert!(!whole::cut_short(&file), "{name}");
            // Our own decoders, as on Linux: BMP and GIF; no WebP of ours.
            let own = decode_with(&file, 1 << 20, decode_own);
            assert_eq!(own.is_some(), kind != Kind::WebP, "{name}");
            // This system's decoder, and the media controls' PNG made from it.
            let system = decode(&file, 1 << 20);
            let art = media_artwork(file.clone(), 1 << 20);
            match system_reads(kind) {
                Some(reads) => {
                    assert_eq!(system.is_some(), reads, "{name}");
                    assert_eq!(art.is_some(), reads, "{name}");
                }
                None => assert_eq!(system.is_some(), art.is_some(), "{name}"),
            }
            if let Some(art) = art {
                assert_eq!(art.mime, "image/png", "{name}");
                assert!(!whole::cut_short(&art.bytes), "{name}");
            }
        }
    }

    #[test]
    fn a_cut_gif_bmp_or_webp_is_no_picture_on_every_decoder() {
        for case in cases() {
            for &cut in &case.cuts {
                let (name, part) = (case.name, &case.file[..cut]);
                assert!(whole::cut_short(part), "{name} cut at {cut}");
                assert_eq!(decode_with(part, 1 << 20, decode_own), None, "{name} {cut}");
                assert_eq!(decode(part, 1 << 20), None, "{name} cut at {cut}");
                assert_eq!(decode_scaled(part, 1 << 20), None, "{name} cut at {cut}");
                assert_eq!(media_artwork(part.to_vec(), 1 << 20), None, "{name} {cut}");
            }
        }
        // Our GIF decoder alone would show the rows it has, the rest transparent.
        let noise = cases().swap_remove(3);
        assert!(gif::decode(&noise.file[..noise.file.len() / 2]).is_some());
    }

    /// The bound of a PNG [`png::encode`] writes for a picture of `w` × `h`, RGBA: signature,
    /// IHDR, the IDAT's frame, the zlib header and check sum, the rows, five bytes per stored
    /// block, IEND.
    fn png_bound(w: u64, h: u64) -> u64 {
        let raw = h * (w * 4 + 1);
        8 + 25 + 12 + 2 + 4 + raw + raw.div_ceil(0xFFFF) * 5 + 12
    }

    #[test]
    fn the_media_controls_get_a_cover_no_larger_than_they_draw() {
        assert_eq!(MEDIA_EDGE, 512);
        // Each half its own colour (top red, bottom blue; left and right told apart too), so a
        // shrink that turned or mirrored the picture would show.
        let halves = |w: usize, h: usize| -> Vec<u8> {
            (0..w * h)
                .flat_map(|i| {
                    let (x, y) = (i % w, i / w);
                    [
                        if y < h / 2 { 220 } else { 10 },
                        if x < w / 2 { 200 } else { 40 },
                        if y < h / 2 { 10 } else { 230 },
                        255,
                    ]
                })
                .collect()
        };
        for ((w, h), want) in [
            ((1000, 600), (512, 307)),
            ((300, 900), (171, 512)),
            ((3000, 40), (512, 7)),
            ((200, 100), (200, 100)),
        ] {
            let rgba = halves(w, h);
            let file = support::bmp(w, h, support::BmpPixels::Rgb24(&rgba), false);
            let art = media_artwork(file, 16 << 20).expect("a cover");
            let got = png::tests::read_written(&art.bytes);
            assert_eq!((got.width, got.height), want, "{w} x {h}");
            // The proportions kept, to the rounding of a side.
            let ratio = w as f64 / h as f64;
            let (gw, gh) = (f64::from(got.width), f64::from(got.height));
            assert!(
                (gw / gh - ratio).abs() <= ratio / gh.min(gw) + 1e-9,
                "{w} x {h}"
            );
            assert!(art.bytes.len() as u64 <= png_bound(want.0.into(), want.1.into()));
            let at = |x: u32, y: u32| {
                let i = ((y * got.width + x) * 4) as usize;
                [got.rgba[i], got.rgba[i + 1], got.rgba[i + 2]]
            };
            let (gw, gh) = (got.width, got.height);
            if gh >= 4 {
                let (top, bottom) = (at(gw / 4, gh / 4), at(gw / 4, gh * 3 / 4));
                assert!(top[0] > 200 && top[2] < 30, "{w} x {h}: {top:?}");
                assert!(bottom[0] < 30 && bottom[2] > 200, "{w} x {h}: {bottom:?}");
            }
            let (left, right) = (at(gw / 8, 0), at(gw * 7 / 8, 0));
            assert!(
                left[1] > 190 && right[1] < 50,
                "{w} x {h}: {left:?} {right:?}"
            );
        }
    }

    #[test]
    fn the_largest_cover_makes_a_png_of_about_a_mebibyte() {
        // A 2048 x 2048 cover with transparency, the most any decode gives (16 MiB of RGBA):
        // its PNG for the media controls was 16 MiB, now it is the bound of 512 x 512 RGBA.
        let (w, h) = (2048usize, 2048usize);
        let mut rgba = support::pattern(w, h, 11);
        for (i, p) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            p[3] = (i % 7 * 40) as u8;
        }
        let file = support::bmp(w, h, support::BmpPixels::Rgba32(&rgba), true);
        let art = media_artwork(file, 32 << 20).expect("a cover");
        let got = png::tests::read_written(&art.bytes);
        assert_eq!((got.width, got.height), (512, 512));
        let bound = png_bound(512, 512);
        assert!(
            art.bytes.len() as u64 <= bound,
            "{} > {bound}",
            art.bytes.len()
        );
        assert!(bound < 1_100_000);
    }
}
