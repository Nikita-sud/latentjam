// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The bit reader of the phone decoder (`ljaac::BitReader` in lj_aac.h): most significant bit
//! first; reading past the end gives zeros and sets the overrun flag, and the position keeps
//! counting, so a caller can tell how far past the end a field would have reached.

#[derive(Clone, Debug)]
pub struct BitReader<'a> {
    data: &'a [u8],
    bits: usize,
    position: usize,
    overrun: bool,
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        BitReader {
            data,
            bits: data.len() * 8,
            position: 0,
            overrun: false,
        }
    }

    /// The next bits from the top of a word: the first 57 count, and those past the end are 0.
    #[inline]
    fn window(&self) -> u64 {
        let at = self.position >> 3;
        let word = match self.data.get(at..).and_then(|d| d.first_chunk::<8>()) {
            Some(b) => u64::from_be_bytes(*b),
            None => self.last_bytes(at),
        };
        word << (self.position & 7)
    }

    /// [`window`](Self::window) where fewer than eight bytes are left.
    #[cold]
    fn last_bytes(&self, at: usize) -> u64 {
        let mut b = [0u8; 8];
        let rest = self.data.get(at..).unwrap_or(&[]);
        for (o, &x) in b.iter_mut().zip(rest) {
            *o = x;
        }
        u64::from_be_bytes(b)
    }

    /// The next 57 bits at the top of a word, or `None` near the end of the data (within eight
    /// bytes of it). Whoever takes them says how many with [`take`](Self::take).
    #[inline]
    pub fn peek(&self) -> Option<u64> {
        let b = self
            .data
            .get(self.position >> 3..)
            .and_then(|d| d.first_chunk::<8>())?;
        Some(u64::from_be_bytes(*b) << (self.position & 7))
    }

    /// Goes past `count` bits (at most 57) that [`peek`](Self::peek) showed: they are inside
    /// the data.
    #[inline]
    pub fn take(&mut self, count: u32) {
        self.position += count as usize;
    }

    /// `count` bits (at most 32) as an unsigned number.
    #[inline]
    pub fn read(&mut self, count: u32) -> u32 {
        debug_assert!(count <= 32);
        // Two shifts, so that a count of 0 is no shift by 64.
        let value = (self.window() >> 1 >> (63 - count)) as u32;
        self.skip(count as usize);
        value
    }

    /// `count` bits as a signed integer of the C++ `static_cast<int>(read(count))` kind (always
    /// non-negative for counts below 32).
    #[inline]
    pub fn read_i(&mut self, count: u32) -> i32 {
        self.read(count) as i32
    }

    #[inline]
    pub fn bit(&mut self) -> u32 {
        if self.position >= self.bits {
            self.overrun = true;
            self.position += 1;
            return 0;
        }
        let value = (self.data[self.position >> 3] >> (7 - (self.position & 7))) & 1;
        self.position += 1;
        value as u32
    }

    pub fn skip(&mut self, count: usize) {
        self.position = self.position.saturating_add(count);
        if self.position > self.bits {
            self.overrun = true;
        }
    }

    pub fn align(&mut self) {
        self.position = (self.position + 7) & !7usize;
    }

    pub fn position(&self) -> usize {
        self.position
    }

    pub fn left(&self) -> usize {
        self.bits.saturating_sub(self.position)
    }

    pub fn overrun(&self) -> bool {
        self.overrun
    }
}
