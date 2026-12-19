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
//! not noticed here.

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

#[cfg(test)]
mod tests {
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
}
