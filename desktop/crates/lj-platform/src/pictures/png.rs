// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! One question about a PNG, answered from its chunk headers alone: can the compressed data in
//! the file possibly hold the picture its header declares?
//!
//! A system decoder may take a PNG whose data ends early and give the missing rows as empty
//! ones (Windows' does: a 60 000 × 60 000 header with eight bytes of data came back as an empty
//! picture, scaled down, instead of no picture). The format's compression (deflate) cannot make
//! data more than 1032 times smaller, so a file whose image data, times 1032, is still less than
//! the declared rows cannot be whole, and is refused before any decoder is asked. A whole PNG is
//! never refused by this: the bound is the format's own. A PNG cut short by less than that is
//! not noticed here ([`super::whole`] is the check for that).
//!
//! And one writer, [`encode`]: a decoded picture as a PNG, for the media controls that take only
//! JPEG and PNG (see [`super::media_artwork`]).

use super::Picture;

/// The most deflate can expand its input: 258 bytes out of 2 bits, 1032 to 1.
const MOST_EXPANSION: u64 = 1032;

/// Whether `bytes` is a PNG that declares more pixels than its image data can hold. `false` for
/// anything that is not a PNG with a readable header: that is for the decoder to judge.
pub fn too_little_data(bytes: &[u8]) -> bool {
    let Some(rest) = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n") else {
        return false;
    };
    // IHDR: length 13, then width, height, bit depth, colour type.
    if rest.len() < 8 + 13 || rest[..8] != [0, 0, 0, 13, b'I', b'H', b'D', b'R'] {
        return false;
    }
    let number =
        |at: usize| u32::from_be_bytes([rest[at], rest[at + 1], rest[at + 2], rest[at + 3]]);
    let (width, height) = (u64::from(number(8)), u64::from(number(12)));
    let depth = u64::from(rest[16]);
    let samples = match rest[17] {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return false,
    };
    if !matches!(depth, 1 | 2 | 4 | 8 | 16) {
        return false;
    }
    // Every row, without the byte that leads each: no less than any PNG's rows, interlaced or
    // not.
    let declared = height.saturating_mul((width.saturating_mul(depth * samples)).div_ceil(8));
    // The image data that is really in the file.
    let mut data = 0u64;
    let mut at = 0usize;
    while let Some(head) = rest.get(at..at + 8) {
        let length = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let kind = &head[4..8];
        let body = at + 8;
        if kind == b"IDAT" {
            data += length.min(rest.len().saturating_sub(body)) as u64;
        }
        if kind == b"IEND" {
            break;
        }
        // The body and its check sum.
        let Some(next) = body.checked_add(length).and_then(|n| n.checked_add(4)) else {
            break;
        };
        at = next;
    }
    data.saturating_mul(MOST_EXPANSION) < declared
}

/// The PNG signature.
const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// The most a deflate block stored as it is may hold (its length is 16 bits).
const STORED_BLOCK: usize = 0xFFFF;

/// The picture as a PNG: 8-bit RGB when every pixel is opaque, else RGBA; rows unfiltered, the
/// data in deflate's stored blocks (no compression). No compressor is in this crate, and the
/// pictures written are the covers made for the media controls, no larger than
/// [`MEDIA_EDGE`](super::MEDIA_EDGE) on their longer side ([`super::shrink`]): the file is about
/// as large as the pixels, at most about 1 MiB, which the media controls read once a track. `None`
/// for a picture whose pixels do not match its size, or one too large for a single chunk.
pub fn encode(picture: &Picture) -> Option<Vec<u8>> {
    let (w, h) = (picture.width as usize, picture.height as usize);
    if w == 0 || h == 0 || picture.rgba.len() != w.checked_mul(h)?.checked_mul(4)? {
        return None;
    }
    let opaque = picture.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
    let channels = if opaque { 3 } else { 4 };
    let row = w.checked_mul(channels)?.checked_add(1)?;
    let raw = row.checked_mul(h)?;
    let blocks = raw.div_ceil(STORED_BLOCK);
    // zlib's two-byte header, five bytes before each block, the Adler-32 at the end.
    let data = raw.checked_add(blocks * 5)?.checked_add(6)?;
    // A chunk's length is at most 2^31 - 1 (the PNG specification, 5.3).
    if data > i32::MAX as usize {
        return None;
    }
    let mut out = Vec::with_capacity(8 + 25 + 12 + data + 12);
    out.extend_from_slice(SIGNATURE);
    let mut ihdr = [0u8; 13];
    ihdr[..4].copy_from_slice(&picture.width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&picture.height.to_be_bytes());
    // Bit depth 8; colour type 2 (RGB) or 6 (RGBA); deflate; adaptive filters; no interlace.
    ihdr[8] = 8;
    ihdr[9] = if opaque { 2 } else { 6 };
    write_chunk(&mut out, b"IHDR", &ihdr);
    // IDAT, written in place: its length, its type, then the zlib stream.
    let start = out.len();
    out.extend_from_slice(&(data as u32).to_be_bytes());
    out.extend_from_slice(b"IDAT");
    // CMF 0x78 (deflate, 32 KiB window), FLG 0x01: 0x7801 is a multiple of 31, as zlib asks.
    out.extend_from_slice(&[0x78, 0x01]);
    let mut stream = Stored {
        out: &mut out,
        left: raw,
        in_block: 0,
        adler: Adler::default(),
    };
    for pixels in picture.rgba.chunks_exact(w * 4) {
        // Filter type 0, then the row as it is.
        stream.push(&[0]);
        if opaque {
            for p in pixels.as_chunks::<4>().0 {
                stream.push(&p[..3]);
            }
        } else {
            stream.push(pixels);
        }
    }
    let adler = stream.adler.value();
    out.extend_from_slice(&adler.to_be_bytes());
    let crc = crc32(&out[start + 4..]);
    out.extend_from_slice(&crc.to_be_bytes());
    write_chunk(&mut out, b"IEND", &[]);
    Some(out)
}

fn write_chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    let at = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    let crc = crc32(&out[at..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Deflate's stored blocks, written as the bytes come: a block's header goes out before its
/// first byte, its length known from what is left.
struct Stored<'a> {
    out: &'a mut Vec<u8>,
    /// The bytes still to come, this block's included.
    left: usize,
    /// The bytes still to come in the block now open.
    in_block: usize,
    adler: Adler,
}

impl Stored<'_> {
    fn push(&mut self, mut bytes: &[u8]) {
        self.adler.update(bytes);
        while !bytes.is_empty() {
            if self.in_block == 0 {
                let len = self.left.min(STORED_BLOCK);
                // BFINAL on the last block; BTYPE 00, stored. Then LEN and its complement.
                self.out.push(u8::from(len == self.left));
                self.out.extend_from_slice(&(len as u16).to_le_bytes());
                self.out.extend_from_slice(&(!(len as u16)).to_le_bytes());
                self.in_block = len;
            }
            let n = bytes.len().min(self.in_block);
            self.out.extend_from_slice(&bytes[..n]);
            self.in_block -= n;
            self.left -= n;
            bytes = &bytes[n..];
        }
    }
}

/// zlib's Adler-32 check sum (RFC 1950, 8.2).
struct Adler {
    a: u32,
    b: u32,
}

impl Default for Adler {
    fn default() -> Adler {
        Adler { a: 1, b: 0 }
    }
}

impl Adler {
    /// The largest prime below 2^16.
    const BASE: u32 = 65_521;
    /// The most bytes summed before `b` could pass 2^32 (zlib's NMAX).
    const RUN: usize = 5552;

    fn update(&mut self, bytes: &[u8]) {
        for run in bytes.chunks(Self::RUN) {
            for &x in run {
                self.a += u32::from(x);
                self.b += self.a;
            }
            self.a %= Self::BASE;
            self.b %= Self::BASE;
        }
    }

    fn value(&self) -> u32 {
        (self.b << 16) | self.a
    }
}

/// The CRC-32 of PNG chunks (ISO 3309, polynomial 0xEDB88320 reflected), by a table.
pub(crate) fn crc32(bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0u32; 256];
        let mut n = 0;
        while n < 256 {
            let mut c = n as u32;
            let mut k = 0;
            while k < 8 {
                c = if c & 1 == 1 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
                k += 1;
            }
            table[n] = c;
            n += 1;
        }
        table
    };
    let mut c = !0u32;
    for &b in bytes {
        c = TABLE[((c ^ u32::from(b)) & 0xFF) as usize] ^ (c >> 8);
    }
    !c
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn chunk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut c = (body.len() as u32).to_be_bytes().to_vec();
        c.extend_from_slice(kind);
        c.extend_from_slice(body);
        c.extend_from_slice(&[0; 4]);
        c
    }

    fn png(width: u32, height: u32, depth: u8, colour: u8, data: &[&[u8]]) -> Vec<u8> {
        let mut ihdr = width.to_be_bytes().to_vec();
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[depth, colour, 0, 0, 0]);
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend(chunk(b"IHDR", &ihdr));
        for d in data {
            png.extend(chunk(b"IDAT", d));
        }
        png.extend(chunk(b"IEND", &[]));
        png
    }

    #[test]
    fn a_header_with_almost_no_data_behind_it_is_known() {
        // The case seen on Windows: 60 000 x 60 000 RGB, eight bytes of data.
        assert!(too_little_data(&png(60_000, 60_000, 8, 2, &[&[0; 8]])));
        // No data at all.
        assert!(too_little_data(&png(64, 64, 8, 6, &[])));
        // A file cut inside its data: only what is there counts.
        let mut cut = png(4096, 4096, 8, 2, &[&[0; 60_000]]);
        cut.truncate(8 + 25 + 8 + 100);
        assert!(too_little_data(&cut));
    }

    #[test]
    fn a_picture_whose_data_could_hold_it_is_left_to_the_decoder() {
        // 4096 x 4096 RGB is 50 331 648 bytes of rows; 1032 to 1 needs 48 771 bytes of data.
        assert!(too_little_data(&png(4096, 4096, 8, 2, &[&[0; 48_770]])));
        assert!(!too_little_data(&png(4096, 4096, 8, 2, &[&[0; 48_771]])));
        // The data may come in several chunks.
        assert!(!too_little_data(&png(
            4096,
            4096,
            8,
            2,
            &[&[0; 30_000], &[0; 18_771]]
        )));
        // One bit a pixel, one pixel: one byte of rows.
        assert!(!too_little_data(&png(1, 1, 1, 0, &[&[0; 1]])));
    }

    #[test]
    fn what_is_not_a_readable_png_is_not_judged() {
        assert!(!too_little_data(b""));
        assert!(!too_little_data(b"\xff\xd8\xff\xe0 a JPEG"));
        assert!(!too_little_data(b"\x89PNG\r\n\x1a\n"));
        // A colour type and a bit depth the format does not have.
        assert!(!too_little_data(&png(64, 64, 8, 5, &[])));
        assert!(!too_little_data(&png(64, 64, 3, 2, &[])));
    }

    /// A PNG [`encode`] wrote, read back by the format's rules: every chunk's check sum, the zlib
    /// header and Adler-32, the stored blocks' lengths and their complements, filter type 0. Panics
    /// on anything else, so a test sees what is wrong.
    pub(crate) fn read_written(png: &[u8]) -> Picture {
        let mut rest = png.strip_prefix(SIGNATURE).expect("the signature");
        let (mut width, mut height, mut colour) = (0, 0, 0);
        let mut data = Vec::new();
        loop {
            let length = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
            let kind: [u8; 4] = rest[4..8].try_into().unwrap();
            let body = &rest[8..8 + length];
            let crc = u32::from_be_bytes(rest[8 + length..12 + length].try_into().unwrap());
            assert_eq!(crc, crc32(&rest[4..8 + length]), "{:?}", kind);
            match &kind {
                b"IHDR" => {
                    width = u32::from_be_bytes(body[..4].try_into().unwrap());
                    height = u32::from_be_bytes(body[4..8].try_into().unwrap());
                    assert_eq!(body[8], 8);
                    colour = body[9];
                    assert_eq!(&body[10..], &[0, 0, 0]);
                }
                b"IDAT" => data.extend_from_slice(body),
                b"IEND" => {
                    assert_eq!(length + 12, rest.len(), "nothing after IEND");
                    break;
                }
                other => panic!("an unexpected chunk {other:?}"),
            }
            rest = &rest[12 + length..];
        }
        assert_eq!(&data[..2], &[0x78, 0x01]);
        assert_eq!(u16::from_be_bytes([data[0], data[1]]) % 31, 0);
        let mut at = 2;
        let mut raw = Vec::new();
        loop {
            let last = data[at] == 1;
            assert!(data[at] <= 1, "a stored block");
            let len = u16::from_le_bytes([data[at + 1], data[at + 2]]);
            let nlen = u16::from_le_bytes([data[at + 3], data[at + 4]]);
            assert_eq!(len, !nlen);
            raw.extend_from_slice(&data[at + 5..at + 5 + len as usize]);
            at += 5 + len as usize;
            if last {
                break;
            }
            assert_eq!(len as usize, STORED_BLOCK, "only the last block is short");
        }
        let mut adler = Adler::default();
        adler.update(&raw);
        assert_eq!(&data[at..], &adler.value().to_be_bytes());
        let channels = match colour {
            2 => 3,
            6 => 4,
            other => panic!("colour type {other}"),
        };
        let row = width as usize * channels + 1;
        assert_eq!(raw.len(), row * height as usize);
        let mut rgba = Vec::new();
        for r in raw.chunks_exact(row) {
            assert_eq!(r[0], 0, "filter type 0");
            for p in r[1..].chunks_exact(channels) {
                rgba.extend_from_slice(&p[..3]);
                rgba.push(if channels == 4 { p[3] } else { 255 });
            }
        }
        Picture {
            width,
            height,
            rgba,
        }
    }

    fn pattern(width: u32, height: u32, alpha: impl Fn(u32, u32) -> u8) -> Picture {
        let mut rgba = Vec::new();
        for y in 0..height {
            for x in 0..width {
                rgba.extend_from_slice(&[
                    (x * 7) as u8,
                    (y * 13) as u8,
                    (x ^ y) as u8,
                    alpha(x, y),
                ]);
            }
        }
        Picture {
            width,
            height,
            rgba,
        }
    }

    #[test]
    fn the_check_sums_are_the_published_ones() {
        // The CRC of an empty IEND chunk, which every PNG ends with, and zlib's Adler-32 example.
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let mut adler = Adler::default();
        adler.update(b"Wikipedia");
        assert_eq!(adler.value(), 0x11E6_0398);
        // Long runs of the largest byte: the sums are reduced before they could overflow.
        let mut long = Adler::default();
        let mut split = Adler::default();
        let ones = vec![0xFF; 3 * Adler::RUN + 17];
        long.update(&ones);
        for part in ones.chunks(1000) {
            split.update(part);
        }
        assert_eq!(long.value(), split.value());
        let (mut a, mut b) = (1u64, 0u64);
        for &x in &ones {
            a = (a + u64::from(x)) % 65_521;
            b = (b + a) % 65_521;
        }
        assert_eq!(long.value(), ((b << 16) | a) as u32);
    }

    #[test]
    fn a_picture_is_written_as_a_png_and_read_back_the_same() {
        // Opaque: RGB. One with any transparent pixel: RGBA.
        for (picture, colour) in [
            (pattern(5, 3, |_, _| 255), 2),
            (
                pattern(5, 3, |x, y| if (x, y) == (4, 2) { 0 } else { 255 }),
                6,
            ),
            (pattern(1, 1, |_, _| 128), 6),
        ] {
            let png = encode(&picture).expect("written");
            assert_eq!(read_written(&png), picture);
            // The signature, IHDR's length and type, width, height, bit depth: the colour type.
            assert_eq!(png[8 + 8 + 9], colour);
            // The structure checks agree that it is whole.
            assert!(!too_little_data(&png));
            assert!(!super::super::whole::cut_short(&png));
        }
    }

    #[test]
    fn a_picture_past_one_stored_block_is_split_into_blocks() {
        // 300 x 300 RGBA: 360 300 bytes of rows, six blocks of 65 535 and a shorter last one.
        let picture = pattern(300, 300, |x, _| x as u8);
        let png = encode(&picture).unwrap();
        assert_eq!(read_written(&png), picture);
        // Exactly one block's worth: 65 535 = 771 rows of 1 + 28 * 3 bytes (RGB, 28 wide).
        let exact = pattern(28, 771, |_, _| 255);
        let png = encode(&exact).unwrap();
        assert_eq!(read_written(&png), exact);
    }

    #[test]
    fn pixels_that_do_not_match_the_size_are_not_written() {
        let mut picture = pattern(4, 4, |_, _| 255);
        picture.rgba.pop();
        assert_eq!(encode(&picture), None);
        assert_eq!(
            encode(&Picture {
                width: 0,
                height: 0,
                rgba: Vec::new()
            }),
            None
        );
    }
}
