// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Our own GIF decoder for a cover: the first image of a GIF87a/GIF89a file, from the format's
//! public description. The picture is the logical screen (the image's own size when the screen
//! says 0), transparent where the first image does not reach or uses its transparent index (from
//! a graphic control extension before it). Global and local colour tables, interlaced rows and
//! the variable-width LZW codes are read; the other extensions are skipped. Data that ends early
//! (or a file cut inside it) leaves the rest of the image transparent, as browsers show a partly
//! loaded GIF; a file with no image, no colour table, a damaged header or a code that was never
//! defined is `None`.

use super::{fits, Picture};

/// The LZW decoder's largest code (12-bit codes).
const MAX_CODES: usize = 4096;

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn byte(&mut self) -> Option<u8> {
        let v = *self.b.get(self.at)?;
        self.at += 1;
        Some(v)
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from(self.byte()?) | (u16::from(self.byte()?) << 8))
    }

    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let s = self.b.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(s)
    }

    /// Skips data sub-blocks up to and with the empty one that ends them.
    fn skip_blocks(&mut self) -> Option<()> {
        loop {
            let n = usize::from(self.byte()?);
            if n == 0 {
                return Some(());
            }
            self.take(n)?;
        }
    }

    fn colour_table(&mut self, packed: u8) -> Option<Vec<[u8; 3]>> {
        let n = 2usize << (packed & 7);
        let t = self.take(n * 3)?;
        Some(t.as_chunks::<3>().0.to_vec())
    }
}

/// Where the first image of a GIF sits: the picture's size (the logical screen, or the image's
/// own size when the screen says 0) and the image's place and size in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub width: u32,
    pub height: u32,
    pub left: u32,
    pub top: u32,
    pub image_width: u32,
    pub image_height: u32,
}

/// The header up to the first image descriptor: the reader stands on the image's left position.
struct Head {
    screen_w: u16,
    screen_h: u16,
    global: Option<Vec<[u8; 3]>>,
    transparent: Option<u8>,
}

fn head(r: &mut Reader<'_>) -> Option<Head> {
    if !(r.b.starts_with(b"GIF87a") || r.b.starts_with(b"GIF89a")) {
        return None;
    }
    r.at = 6;
    let screen_w = r.u16()?;
    let screen_h = r.u16()?;
    let packed = r.byte()?;
    let _background = r.byte()?;
    let _aspect = r.byte()?;
    let global = if packed & 0x80 != 0 {
        Some(r.colour_table(packed)?)
    } else {
        None
    };
    let mut transparent: Option<u8> = None;
    loop {
        match r.byte()? {
            0x21 => {
                let label = r.byte()?;
                if label == 0xF9 {
                    // Graphic control: size 4, flags, delay, transparent index, then blocks.
                    let size = usize::from(r.byte()?);
                    let block = r.take(size)?;
                    if size >= 4 && block[0] & 1 != 0 {
                        transparent = Some(block[3]);
                    }
                }
                r.skip_blocks()?;
            }
            0x2C => {
                return Some(Head {
                    screen_w,
                    screen_h,
                    global,
                    transparent,
                })
            }
            // The trailer before any image, or anything else: no picture.
            _ => return None,
        }
    }
}

/// The [`Layout`] of the GIF in `bytes`, read from its headers only (for a system decoder that
/// gives the first image at its own size, which is then placed on the picture).
pub fn layout(bytes: &[u8]) -> Option<Layout> {
    let mut r = Reader { b: bytes, at: 0 };
    let head = head(&mut r)?;
    let left = r.u16()?;
    let top = r.u16()?;
    let fw = r.u16()?;
    let fh = r.u16()?;
    if fw == 0 || fh == 0 {
        return None;
    }
    let (w, h) = if head.screen_w == 0 || head.screen_h == 0 {
        (fw, fh)
    } else {
        (head.screen_w, head.screen_h)
    };
    Some(Layout {
        width: w.into(),
        height: h.into(),
        left: left.into(),
        top: top.into(),
        image_width: fw.into(),
        image_height: fh.into(),
    })
}

/// The first image of the GIF in `bytes`, or `None`.
pub fn decode(bytes: &[u8]) -> Option<Picture> {
    let mut r = Reader { b: bytes, at: 0 };
    let head = head(&mut r)?;
    image(
        &mut r,
        head.screen_w,
        head.screen_h,
        head.global.as_deref(),
        head.transparent,
    )
}

/// `image` (RGBA, `layout`'s image size) placed on a transparent picture of `layout`'s size;
/// what falls outside the picture is cut off. `None` when `image` is not of the size given.
pub fn place(layout: &Layout, image: &[u8]) -> Option<Picture> {
    let (w, h) = (layout.width as usize, layout.height as usize);
    let (fw, fh) = (layout.image_width as usize, layout.image_height as usize);
    if !fits(w as u64, h as u64) || image.len() != fw.checked_mul(fh)?.checked_mul(4)? {
        return None;
    }
    let mut rgba = vec![0u8; w * h * 4];
    let (left, top) = (layout.left as usize, layout.top as usize);
    for y in 0..fh {
        let cy = top + y;
        if cy >= h || left >= w {
            break;
        }
        let n = fw.min(w - left);
        let src = &image[y * fw * 4..(y * fw + n) * 4];
        rgba[(cy * w + left) * 4..(cy * w + left + n) * 4].copy_from_slice(src);
    }
    Some(Picture {
        width: layout.width,
        height: layout.height,
        rgba,
    })
}

fn image(
    r: &mut Reader<'_>,
    screen_w: u16,
    screen_h: u16,
    global: Option<&[[u8; 3]]>,
    transparent: Option<u8>,
) -> Option<Picture> {
    let left = usize::from(r.u16()?);
    let top = usize::from(r.u16()?);
    let fw = usize::from(r.u16()?);
    let fh = usize::from(r.u16()?);
    let packed = r.byte()?;
    let local = if packed & 0x80 != 0 {
        Some(r.colour_table(packed)?)
    } else {
        None
    };
    let interlaced = packed & 0x40 != 0;
    let table: &[[u8; 3]] = match &local {
        Some(t) => t,
        None => global?,
    };
    if fw == 0 || fh == 0 {
        return None;
    }
    let (w, h) = if screen_w == 0 || screen_h == 0 {
        (fw, fh)
    } else {
        (usize::from(screen_w), usize::from(screen_h))
    };
    if !fits(w as u64, h as u64) || !fits(fw as u64, fh as u64) {
        return None;
    }
    let min_code = r.byte()?;
    if !(1..=11).contains(&min_code) {
        return None;
    }
    let indices = lzw(r, min_code, fw * fh)?;
    let mut rgba = vec![0u8; w * h * 4];
    let rows = interlaced_rows(fh, interlaced);
    for (n, &y) in rows.iter().enumerate() {
        // Rows the data did not reach stay transparent.
        let Some(row) = indices.get(n * fw..) else {
            break;
        };
        let canvas_y = top + y;
        if canvas_y >= h {
            continue;
        }
        for (x, &index) in row.iter().take(fw).enumerate() {
            let canvas_x = left + x;
            if canvas_x >= w || Some(index) == transparent {
                continue;
            }
            // An index past the table draws black, as the system's decoders do.
            let [cr, cg, cb] = table.get(usize::from(index)).copied().unwrap_or([0; 3]);
            let at = (canvas_y * w + canvas_x) * 4;
            rgba[at..at + 4].copy_from_slice(&[cr, cg, cb, 255]);
        }
    }
    Some(Picture {
        width: w as u32,
        height: h as u32,
        rgba,
    })
}

/// The image rows in the order they are stored: straight, or the four interlace passes.
fn interlaced_rows(h: usize, interlaced: bool) -> Vec<usize> {
    if !interlaced {
        return (0..h).collect();
    }
    let mut rows = Vec::with_capacity(h);
    for (start, step) in [(0, 8), (4, 8), (2, 4), (1, 2)] {
        rows.extend((start..h).step_by(step));
    }
    rows
}

/// Decodes the LZW data sub-blocks into at most `want` colour indices (fewer when the data ends
/// early, the file ends inside them, or an end code comes first; the rest of the image is then
/// left out). A code not yet defined is `None`.
fn lzw(r: &mut Reader<'_>, min_code: u8, want: usize) -> Option<Vec<u8>> {
    let clear = 1usize << min_code;
    let end = clear + 1;
    // Each code's entry: the code before it (`MAX_CODES` for none), its last byte, its length.
    let mut prefix = vec![MAX_CODES as u16; MAX_CODES];
    let mut suffix = vec![0u8; MAX_CODES];
    let mut length = vec![0u16; MAX_CODES];
    for c in 0..clear {
        suffix[c] = c as u8;
        length[c] = 1;
    }
    let mut next = end + 1;
    let mut width = u32::from(min_code) + 1;
    let mut previous: Option<usize> = None;
    let mut out = Vec::with_capacity(want.min(1 << 24));
    let mut scratch = vec![0u8; MAX_CODES];

    let mut bits: u32 = 0;
    let mut held: u32 = 0;
    let mut block_left = 0usize;
    'data: loop {
        while held < width {
            if block_left == 0 {
                // No more sub-blocks, or the file ends: what was decoded is kept.
                block_left = usize::from(r.byte().unwrap_or(0));
                if block_left == 0 {
                    break 'data;
                }
            }
            let Some(byte) = r.byte() else {
                break 'data;
            };
            bits |= u32::from(byte) << held;
            held += 8;
            block_left -= 1;
        }
        let code = (bits & ((1 << width) - 1)) as usize;
        bits >>= width;
        held -= width;

        if code == clear {
            next = end + 1;
            width = u32::from(min_code) + 1;
            previous = None;
            continue;
        }
        if code == end {
            break;
        }
        let first;
        if code < next {
            // A known code: write it out.
            let n = usize::from(length[code]);
            let mut c = code;
            for i in (0..n).rev() {
                scratch[i] = suffix[c];
                c = usize::from(prefix[c]);
            }
            first = scratch[0];
            out.extend_from_slice(&scratch[..n]);
            if let Some(p) = previous {
                add(&mut prefix, &mut suffix, &mut length, &mut next, p, first);
            }
        } else if code == next {
            // The code being defined: the previous string and its own first byte.
            let p = previous?;
            let n = usize::from(length[p]);
            let mut c = p;
            for i in (0..n).rev() {
                scratch[i] = suffix[c];
                c = usize::from(prefix[c]);
            }
            first = scratch[0];
            out.extend_from_slice(&scratch[..n]);
            out.push(first);
            add(&mut prefix, &mut suffix, &mut length, &mut next, p, first);
        } else {
            return None;
        }
        previous = Some(code);
        if next >= (1 << width) && width < 12 {
            width += 1;
        }
        if out.len() >= want {
            out.truncate(want);
            break;
        }
    }
    // What follows (the rest of the data, other frames) is not needed for the first image.
    Some(out)
}

fn add(
    prefix: &mut [u16],
    suffix: &mut [u8],
    length: &mut [u16],
    next: &mut usize,
    previous: usize,
    first: u8,
) {
    if *next >= MAX_CODES {
        // A full table stays as it is until the next clear code.
        return;
    }
    prefix[*next] = previous as u16;
    suffix[*next] = first;
    length[*next] = length[previous] + 1;
    *next += 1;
}
