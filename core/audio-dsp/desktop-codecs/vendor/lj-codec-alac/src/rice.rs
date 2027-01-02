// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from Apple Lossless Audio Codec sources (ag_dec.c, aglib.h), Copyright (c) 2001-2011
// Apple Inc., Apache License 2.0.

//! ALAC's adaptive Golomb-Rice entropy decoder ("dyn_decomp"): Rice codes whose parameter follows
//! a running mean of the values, an escape for long prefixes, and run-length coded zeros when the
//! mean falls low.
//!
//! Where Apple's code reads from a 32-bit window (and so would see zeros where a code is longer
//! than the window), this reads the real bits; the two agree whenever the cookie's `kb` is 16 or
//! less (every known encoder writes 14).
//!
//! A value above 0xffff sets the mean to 0xffff. After a run of zeros (it may be empty) the value is
//! written less one, and the format looks at the number as written; ffmpeg's encoder goes on as if it had
//! looked at the value itself. The two part at one value only, 0x10000 right after a run:
//! [`Residuals`] tells of it ([`Residuals::parted`]) and can go ffmpeg's way (`FFMPEG`).

use std::hint::cold_path;

use crate::bits::BitReader;
use crate::predictor::Source;

pub(crate) const QBSHIFT: u32 = 9;
pub(crate) const QB: u32 = 1 << QBSHIFT;
pub(crate) const MMULSHIFT: u32 = 2;
pub(crate) const MDENSHIFT: u32 = QBSHIFT - MMULSHIFT - 1;
pub(crate) const MOFF: u32 = 1 << (MDENSHIFT - 2);
pub(crate) const BITOFF: i64 = 24;
pub(crate) const MAX_PREFIX_16: u32 = 9;
pub(crate) const MAX_PREFIX_32: u32 = 9;
pub(crate) const MAX_DATATYPE_BITS_16: u32 = 16;
pub(crate) const N_MAX_MEAN_CLAMP: u32 = 0xffff;
pub(crate) const N_MEAN_CLAMP_VAL: u32 = 0xffff;

/// Parameters of one channel's entropy decoding.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AgParams {
    /// Initial mean (`mb0`).
    pub mb: u32,
    /// Adaptation rate.
    pub pb: u32,
    /// Limit of the Rice parameter.
    pub kb: u32,
}

impl AgParams {
    pub(crate) fn wb(&self) -> u32 {
        if self.kb >= 32 {
            u32::MAX
        } else {
            (1u32 << self.kb) - 1
        }
    }
}

/// Apple's `lg3a`: floor(log2(x + 3)). [`Residuals`] has it in its own steps.
#[cfg(any(test, feature = "testenc"))]
#[inline]
pub(crate) fn lg3a(x: u32) -> u32 {
    31 - x.wrapping_add(3).leading_zeros().min(31)
}

/// `(1 << k) - 1` for any `k` (Apple never shifts by 32 or more).
#[inline]
pub(crate) fn mask(k: u32) -> u32 {
    if k >= 32 {
        u32::MAX
    } else {
        (1u32 << k) - 1
    }
}

/// The Rice parameter of a zero run for mean `mb` (`lead(mb) - BITOFF + ((mb + MOFF) >>
/// MDENSHIFT)`), clamped to 0..=32.
#[inline]
pub(crate) fn run_k(mb: u32) -> u32 {
    let k = mb.leading_zeros() as i64 - BITOFF + (mb.wrapping_add(MOFF) >> MDENSHIFT) as i64;
    k.clamp(0, 32) as u32
}

/// `dyn_get_32bit`: one value coded with Rice parameter `k` (divisor `m`), or escaped as
/// `maxbits` plain bits after 9 ones.
#[inline]
fn get_32bit(br: &BitReader<'_>, pos: &mut usize, m: u32, k: u32, maxbits: u32) -> u32 {
    let window = br.peek32_at(*pos);
    let prefix = (!window).leading_zeros();
    if prefix >= MAX_PREFIX_32 {
        let v = br.bits64_at(*pos + MAX_PREFIX_32 as usize, maxbits) as u32;
        *pos += (MAX_PREFIX_32 + maxbits) as usize;
        return v;
    }
    *pos += prefix as usize + 1;
    if k == 1 {
        return prefix;
    }
    if k == 0 {
        // Apple's arithmetic for k = 0 (a `kb` of 0, which no encoder writes): the terminating
        // zero is handed back and the value is 0.
        *pos -= 1;
        return 0;
    }
    let v = br.bits_at(*pos, k);
    *pos += k as usize - 1;
    let mut result = prefix.wrapping_mul(m);
    if v >= 2 {
        result = result.wrapping_add(v - 1);
        *pos += 1;
    }
    result
}

/// `dyn_get`: a zero-run length, escaped as 16 plain bits after 9 ones.
#[inline]
fn get_16bit(br: &BitReader<'_>, pos: &mut usize, m: u32, k: u32) -> u32 {
    let window = br.peek32_at(*pos);
    let pre = (!window).leading_zeros();
    if pre >= MAX_PREFIX_16 {
        let v = br.bits_at(*pos + MAX_PREFIX_16 as usize, MAX_DATATYPE_BITS_16);
        *pos += (MAX_PREFIX_16 + MAX_DATATYPE_BITS_16) as usize;
        return v;
    }
    *pos += pre as usize + 1;
    let v = br.bits_at(*pos, k.min(32));
    *pos += k as usize;
    let mut result = pre.wrapping_mul(m).wrapping_add(v).wrapping_sub(1);
    if v < 2 {
        result = result.wrapping_sub(v.wrapping_sub(1));
        *pos -= 1;
    }
    result
}

/// The bits at the decoding position, kept in a register: the next code is shifted up instead of
/// loaded, so a code does not wait for a load that waits for the length of the one before.
#[derive(Clone, Copy)]
struct Window {
    /// Next byte to load.
    next: usize,
    /// Valid bits sit at the top; below them are either zeros or the true following bits.
    cache: u64,
    bits: u32,
}

impl Window {
    #[inline(always)]
    fn at(br: &BitReader<'_>, pos: usize) -> Self {
        Window {
            next: (pos >> 3) + 8,
            cache: br.word_at(pos),
            bits: 64 - (pos & 7) as u32,
        }
    }

    /// Where the next code starts, in bits from the start of the packet.
    #[inline(always)]
    fn pos(&self) -> usize {
        // Past the packet's end more bits may be used than there were: `bits` is then below zero.
        (self.next << 3).wrapping_sub(self.bits as i32 as usize)
    }

    /// Makes at least 56 bits from the position on true (zeros past the end). False when the
    /// position itself is past the end.
    #[inline(always)]
    fn refill(&mut self, br: &BitReader<'_>) -> bool {
        match br.whole64(self.next) {
            Some(word) if self.bits < 64 => {
                self.cache |= word >> self.bits;
                self.next += ((63 - self.bits) >> 3) as usize;
                self.bits |= 56;
            }
            Some(_) => {}
            // The last bytes of the packet: loaded with zeros behind them, every time.
            None => {
                let pos = self.pos();
                self.cache = br.word_at(pos);
                return pos < br.len_bits();
            }
        }
        true
    }

    #[inline(always)]
    fn used(&mut self, n: u32) {
        self.cache <<= n;
        self.bits = self.bits.wrapping_sub(n);
    }
}

/// The prediction residuals of one channel, decoded one at a time as they are asked for: the
/// predictor's arithmetic and this decoding are two chains of dependent steps the processor can
/// run side by side.
///
/// Errors where Apple's decoder returns `kALAC_ParamError`: a sample starting past the packet, a
/// zero run longer than what is left, or a read past the end. After an error the residuals are
/// zeros; [`Residuals::finish`] tells.
///
/// The rare cases take and return the whole state by value: a reference to it would keep it in
/// memory, where every residual would wait for the one before to be stored.
#[derive(Clone, Copy)]
pub(crate) struct Residuals<'a, const FFMPEG: bool = false> {
    br: BitReader<'a>,
    window: Window,
    p: AgParams,
    max_size: u32,
    mb: u32,
    zmode: u32,
    /// Residuals still to be asked for.
    left: usize,
    /// Zeros of a run still to be handed out (without end after an error).
    zeros: usize,
    /// A value came for which the format and ffmpeg's encoder leave different means.
    parted: bool,
    error: Option<&'static str>,
}

impl<'a, const FFMPEG: bool> Residuals<'a, FFMPEG> {
    /// `num` residuals of at most `max_size` bits each from `br`'s position on.
    pub(crate) fn new(br: BitReader<'a>, p: AgParams, num: usize, max_size: u32) -> Self {
        Residuals {
            window: Window::at(&br, br.pos()),
            br,
            p,
            max_size,
            mb: p.mb,
            zmode: 0,
            left: num,
            zeros: 0,
            parted: false,
            error: None,
        }
    }

    #[cold]
    fn fail(mut self, why: &'static str) -> Self {
        self.error = Some(why);
        self.zeros = usize::MAX;
        self
    }

    /// An escaped value, or one with a parameter out of the usual range.
    #[inline(never)]
    fn other_code(mut self, k: u32) -> (u32, Self) {
        let mut pos = self.window.pos();
        let n = get_32bit(&self.br, &mut pos, mask(k), k, self.max_size);
        self.window = Window::at(&self.br, pos);
        // Every value right after a run comes here: the mean is 0 then, and `k` at most 1.
        self.parted |= n == N_MAX_MEAN_CLAMP && self.zmode != 0;
        (n, self)
    }

    #[inline(never)]
    fn zero_run(mut self) -> Self {
        self.zmode = 1;
        let k = run_k(self.mb);
        let mz = mask(k) & self.p.wb();
        let mut pos = self.window.pos();
        let n = get_16bit(&self.br, &mut pos, mz, k) as usize;
        if n > self.left {
            return self.fail("zero run longer than the frame");
        }
        self.zeros = n;
        if n >= 65535 {
            self.zmode = 0;
        }
        self.mb = 0;
        self.window = Window::at(&self.br, pos);
        self
    }

    /// True when the format and ffmpeg's encoder have parted ways, also after an error.
    pub(crate) fn parted(&self) -> bool {
        self.parted
    }

    /// The position after the residuals, or what was wrong with them.
    pub(crate) fn finish(self) -> Result<usize, &'static str> {
        if let Some(why) = self.error {
            return Err(why);
        }
        let pos = self.window.pos();
        if pos > self.br.len_bits() {
            return Err("entropy data runs past the packet");
        }
        Ok(pos)
    }
}

impl<const FFMPEG: bool> Source for Residuals<'_, FFMPEG> {
    /// The next residual; not to be asked for more than `num` times.
    #[inline(always)]
    fn next(&mut self) -> i32 {
        self.left = self.left.wrapping_sub(1);
        if self.zeros > 0 {
            self.zeros -= 1;
            return 0;
        }
        if !self.window.refill(&self.br) {
            *self = self.fail("entropy data runs past the packet");
            return 0;
        }
        // Every residual waits for the mean the one before left, so few steps may lie between:
        // shifts by the leading zeros themselves, not by the parameter, which is 31 less them.
        let zeros = ((self.mb >> QBSHIFT) + 3).leading_zeros();
        let k = 31 - zeros;
        let w = self.window.cache;
        let prefix = (!w).leading_zeros();
        let n = if prefix < MAX_PREFIX_32 && k >= 2 && k <= self.p.kb {
            // `get_32bit` for the codes nearly every sample has: at most 8 + 1 + 23 bits. The
            // `k` bits after the prefix, and the prefix times 2^k above them.
            let after = w << (prefix + 1) >> 33;
            let v = after >> zeros;
            let all = ((prefix as u64) << 31 | after) >> zeros;
            self.window.used(prefix + k + (v >= 2) as u32);
            // `prefix` counts 2^k - 1 each, and `v` one less unless it is zero.
            (all as u32)
                .wrapping_sub(prefix)
                .wrapping_sub((v != 0) as u32)
        } else {
            let (n, after) = self.other_code(k.min(self.p.kb));
            *self = after;
            n
        };
        let ndecode = n.wrapping_add(self.zmode);
        // Odd codes are negative.
        let half = (ndecode.wrapping_add(1) >> 1) as i32;
        let negative = (ndecode & 1) as i32;
        let pb = self.p.pb;
        self.mb = pb
            .wrapping_mul(ndecode)
            .wrapping_add(self.mb)
            .wrapping_sub(pb.wrapping_mul(self.mb) >> QBSHIFT);
        if n > N_MAX_MEAN_CLAMP || (FFMPEG && ndecode > N_MAX_MEAN_CLAMP) {
            cold_path();
            self.mb = N_MEAN_CLAMP_VAL;
        }
        self.zmode = 0;
        if (self.mb << MMULSHIFT) < QB && self.left > 0 {
            *self = self.zero_run();
        }
        (half ^ -negative).wrapping_add(negative)
    }
}

/// [`Residuals`] all at once: fills `out` and moves `br` behind them.
#[cfg(test)]
pub(crate) fn dyn_decomp(
    br: &mut BitReader<'_>,
    p: AgParams,
    out: &mut [i32],
    max_size: u32,
) -> Result<(), &'static str> {
    let mut residuals = Residuals::<false>::new(*br, p, out.len(), max_size);
    for v in out.iter_mut() {
        *v = residuals.next();
    }
    br.set_pos(residuals.finish()?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The decoding as Apple's code has it, every code read from its own place: what the window
    /// above must repeat exactly, damaged and cut packets included.
    mod plain {
        use super::super::*;

        /// Decodes `out.len()` prediction residuals of at most `max_size` bits each. Errors where Apple's
        /// decoder returns `kALAC_ParamError`: a sample starting past the packet, a zero run longer than
        /// what is left, or a read past the end.
        pub(crate) fn dyn_decomp(
            br: &mut BitReader<'_>,
            p: AgParams,
            out: &mut [i32],
            max_size: u32,
        ) -> Result<(), &'static str> {
            let num = out.len();
            let max_pos = br.len_bits();
            let mut pos = br.pos();
            let wb = p.wb();
            let pb = p.pb;
            let mut mb = p.mb;
            let mut zmode = 0u32;
            let mut c = 0usize;
            while c < num {
                if pos >= max_pos {
                    br.set_pos(pos);
                    return Err("entropy data runs past the packet");
                }
                let m0 = mb >> QBSHIFT;
                let k = lg3a(m0).min(p.kb);
                let m = mask(k);
                let n = get_32bit(br, &mut pos, m, k, max_size);
                let ndecode = n.wrapping_add(zmode);
                let multiplier = (-((ndecode & 1) as i32)) | 1;
                out[c] = ((ndecode.wrapping_add(1) >> 1) as i32).wrapping_mul(multiplier);
                c += 1;
                mb = pb
                    .wrapping_mul(n.wrapping_add(zmode))
                    .wrapping_add(mb)
                    .wrapping_sub(pb.wrapping_mul(mb) >> QBSHIFT);
                if n > N_MAX_MEAN_CLAMP {
                    mb = N_MEAN_CLAMP_VAL;
                }
                zmode = 0;
                if (mb << MMULSHIFT) < QB && c < num {
                    zmode = 1;
                    let k = run_k(mb);
                    let mz = mask(k) & wb;
                    let n = get_16bit(br, &mut pos, mz, k) as usize;
                    if n > num - c {
                        br.set_pos(pos);
                        return Err("zero run longer than the frame");
                    }
                    out[c..c + n].fill(0);
                    c += n;
                    if n >= 65535 {
                        zmode = 0;
                    }
                    mb = 0;
                }
            }
            br.set_pos(pos);
            if !br.not_past_end() {
                return Err("entropy data runs past the packet");
            }
            Ok(())
        }
    }

    #[test]
    fn residuals_agree_with_the_plain_decoding() {
        let mut seed = 0x00A1_AC00_5EED_u64;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed >> 13
        };
        let (mut good, mut bad) = (0, 0);
        for round in 0..20_000 {
            let len = (rnd() % if round % 3 == 0 { 24 } else { 900 }) as usize;
            let kind = rnd() % 4;
            let data: Vec<u8> = (0..len)
                .map(|_| match (kind, rnd() % 5) {
                    (1, 0..=3) => 0,
                    (2, 0..=3) => 0xFF,
                    (3, 0..=2) => 0xF7,
                    _ => rnd() as u8,
                })
                .collect();
            let p = AgParams {
                mb: [10, 0, 255, 1 << 20][(rnd() % 4) as usize],
                pb: [40, 10, 0, 446][(rnd() % 4) as usize],
                kb: [14, 14, 14, 16, 0, 1, 2, 31, 255][(rnd() % 9) as usize],
            };
            let max_size = [16, 17, 20, 24, 25, 32, 33][(rnd() % 7) as usize];
            let num = (rnd() % if round % 2 == 0 { 40 } else { 4096 }) as usize;
            let start = (rnd() % 70) as usize;
            let (mut a, mut b) = (BitReader::new(&data), BitReader::new(&data));
            a.set_pos(start);
            b.set_pos(start);
            let (mut x, mut y) = (vec![7; num], vec![7; num]);
            let r = dyn_decomp(&mut a, p, &mut x, max_size);
            assert_eq!(r, plain::dyn_decomp(&mut b, p, &mut y, max_size), "{round}");
            if r.is_ok() {
                assert_eq!(a.pos(), b.pos(), "{round}");
                assert_eq!(x, y, "{round}");
                good += 1;
            } else {
                bad += 1;
            }
        }
        assert!(good > 2000 && bad > 2000, "{good} good, {bad} bad");
    }
}
