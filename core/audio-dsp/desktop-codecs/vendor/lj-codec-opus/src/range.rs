// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, celt/entcode.h, celt/entcode.c, celt/entdec.h, celt/entdec.c,
// Copyright (c) 2001-2011 Timothy B. Terriberry, Copyright (c) 2008-2009 Xiph.Org Foundation,
// BSD 3-Clause (see COPYING.libopus).

//! The range decoder shared by SILK and CELT (RFC 6716 section 4.1).

pub const EC_SYM_BITS: u32 = 8;
pub const EC_CODE_BITS: u32 = 32;
pub const EC_SYM_MAX: u32 = (1 << EC_SYM_BITS) - 1;
pub const EC_CODE_TOP: u32 = 1 << (EC_CODE_BITS - 1);
pub const EC_CODE_BOT: u32 = EC_CODE_TOP >> EC_SYM_BITS;
pub const EC_CODE_EXTRA: u32 = (EC_CODE_BITS - 2) % EC_SYM_BITS + 1;
pub const EC_UINT_BITS: u32 = 8;
pub const EC_WINDOW_SIZE: i32 = 32;
pub const BITRES: u32 = 3;

/// `EC_ILOG`: one plus the index of the highest set bit; 0 for 0.
#[inline]
pub fn ec_ilog(v: u32) -> i32 {
    (32 - v.leading_zeros()) as i32
}

/// Range decoder over one packet (or the part of it the caller hands in).
#[derive(Clone, Debug)]
pub struct RangeDecoder<'a> {
    buf: &'a [u8],
    pub storage: u32,
    pub end_offs: u32,
    pub end_window: u32,
    pub nend_bits: i32,
    pub nbits_total: i32,
    pub offs: u32,
    pub rng: u32,
    pub val: u32,
    pub ext: u32,
    pub rem: i32,
    pub error: i32,
}

impl<'a> RangeDecoder<'a> {
    /// `ec_dec_init`. `buf` is the coded data; its length is the storage.
    pub fn new(buf: &'a [u8]) -> Self {
        let storage = buf.len().min(u32::MAX as usize) as u32;
        let mut d = RangeDecoder {
            buf,
            storage,
            end_offs: 0,
            end_window: 0,
            nend_bits: 0,
            nbits_total: (EC_CODE_BITS + 1
                - ((EC_CODE_BITS - EC_CODE_EXTRA) / EC_SYM_BITS) * EC_SYM_BITS)
                as i32,
            offs: 0,
            rng: 1 << EC_CODE_EXTRA,
            val: 0,
            ext: 0,
            rem: 0,
            error: 0,
        };
        d.rem = d.read_byte();
        d.val = d.rng - 1 - ((d.rem as u32) >> (EC_SYM_BITS - EC_CODE_EXTRA));
        d.normalize();
        d
    }

    /// Shrinks the storage (the decoder then reads only the first `storage` bytes),
    /// as `opus_decoder` does when it splits redundancy off the end of a packet.
    pub fn set_storage(&mut self, storage: u32) {
        self.storage = storage.min(self.buf.len() as u32);
    }

    #[inline]
    fn read_byte(&mut self) -> i32 {
        if self.offs < self.storage {
            let b = self.buf[self.offs as usize];
            self.offs += 1;
            b as i32
        } else {
            0
        }
    }

    #[inline]
    fn read_byte_from_end(&mut self) -> i32 {
        if self.end_offs < self.storage {
            self.end_offs += 1;
            self.buf[(self.storage - self.end_offs) as usize] as i32
        } else {
            0
        }
    }

    #[inline]
    fn normalize(&mut self) {
        while self.rng <= EC_CODE_BOT {
            self.nbits_total += EC_SYM_BITS as i32;
            self.rng <<= EC_SYM_BITS;
            let mut sym = self.rem;
            self.rem = self.read_byte();
            sym = ((sym << EC_SYM_BITS) | self.rem) >> (EC_SYM_BITS - EC_CODE_EXTRA);
            self.val = ((self.val << EC_SYM_BITS).wrapping_add(EC_SYM_MAX & !(sym as u32)))
                & (EC_CODE_TOP - 1);
        }
    }

    /// `ec_decode`
    #[inline]
    pub fn decode(&mut self, ft: u32) -> u32 {
        self.ext = self.rng / ft;
        let s = self.val / self.ext;
        ft - (s + 1).min(ft)
    }

    /// `ec_decode_bin`
    #[inline]
    pub fn decode_bin(&mut self, bits: u32) -> u32 {
        self.ext = self.rng >> bits;
        let s = self.val / self.ext;
        (1u32 << bits) - (s + 1).min(1u32 << bits)
    }

    /// `ec_dec_update`
    #[inline]
    pub fn update(&mut self, fl: u32, fh: u32, ft: u32) {
        let s = self.ext.wrapping_mul(ft - fh);
        self.val = self.val.wrapping_sub(s);
        self.rng = if fl > 0 {
            self.ext.wrapping_mul(fh - fl)
        } else {
            self.rng.wrapping_sub(s)
        };
        self.normalize();
    }

    /// `ec_dec_bit_logp`
    #[inline]
    pub fn bit_logp(&mut self, logp: u32) -> bool {
        let r = self.rng;
        let d = self.val;
        let s = r >> logp;
        let ret = d < s;
        if !ret {
            self.val = d - s;
        }
        self.rng = if ret { s } else { r - s };
        self.normalize();
        ret
    }

    /// `ec_dec_icdf`
    #[inline]
    pub fn icdf(&mut self, icdf: &[u8], ftb: u32) -> i32 {
        let mut s = self.rng;
        let d = self.val;
        let r = s >> ftb;
        let mut ret: usize = 0;
        let mut t;
        loop {
            t = s;
            s = r.wrapping_mul(icdf[ret] as u32);
            if d >= s {
                break;
            }
            ret += 1;
            if ret >= icdf.len() {
                // A well-formed table ends in 0 so this cannot happen; keep the decoder safe.
                s = 0;
                break;
            }
        }
        self.val = d.wrapping_sub(s);
        self.rng = t.wrapping_sub(s);
        self.normalize();
        ret as i32
    }

    /// `ec_dec_uint`
    pub fn uint(&mut self, ft0: u32) -> u32 {
        debug_assert!(ft0 > 1);
        let ft = ft0 - 1;
        let mut ftb = ec_ilog(ft);
        if ftb > EC_UINT_BITS as i32 {
            ftb -= EC_UINT_BITS as i32;
            let f = (ft >> ftb) + 1;
            let s = self.decode(f);
            self.update(s, s + 1, f);
            let t = (s << ftb) | self.bits(ftb as u32);
            if t <= ft {
                return t;
            }
            self.error = 1;
            ft
        } else {
            let f = ft + 1;
            let s = self.decode(f);
            self.update(s, s + 1, f);
            s
        }
    }

    /// `ec_dec_bits`: raw bits from the end of the buffer.
    pub fn bits(&mut self, bits: u32) -> u32 {
        debug_assert!(bits <= 25);
        let mut window = self.end_window;
        let mut available = self.nend_bits;
        if (available as u32) < bits {
            let end = self.storage.saturating_sub(self.end_offs) as usize;
            if let Some(last) = self.buf.get(..end).and_then(|b| b.last_chunk()) {
                // Whole bytes until the window has more than 24 bits, all at once.
                let bytes = (EC_WINDOW_SIZE - available) as u32 / EC_SYM_BITS;
                let new = u32::from_be_bytes(*last)
                    & (u32::MAX >> (EC_WINDOW_SIZE as u32 - EC_SYM_BITS * bytes));
                window |= new << available;
                available += (EC_SYM_BITS * bytes) as i32;
                self.end_offs += bytes;
            }
            while available <= EC_WINDOW_SIZE - EC_SYM_BITS as i32 {
                window |= (self.read_byte_from_end() as u32) << available;
                available += EC_SYM_BITS as i32;
            }
        }
        let ret = window & ((1u64 << bits) - 1) as u32;
        window = if bits >= 32 { 0 } else { window >> bits };
        available -= bits as i32;
        self.end_window = window;
        self.nend_bits = available;
        self.nbits_total += bits as i32;
        ret
    }

    /// `ec_tell`: bits used so far, rounded up.
    #[inline]
    pub fn tell(&self) -> i32 {
        self.nbits_total - ec_ilog(self.rng)
    }

    /// `ec_tell_frac`: bits used so far in 1/8 bit.
    pub fn tell_frac(&self) -> u32 {
        const CORRECTION: [u32; 8] = [35733, 38967, 42495, 46340, 50535, 55109, 60097, 65535];
        let nbits = (self.nbits_total as u32) << BITRES;
        let mut l = ec_ilog(self.rng);
        let r = self.rng >> (l - 16);
        let mut b = (r >> 12) - 8;
        if r > CORRECTION[b as usize] {
            b += 1;
        }
        l = (l << 3) + b as i32;
        nbits.wrapping_sub(l as u32)
    }

    #[inline]
    pub fn get_error(&self) -> bool {
        self.error != 0
    }

    #[inline]
    pub fn range_bytes(&self) -> u32 {
        self.offs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_buffer_decodes_zeros_without_panic() {
        let mut d = RangeDecoder::new(&[]);
        for _ in 0..100 {
            d.bit_logp(1);
            d.icdf(&[2, 1, 0], 2);
            d.uint(1000);
            d.bits(17);
        }
        assert!(d.tell() > 0);
    }
}
