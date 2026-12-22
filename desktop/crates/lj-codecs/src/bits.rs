// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! An MSB-first bit reader over a byte slice, as FLAC frames are coded.

/// The slice ended before the requested bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Eof;

/// How a decoder stores samples: `i32`, or `i64` for the one case of 33 bits (the side channel
/// of 32-bit stereo).
pub(crate) trait Sample: Copy {
    /// `v` without the bits that do not fit.
    fn cut(v: i64) -> Self;
    fn wide(self) -> i64;
}

impl Sample for i32 {
    #[inline(always)]
    fn cut(v: i64) -> Self {
        v as i32
    }
    #[inline(always)]
    fn wide(self) -> i64 {
        self as i64
    }
}

impl Sample for i64 {
    #[inline(always)]
    fn cut(v: i64) -> Self {
        v
    }
    #[inline(always)]
    fn wide(self) -> i64 {
        self
    }
}

pub(crate) struct BitReader<'a> {
    data: &'a [u8],
    /// Next byte of `data` to load into the cache.
    pos: usize,
    /// Valid bits sit at the top; bits below them are either zero or the true following data.
    cache: u64,
    /// Number of valid bits in `cache`.
    bits: u32,
}

impl<'a> BitReader<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        BitReader {
            data,
            pos: 0,
            cache: 0,
            bits: 0,
        }
    }

    #[inline]
    fn refill(&mut self) {
        if self.bits > 56 {
            return;
        }
        if let Some(chunk) = self.data.get(self.pos..self.pos + 8) {
            let mut word = [0u8; 8];
            word.copy_from_slice(chunk);
            let w = u64::from_be_bytes(word);
            // Whole bytes that fit; the partial byte below them is true data and is loaded again
            // by the next refill.
            let take = (64 - self.bits) / 8;
            self.cache |= w >> self.bits;
            self.bits += take * 8;
            self.pos += take as usize;
        } else {
            while self.bits <= 56 {
                let Some(&b) = self.data.get(self.pos) else {
                    break;
                };
                self.cache |= (b as u64) << (56 - self.bits);
                self.bits += 8;
                self.pos += 1;
            }
        }
    }

    #[inline]
    fn consume(&mut self, n: u32) {
        // n < 64 always here; n == 64 only when emptying, handled by callers.
        if n >= 64 {
            self.cache = 0;
            self.bits = 0;
        } else {
            self.cache <<= n;
            self.bits -= n;
        }
    }

    /// Reads `n` (0..=56) bits as an unsigned number.
    #[inline]
    pub(crate) fn read(&mut self, n: u32) -> Result<u64, Eof> {
        if n == 0 {
            return Ok(0);
        }
        if n > 56 {
            return Err(Eof);
        }
        if self.bits < n {
            self.refill();
            if self.bits < n {
                return Err(Eof);
            }
        }
        let v = self.cache >> (64 - n);
        self.consume(n);
        Ok(v)
    }

    /// Reads `n` (1..=56) bits as a two's complement signed number.
    #[inline]
    pub(crate) fn read_signed(&mut self, n: u32) -> Result<i64, Eof> {
        if n == 0 {
            return Ok(0);
        }
        let v = self.read(n)?;
        let shift = 64 - n;
        Ok(((v << shift) as i64) >> shift)
    }

    /// Counts zero bits up to and including the terminating one bit.
    pub(crate) fn read_unary(&mut self) -> Result<u64, Eof> {
        let mut count: u64 = 0;
        loop {
            if self.bits == 0 {
                self.refill();
                if self.bits == 0 {
                    return Err(Eof);
                }
            }
            let lz = self.cache.leading_zeros();
            if lz < self.bits {
                count += lz as u64;
                self.consume(lz + 1);
                return Ok(count);
            }
            count += self.bits as u64;
            self.cache = 0;
            self.bits = 0;
        }
    }

    /// Reads one Rice-coded unsigned value with parameter `k` (0..=30): a unary quotient, then
    /// `k` low bits.
    #[inline]
    pub(crate) fn read_rice(&mut self, k: u32) -> Result<u64, Eof> {
        if self.bits < 32 {
            self.refill();
        }
        let lz = self.cache.leading_zeros();
        if lz < self.bits && lz + 1 + k <= self.bits {
            let after = (self.cache << lz) << 1;
            let low = if k == 0 { 0 } else { after >> (64 - k) };
            self.cache = after << k;
            self.bits -= lz + 1 + k;
            return Ok(((lz as u64) << k) | low);
        }
        let q = self.read_unary()?;
        let low = self.read(k)?;
        Ok(q.wrapping_shl(k) | low)
    }

    /// Fills `out` with Rice-coded values of parameter `k` (0..=30), the sign in the lowest bit.
    pub(crate) fn read_rice_signed<S: Sample>(&mut self, k: u32, out: &mut [S]) -> Result<(), Eof> {
        let k = k & 31;
        // Codes to take from one refill (56 bits): nearly always as many as fit, and one that
        // does not is left to `read_rice`.
        let group = (56 / (k as usize + 6)).max(1);
        for part in out.chunks_mut(group) {
            // The state in locals, so that it stays in registers.
            let (mut pos, mut cache, mut bits) = (self.pos, self.cache, self.bits);
            if bits < 64 {
                if let Some(word) = self.data.get(pos..).and_then(|d| d.first_chunk()) {
                    cache |= u64::from_be_bytes(*word) >> bits;
                    pos += ((63 - bits) >> 3) as usize;
                    bits |= 56;
                }
            }
            for s in part {
                let lz = cache.leading_zeros();
                let used = lz + 1 + k;
                let u = if used <= bits.min(63) {
                    // The terminating one and the `k` bits below it; the one stands for 2^k.
                    let low = (cache << lz >> (63 - k)) as i64;
                    cache <<= used;
                    bits -= used;
                    (((lz as i64 - 1) << k) + low) as u64
                } else {
                    (self.pos, self.cache, self.bits) = (pos, cache, bits);
                    let u = self.read_rice(k)?;
                    (pos, cache, bits) = (self.pos, self.cache, self.bits);
                    u
                };
                *s = S::cut(((u >> 1) as i64) ^ -((u & 1) as i64));
            }
            (self.pos, self.cache, self.bits) = (pos, cache, bits);
        }
        Ok(())
    }

    /// Skips to the next byte boundary.
    pub(crate) fn align(&mut self) {
        let r = self.bits % 8;
        self.consume(r);
    }

    /// Bytes consumed so far (rounded down to a whole byte).
    pub(crate) fn byte_pos(&self) -> usize {
        self.pos - self.bits.div_ceil(8) as usize
    }

    /// True when the reader sits on a byte boundary.
    #[cfg(test)]
    pub(crate) fn is_aligned(&self) -> bool {
        self.bits.is_multiple_of(8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_bits_across_bytes() {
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
            0xBC,
        ];
        let mut br = BitReader::new(&data);
        assert_eq!(br.read(1).unwrap(), 1);
        assert_eq!(br.read(3).unwrap(), 0b010);
        assert_eq!(br.read(8).unwrap(), 0b1100_0101);
        assert_eq!(br.read_signed(4).unwrap(), 3);
        assert!(br.is_aligned());
        assert_eq!(br.byte_pos(), 2);
        assert_eq!(br.read_signed(8).unwrap(), -1);
        assert_eq!(br.read(56).unwrap(), 0x00_1234_5678_9ABC);
        assert_eq!(br.read(1), Err(Eof));
    }

    #[test]
    fn unary_and_rice() {
        // 0001 | 1 | 000 00000000 01
        let data = [0b0001_1000, 0, 0b0100_0000];
        let mut br = BitReader::new(&data);
        assert_eq!(br.read_unary().unwrap(), 3);
        assert_eq!(br.read_unary().unwrap(), 0);
        assert_eq!(br.read_unary().unwrap(), 12);
        assert!(br.read_unary().is_err());

        // Rice k=2: quotient 2 (001), low 0b11 -> 2*4+3 = 11; then quotient 0, low 0b01 -> 1.
        let data = [0b0011_1101, 0];
        let mut br = BitReader::new(&data);
        assert_eq!(br.read_rice(2).unwrap(), 11);
        assert_eq!(br.read_rice(2).unwrap(), 1);
    }

    #[test]
    fn rice_slow_path_matches_fast_path() {
        // A long run of zeros forces the slow path.
        let mut data = vec![0u8; 20];
        data.push(0b1011_0000);
        let mut br = BitReader::new(&data);
        assert_eq!(br.read_rice(3).unwrap(), (160 << 3) | 0b011);
    }

    #[test]
    fn align_and_byte_pos() {
        let data = [0xAB, 0xCD, 0xEF];
        let mut br = BitReader::new(&data);
        br.read(3).unwrap();
        br.align();
        assert_eq!(br.byte_pos(), 1);
        assert_eq!(br.read(8).unwrap(), 0xCD);
        br.align();
        assert_eq!(br.byte_pos(), 2);
    }
}
