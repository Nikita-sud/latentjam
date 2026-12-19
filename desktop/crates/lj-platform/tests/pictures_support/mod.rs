// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Small synthetic pictures built here, from the formats' public descriptions: BMPs of several
//! depths, GIFs through our own LZW encoder, and a lossless WebP of one colour.

#![allow(dead_code)]

/// Deterministic pseudo-random numbers (xorshift32).
pub struct Rng(pub u32);

impl Rng {
    pub fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
}

/// A test picture's pixels: RGBA, rows top first.
pub fn pattern(w: usize, h: usize, seed: u32) -> Vec<u8> {
    let mut r = Rng(seed | 1);
    (0..w * h)
        .flat_map(|_| {
            let v = r.next();
            [v as u8, (v >> 8) as u8, (v >> 16) as u8, 255]
        })
        .collect()
}

// ------------------------------------------------------------------------------------- BMP

pub enum BmpPixels<'a> {
    /// 24-bit BGR, from RGBA (alpha dropped).
    Rgb24(&'a [u8]),
    /// 32-bit with masks R, G, B, A as in a V5 header (`BI_BITFIELDS`), from RGBA.
    Rgba32(&'a [u8]),
    /// `bits` per pixel through `palette` (RGB), from indices.
    Indexed {
        bits: u16,
        palette: &'a [[u8; 3]],
        indices: &'a [u8],
    },
    /// 16 bits, 5-6-5 masks (`BI_BITFIELDS` after a 40-byte header), from RGBA.
    Rgb565(&'a [u8]),
}

/// A BMP of `w` × `h`; `top_down` stores a negative height.
pub fn bmp(w: usize, h: usize, pixels: BmpPixels<'_>, top_down: bool) -> Vec<u8> {
    let (bpp, compression, header, extra): (u16, u32, usize, Vec<u8>) = match &pixels {
        BmpPixels::Rgb24(_) => (24, 0, 40, Vec::new()),
        BmpPixels::Rgba32(_) => (32, 3, 124, Vec::new()),
        BmpPixels::Indexed { bits, palette, .. } => (
            *bits,
            0,
            40,
            palette.iter().flat_map(|c| [c[2], c[1], c[0], 0]).collect(),
        ),
        BmpPixels::Rgb565(_) => (
            16,
            3,
            40,
            [0xF800u32, 0x07E0, 0x001F]
                .iter()
                .flat_map(|m| m.to_le_bytes())
                .collect(),
        ),
    };
    let stride = (w * usize::from(bpp)).div_ceil(32) * 4;
    let data_at = 14 + header + extra.len();
    let mut out = Vec::new();
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((data_at + stride * h) as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(data_at as u32).to_le_bytes());
    let mut info = vec![0u8; header];
    info[0..4].copy_from_slice(&(header as u32).to_le_bytes());
    info[4..8].copy_from_slice(&(w as i32).to_le_bytes());
    let height = if top_down { -(h as i32) } else { h as i32 };
    info[8..12].copy_from_slice(&height.to_le_bytes());
    info[12..14].copy_from_slice(&1u16.to_le_bytes());
    info[14..16].copy_from_slice(&bpp.to_le_bytes());
    info[16..20].copy_from_slice(&compression.to_le_bytes());
    info[20..24].copy_from_slice(&((stride * h) as u32).to_le_bytes());
    if let BmpPixels::Indexed { palette, .. } = &pixels {
        info[32..36].copy_from_slice(&(palette.len() as u32).to_le_bytes());
    }
    if header == 124 {
        for (i, m) in [0x00FF_0000u32, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000]
            .iter()
            .enumerate()
        {
            info[40 + i * 4..44 + i * 4].copy_from_slice(&m.to_le_bytes());
        }
        // LCS_sRGB, so a system decoder takes the colours as they are.
        info[56..60].copy_from_slice(b"BGRs");
    }
    out.extend_from_slice(&info);
    out.extend_from_slice(&extra);
    for row in 0..h {
        let y = if top_down { row } else { h - 1 - row };
        let mut line = vec![0u8; stride];
        for x in 0..w {
            let p = y * w + x;
            match &pixels {
                BmpPixels::Rgb24(rgba) => {
                    line[x * 3..x * 3 + 3].copy_from_slice(&[
                        rgba[p * 4 + 2],
                        rgba[p * 4 + 1],
                        rgba[p * 4],
                    ]);
                }
                BmpPixels::Rgba32(rgba) => {
                    let v = u32::from(rgba[p * 4 + 3]) << 24
                        | u32::from(rgba[p * 4]) << 16
                        | u32::from(rgba[p * 4 + 1]) << 8
                        | u32::from(rgba[p * 4 + 2]);
                    line[x * 4..x * 4 + 4].copy_from_slice(&v.to_le_bytes());
                }
                BmpPixels::Indexed { bits, indices, .. } => {
                    let bits = usize::from(*bits);
                    let bit = x * bits;
                    line[bit / 8] |= indices[p] << (8 - bits - bit % 8);
                }
                BmpPixels::Rgb565(rgba) => {
                    let v = (u16::from(rgba[p * 4]) >> 3) << 11
                        | (u16::from(rgba[p * 4 + 1]) >> 2) << 5
                        | u16::from(rgba[p * 4 + 2]) >> 3;
                    line[x * 2..x * 2 + 2].copy_from_slice(&v.to_le_bytes());
                }
            }
        }
        out.extend_from_slice(&line);
    }
    out
}

// ------------------------------------------------------------------------------------- GIF

/// LZW codes of `indices` as GIF packs them: least significant bit first, a clear code first, a
/// clear code whenever the table fills, an end code last.
pub fn lzw(indices: &[u8], min_code: u8) -> Vec<u8> {
    use std::collections::HashMap;
    let clear = 1u32 << min_code;
    let end = clear + 1;
    let mut out = Vec::new();
    let (mut acc, mut held) = (0u64, 0u32);
    let mut width = u32::from(min_code) + 1;
    let mut emit = |code: u32, width: u32, out: &mut Vec<u8>| {
        acc |= u64::from(code) << held;
        held += width;
        while held >= 8 {
            out.push(acc as u8);
            acc >>= 8;
            held -= 8;
        }
    };
    let mut table: HashMap<(u32, u8), u32> = HashMap::new();
    let mut next = end + 1;
    emit(clear, width, &mut out);
    let mut current: Option<u32> = None;
    for &byte in indices {
        let Some(c) = current else {
            current = Some(u32::from(byte));
            continue;
        };
        if let Some(&code) = table.get(&(c, byte)) {
            current = Some(code);
            continue;
        }
        emit(c, width, &mut out);
        table.insert((c, byte), next);
        next += 1;
        if next > (1 << width) && width < 12 {
            width += 1;
        }
        if next == 4096 {
            emit(clear, width, &mut out);
            table.clear();
            next = end + 1;
            width = u32::from(min_code) + 1;
        }
        current = Some(u32::from(byte));
    }
    if let Some(c) = current {
        emit(c, width, &mut out);
        next += 1;
        if next > (1 << width) && width < 12 {
            width += 1;
        }
    }
    emit(end, width, &mut out);
    if held > 0 {
        out.push(acc as u8);
    }
    out
}

/// One GIF image: where it sits, its size and indices, a local table, interlacing.
pub struct GifImage<'a> {
    pub left: u16,
    pub top: u16,
    pub w: u16,
    pub h: u16,
    /// Indices in display order (row by row, top first); stored interlaced when asked.
    pub indices: &'a [u8],
    pub local: Option<&'a [[u8; 3]]>,
    pub interlaced: bool,
    pub transparent: Option<u8>,
}

fn table_bits(table: &[[u8; 3]]) -> u8 {
    let mut bits = 0u8;
    while (2usize << bits) < table.len() {
        bits += 1;
    }
    bits
}

fn push_table(out: &mut Vec<u8>, table: &[[u8; 3]]) {
    let n = 2usize << table_bits(table);
    for i in 0..n {
        out.extend_from_slice(&table.get(i).copied().unwrap_or([0; 3]));
    }
}

/// A GIF89a of `screen` size with `global` table and `images` (the decoders take the first).
pub fn gif(screen: (u16, u16), global: Option<&[[u8; 3]]>, images: &[GifImage<'_>]) -> Vec<u8> {
    let mut out = b"GIF89a".to_vec();
    out.extend_from_slice(&screen.0.to_le_bytes());
    out.extend_from_slice(&screen.1.to_le_bytes());
    match global {
        Some(t) => out.push(0x80 | 0x70 | table_bits(t)),
        None => out.push(0),
    }
    out.extend_from_slice(&[0, 0]);
    if let Some(t) = global {
        push_table(&mut out, t);
    }
    for image in images {
        if let Some(t) = image.transparent {
            out.extend_from_slice(&[0x21, 0xF9, 4, 1, 0, 0, t, 0]);
        }
        // A comment extension, which decoders skip.
        out.extend_from_slice(&[0x21, 0xFE, 3, b'l', b'j', b'!', 0]);
        out.push(0x2C);
        for v in [image.left, image.top, image.w, image.h] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        let mut packed = if image.interlaced { 0x40 } else { 0 };
        if let Some(t) = image.local {
            packed |= 0x80 | table_bits(t);
        }
        out.push(packed);
        if let Some(t) = image.local {
            push_table(&mut out, t);
        }
        let colours = image.local.or(global).map_or(4, <[_]>::len);
        let min_code = (table_bits(&vec![[0; 3]; colours]) + 1).max(2);
        out.push(min_code);
        let stored: Vec<u8> = if image.interlaced {
            let (w, h) = (usize::from(image.w), usize::from(image.h));
            let mut rows = Vec::new();
            for (start, step) in [(0, 8), (4, 8), (2, 4), (1, 2)] {
                rows.extend((start..h).step_by(step));
            }
            rows.iter()
                .flat_map(|&y| image.indices[y * w..(y + 1) * w].iter().copied())
                .collect()
        } else {
            image.indices.to_vec()
        };
        for block in lzw(&stored, min_code).chunks(255) {
            out.push(block.len() as u8);
            out.extend_from_slice(block);
        }
        out.push(0);
    }
    out.push(0x3B);
    out
}

/// The RGBA a decoder should give for the first image of a [`gif`].
pub fn gif_expected(
    screen: (u16, u16),
    global: Option<&[[u8; 3]]>,
    image: &GifImage<'_>,
) -> Vec<u8> {
    let (sw, sh) = (usize::from(screen.0), usize::from(screen.1));
    let mut out = vec![0u8; sw * sh * 4];
    let table = image.local.or(global).unwrap();
    for y in 0..usize::from(image.h) {
        for x in 0..usize::from(image.w) {
            let (cx, cy) = (usize::from(image.left) + x, usize::from(image.top) + y);
            let index = image.indices[y * usize::from(image.w) + x];
            if cx >= sw || cy >= sh || Some(index) == image.transparent {
                continue;
            }
            let [r, g, b] = table[usize::from(index)];
            out[(cy * sw + cx) * 4..(cy * sw + cx) * 4 + 4].copy_from_slice(&[r, g, b, 255]);
        }
    }
    out
}

// ------------------------------------------------------------------------------------ WebP

/// Bits least significant first, as WebP's lossless format packs them.
struct Bits {
    out: Vec<u8>,
    acc: u64,
    held: u32,
}

impl Bits {
    fn put(&mut self, value: u32, n: u32) {
        self.acc |= u64::from(value) << self.held;
        self.held += n;
        while self.held >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.held -= 8;
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.held > 0 {
            self.out.push(self.acc as u8);
        }
        self.out
    }
}

/// A lossless WebP (VP8L) of `w` × `h` in one colour `rgba`: no transforms, no colour cache,
/// and five prefix codes of one symbol each, so every pixel takes no bits at all.
pub fn webp_solid(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut b = Bits {
        out: vec![0x2F],
        acc: 0,
        held: 0,
    };
    b.put(w - 1, 14);
    b.put(h - 1, 14);
    b.put(u32::from(rgba[3] != 255), 1);
    b.put(0, 3); // version
    b.put(0, 1); // no transform
    b.put(0, 1); // no colour cache
    b.put(0, 1); // no meta prefix codes
                 // Green, red, blue, alpha, distance: a simple code of one 8-bit symbol each.
    for symbol in [rgba[1], rgba[0], rgba[2], rgba[3], 0] {
        b.put(1, 1); // simple
        b.put(0, 1); // one symbol
        b.put(1, 1); // eight bits
        b.put(u32::from(symbol), 8);
    }
    let mut vp8l = b.finish();
    let size = vp8l.len() as u32;
    if vp8l.len() % 2 == 1 {
        vp8l.push(0);
    }
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(4 + 8 + vp8l.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(b"VP8L");
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&vp8l);
    out
}
