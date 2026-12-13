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

    /// `count` bits (at most 32) as an unsigned number.
    #[inline]
    pub fn read(&mut self, count: u32) -> u32 {
        let mut value = 0u32;
        for _ in 0..count {
            value = (value << 1) | self.bit();
        }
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
