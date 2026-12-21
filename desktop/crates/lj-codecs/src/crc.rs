// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The three checksums the formats use, all MSB-first with a zero start value and no final XOR:
//! FLAC frame header CRC-8 (polynomial 0x07), FLAC frame CRC-16 (0x8005), Ogg page CRC-32
//! (0x04C11DB7).

const fn table8() -> [u8; 256] {
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u8;
        let mut b = 0;
        while b < 8 {
            c = if c & 0x80 != 0 {
                (c << 1) ^ 0x07
            } else {
                c << 1
            };
            b += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

/// Eight tables so CRC-16 can take eight bytes per step; it runs over every byte of every frame.
const fn tables16() -> [[u16; 256]; 8] {
    let mut t = [[0u16; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut c = (i as u16) << 8;
        let mut b = 0;
        while b < 8 {
            c = if c & 0x8000 != 0 {
                (c << 1) ^ 0x8005
            } else {
                c << 1
            };
            b += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut k = 1;
    while k < 8 {
        let mut i = 0;
        while i < 256 {
            let prev = t[k - 1][i];
            t[k][i] = (prev << 8) ^ t[0][(prev >> 8) as usize];
            i += 1;
        }
        k += 1;
    }
    t
}

/// Eight tables so CRC-32 can take eight bytes per step; it runs over every byte of every Ogg
/// page, and an Ogg file is read whole when it is opened.
const fn tables32() -> [[u32; 256]; 8] {
    let mut t = [[0u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut c = (i as u32) << 24;
        let mut b = 0;
        while b < 8 {
            c = if c & 0x8000_0000 != 0 {
                (c << 1) ^ 0x04C1_1DB7
            } else {
                c << 1
            };
            b += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut k = 1;
    while k < 8 {
        let mut i = 0;
        while i < 256 {
            let prev = t[k - 1][i];
            t[k][i] = (prev << 8) ^ t[0][(prev >> 24) as usize];
            i += 1;
        }
        k += 1;
    }
    t
}

static T8: [u8; 256] = table8();
static T16: [[u16; 256]; 8] = tables16();
static T32: [[u32; 256]; 8] = tables32();

pub(crate) fn crc8(data: &[u8]) -> u8 {
    data.iter().fold(0u8, |c, &b| T8[(c ^ b) as usize])
}

pub(crate) fn crc16(data: &[u8]) -> u16 {
    let mut c: u16 = 0;
    let (blocks, rest) = data.as_chunks::<8>();
    for ch in blocks {
        // The running CRC folds into the first two bytes of the block.
        let b0 = ch[0] ^ (c >> 8) as u8;
        let b1 = ch[1] ^ c as u8;
        c = T16[7][b0 as usize]
            ^ T16[6][b1 as usize]
            ^ T16[5][ch[2] as usize]
            ^ T16[4][ch[3] as usize]
            ^ T16[3][ch[4] as usize]
            ^ T16[2][ch[5] as usize]
            ^ T16[1][ch[6] as usize]
            ^ T16[0][ch[7] as usize];
    }
    for &b in rest {
        c = (c << 8) ^ T16[0][((c >> 8) as u8 ^ b) as usize];
    }
    c
}

#[cfg(test)]
pub(crate) fn crc32(data: &[u8]) -> u32 {
    crc32_update(0, data)
}

/// CRC-32 continued over more data, for an Ogg page whose CRC field is zeroed in place.
pub(crate) fn crc32_update(mut c: u32, data: &[u8]) -> u32 {
    let (blocks, rest) = data.as_chunks::<8>();
    for ch in blocks {
        // The running CRC folds into the first four bytes of the block.
        let b0 = ch[0] ^ (c >> 24) as u8;
        let b1 = ch[1] ^ (c >> 16) as u8;
        let b2 = ch[2] ^ (c >> 8) as u8;
        let b3 = ch[3] ^ c as u8;
        c = T32[7][b0 as usize]
            ^ T32[6][b1 as usize]
            ^ T32[5][b2 as usize]
            ^ T32[4][b3 as usize]
            ^ T32[3][ch[4] as usize]
            ^ T32[2][ch[5] as usize]
            ^ T32[1][ch[6] as usize]
            ^ T32[0][ch[7] as usize];
    }
    for &b in rest {
        c = (c << 8) ^ T32[0][((c >> 24) as u8 ^ b) as usize];
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_values() {
        // Standard "123456789" check values for these parameter sets.
        assert_eq!(crc8(b"123456789"), 0xF4);
        assert_eq!(crc16(b"123456789"), 0xFEE8);
        assert_eq!(crc32(b"123456789"), 0x89A1_897F);
        assert_eq!(crc32_update(crc32(b"1234"), b"56789"), 0x89A1_897F);
    }

    #[test]
    fn crc32_sliced_matches_bytewise() {
        let data: Vec<u8> = (0..1000u32).map(|i| (i * 7919 % 251) as u8).collect();
        for start in [0u32, 1, 0xDEAD_BEEF, u32::MAX] {
            for len in 0..data.len() {
                let slow = data[..len].iter().fold(start, |c, &b| {
                    (c << 8) ^ T32[0][((c >> 24) as u8 ^ b) as usize]
                });
                assert_eq!(crc32_update(start, &data[..len]), slow, "len {len}");
            }
        }
    }

    #[test]
    fn crc16_sliced_matches_bytewise() {
        let data: Vec<u8> = (0..1000u32).map(|i| (i * 7919 % 251) as u8).collect();
        for len in 0..data.len() {
            let slow = data[..len].iter().fold(0u16, |c, &b| {
                (c << 8) ^ T16[0][((c >> 8) as u8 ^ b) as usize]
            });
            assert_eq!(crc16(&data[..len]), slow, "len {len}");
        }
    }
}
