// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! An LSB-first bit reader over one packet, as Vorbis packs its fields (spec section 2).
//!
//! Reading past the end of the packet is the "end-of-packet" condition. It is not an error in
//! Vorbis audio packets, so it is a plain value here, and it is sticky: once hit, every later
//! read fails too (spec 2.1.8).

/// The packet ended before the requested bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Eop;

#[derive(Clone)]
pub(crate) struct BitReader<'a> {
    data: &'a [u8],
    /// Next byte of `data` to load into the cache.
    pos: usize,
    /// Valid bits sit at the bottom; bits above them are zero or the true following data.
    cache: u64,
    /// Number of valid bits in `cache`, at most 63.
    bits: u32,
    eop: bool,
}

impl<'a> BitReader<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        BitReader {
            data,
            pos: 0,
            cache: 0,
            bits: 0,
            eop: false,
        }
    }

    /// Fills the cache to 56 bits or more, whatever it holds, while eight more bytes of data are
    /// there. `false` near the packet's end: then nothing has changed.
    #[inline(always)]
    pub(crate) fn top_up(&mut self) -> bool {
        let Some(word) = self.data.get(self.pos..).and_then(|d| d.first_chunk()) else {
            return false;
        };
        // Whole bytes that fit; the partial byte above them is true data and is loaded again by
        // the next refill.
        self.cache |= u64::from_le_bytes(*word) << self.bits;
        self.pos += ((63 - self.bits) / 8) as usize;
        self.bits |= 56;
        true
    }

    /// The cache's lowest `n` (at most 32) bits, without a look at whether it holds them.
    #[inline(always)]
    pub(crate) fn cached(&self, n: u32) -> u32 {
        (self.cache & ((1u64 << n) - 1)) as u32
    }

    /// Whether the cache holds `n` bits.
    #[inline(always)]
    pub(crate) fn holds(&self, n: u32) -> bool {
        self.bits >= n
    }

    /// Takes the number of bits in the lowest six bits of `n` from the cache, which holds them.
    #[inline(always)]
    pub(crate) fn take_cached(&mut self, n: u32) {
        self.cache >>= n & 63;
        self.bits -= n & 63;
    }

    /// Fills the cache to 56 bits or more, or with all there is.
    #[inline]
    pub(crate) fn fill(&mut self) {
        if !self.top_up() {
            while self.bits < 56 {
                let Some(&b) = self.data.get(self.pos) else {
                    break;
                };
                self.cache |= (b as u64) << self.bits;
                self.bits += 8;
                self.pos += 1;
            }
        }
    }

    /// True once a read has run past the end.
    pub(crate) fn eop(&self) -> bool {
        self.eop
    }

    /// Bits not yet read.
    pub(crate) fn remaining(&self) -> u64 {
        if self.eop {
            return 0;
        }
        (self.data.len() - self.pos) as u64 * 8 + self.bits as u64
    }

    /// The next `n` (0..=32) bits without consuming them; zeros past the end.
    #[inline]
    pub(crate) fn peek(&mut self, n: u32) -> u32 {
        if self.bits < n {
            self.fill();
        }
        (self.cache & ((1u64 << n) - 1)) as u32
    }

    /// Consumes `n` (0..=32) bits that were peeked.
    #[inline]
    pub(crate) fn consume(&mut self, n: u32) -> Result<(), Eop> {
        if self.eop {
            return Err(Eop);
        }
        if self.bits < n {
            self.fill();
            if self.bits < n {
                self.set_eop();
                return Err(Eop);
            }
        }
        self.cache >>= n;
        self.bits -= n;
        Ok(())
    }

    fn set_eop(&mut self) {
        self.eop = true;
        self.cache = 0;
        self.bits = 0;
        self.pos = self.data.len();
    }

    /// Reads `n` (0..=32) bits as an unsigned number. A zero-bit read succeeds unless the end
    /// was already hit (spec 2.1.9).
    #[inline]
    pub(crate) fn read(&mut self, n: u32) -> Result<u32, Eop> {
        if self.eop {
            return Err(Eop);
        }
        if n == 0 {
            return Ok(0);
        }
        if self.bits < n {
            self.fill();
            if self.bits < n {
                self.set_eop();
                return Err(Eop);
            }
        }
        let v = (self.cache & ((1u64 << n) - 1)) as u32;
        self.cache >>= n;
        self.bits -= n;
        Ok(v)
    }

    #[inline]
    pub(crate) fn read_bool(&mut self) -> Result<bool, Eop> {
        Ok(self.read(1)? != 0)
    }
}

/// Position of the highest set bit, 1-based; 0 for zero and negative numbers (spec 9.2.1).
pub(crate) fn ilog(x: i64) -> u32 {
    if x <= 0 {
        0
    } else {
        64 - (x as u64).leading_zeros()
    }
}

// Also built for the `testenc` feature: the test encoder writes with these helpers.
#[cfg(any(test, feature = "testenc"))]
#[cfg_attr(not(test), allow(dead_code, unused_imports))]
pub(crate) mod tests {
    use super::*;

    /// LSB-first bit writer for building test packets.
    #[derive(Default)]
    pub(crate) struct BitWriter {
        pub bytes: Vec<u8>,
        bit: u32,
    }

    impl BitWriter {
        pub(crate) fn put(&mut self, value: u64, n: u32) {
            for i in 0..n {
                if self.bit == 0 {
                    self.bytes.push(0);
                }
                let b = ((value >> i) & 1) as u8;
                if let Some(last) = self.bytes.last_mut() {
                    *last |= b << self.bit;
                }
                self.bit = (self.bit + 1) % 8;
            }
        }
        pub(crate) fn put_bool(&mut self, b: bool) {
            self.put(b as u64, 1);
        }
    }

    #[test]
    fn spec_coding_example() {
        // Section 2.1.6: 12 in 4 bits, -1 in 3 bits, 17 in 7 bits, 6969 in 13 bits.
        let mut w = BitWriter::default();
        w.put(12, 4);
        w.put(0b111, 3);
        w.put(17, 7);
        w.put(6969, 13);
        assert_eq!(
            w.bytes,
            [0b1111_1100, 0b0100_1000, 0b1100_1110, 0b0000_0110]
        );
        let mut r = BitReader::new(&w.bytes);
        // Section 2.1.7 reads two 2-bit fields first.
        assert_eq!(r.read(2), Ok(0b00));
        assert_eq!(r.read(2), Ok(0b11));
        let mut r = BitReader::new(&w.bytes);
        assert_eq!(r.read(4), Ok(12));
        assert_eq!(r.read(3), Ok(7));
        assert_eq!(r.read(7), Ok(17));
        assert_eq!(r.read(13), Ok(6969));
        // Five padding bits remain, then the end.
        assert_eq!(r.remaining(), 5);
        assert_eq!(r.read(5), Ok(0));
        assert_eq!(r.read(0), Ok(0));
        assert_eq!(r.read(1), Err(Eop));
        assert!(r.eop());
        // Sticky, including zero-bit reads.
        assert_eq!(r.read(0), Err(Eop));
    }

    #[test]
    fn long_reads_and_peeks() {
        let data: Vec<u8> = (0..40u32).map(|i| (i * 37 + 11) as u8).collect();
        let mut w = BitWriter::default();
        let mut vals = Vec::new();
        let mut seed = 12345u64;
        for i in 0..60 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let n = (i % 33) as u32;
            let v = if n == 0 {
                0
            } else {
                (seed >> 20) & ((1u64 << n) - 1)
            };
            w.put(v, n);
            vals.push((v as u32, n));
        }
        let mut r = BitReader::new(&w.bytes);
        for &(v, n) in &vals {
            assert_eq!(r.peek(n), v);
            assert_eq!(r.read(n), Ok(v), "width {n}");
        }
        // Reading more than is left fails and leaves the reader at the end.
        let mut r = BitReader::new(&data);
        for _ in 0..10 {
            assert!(r.read(32).is_ok());
        }
        assert_eq!(r.remaining(), 0);
        assert_eq!(r.peek(32), 0);
        assert_eq!(r.consume(1), Err(Eop));
        let mut r = BitReader::new(&data);
        assert!(r.read(31).is_ok());
        assert_eq!(r.remaining(), 40 * 8 - 31);
        for _ in 0..9 {
            assert!(r.read(32).is_ok());
        }
        assert_eq!(r.read(2), Err(Eop));
        assert_eq!(r.remaining(), 0);
    }

    #[test]
    fn ilog_values() {
        assert_eq!(ilog(0), 0);
        assert_eq!(ilog(1), 1);
        assert_eq!(ilog(2), 2);
        assert_eq!(ilog(3), 2);
        assert_eq!(ilog(4), 3);
        assert_eq!(ilog(7), 3);
        assert_eq!(ilog(-5), 0);
        assert_eq!(ilog(1 << 24), 25);
    }
}
