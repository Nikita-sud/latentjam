// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! An MSB-first bit reader over a byte slice. Reading past the end yields zero bits instead of
//! failing, and the caller compares [`BitReader::pos`] with the limit it was given: Layer III
//! lengths come from the stream and can lie, so every region is checked once after decoding
//! rather than on every bit.

pub(crate) struct BitReader<'a> {
    data: &'a [u8],
    /// Next byte of `data` to load into the cache (may pass the end; those bytes read as zero).
    next: usize,
    /// Valid bits sit at the top of the cache.
    cache: u64,
    bits: u32,
    /// Bits consumed since the start of `data`.
    pos: usize,
}

impl<'a> BitReader<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        BitReader {
            data,
            next: 0,
            cache: 0,
            bits: 0,
            pos: 0,
        }
    }

    /// A reader that starts `bit` bits into `data`.
    pub(crate) fn at(data: &'a [u8], bit: usize) -> Self {
        let mut r = BitReader::new(data);
        let byte = bit / 8;
        if byte >= data.len() {
            // Everything from here reads as zero.
            r.next = data.len();
            r.pos = bit;
            return r;
        }
        r.next = byte;
        r.pos = byte * 8;
        r.skip((bit % 8) as u32);
        r
    }

    #[inline]
    fn refill(&mut self) {
        if let Some(chunk) = self.data.get(self.next..self.next + 8) {
            let mut w = [0u8; 8];
            w.copy_from_slice(chunk);
            let w = u64::from_be_bytes(w);
            let take = (64 - self.bits) / 8;
            // `bits` < 64 here, so the shift is in range.
            self.cache |= w >> self.bits;
            self.bits += take * 8;
            self.next += take as usize;
        } else {
            while self.bits <= 56 {
                let b = self.data.get(self.next).copied().unwrap_or(0);
                self.cache |= (b as u64) << (56 - self.bits);
                self.bits += 8;
                self.next += 1;
            }
        }
    }

    /// The next `n` (0..=32) bits without consuming them.
    #[inline]
    pub(crate) fn peek(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        if self.bits < n {
            self.refill();
        }
        (self.cache >> (64 - n)) as u32
    }

    /// Drops `n` (0..=32) bits.
    #[inline]
    pub(crate) fn skip(&mut self, n: u32) {
        if n == 0 {
            return;
        }
        if self.bits < n {
            self.refill();
        }
        self.cache <<= n;
        self.bits -= n;
        self.pos += n as usize;
    }

    /// Reads `n` (0..=32) bits as an unsigned number.
    #[inline]
    pub(crate) fn read(&mut self, n: u32) -> u32 {
        let v = self.peek(n);
        self.skip(n);
        v
    }

    #[inline]
    pub(crate) fn bit(&mut self) -> bool {
        self.read(1) != 0
    }

    /// Bits consumed since the start of the slice.
    #[inline]
    pub(crate) fn pos(&self) -> usize {
        self.pos
    }

    /// Bits in the slice.
    pub(crate) fn len(&self) -> usize {
        self.data.len() * 8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_across_bytes_and_past_the_end() {
        let data = [
            0b1010_1100,
            0b0101_0011,
            0xFF,
            0x00,
            0x12,
            0x34,
            0x56,
            0x78,
            0x9A,
        ];
        let mut r = BitReader::new(&data);
        assert_eq!(r.read(1), 1);
        assert_eq!(r.read(3), 0b010);
        assert_eq!(r.read(8), 0b1100_0101);
        assert_eq!(r.peek(4), 0b0011);
        assert_eq!(r.read(4), 0b0011);
        assert_eq!(r.pos(), 16);
        assert_eq!(r.read(32), 0xFF00_1234);
        assert_eq!(r.read(24), 0x56_789A);
        assert_eq!(r.pos(), 72);
        // Past the end: zeros, and the position keeps counting.
        assert_eq!(r.read(32), 0);
        assert_eq!(r.pos(), 104);
        assert!(r.pos() > r.len());
    }

    #[test]
    fn starts_mid_byte() {
        let data = [0xAB, 0xCD, 0xEF];
        let mut r = BitReader::at(&data, 4);
        assert_eq!(r.read(8), 0xBC);
        assert_eq!(r.pos(), 12);
        let mut r = BitReader::at(&data, 16);
        assert_eq!(r.read(8), 0xEF);
        let mut r = BitReader::at(&data, 100);
        assert_eq!(r.read(8), 0);
    }
}
