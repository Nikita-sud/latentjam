// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Checksums.kt (Crc32, OggCrc)

const fn crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xEDB8_8320
            } else {
                c >> 1
            };
            k += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
}

const CRC32_TABLE: [u32; 256] = crc32_table();

/// CRC-32 (IEEE 802.3, reflected), the checksum zip and PNG use. Streaming.
#[derive(Clone, Debug)]
pub struct Crc32 {
    crc: u32,
}

impl Default for Crc32 {
    fn default() -> Self {
        Crc32 { crc: 0xFFFF_FFFF }
    }
}

impl Crc32 {
    pub fn new() -> Crc32 {
        Crc32::default()
    }

    pub fn update(&mut self, bytes: &[u8]) {
        let mut c = self.crc;
        for &b in bytes {
            c = CRC32_TABLE[((c ^ u32::from(b)) & 0xFF) as usize] ^ (c >> 8);
        }
        self.crc = c;
    }

    /// The checksum of everything passed to [`update`](Self::update) so far.
    pub fn value(&self) -> i64 {
        i64::from(!self.crc)
    }

    pub fn of(bytes: &[u8]) -> i64 {
        let mut crc = Crc32::new();
        crc.update(bytes);
        crc.value()
    }
}

const fn ogg_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut r = (n as u32) << 24;
        let mut k = 0;
        while k < 8 {
            r = if r & 0x8000_0000 != 0 {
                (r << 1) ^ 0x04C1_1DB7
            } else {
                r << 1
            };
            k += 1;
        }
        table[n] = r;
        n += 1;
    }
    table
}

const OGG_TABLE: [u32; 256] = ogg_table();

/// The Ogg page checksum: polynomial 0x04C11DB7, initial value 0, no reflection, no final XOR.
pub fn ogg_crc(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0;
    for &b in bytes {
        crc = (crc << 8) ^ OGG_TABLE[(((crc >> 24) ^ u32::from(b)) & 0xFF) as usize];
    }
    crc
}

/// The checksum that ends a FLAC frame header: polynomial 0x07, initial value 0.
pub fn flac_crc8(bytes: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &b in bytes {
        crc ^= b;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 {
                (crc << 1) ^ 0x07
            } else {
                crc << 1
            };
        }
    }
    crc
}
