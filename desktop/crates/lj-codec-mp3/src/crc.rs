// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The two CRC-16 variants an MP3 file carries: the frame check word of ISO/IEC 11172-3
//! (polynomial 0x8005, MSB first, start value 0xFFFF) and the LAME tag's own check (the same
//! polynomial reflected, 0xA001, LSB first, start value 0).

const fn table_msb() -> [u16; 256] {
    let mut t = [0u16; 256];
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
        t[i] = c;
        i += 1;
    }
    t
}

const fn table_lsb() -> [u16; 256] {
    let mut t = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u16;
        let mut b = 0;
        while b < 8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xA001
            } else {
                c >> 1
            };
            b += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

static T_MSB: [u16; 256] = table_msb();
static T_LSB: [u16; 256] = table_lsb();

/// Continues the frame CRC over whole bytes.
pub(crate) fn update_bytes(mut c: u16, data: &[u8]) -> u16 {
    for &b in data {
        c = (c << 8) ^ T_MSB[((c >> 8) as u8 ^ b) as usize];
    }
    c
}

/// Continues the frame CRC over the first `nbits` bits of `data` (MSB first). Layer I and II
/// protect a bit count that need not be a whole number of bytes.
pub(crate) fn update_bits(mut c: u16, data: &[u8], nbits: usize) -> u16 {
    let whole = nbits / 8;
    c = update_bytes(c, data.get(..whole).unwrap_or(data));
    let rest = nbits % 8;
    if rest > 0 {
        let b = data.get(whole).copied().unwrap_or(0);
        for i in 0..rest {
            let bit = (b >> (7 - i)) & 1;
            let top = (c >> 15) as u8 & 1;
            c <<= 1;
            if top ^ bit != 0 {
                c ^= 0x8005;
            }
        }
    }
    c
}

/// The frame check word over the header's last two bytes and `nbits` bits of `body`.
pub(crate) fn frame_crc(header: &[u8; 4], body: &[u8], nbits: usize) -> u16 {
    let c = update_bytes(0xFFFF, &header[2..4]);
    update_bits(c, body, nbits)
}

/// The LAME tag check over the first 190 bytes of the tag frame.
pub(crate) fn lame_crc(data: &[u8]) -> u16 {
    data.iter()
        .fold(0u16, |c, &b| (c >> 8) ^ T_LSB[((c as u8) ^ b) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_values() {
        // CRC-16/CMS ("123456789" -> 0xAEE7) has the frame CRC's parameters; CRC-16/ARC
        // (0xBB3D) has the LAME tag's.
        assert_eq!(update_bytes(0xFFFF, b"123456789"), 0xAEE7);
        assert_eq!(lame_crc(b"123456789"), 0xBB3D);
    }

    #[test]
    fn bitwise_matches_bytewise() {
        let data: Vec<u8> = (0..64u32).map(|i| (i * 37 + 11) as u8).collect();
        for n in 0..data.len() {
            assert_eq!(
                update_bits(0xFFFF, &data, n * 8),
                update_bytes(0xFFFF, &data[..n])
            );
        }
        // A partial byte equals feeding its bits one at a time.
        let c = update_bits(0xFFFF, &[0b1011_0000], 4);
        let mut d = 0xFFFFu16;
        for bit in [1u16, 0, 1, 1] {
            let top = d >> 15;
            d <<= 1;
            if top ^ bit != 0 {
                d ^= 0x8005;
            }
        }
        assert_eq!(c, d);
    }
}
