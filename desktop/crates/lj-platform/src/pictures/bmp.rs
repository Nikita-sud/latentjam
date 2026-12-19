// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Our own Windows bitmap (BMP) decoder, from the format's public description: the 14-byte file
//! header, then an OS/2 1.x core header (12 bytes) or a Windows info header (40 bytes and its
//! longer versions: 52, 56, 64, 108, 124). Read: 1, 2, 4 and 8 bits through the palette; 16, 24
//! and 32 bits uncompressed or with bit masks (`BI_BITFIELDS`, `BI_ALPHABITFIELDS`). Not read
//! (`None`): run-length (RLE4/RLE8) and embedded JPEG/PNG bitmaps, which covers do not come in.
//! Rows may run bottom-up (positive height) or top-down (negative). A file cut short is `None`.

use super::{fits, Picture};

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;
const BI_ALPHABITFIELDS: u32 = 6;

/// One channel's bit mask: where it sits and how wide it is (at most 8 bits are kept).
#[derive(Clone, Copy)]
struct Channel {
    shift: u32,
    bits: u32,
}

impl Channel {
    fn of(mask: u32) -> Option<Channel> {
        if mask == 0 {
            return Some(Channel { shift: 0, bits: 0 });
        }
        let shift = mask.trailing_zeros();
        let bits = (mask >> shift).trailing_ones();
        // A mask with a hole in it is not a channel.
        if (mask >> shift).checked_shr(bits).unwrap_or(0) != 0 {
            return None;
        }
        Some(Channel { shift, bits })
    }

    /// The channel of `pixel` scaled to 0..=255; `none` when the mask is empty.
    fn take(self, pixel: u32, none: u8) -> u8 {
        if self.bits == 0 {
            return none;
        }
        let max = if self.bits >= 32 {
            u32::MAX
        } else {
            (1u32 << self.bits) - 1
        };
        let v = (pixel >> self.shift) & max;
        ((u64::from(v) * 255 + u64::from(max) / 2) / u64::from(max)) as u8
    }
}

/// The picture in `bytes`, or `None` when it is not a BMP this reads or is damaged.
pub fn decode(bytes: &[u8]) -> Option<Picture> {
    if bytes.get(..2)? != b"BM" {
        return None;
    }
    let data_at = u32_at(bytes, 10)? as usize;
    let header = u32_at(bytes, 14)? as usize;
    let (width, height, bpp, compression, palette_at, palette_entry): (
        i64,
        i64,
        u16,
        u32,
        usize,
        usize,
    );
    let mut colours_used = 0u32;
    if header == 12 {
        width = i64::from(u16_at(bytes, 18)?);
        height = i64::from(u16_at(bytes, 20)?);
        bpp = u16_at(bytes, 24)?;
        compression = BI_RGB;
        palette_at = 14 + 12;
        palette_entry = 3;
    } else if matches!(header, 40 | 52 | 56 | 64 | 108 | 124) {
        width = i64::from(u32_at(bytes, 18)? as i32);
        height = i64::from(u32_at(bytes, 22)? as i32);
        bpp = u16_at(bytes, 28)?;
        compression = u32_at(bytes, 30)?;
        colours_used = u32_at(bytes, 46)?;
        palette_at = 14 + header;
        palette_entry = 4;
    } else {
        return None;
    }
    let top_down = height < 0;
    let (w, h) = (width, height.abs());
    if w <= 0 || !fits(w as u64, h as u64) {
        return None;
    }
    let (w, h) = (w as usize, h as usize);

    // The masks of 16- and 32-bit pixels: after a 40-byte header, else inside the longer one.
    let masks = |count: usize| -> Option<Vec<u32>> {
        let at = 14 + 40;
        (0..count).map(|i| u32_at(bytes, at + i * 4)).collect()
    };
    let (r, g, b, a) = match (bpp, compression) {
        (1 | 2 | 4 | 8 | 24, BI_RGB) => (0, 0, 0, 0),
        (16, BI_RGB) => (0x7C00, 0x03E0, 0x001F, 0),
        (32, BI_RGB) => (0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0),
        (16 | 32, BI_BITFIELDS) => {
            let m = masks(3)?;
            // A header long enough to hold the alpha mask gives it too.
            let alpha = if header >= 56 {
                u32_at(bytes, 14 + 52)?
            } else {
                0
            };
            (m[0], m[1], m[2], alpha)
        }
        (16 | 32, BI_ALPHABITFIELDS) => {
            let m = masks(4)?;
            (m[0], m[1], m[2], m[3])
        }
        _ => return None,
    };
    let channels = [
        Channel::of(r)?,
        Channel::of(g)?,
        Channel::of(b)?,
        Channel::of(a)?,
    ];

    let palette: Vec<[u8; 3]> = if bpp <= 8 {
        let most = 1usize << bpp;
        let count = match colours_used as usize {
            0 => most,
            n => n.min(most),
        };
        // The palette ends where the pixels start (a short palette is allowed).
        let room = data_at.checked_sub(palette_at)? / palette_entry;
        let count = count.min(room);
        if count == 0 {
            return None;
        }
        (0..count)
            .map(|i| {
                let e = bytes.get(palette_at + i * palette_entry..)?.get(..3)?;
                Some([e[2], e[1], e[0]])
            })
            .collect::<Option<_>>()?
    } else {
        Vec::new()
    };

    let stride = (w.checked_mul(usize::from(bpp))?.checked_add(31)? / 32).checked_mul(4)?;
    let end = stride.checked_mul(h)?.checked_add(data_at)?;
    if end > bytes.len() {
        return None;
    }
    let mut rgba = vec![0u8; w * h * 4];
    for row in 0..h {
        let src = &bytes[data_at + row * stride..data_at + (row + 1) * stride];
        let y = if top_down { row } else { h - 1 - row };
        let dst = &mut rgba[y * w * 4..(y + 1) * w * 4];
        for x in 0..w {
            let px: [u8; 4] = match bpp {
                1 | 2 | 4 | 8 => {
                    let bits = usize::from(bpp);
                    let bit = x * bits;
                    let byte = src[bit / 8];
                    let index = (byte >> (8 - bits - bit % 8)) & ((1u16 << bits) - 1) as u8;
                    // An index past the palette is black, as the system's decoders draw it.
                    let [r, g, b] = palette.get(usize::from(index)).copied().unwrap_or([0; 3]);
                    [r, g, b, 255]
                }
                24 => [src[x * 3 + 2], src[x * 3 + 1], src[x * 3], 255],
                _ => {
                    let pixel = if bpp == 16 {
                        u32::from(u16::from_le_bytes([src[x * 2], src[x * 2 + 1]]))
                    } else {
                        u32::from_le_bytes(src[x * 4..x * 4 + 4].try_into().ok()?)
                    };
                    [
                        channels[0].take(pixel, 0),
                        channels[1].take(pixel, 0),
                        channels[2].take(pixel, 0),
                        channels[3].take(pixel, 255),
                    ]
                }
            };
            dst[x * 4..x * 4 + 4].copy_from_slice(&px);
        }
    }
    Some(Picture {
        width: w as u32,
        height: h as u32,
        rgba,
    })
}
