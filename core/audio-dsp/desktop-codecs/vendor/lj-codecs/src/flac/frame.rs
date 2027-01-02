// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
// Android subset modified by LatentJam. See desktop-codecs/README.md.

//! One FLAC frame (RFC 9639 section 9): header, subframes, stereo decorrelation and both CRCs.
//! Works on a byte slice that starts at the frame's sync code; shared by native and Ogg FLAC.

use crate::bits::{BitReader, Eof, Sample};
use crate::crc::{crc16, crc8};

/// Why a frame could not be decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameError {
    /// The slice ended inside the frame; more bytes may complete it.
    NeedMore,
    /// Not a valid frame (bad sync, reserved value, CRC mismatch, impossible parameters).
    Invalid(&'static str),
}

impl From<Eof> for FrameError {
    fn from(_: Eof) -> Self {
        FrameError::NeedMore
    }
}

type FResult<T> = std::result::Result<T, FrameError>;

/// What STREAMINFO says, as far as frames need it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StreamParams {
    pub sample_rate: u32,
    pub channels: u32,
    pub bits: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Assignment {
    Independent,
    LeftSide,
    SideRight,
    MidSide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrameHeader {
    /// Variable block size: `number` is the first sample's number, otherwise the frame number.
    pub variable: bool,
    pub block_size: u32,
    pub sample_rate: u32,
    pub channels: u32,
    pub assignment: Assignment,
    pub bits: u32,
    pub number: u64,
    pub header_len: usize,
}

/// True when `b` starts with a frame sync code (either blocking strategy).
#[inline]
pub(crate) fn is_sync(b: &[u8]) -> bool {
    matches!(b, [0xFF, x, ..] if x & 0xFE == 0xF8)
}

/// Reads the UTF-8-like coded frame or sample number at `b[pos..]`. Returns the value and the
/// position after it.
pub(crate) fn coded_number(b: &[u8], pos: usize, max_bytes: usize) -> FResult<(u64, usize)> {
    let first = *b.get(pos).ok_or(FrameError::NeedMore)?;
    let ones = first.leading_ones() as usize;
    let (len, mut v) = match ones {
        0 => return Ok((first as u64, pos + 1)),
        1 | 8 => return Err(FrameError::Invalid("bad coded number")),
        n => (n, (first as u64) & (0x7F >> n)),
    };
    if len > max_bytes {
        return Err(FrameError::Invalid("coded number too long"));
    }
    for i in 1..len {
        let c = *b.get(pos + i).ok_or(FrameError::NeedMore)?;
        if c & 0xC0 != 0x80 {
            return Err(FrameError::Invalid("bad coded number continuation"));
        }
        v = (v << 6) | (c & 0x3F) as u64;
    }
    Ok((v, pos + len))
}

/// Parses and CRC-8-checks a frame header at the start of `b`.
pub(crate) fn parse_header(b: &[u8], sp: &StreamParams) -> FResult<FrameHeader> {
    if b.len() < 2 {
        return Err(FrameError::NeedMore);
    }
    if !is_sync(b) {
        return Err(FrameError::Invalid("no sync code"));
    }
    let variable = b.get(1).is_some_and(|x| x & 1 == 1);
    let b2 = *b.get(2).ok_or(FrameError::NeedMore)?;
    let b3 = *b.get(3).ok_or(FrameError::NeedMore)?;
    let bs_code = b2 >> 4;
    let sr_code = b2 & 0x0F;
    let ch_code = b3 >> 4;
    let ss_code = (b3 >> 1) & 0x07;
    if b3 & 1 != 0 {
        return Err(FrameError::Invalid("reserved header bit set"));
    }
    let (number, mut pos) = coded_number(b, 4, if variable { 7 } else { 6 })?;
    let byte = |p: usize| b.get(p).copied().ok_or(FrameError::NeedMore);
    let block_size = match bs_code {
        0 => return Err(FrameError::Invalid("reserved block size")),
        1 => 192,
        2..=5 => 576 << (bs_code - 2),
        6 => {
            pos += 1;
            byte(pos - 1)? as u32 + 1
        }
        7 => {
            pos += 2;
            (((byte(pos - 2)? as u32) << 8) | byte(pos - 1)? as u32) + 1
        }
        _ => 256 << (bs_code - 8),
    };
    let sample_rate = match sr_code {
        0 => sp.sample_rate,
        1 => 88_200,
        2 => 176_400,
        3 => 192_000,
        4 => 8_000,
        5 => 16_000,
        6 => 22_050,
        7 => 24_000,
        8 => 32_000,
        9 => 44_100,
        10 => 48_000,
        11 => 96_000,
        12 => {
            pos += 1;
            byte(pos - 1)? as u32 * 1000
        }
        13 => {
            pos += 2;
            ((byte(pos - 2)? as u32) << 8) | byte(pos - 1)? as u32
        }
        14 => {
            pos += 2;
            (((byte(pos - 2)? as u32) << 8) | byte(pos - 1)? as u32) * 10
        }
        _ => return Err(FrameError::Invalid("forbidden sample rate code")),
    };
    let (channels, assignment) = match ch_code {
        0..=7 => (ch_code as u32 + 1, Assignment::Independent),
        8 => (2, Assignment::LeftSide),
        9 => (2, Assignment::SideRight),
        10 => (2, Assignment::MidSide),
        _ => return Err(FrameError::Invalid("reserved channel assignment")),
    };
    let bits = match ss_code {
        0 => sp.bits,
        1 => 8,
        2 => 12,
        4 => 16,
        5 => 20,
        6 => 24,
        7 => 32,
        _ => return Err(FrameError::Invalid("reserved sample size")),
    };
    let crc = byte(pos)?;
    let header = b.get(..pos).ok_or(FrameError::NeedMore)?;
    if crc8(header) != crc {
        return Err(FrameError::Invalid("header CRC-8 mismatch"));
    }
    // The output format is fixed by STREAMINFO; a frame that disagrees is treated as damage.
    if channels != sp.channels {
        return Err(FrameError::Invalid("channel count differs from STREAMINFO"));
    }
    if bits != sp.bits {
        return Err(FrameError::Invalid("bit depth differs from STREAMINFO"));
    }
    if sample_rate == 0 || sample_rate != sp.sample_rate || block_size > 8192 {
        return Err(FrameError::Invalid(
            "mobile: unsupported FLAC block size or sample rate",
        ));
    }
    Ok(FrameHeader {
        variable,
        block_size,
        sample_rate,
        channels,
        assignment,
        bits,
        number,
        header_len: pos + 1,
    })
}

/// Sign-extends the low `bits` of `v`. Keeps values of hostile streams bounded so the predictor
/// arithmetic below cannot overflow; a no-op for valid streams.
#[inline(always)]
pub(super) fn wrap(v: i64, bits: u32) -> i64 {
    let s = 64 - bits;
    (v << s) >> s
}

fn decode_residual<S: Sample>(
    br: &mut BitReader,
    out: &mut [S],
    order: usize,
    block: usize,
) -> FResult<()> {
    let param_bits = match br.read(2)? {
        0 => 4,
        1 => 5,
        _ => return Err(FrameError::Invalid("reserved residual coding method")),
    };
    let escape = (1u64 << param_bits) - 1;
    let part_order = br.read(4)? as u32;
    let parts = 1usize << part_order;
    if !block.is_multiple_of(parts) {
        return Err(FrameError::Invalid(
            "partition order does not divide block size",
        ));
    }
    let part_len = block >> part_order;
    if part_len < order {
        return Err(FrameError::Invalid(
            "first partition shorter than predictor order",
        ));
    }
    let mut rest = out
        .get_mut(order..block)
        .ok_or(FrameError::Invalid("residual outside block"))?;
    for p in 0..parts {
        let n = if p == 0 { part_len - order } else { part_len };
        if n > rest.len() {
            return Err(FrameError::Invalid("partition sizes exceed block"));
        }
        let (part, tail) = std::mem::take(&mut rest).split_at_mut(n);
        rest = tail;
        let k = br.read(param_bits)?;
        if k == escape {
            let w = br.read(5)? as u32;
            for s in part.iter_mut() {
                *s = S::cut(br.read_signed(w)?);
            }
        } else {
            br.read_rice_signed(k as u32, part)?;
        }
    }
    Ok(())
}

/// Adds the prediction of a fixed predictor to the residuals in `s`. Only the low `bits` bits of a
/// sample count, so it does not matter what a stored residual lost above them.
fn fixed_restore<S: Sample>(s: &mut [S], order: usize, bits: u32) {
    /// The next sample from its residual and the N samples before, newest first.
    #[inline(always)]
    fn run<S: Sample, const N: usize>(s: &mut [S], bits: u32, predict: impl Fn(&[i64; N]) -> i64) {
        let Some((first, rest)) = s.split_first_chunk_mut::<N>() else {
            return;
        };
        let mut past = first.map(S::wide);
        past.reverse();
        for v in rest {
            let new = wrap(v.wide().wrapping_add(predict(&past)), bits);
            *v = S::cut(new);
            past.copy_within(..N - 1, 1);
            past[0] = new;
        }
    }
    match order {
        1 => run(s, bits, |&[a]| a),
        2 => run(s, bits, |&[a, b]| 2 * a - b),
        3 => run(s, bits, |&[a, b, c]| 3 * a - 3 * b + c),
        4 => run(s, bits, |&[a, b, c, d]| 4 * a - 6 * b + 4 * c - d),
        _ => {
            for v in s.iter_mut() {
                *v = S::cut(wrap(v.wide(), bits));
            }
        }
    }
}

/// A linear predictor: `coefs[j]`, of which `order` are used, weighs the sample j + 1 back.
struct Lpc {
    coefs: [i32; 32],
    order: usize,
    shift: u32,
    /// Width of the samples.
    bits: u32,
}

/// Runs `$f::<N>` for `$order` = N, 1 to 32.
macro_rules! with_order {
    ($order:expr, $f:ident($($arg:expr),*)) => {
        with_order!(@ $order, $f($($arg),*), 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21
            22 23 24 25 26 27 28 29 30 31 32)
    };
    (@ $order:expr, $f:ident $args:tt, $($n:literal)*) => {
        match $order {
            $($n => with_order!(@@ $f, $n, $args),)*
            _ => {}
        }
    };
    (@@ $f:ident, $n:literal, ($($arg:expr),*)) => { $f::<$n>($($arg),*) };
}

/// Samples restored in one step of [`Restore`].
const STEP: usize = 4;

/// One channel on its way through [`Lpc`] at order `N`.
///
/// Every sample needs the one before, but most products of the next four samples are with samples
/// known already: those are summed first, for all four side by side.
struct Restore<const N: usize> {
    coefs: [i32; N],
    shift: u32,
    bits: u32,
}

impl<const N: usize> Restore<N> {
    #[inline(always)]
    fn new(p: &Lpc) -> Self {
        let mut coefs = [0; N];
        coefs.copy_from_slice(&p.coefs[..N]);
        Restore {
            coefs,
            shift: p.shift,
            bits: p.bits,
        }
    }

    /// Restores the last [`STEP`] samples of `w`, which holds the N before them as well.
    #[inline(always)]
    fn step(&self, w: &mut [i32]) {
        let c = &self.coefs;
        let mut sums = [0i64; STEP];
        for j in STEP - 1..N {
            for (t, sum) in sums.iter_mut().enumerate() {
                *sum += c[j] as i64 * w[N - 1 - j + t] as i64;
            }
        }
        for (t, &known) in sums.iter().enumerate() {
            let mut sum = known;
            for j in (0..N.min(STEP - 1)).rev() {
                sum += c[j] as i64 * w[N - 1 - j + t] as i64;
            }
            self.put(&mut w[N + t], sum);
        }
    }

    /// Restores the last sample of `w`, which holds the N before it as well.
    #[inline(always)]
    fn one(&self, w: &mut [i32]) {
        let sum = (0..N)
            .map(|j| self.coefs[j] as i64 * w[N - 1 - j] as i64)
            .sum();
        self.put(&mut w[N], sum);
    }

    #[inline(always)]
    fn put(&self, v: &mut i32, sum: i64) {
        *v = wrap((*v as i64).wrapping_add(sum >> self.shift), self.bits) as i32;
    }

    /// Restores `s[from..]`.
    #[inline(always)]
    fn rest(&self, s: &mut [i32], from: usize) {
        for i in from..s.len() {
            if let Some(w) = s.get_mut(i - N..=i) {
                self.one(w);
            }
        }
    }
}

/// Adds the prediction to the residuals in `s`, which starts with `p.order` samples.
fn lpc_restore(s: &mut [i32], p: &Lpc) {
    fn run<const N: usize>(s: &mut [i32], p: &Lpc) {
        let restore = Restore::<N>::new(p);
        let mut i = N;
        while let Some(w) = s.get_mut(i - N..i + STEP) {
            restore.step(w);
            i += STEP;
        }
        restore.rest(s, i);
    }
    with_order!(p.order, run(s, p));
}

/// [`lpc_restore`] of two channels side by side: one channel's steps leave much of the processor
/// idle.
fn lpc_restore_pair(a: &mut [i32], pa: &Lpc, b: &mut [i32], pb: &Lpc) {
    fn run<const N: usize>(a: &mut [i32], pa: &Lpc, b: &mut [i32], pb: &Lpc) {
        let (ra, rb) = (Restore::<N>::new(pa), Restore::<N>::new(pb));
        let mut i = N;
        while let (Some(wa), Some(wb)) = (a.get_mut(i - N..i + STEP), b.get_mut(i - N..i + STEP)) {
            ra.step(wa);
            rb.step(wb);
            i += STEP;
        }
        ra.rest(a, i);
        rb.rest(b, i);
    }
    // The lower order goes on as the higher one, with zeros for the missing coefficients.
    let order = pa.order.max(pb.order);
    if a.len() != b.len() || order > a.len() {
        lpc_restore(a, pa);
        lpc_restore(b, pb);
        return;
    }
    lpc_restore(&mut a[..order], pa);
    lpc_restore(&mut b[..order], pb);
    with_order!(order, run(a, pa, b, pb));
}

/// [`lpc_restore`] for samples of any width.
fn lpc_restore_wide(s: &mut [i64], p: &Lpc) {
    let coefs = &p.coefs[..p.order];
    for i in p.order..s.len() {
        let sum: i64 = coefs
            .iter()
            .zip(s[..i].iter().rev())
            .map(|(&c, &x)| c as i64 * x)
            .sum();
        s[i] = wrap(s[i].wrapping_add(sum >> p.shift), p.bits);
    }
}

/// What is left to do to a subframe once its bits are read.
struct Pending {
    lpc: Option<Lpc>,
    wasted: u32,
}

impl Pending {
    fn shift_wasted<S: Sample>(&self, s: &mut [S]) {
        if self.wasted > 0 {
            s.iter_mut()
                .for_each(|s| *s = S::cut(s.wide() << self.wasted));
        }
    }
}

/// Turns the residuals of `chans` into samples.
fn finish_subframes(chans: &mut [Vec<i32>], pending: &[Pending]) {
    for (chans, pending) in chans.chunks_mut(2).zip(pending.chunks(2)) {
        match (&mut *chans, pending) {
            ([a, b], [Pending { lpc: Some(pa), .. }, Pending { lpc: Some(pb), .. }]) => {
                lpc_restore_pair(a, pa, b, pb)
            }
            (chans, pending) => {
                for (chan, p) in chans.iter_mut().zip(pending) {
                    if let Some(lpc) = &p.lpc {
                        lpc_restore(chan, lpc);
                    }
                }
            }
        }
        for (chan, p) in chans.iter_mut().zip(pending) {
            p.shift_wasted(chan);
        }
    }
}

/// Reads one subframe of `out.len()` samples at `bits` bits (already including the side
/// channel's extra bit); [`finish_subframes`] does the rest.
fn decode_subframe<S: Sample>(br: &mut BitReader, out: &mut [S], bits: u32) -> FResult<Pending> {
    let block = out.len();
    if br.read(1)? != 0 {
        return Err(FrameError::Invalid("subframe padding bit set"));
    }
    let kind = br.read(6)? as u32;
    let wasted = if br.read(1)? == 1 {
        let z = br.read_unary()?;
        if z >= bits as u64 {
            return Err(FrameError::Invalid("too many wasted bits"));
        }
        z as u32 + 1
    } else {
        0
    };
    if wasted >= bits {
        return Err(FrameError::Invalid("too many wasted bits"));
    }
    let sbits = bits - wasted;
    let mut lpc = None;
    match kind {
        0 => {
            let v = br.read_signed(sbits)?;
            out.fill(S::cut(v));
        }
        1 => {
            for s in out.iter_mut() {
                *s = S::cut(br.read_signed(sbits)?);
            }
        }
        8..=12 => {
            let order = (kind - 8) as usize;
            if order > block {
                return Err(FrameError::Invalid("fixed order above block size"));
            }
            for s in out.iter_mut().take(order) {
                *s = S::cut(br.read_signed(sbits)?);
            }
            decode_residual(br, out, order, block)?;
            fixed_restore(out, order, sbits);
        }
        32..=63 => {
            let order = (kind - 31) as usize;
            if order > block {
                return Err(FrameError::Invalid("LPC order above block size"));
            }
            for s in out.iter_mut().take(order) {
                *s = S::cut(br.read_signed(sbits)?);
            }
            let precision = br.read(4)? as u32 + 1;
            if precision == 16 {
                return Err(FrameError::Invalid("invalid LPC precision"));
            }
            let shift = br.read_signed(5)?;
            if shift < 0 {
                return Err(FrameError::Invalid("negative LPC shift"));
            }
            let mut coefs = [0i32; 32];
            for c in coefs.iter_mut().take(order) {
                *c = br.read_signed(precision)? as i32;
            }
            decode_residual(br, out, order, block)?;
            lpc = Some(Lpc {
                coefs,
                order,
                shift: shift as u32,
                bits: sbits,
            });
        }
        _ => return Err(FrameError::Invalid("reserved subframe type")),
    }
    Ok(Pending { lpc, wasted })
}

/// Per-channel sample buffers reused from frame to frame.
#[derive(Default)]
pub(crate) struct FrameBuffers {
    chans: Vec<Vec<i32>>,
    /// The side channel of 32-bit stereo, which has 33 bits.
    side33: Vec<i64>,
}

/// Decodes the frame at the start of `data`, checking both CRCs. On success the channels'
/// samples are in `bufs.chans[..channels][..block_size]` and the frame's length in bytes is
/// returned with its header.
pub(crate) fn decode_frame(
    data: &[u8],
    sp: &StreamParams,
    bufs: &mut FrameBuffers,
) -> FResult<(FrameHeader, usize)> {
    let h = parse_header(data, sp)?;
    let block = h.block_size as usize;
    let nch = h.channels as usize;
    if bufs.chans.len() < nch {
        bufs.chans.resize_with(nch, Vec::new);
    }
    let chans = &mut bufs.chans[..nch];
    let body = data.get(h.header_len..).ok_or(FrameError::NeedMore)?;
    let mut br = BitReader::new(body);
    let mut pending = [const {
        Pending {
            lpc: None,
            wasted: 0,
        }
    }; 8];
    let mut wide = None;
    for (ch, (buf, pending)) in chans.iter_mut().zip(&mut pending).enumerate() {
        let side = match h.assignment {
            Assignment::Independent => false,
            Assignment::LeftSide | Assignment::MidSide => ch == 1,
            Assignment::SideRight => ch == 0,
        };
        buf.resize(block, 0);
        if side && h.bits == 32 {
            bufs.side33.resize(block, 0);
            wide = Some((ch, decode_subframe(&mut br, &mut bufs.side33, 33)?));
        } else {
            *pending = decode_subframe(&mut br, buf, h.bits + side as u32)?;
        }
    }
    br.align();
    let crc_at = h.header_len + br.byte_pos();
    let stored = data.get(crc_at..crc_at + 2).ok_or(FrameError::NeedMore)?;
    let stored = u16::from_be_bytes([stored[0], stored[1]]);
    let covered = data.get(..crc_at).ok_or(FrameError::NeedMore)?;
    if crc16(covered) != stored {
        return Err(FrameError::Invalid("frame CRC-16 mismatch"));
    }
    finish_subframes(chans, &pending);
    // Half the side channel, which has the one bit that a sample of 33 bits loses in `chans`.
    let mut half33 = None;
    if let Some((ch, pending)) = wide {
        let side = &mut bufs.side33[..];
        if let Some(lpc) = &pending.lpc {
            lpc_restore_wide(side, lpc);
        }
        pending.shift_wasted(side);
        for (s, &v) in chans[ch].iter_mut().zip(side.iter()) {
            *s = v as i32;
        }
        half33 = Some(side);
    }
    // Sums and differences wrap: what they pass above 32 bits is cut from the samples anyway.
    if let [a, b, ..] = chans {
        match h.assignment {
            Assignment::Independent => {}
            Assignment::LeftSide => {
                for (l, s) in a.iter().zip(b) {
                    *s = l.wrapping_sub(*s);
                }
            }
            Assignment::SideRight => {
                for (s, r) in a.iter_mut().zip(b) {
                    *s = s.wrapping_add(*r);
                }
            }
            // The coded middle is (l + r) >> 1; the bit it lost is the lowest one of l - r.
            Assignment::MidSide => match half33 {
                None => {
                    for (m, s) in a.iter_mut().zip(b) {
                        let r = m.wrapping_sub(*s >> 1);
                        *m = r.wrapping_add(*s);
                        *s = r;
                    }
                }
                Some(side) => {
                    for ((m, r), &s) in a.iter_mut().zip(b).zip(side.iter()) {
                        *r = m.wrapping_sub((s >> 1) as i32);
                        *m = r.wrapping_add(s as i32);
                    }
                }
            },
        }
    }
    Ok((h, crc_at + 2))
}

/// Interleaves the decoded channels of a frame into `out` (appending).
pub(crate) fn interleave(bufs: &FrameBuffers, channels: usize, block: usize, out: &mut Vec<i32>) {
    let start = out.len();
    out.resize(start + block * channels, 0);
    let out = &mut out[start..];
    match bufs.chans.as_slice() {
        [a, ..] if channels == 1 => out.copy_from_slice(&a[..block]),
        [a, b, ..] if channels == 2 => {
            for ((o, &l), &r) in out.as_chunks_mut::<2>().0.iter_mut().zip(a).zip(b) {
                *o = [l, r];
            }
        }
        chans => {
            for (i, o) in out.chunks_exact_mut(channels.max(1)).enumerate() {
                for (o, c) in o.iter_mut().zip(chans) {
                    *o = c.get(i).copied().unwrap_or(0);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coded_numbers() {
        assert_eq!(coded_number(&[0x00], 0, 6), Ok((0, 1)));
        assert_eq!(coded_number(&[0x7F], 0, 6), Ok((127, 1)));
        assert_eq!(coded_number(&[0xC2, 0x80], 0, 6), Ok((128, 2)));
        assert_eq!(coded_number(&[0xDF, 0xBF], 0, 6), Ok((0x7FF, 2)));
        assert_eq!(coded_number(&[0xE0, 0xA0, 0x80], 0, 6), Ok((0x800, 3)));
        // Six bytes: 31 bits, the largest frame number.
        assert_eq!(
            coded_number(&[0xFD, 0xBF, 0xBF, 0xBF, 0xBF, 0xBF], 0, 6),
            Ok((0x7FFF_FFFF, 6))
        );
        // Seven bytes (variable block size only): 36 bits.
        let seven = [0xFE, 0xBF, 0xBF, 0xBF, 0xBF, 0xBF, 0xBF];
        assert_eq!(coded_number(&seven, 0, 7), Ok((0xF_FFFF_FFFF, 7)));
        assert!(matches!(
            coded_number(&seven, 0, 6),
            Err(FrameError::Invalid(_))
        ));
        assert!(matches!(
            coded_number(&[0x80], 0, 6),
            Err(FrameError::Invalid(_))
        ));
        assert!(matches!(
            coded_number(&[0xFF], 0, 7),
            Err(FrameError::Invalid(_))
        ));
        assert!(matches!(
            coded_number(&[0xC2, 0x00], 0, 6),
            Err(FrameError::Invalid(_))
        ));
        assert_eq!(coded_number(&[0xC2], 0, 6), Err(FrameError::NeedMore));
    }

    #[test]
    fn wrap_sign_extends() {
        assert_eq!(wrap(0x1_0000_0000, 33), -0x1_0000_0000);
        assert_eq!(wrap(-5, 16), -5);
        assert_eq!(wrap(0x8000, 16), -0x8000);
    }
}
