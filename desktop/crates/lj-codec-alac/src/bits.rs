// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from Apple Lossless Audio Codec sources (ALACBitUtilities.c), Copyright (c) 2011
// Apple Inc., Apache License 2.0.

//! MSB-first bit reader over one packet. Reads past the end give zero bits and leave the position
//! past the end, where the caller's checks find it; nothing here can index out of bounds.

#[derive(Clone, Copy)]
pub(crate) struct BitReader<'a> {
    data: &'a [u8],
    /// Position in bits from the start of `data`; may run past the end.
    pos: usize,
}

impl<'a> BitReader<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        BitReader { data, pos: 0 }
    }

    pub(crate) fn pos(&self) -> usize {
        self.pos
    }

    pub(crate) fn set_pos(&mut self, pos: usize) {
        self.pos = pos;
    }

    pub(crate) fn len_bits(&self) -> usize {
        self.data.len() * 8
    }

    /// True while the position is inside the packet (Apple: `bits->cur < bits->end`).
    pub(crate) fn inside(&self) -> bool {
        (self.pos >> 3) < self.data.len()
    }

    /// True when the position has not run past the end (Apple: `bits->cur <= bits->end`).
    pub(crate) fn not_past_end(&self) -> bool {
        self.pos <= self.len_bits()
    }

    /// The 64 bits starting at byte `byte`, zero-padded past the end.
    #[inline]
    fn load64(&self, byte: usize) -> u64 {
        if let Some(s) = self.data.get(byte..byte + 8) {
            let mut a = [0u8; 8];
            a.copy_from_slice(s);
            u64::from_be_bytes(a)
        } else {
            let mut a = [0u8; 8];
            if byte < self.data.len() {
                let s = &self.data[byte..];
                a[..s.len()].copy_from_slice(s);
            }
            u64::from_be_bytes(a)
        }
    }

    /// The bits from `pos` on, at least 57 of them true, from the top down (zeros past the end).
    #[inline(always)]
    pub(crate) fn word_at(&self, pos: usize) -> u64 {
        self.load64(pos >> 3) << (pos & 7)
    }

    /// The eight bytes at `byte`, when all of them are in the packet.
    #[inline(always)]
    pub(crate) fn whole64(&self, byte: usize) -> Option<u64> {
        let word = self.data.get(byte..)?.first_chunk()?;
        Some(u64::from_be_bytes(*word))
    }

    /// The next 32 bits at `pos` without moving (zeros past the end).
    #[inline]
    pub(crate) fn peek32_at(&self, pos: usize) -> u32 {
        let w = self.load64(pos >> 3) << (pos & 7);
        (w >> 32) as u32
    }

    /// `n` (0..=32) bits at bit position `pos`, without moving.
    #[inline]
    pub(crate) fn bits_at(&self, pos: usize, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        let w = self.load64(pos >> 3) << (pos & 7);
        (w >> (64 - n)) as u32
    }

    /// `n` (0..=57) bits at bit position `pos` as a u64.
    pub(crate) fn bits64_at(&self, pos: usize, n: u32) -> u64 {
        if n == 0 {
            return 0;
        }
        if n <= 32 {
            return self.bits_at(pos, n) as u64;
        }
        let hi = self.bits_at(pos, n - 32) as u64;
        let lo = self.bits_at(pos + (n - 32) as usize, 32) as u64;
        (hi << 32) | lo
    }

    /// Reads `n` (0..=32) bits.
    #[inline]
    pub(crate) fn read(&mut self, n: u32) -> u32 {
        let v = self.bits_at(self.pos, n);
        self.pos = self.pos.saturating_add(n as usize);
        v
    }

    pub(crate) fn advance(&mut self, n: usize) {
        self.pos = self.pos.saturating_add(n);
    }

    pub(crate) fn byte_align(&mut self) {
        self.pos = self.pos.saturating_add(7) & !7;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_msb_first_and_zero_past_end() {
        let d = [0b1010_1100, 0xFF, 0x01];
        let mut r = BitReader::new(&d);
        assert_eq!(r.read(1), 1);
        assert_eq!(r.read(3), 0b010);
        assert_eq!(r.read(8), 0b1100_1111);
        assert_eq!(r.read(12), 0b1111_0000_0001);
        assert!(!r.inside());
        assert!(r.not_past_end());
        assert_eq!(r.read(32), 0);
        assert!(!r.not_past_end());
        let r = BitReader::new(&d);
        assert_eq!(r.peek32_at(4), 0xCFF0_1000);
        assert_eq!(r.bits_at(3, 32), 0x67F8_0800);
        assert_eq!(r.bits64_at(0, 33), 0x1_59FE_0200);
        let mut r = BitReader::new(&d);
        r.read(3);
        r.byte_align();
        assert_eq!(r.pos(), 8);
        r.byte_align();
        assert_eq!(r.pos(), 8);
    }
}
