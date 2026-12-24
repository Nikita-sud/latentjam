// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! One question about a cover picture, answered from its structure alone: does the file reach
//! its end, or was it cut short? Asked of JPEG, PNG, GIF, BMP and WebP.
//!
//! The decoders do not all refuse a cut picture. Tried on this project's own synthetic files cut
//! in half: macOS' ImageIO gives a cut JPEG's missing rows grey and a cut PNG's black, Windows'
//! WIC gives them empty, and the `image` crate's JPEG decoder gives them grey (its PNG decoder
//! refuses); our own GIF decoder leaves a cut GIF's missing rows transparent, as browsers show a
//! GIF still loading. A cover with a blank lower part is worse than the placeholder, so a
//! picture whose structure ends early is refused before any decoder is asked.
//!
//! - PNG: the chain of chunks, each its length, type, body and check sum, must reach `IEND`
//!   with every chunk wholly inside the file.
//! - JPEG: the chain of markers must reach `EOI`. A segment's length covers its body (an
//!   embedded thumbnail in an APP segment is skipped whole); after each scan header the
//!   compressed data is read up to the next marker, which in that data is a `0xFF` followed by
//!   neither `0x00` (a stuffed `0xFF`) nor a restart marker (`0xD0`–`0xD7`), so a progressive
//!   JPEG's later scans are found as any other segment.
//! - GIF: the blocks (extensions, each a label and its data sub-blocks; image descriptors with
//!   their colour tables) must reach the end of the first image's data, the empty sub-block
//!   after its LZW codes. That image is the cover (every decoder here shows the first frame), so
//!   what follows it (later frames, the trailer) is not needed: a GIF without its trailer is
//!   whole, as decoders show it.
//! - BMP: the pixels the headers declare must be in the file: every row of an uncompressed or
//!   bit-field bitmap (the last row's padding to four bytes may be missing, which writers do and
//!   decoders allow), a run-length bitmap's runs up to its end-of-bitmap code (or its last row),
//!   an embedded JPEG or PNG judged as one. The file is taken as a BMP only once its info
//!   header's size is one the format has: "BM" alone is too short a mark to judge anything else
//!   by.
//! - WebP: the RIFF container, whose header gives its size, must be wholly in the file, and every
//!   chunk in it too (the image's `VP8 ` or `VP8L`, an animation's frames, the extras). A missing
//!   pad byte after an odd-sized last chunk is not counted as a cut.
//!
//! What a whole file may carry is never refused: bytes after `IEND`, `EOI`, the GIF's first
//! image or the RIFF container (a second picture of an MPO, an editor's leftovers) are not looked
//! at, and what the walk does not understand (no `0xFF` where a marker belongs, a segment length
//! below its own two bytes, an unknown GIF block, a BMP header or compression it does not know)
//! is left to the decoder, which judges damage better. Only a chain that runs past the last byte
//! is "cut". A JPEG written without its `EOI` is counted as cut: from its bytes it cannot be told
//! from one cut right after its last scan.
//!
//! The walk reads the bytes in place and allocates nothing; the parts that are not jumps are the
//! search for markers through a JPEG's compressed data and the reading of a run-length BMP's
//! codes, each a single pass over them.

/// Whether `bytes` is a PNG, JPEG, GIF, BMP or WebP that ends before its structure does.
/// `false` for a whole one and for anything else: that is for the decoder to judge.
pub fn cut_short(bytes: &[u8]) -> bool {
    if let Some(cut) = png_or_jpeg_cut(bytes) {
        return cut;
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return gif_cut(bytes);
    }
    if bytes.starts_with(b"BM") {
        return bmp_cut(bytes);
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return webp_cut(bytes);
    }
    false
}

/// The same of a PNG or JPEG alone; `None` for anything else.
fn png_or_jpeg_cut(bytes: &[u8]) -> Option<bool> {
    if let Some(rest) = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n") {
        return Some(png_cut(rest));
    }
    bytes.strip_prefix(&[0xFF, 0xD8]).map(jpeg_cut)
}

/// The chunks after a PNG's signature: whether the chain stops before `IEND`.
fn png_cut(rest: &[u8]) -> bool {
    let mut at = 0usize;
    loop {
        // Length, type, then (after the body) the check sum: twelve bytes around every body.
        let Some(head) = rest.get(at..at + 8) else {
            return true;
        };
        let length = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let Some(end) = at.checked_add(12).and_then(|e| e.checked_add(length)) else {
            return true;
        };
        if end > rest.len() {
            return true;
        }
        if &head[4..8] == b"IEND" {
            return false;
        }
        at = end;
    }
}

/// The markers after a JPEG's start of image: whether the chain stops before `EOI`.
fn jpeg_cut(rest: &[u8]) -> bool {
    let mut at = 0usize;
    loop {
        // A marker: one 0xFF or more (the extra ones are fill the format allows), then its code.
        match rest.get(at) {
            None => return true,
            Some(0xFF) => {}
            // Not a marker where one belongs: damage, not a cut, for the decoder to judge.
            Some(_) => return false,
        }
        while rest.get(at) == Some(&0xFF) {
            at += 1;
        }
        let Some(&code) = rest.get(at) else {
            return true;
        };
        at += 1;
        match code {
            // End of image: everything after it is not this picture's.
            0xD9 => return false,
            // The markers that stand alone, without a length: restart, TEM, and a stray start of
            // image (which decoders pass over). 0x00 here is a stuffed byte out of place.
            0xD0..=0xD8 | 0x01 | 0x00 => {}
            _ => {
                let Some(length) = rest.get(at..at + 2) else {
                    return true;
                };
                let length = usize::from(u16::from_be_bytes([length[0], length[1]]));
                if length < 2 {
                    return false;
                }
                at += length;
                if at > rest.len() {
                    return true;
                }
                if code == 0xDA {
                    // Start of scan: its compressed data runs up to the next real marker.
                    match next_marker(rest, at) {
                        Some(next) => at = next,
                        None => return true,
                    }
                }
            }
        }
    }
}

/// Where the first marker at or after `from` begins in a scan's compressed data: a `0xFF` that is
/// neither stuffing (`0xFF 0x00`) nor a restart marker, both of which belong to the data. A run of
/// `0xFF` is fill before the marker that ends it. `None` when the data runs to the end.
fn next_marker(bytes: &[u8], from: usize) -> Option<usize> {
    let mut at = from;
    loop {
        at += bytes.get(at..)?.iter().position(|&b| b == 0xFF)?;
        let mut code = at + 1;
        while bytes.get(code) == Some(&0xFF) {
            code += 1;
        }
        match *bytes.get(code)? {
            0x00 | 0xD0..=0xD7 => at = code + 1,
            _ => return Some(at),
        }
    }
}

/// A GIF from its signature: whether the blocks stop before the first image's data has ended.
fn gif_cut(bytes: &[u8]) -> bool {
    // The signature and version (6), the logical screen's size, flags, background and aspect (7).
    let Some(&flags) = bytes.get(10) else {
        return true;
    };
    let mut at = 13usize;
    if flags & 0x80 != 0 {
        at += 3 * (2usize << (flags & 7));
    }
    loop {
        match bytes.get(at) {
            None => return true,
            // An extension: its label, then its data sub-blocks.
            Some(0x21) => match sub_blocks_end(bytes, at + 2) {
                Some(end) => at = end,
                None => return true,
            },
            // The first image: its place and size (8 bytes), flags, a local colour table, the
            // LZW code size, then its data sub-blocks; whole once they end.
            Some(0x2C) => {
                let Some(&flags) = bytes.get(at + 9) else {
                    return true;
                };
                let mut data = at + 10;
                if flags & 0x80 != 0 {
                    data += 3 * (2usize << (flags & 7));
                }
                // The code size, then the sub-blocks.
                return sub_blocks_end(bytes, data + 1).is_none();
            }
            // The trailer before any image, or a byte that starts no block: no picture, or
            // damage, for the decoder to say.
            Some(_) => return false,
        }
    }
}

/// Where the data sub-blocks starting at `from` end (just after the empty one that closes them);
/// `None` when the file ends first.
fn sub_blocks_end(bytes: &[u8], from: usize) -> Option<usize> {
    let mut at = from;
    loop {
        let n = usize::from(*bytes.get(at)?);
        at += 1;
        if n == 0 {
            return Some(at);
        }
        at += n;
        if at > bytes.len() {
            return None;
        }
    }
}

fn u16_le(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_le(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// A BMP from its "BM": whether the file ends before the pixels its headers declare.
fn bmp_cut(bytes: &[u8]) -> bool {
    // The file header (14 bytes), then the info header, which begins with its own size: 12 for
    // OS/2 1.x, 16 to 64 for OS/2 2.x, 40, 52, 56, 108 and 124 for Windows'.
    let Some(header) = u32_le(bytes, 14) else {
        return false;
    };
    if !matches!(header, 12 | 16 | 40 | 52 | 56 | 64 | 108 | 124) {
        return false;
    }
    let header = header as usize;
    if bytes.len() < 14 + header {
        return true;
    }
    let (Some(data_at), Some(width), Some(height), Some(bpp)) = (
        u32_le(bytes, 10),
        if header == 12 {
            u16_le(bytes, 18).map(i64::from)
        } else {
            u32_le(bytes, 18).map(|w| i64::from(w as i32))
        },
        if header == 12 {
            u16_le(bytes, 20).map(i64::from)
        } else {
            u32_le(bytes, 22).map(|h| i64::from(h as i32))
        },
        u16_le(bytes, if header == 12 { 24 } else { 28 }),
    ) else {
        return false;
    };
    let compression = if header >= 20 {
        u32_le(bytes, 30).unwrap_or(0)
    } else {
        0
    };
    let data_at = data_at as usize;
    let (width, height) = (width as u64, height.unsigned_abs());
    // An empty picture, pixels that begin inside the headers: damage, for the decoder to judge.
    if width == 0 || height == 0 || width > i64::MAX as u64 || data_at < 14 + header {
        return false;
    }
    if data_at > bytes.len() {
        return true;
    }
    // OS/2 2.x numbers its compressions apart from Windows from 3 on (Huffman, 24-bit RLE).
    let os2 = header == 16 || header == 64;
    match (compression, bpp) {
        (0, 1 | 2 | 4 | 8 | 16 | 24 | 32 | 64) | (3 | 6, 16 | 32) if !(os2 && compression > 0) => {
            // Every row padded to four bytes, but the last row's padding may be missing.
            let Some(bits) = width.checked_mul(u64::from(bpp)) else {
                return true;
            };
            let stride = bits.div_ceil(32) * 4;
            let need = stride
                .checked_mul(height - 1)
                .and_then(|n| n.checked_add(bits.div_ceil(8)))
                .and_then(|n| n.checked_add(data_at as u64));
            need.is_none_or(|n| n > bytes.len() as u64)
        }
        (1, 8) => rle_cut(&bytes[data_at..], height, false),
        (2, 4) => rle_cut(&bytes[data_at..], height, true),
        // A JPEG or PNG inside: judged as one. Nothing else belongs there; another BMP would only
        // lead from one header to the next, as deep as the file is long.
        (4 | 5, 0) if !os2 => png_or_jpeg_cut(&bytes[data_at..]).unwrap_or(false),
        _ => false,
    }
}

/// A run-length bitmap's codes (RLE8, or RLE4 with `nibbles`): whether they stop before the
/// end-of-bitmap code and before the last row has ended.
fn rle_cut(codes: &[u8], height: u64, nibbles: bool) -> bool {
    let mut at = 0usize;
    let mut row = 0u64;
    loop {
        let (Some(&count), Some(&code)) = (codes.get(at), codes.get(at + 1)) else {
            return true;
        };
        at += 2;
        if count > 0 {
            // A run of one value.
            continue;
        }
        match code {
            // The end of a row.
            0 => {
                row += 1;
                if row >= height {
                    return false;
                }
            }
            // The end of the bitmap.
            1 => return false,
            // A move right and down.
            2 => {
                let Some(&down) = codes.get(at + 1) else {
                    return true;
                };
                at += 2;
                row += u64::from(down);
                if row >= height {
                    return false;
                }
            }
            // Pixels as they are, padded to two bytes.
            n => {
                let n = usize::from(n);
                let len = if nibbles { n.div_ceil(2) } else { n };
                at += len + len % 2;
                if at > codes.len() {
                    return true;
                }
            }
        }
    }
}

/// A WebP from its RIFF header: whether the container, or a chunk in it, runs past the file.
fn webp_cut(bytes: &[u8]) -> bool {
    let riff = u64::from(u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]));
    // The container: "RIFF", its size, then that many bytes ("WEBP" and the chunks).
    let extent = 8 + riff;
    if extent < 12 {
        return false;
    }
    let len = bytes.len() as u64;
    let end = extent.min(len);
    let mut at = 12u64;
    // A last chunk of odd size whose pad byte is not there.
    let mut unpadded = false;
    while at < end {
        if at + 8 > len {
            return true;
        }
        if at + 8 > extent {
            // A chunk header past the container's own size: damage, not a cut.
            return false;
        }
        let i = at as usize;
        let size = u64::from(u32::from_le_bytes([
            bytes[i + 4],
            bytes[i + 5],
            bytes[i + 6],
            bytes[i + 7],
        ]));
        let body_end = at + 8 + size;
        if body_end > len {
            return true;
        }
        at = body_end + (size & 1);
        unpadded = at == len + 1;
    }
    // A whole container with no image in it is damage, for the decoder to refuse.
    extent > len && !(unpadded && extent == len + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    // ----- PNG -----

    fn chunk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut c = (body.len() as u32).to_be_bytes().to_vec();
        c.extend_from_slice(kind);
        c.extend_from_slice(body);
        // The check sum is not read by the walk.
        c.extend_from_slice(&[0; 4]);
        c
    }

    fn png(chunks: &[Vec<u8>]) -> Vec<u8> {
        let mut p = b"\x89PNG\r\n\x1a\n".to_vec();
        for c in chunks {
            p.extend_from_slice(c);
        }
        p
    }

    fn whole_png() -> Vec<u8> {
        png(&[
            chunk(b"IHDR", &[0, 0, 0, 4, 0, 0, 0, 4, 8, 2, 0, 0, 0]),
            chunk(b"tEXt", b"Comment\0a note"),
            chunk(b"IDAT", &[0x55; 40]),
            chunk(b"IDAT", &[0x66; 3]),
            chunk(b"IEND", &[]),
        ])
    }

    #[test]
    fn a_whole_png_is_whole() {
        assert!(!cut_short(&whole_png()));
        // Bytes after IEND are not the picture's.
        let mut trailing = whole_png();
        trailing.extend_from_slice(b"some editor's leftovers \x00\x00\x00\xFF");
        assert!(!cut_short(&trailing));
        // Even what looks like a broken chunk after it.
        let mut odd = whole_png();
        odd.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF, b'I', b'D']);
        assert!(!cut_short(&odd));
        // An animated PNG's extra chunks are chunks like any other.
        let apng = png(&[
            chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0]),
            chunk(b"acTL", &[0; 8]),
            chunk(b"fcTL", &[0; 26]),
            chunk(b"IDAT", &[1; 5]),
            chunk(b"fdAT", &[2; 9]),
            chunk(b"IEND", &[]),
        ]);
        assert!(!cut_short(&apng));
    }

    #[test]
    fn a_png_cut_anywhere_is_cut() {
        let whole = whole_png();
        // Every length short of the whole file, past the signature, is a cut one: inside a
        // chunk's header, its body, its check sum, or between chunks before IEND.
        for len in 8..whole.len() {
            assert!(cut_short(&whole[..len]), "cut at {len} of {}", whole.len());
        }
        // No IEND at all, the chain otherwise whole.
        let no_end = png(&[chunk(b"IHDR", &[0; 13]), chunk(b"IDAT", &[0; 4])]);
        assert!(cut_short(&no_end));
        // A length that reaches past the file (or past any address).
        let mut huge = png(&[chunk(b"IHDR", &[0; 13])]);
        huge.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF, b'I', b'D', b'A', b'T', 1, 2, 3]);
        assert!(cut_short(&huge));
    }

    // ----- JPEG -----

    fn segment(code: u8, body: &[u8]) -> Vec<u8> {
        let mut s = vec![0xFF, code];
        s.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
        s.extend_from_slice(body);
        s
    }

    /// A baseline-shaped JPEG: SOI, APP0, DQT, SOF0, DHT, one scan of `data`, EOI. Its tables are
    /// placeholders: the walk reads structure, not meaning.
    fn jpeg(scans: &[&[u8]]) -> Vec<u8> {
        let mut j = vec![0xFF, 0xD8];
        j.extend(segment(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0"));
        j.extend(segment(0xDB, &[0; 65]));
        j.extend(segment(0xC0, &[8, 0, 16, 0, 16, 1, 1, 0x11, 0]));
        for data in scans {
            j.extend(segment(0xC4, &[0; 20]));
            j.extend(segment(0xDA, &[1, 1, 0, 0, 63, 0]));
            j.extend_from_slice(data);
        }
        j.extend_from_slice(&[0xFF, 0xD9]);
        j
    }

    /// Compressed data with what scans really hold: stuffed 0xFF, restart markers, plain bytes.
    const DATA: &[u8] = &[
        0x12, 0xFF, 0x00, 0x34, 0xFF, 0xD0, 0x56, 0xFF, 0x00, 0xFF, 0x00, 0x78, 0xFF, 0xD7, 0x9A,
        0xFF, 0xD1, 0xFF, 0x00,
    ];

    #[test]
    fn a_whole_jpeg_is_whole() {
        assert!(!cut_short(&jpeg(&[DATA])));
        // A progressive JPEG: several scans, tables between them.
        assert!(!cut_short(&jpeg(&[DATA, &[1, 2, 3], DATA, &[0xFF, 0x00]])));
        // An empty scan.
        assert!(!cut_short(&jpeg(&[&[]])));
        // Fill bytes before a marker, inside the scan data and between segments.
        let mut fill = jpeg(&[DATA]);
        let eoi = fill.len() - 2;
        fill.splice(eoi..eoi, [0xFF, 0xFF, 0xFF]);
        assert!(!cut_short(&fill));
        let mut between = jpeg(&[DATA]);
        between.splice(2..2, [0xFF, 0xFF]);
        assert!(!cut_short(&between));
        // Bytes after EOI: an MPO's second picture, or anything else.
        let mut mpo = jpeg(&[DATA]);
        mpo.extend(jpeg(&[DATA]));
        assert!(!cut_short(&mpo));
        let mut trailing = jpeg(&[DATA]);
        trailing.extend_from_slice(&[0, 0, 0xFF, 0xDA, 0xFF]);
        assert!(!cut_short(&trailing));
    }

    #[test]
    fn an_embedded_thumbnail_is_skipped_whole() {
        // An EXIF APP1 holding a whole JPEG thumbnail (with its own EOI), and an APP2 holding
        // MPF-like data with bytes that look like markers: both are inside their segments.
        let thumbnail = jpeg(&[DATA]);
        let mut exif = b"Exif\0\0MM\0\x2A\0\0\0\x08".to_vec();
        exif.extend_from_slice(&thumbnail);
        let mut j = vec![0xFF, 0xD8];
        j.extend(segment(0xE1, &exif));
        j.extend(segment(
            0xE2,
            &[b'M', b'P', b'F', 0, 0xFF, 0xD9, 0xFF, 0xDA, 0, 2],
        ));
        j.extend_from_slice(&jpeg(&[DATA])[2..]);
        assert!(!cut_short(&j));
        // The same picture cut inside its own scan, after the thumbnail's EOI: cut.
        let cut = &j[..j.len() - 5];
        assert!(cut_short(cut));
    }

    #[test]
    fn a_jpeg_cut_anywhere_is_cut() {
        for whole in [jpeg(&[DATA]), jpeg(&[DATA, &[7; 30], DATA])] {
            assert!(!cut_short(&whole));
            // Every length from the start of image to the byte before EOI's last one.
            for len in 2..whole.len() {
                assert!(cut_short(&whole[..len]), "cut at {len} of {}", whole.len());
            }
        }
        // A cut that ends on a stuffed 0xFF or a restart marker is still inside the data.
        let j = jpeg(&[DATA]);
        let scan_end = j.len() - 2;
        assert!(cut_short(&j[..scan_end]));
        assert!(cut_short(&j[..scan_end - 1]));
        // A segment whose length runs past the file.
        let mut long = vec![0xFF, 0xD8];
        long.extend_from_slice(&[0xFF, 0xE1, 0xFF, 0xFF, 1, 2, 3]);
        assert!(cut_short(&long));
    }

    #[test]
    fn what_is_not_understood_is_left_to_the_decoder() {
        assert!(!cut_short(b""));
        // "BM" alone is too short a mark: not judged until the info header's size says BMP.
        assert!(!cut_short(b"BM and so on"));
        let mut odd_header = vec![0u8; 60];
        odd_header[..2].copy_from_slice(b"BM");
        odd_header[14] = 41;
        assert!(!cut_short(&odd_header));
        // Not WebP: another RIFF file.
        assert!(!cut_short(b"RIFF\x04\0\0\0WAVE"));
        assert!(!cut_short(&[0xFF]));
        // Damage, not a cut: a byte where a marker belongs, a length below its own two bytes.
        assert!(!cut_short(&[0xFF, 0xD8, 0x12, 0x34]));
        assert!(!cut_short(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x01, 5, 5]));
        // A start of image alone has nothing after it: cut.
        assert!(cut_short(&[0xFF, 0xD8]));
        // A PNG signature alone: cut. So are a GIF's and a WebP's.
        assert!(cut_short(b"\x89PNG\r\n\x1a\n"));
        assert!(cut_short(b"GIF89a"));
        assert!(cut_short(b"RIFF\x20\0\0\0WEBP"));
    }

    // ----- GIF -----

    /// A 2 x 2 GIF89a: global table, graphic control, comment, the first image, a second frame,
    /// the trailer. The second value is where the first image's data ends.
    fn gif() -> (Vec<u8>, usize) {
        let mut g = b"GIF89a".to_vec();
        g.extend_from_slice(&[2, 0, 2, 0, 0x80, 0, 0]);
        g.extend_from_slice(&[0, 0, 0, 255, 255, 255]);
        g.extend_from_slice(&[0x21, 0xF9, 4, 1, 0, 0, 0, 0]);
        g.extend_from_slice(&[0x21, 0xFE, 3, b'a', b'b', b'c', 0]);
        // The first image: a local table of two colours, two sub-blocks of codes.
        g.extend_from_slice(&[0x2C, 0, 0, 0, 0, 2, 0, 2, 0, 0x80]);
        g.extend_from_slice(&[9, 9, 9, 8, 8, 8]);
        g.extend_from_slice(&[2, 2, 0x8C, 0x2D, 1, 0x05, 0]);
        let first = g.len();
        g.extend_from_slice(&[0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 0x01, 0]);
        g.push(0x3B);
        (g, first)
    }

    #[test]
    fn a_gif_is_whole_once_its_first_image_is() {
        let (whole, first) = gif();
        assert!(!cut_short(&whole));
        for len in 6..first {
            assert!(cut_short(&whole[..len]), "cut at {len} of {}", whole.len());
        }
        // What follows the first image is not the cover's: a later frame cut, no trailer.
        for len in first..whole.len() {
            assert!(!cut_short(&whole[..len]), "cut at {len}");
        }
        // A sub-block whose length runs past the file.
        let mut long = whole[..first - 7].to_vec();
        long.extend_from_slice(&[200, 1, 2, 3]);
        assert!(cut_short(&long));
        // A byte that starts no block, the trailer before any image: for the decoder.
        let mut odd = whole[..13 + 6].to_vec();
        odd.extend_from_slice(&[0x99, 1, 2]);
        assert!(!cut_short(&odd));
        let mut empty = whole[..13 + 6].to_vec();
        empty.push(0x3B);
        assert!(!cut_short(&empty));
    }

    // ----- BMP -----

    /// A BMP: file header, a 40-byte info header of `width` x `height`, `bpp`, `compression`,
    /// `palette` (four bytes an entry), then `pixels`.
    fn bmp(
        width: i32,
        height: i32,
        bpp: u16,
        compression: u32,
        palette: &[u8],
        pixels: &[u8],
    ) -> Vec<u8> {
        let data_at = 14 + 40 + palette.len() as u32;
        let mut b = b"BM".to_vec();
        b.extend_from_slice(&(data_at + pixels.len() as u32).to_le_bytes());
        b.extend_from_slice(&[0; 4]);
        b.extend_from_slice(&data_at.to_le_bytes());
        b.extend_from_slice(&40u32.to_le_bytes());
        b.extend_from_slice(&width.to_le_bytes());
        b.extend_from_slice(&height.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&bpp.to_le_bytes());
        b.extend_from_slice(&compression.to_le_bytes());
        b.extend_from_slice(&[0; 20]);
        b.extend_from_slice(palette);
        b.extend_from_slice(pixels);
        b
    }

    #[test]
    fn a_bmp_is_whole_when_its_rows_are_there() {
        // 3 x 2, 24-bit: rows of nine bytes padded to twelve.
        for height in [2, -2] {
            let whole = bmp(3, height, 24, 0, &[], &[7; 24]);
            assert!(!cut_short(&whole));
            // The last row's padding may be missing; anything shorter is cut.
            for len in [whole.len() - 1, whole.len() - 3] {
                assert!(!cut_short(&whole[..len]), "cut at {len}");
            }
            for len in 18..whole.len() - 3 {
                assert!(cut_short(&whole[..len]), "cut at {len} of {}", whole.len());
            }
            // Bytes after the pixels are not looked at.
            let mut more = whole.clone();
            more.extend_from_slice(b"leftovers");
            assert!(!cut_short(&more));
        }
        // 1-bit through a palette: 9 pixels are two bytes a row, padded to four.
        let mono = bmp(9, 3, 1, 0, &[0, 0, 0, 0, 255, 255, 255, 0], &[0xAA; 12]);
        assert!(!cut_short(&mono));
        assert!(cut_short(&mono[..mono.len() - 3]));
        // 32-bit with bit masks after the header (counted in the palette's place).
        let masks = [0, 0, 0xFF, 0, 0, 0xFF, 0, 0, 0xFF, 0, 0, 0];
        let fields = bmp(2, 2, 32, 3, &masks, &[1; 16]);
        assert!(!cut_short(&fields));
        assert!(cut_short(&fields[..fields.len() - 1]));
        // An OS/2 1.x core header: 12 bytes, sizes of 16 bits.
        let mut core = b"BM".to_vec();
        core.extend_from_slice(&[0; 8]);
        core.extend_from_slice(&26u32.to_le_bytes());
        core.extend_from_slice(&12u32.to_le_bytes());
        core.extend_from_slice(&[2, 0, 2, 0, 1, 0, 24, 0]);
        core.extend_from_slice(&[5; 16]);
        assert!(!cut_short(&core));
        assert!(cut_short(&core[..core.len() - 5]));
        // A size past any file.
        let huge = bmp(i32::MAX, i32::MAX, 32, 0, &[], &[0; 8]);
        assert!(cut_short(&huge));
    }

    #[test]
    fn a_run_length_bmp_is_whole_when_its_codes_end() {
        let palette = [0, 0, 0, 0, 255, 255, 255, 0];
        // RLE8, 4 x 2: a run of three, a row end; three pixels as they are (padded), a move
        // right, the end of the bitmap.
        let codes = [3, 1, 0, 0, 0, 3, 1, 0, 1, 0, 0, 2, 1, 0, 0, 1];
        let whole = bmp(4, 2, 8, 1, &palette, &codes);
        assert!(!cut_short(&whole));
        let data_at = whole.len() - codes.len();
        for len in data_at..whole.len() {
            assert!(cut_short(&whole[..len]), "cut at {len} of {}", whole.len());
        }
        // No end-of-bitmap code, but the last row ended: whole.
        let rows = bmp(2, 2, 8, 1, &palette, &[2, 0, 0, 0, 2, 1, 0, 0]);
        assert!(!cut_short(&rows));
        assert!(cut_short(&rows[..rows.len() - 2]));
        // RLE4: five pixels as they are take three bytes, padded to four.
        let four = bmp(5, 1, 4, 2, &palette, &[0, 5, 0x01, 0x10, 0x10, 0, 0, 1]);
        assert!(!cut_short(&four));
        assert!(cut_short(&four[..four.len() - 3]));
    }

    #[test]
    fn a_bmp_holding_a_png_is_judged_as_one() {
        let whole = bmp(4, 4, 0, 5, &[], &whole_png());
        assert!(!cut_short(&whole));
        assert!(cut_short(&whole[..whole.len() - 4]));
        // Compressions the walk does not know: for the decoder.
        assert!(!cut_short(&bmp(4, 4, 24, 9, &[], &[])));
    }

    #[test]
    fn bmps_inside_one_another_do_not_use_up_the_stack() {
        // Each says that its pixels are a picture of their own: the next one's header.
        let one = bmp(1, 1, 0, 4, &[], &[]);
        let nested = one.repeat(8 * 1024 * 1024 / one.len());
        let judged = std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || cut_short(&nested))
            .unwrap()
            .join()
            .unwrap();
        assert!(!judged);
    }

    // ----- WebP -----

    /// A WebP: an extended header chunk, a lossless image of odd size and its pad byte.
    fn webp() -> Vec<u8> {
        let mut chunks = b"VP8X".to_vec();
        chunks.extend_from_slice(&10u32.to_le_bytes());
        chunks.extend_from_slice(&[0; 10]);
        chunks.extend_from_slice(b"VP8L");
        chunks.extend_from_slice(&5u32.to_le_bytes());
        chunks.extend_from_slice(&[0x2F, 1, 2, 3, 4, 0]);
        let mut w = b"RIFF".to_vec();
        w.extend_from_slice(&(4 + chunks.len() as u32).to_le_bytes());
        w.extend_from_slice(b"WEBP");
        w.extend_from_slice(&chunks);
        w
    }

    #[test]
    fn a_webp_is_whole_when_its_container_is() {
        let whole = webp();
        assert!(!cut_short(&whole));
        // Only the last pad byte may be missing.
        assert!(!cut_short(&whole[..whole.len() - 1]));
        for len in 12..whole.len() - 1 {
            assert!(cut_short(&whole[..len]), "cut at {len} of {}", whole.len());
        }
        // Bytes after the container are not looked at.
        let mut more = whole.clone();
        more.extend_from_slice(b"leftovers");
        assert!(!cut_short(&more));
        // A chunk that runs past the file, inside a container that says it is longer still.
        let mut long = whole.clone();
        long[4..8].copy_from_slice(&1000u32.to_le_bytes());
        assert!(cut_short(&long));
        // A container smaller than its header: damage.
        let mut small = whole;
        small[4..8].copy_from_slice(&2u32.to_le_bytes());
        assert!(!cut_short(&small));
    }
}
