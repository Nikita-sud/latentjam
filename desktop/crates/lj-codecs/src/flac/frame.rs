// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! One FLAC frame (RFC 9639 section 9): header, subframes, stereo decorrelation and both CRCs.
//! Works on a byte slice that starts at the frame's sync code; shared by native and Ogg FLAC.

use crate::bits::{BitReader, Eof};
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
    if sample_rate == 0 {
        return Err(FrameError::Invalid("no sample rate"));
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
fn wrap(v: i64, bits: u32) -> i64 {
    let s = 64 - bits;
    (v << s) >> s
}

fn decode_residual(br: &mut BitReader, out: &mut [i64], order: usize, block: usize) -> FResult<()> {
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
                *s = br.read_signed(w)?;
            }
        } else {
            let k = k as u32;
            for s in part.iter_mut() {
                let u = br.read_rice(k)?;
                *s = ((u >> 1) as i64) ^ -((u & 1) as i64);
            }
        }
    }
    Ok(())
}

fn fixed_restore(s: &mut [i64], order: usize, bits: u32) {
    match order {
        1 => {
            for i in 1..s.len() {
                s[i] = wrap(s[i].wrapping_add(s[i - 1]), bits);
            }
        }
        2 => {
            for i in 2..s.len() {
                let p = 2 * s[i - 1] - s[i - 2];
                s[i] = wrap(s[i].wrapping_add(p), bits);
            }
        }
        3 => {
            for i in 3..s.len() {
                let p = 3 * s[i - 1] - 3 * s[i - 2] + s[i - 3];
                s[i] = wrap(s[i].wrapping_add(p), bits);
            }
        }
        4 => {
            for i in 4..s.len() {
                let p = 4 * s[i - 1] - 6 * s[i - 2] + 4 * s[i - 3] - s[i - 4];
                s[i] = wrap(s[i].wrapping_add(p), bits);
            }
        }
        _ => {
            for v in s.iter_mut() {
                *v = wrap(*v, bits);
            }
        }
    }
}

fn lpc_restore(s: &mut [i64], coefs: &[i64], shift: u32, bits: u32) {
    let order = coefs.len();
    for i in order..s.len() {
        let (hist, cur) = s.split_at_mut(i);
        // coefs[j] multiplies the sample j + 1 steps back.
        let window = hist.get(i - order..).unwrap_or(&[]);
        let sum: i64 = coefs
            .iter()
            .zip(window.iter().rev())
            .map(|(&c, &x)| c * x)
            .sum();
        if let Some(v) = cur.first_mut() {
            *v = wrap(v.wrapping_add(sum >> shift), bits);
        }
    }
}

/// Decodes one subframe of `out.len()` samples at `bits` bits (already including the side
/// channel's extra bit).
fn decode_subframe(br: &mut BitReader, out: &mut [i64], bits: u32) -> FResult<()> {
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
    match kind {
        0 => {
            let v = br.read_signed(sbits)?;
            out.fill(v);
        }
        1 => {
            for s in out.iter_mut() {
                *s = br.read_signed(sbits)?;
            }
        }
        8..=12 => {
            let order = (kind - 8) as usize;
            if order > block {
                return Err(FrameError::Invalid("fixed order above block size"));
            }
            for s in out.iter_mut().take(order) {
                *s = br.read_signed(sbits)?;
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
                *s = br.read_signed(sbits)?;
            }
            let precision = br.read(4)? as u32 + 1;
            if precision == 16 {
                return Err(FrameError::Invalid("invalid LPC precision"));
            }
            let shift = br.read_signed(5)?;
            if shift < 0 {
                return Err(FrameError::Invalid("negative LPC shift"));
            }
            let mut coefs = [0i64; 32];
            for c in coefs.iter_mut().take(order) {
                *c = br.read_signed(precision)?;
            }
            decode_residual(br, out, order, block)?;
            lpc_restore(out, coefs.get(..order).unwrap_or(&[]), shift as u32, sbits);
        }
        _ => return Err(FrameError::Invalid("reserved subframe type")),
    }
    if wasted > 0 {
        for s in out.iter_mut() {
            *s <<= wasted;
        }
    }
    Ok(())
}

/// Per-channel sample buffers reused from frame to frame.
#[derive(Default)]
pub(crate) struct FrameBuffers {
    pub chans: Vec<Vec<i64>>,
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
    let body = data.get(h.header_len..).ok_or(FrameError::NeedMore)?;
    let mut br = BitReader::new(body);
    for (ch, buf) in bufs.chans.iter_mut().take(nch).enumerate() {
        let side = match h.assignment {
            Assignment::Independent => false,
            Assignment::LeftSide | Assignment::MidSide => ch == 1,
            Assignment::SideRight => ch == 0,
        };
        buf.resize(block, 0);
        decode_subframe(&mut br, buf, h.bits + side as u32)?;
    }
    br.align();
    let crc_at = h.header_len + br.byte_pos();
    let stored = data.get(crc_at..crc_at + 2).ok_or(FrameError::NeedMore)?;
    let stored = u16::from_be_bytes([stored[0], stored[1]]);
    let covered = data.get(..crc_at).ok_or(FrameError::NeedMore)?;
    if crc16(covered) != stored {
        return Err(FrameError::Invalid("frame CRC-16 mismatch"));
    }
    if let [a, b, ..] = bufs.chans.as_mut_slice() {
        let (a, b) = (&mut a[..block], &mut b[..block]);
        match h.assignment {
            Assignment::Independent => {}
            Assignment::LeftSide => {
                for (l, s) in a.iter().zip(b.iter_mut()) {
                    *s = l - *s;
                }
            }
            Assignment::SideRight => {
                for (s, r) in a.iter_mut().zip(b.iter()) {
                    *s += r;
                }
            }
            Assignment::MidSide => {
                for (m, s) in a.iter_mut().zip(b.iter_mut()) {
                    let mid = (*m << 1) | (*s & 1);
                    let side = *s;
                    *m = (mid + side) >> 1;
                    *s = (mid - side) >> 1;
                }
            }
        }
    }
    Ok((h, crc_at + 2))
}

/// Interleaves the decoded channels of a frame into `out` (appending).
pub(crate) fn interleave(bufs: &FrameBuffers, channels: usize, block: usize, out: &mut Vec<i32>) {
    out.reserve(block * channels);
    match bufs.chans.as_slice() {
        [a] if channels == 1 => out.extend(a.iter().take(block).map(|&v| v as i32)),
        [a, b, ..] if channels == 2 => {
            for (&l, &r) in a.iter().zip(b.iter()).take(block) {
                out.push(l as i32);
                out.push(r as i32);
            }
        }
        chans => {
            for i in 0..block {
                for c in chans.iter().take(channels) {
                    out.push(c.get(i).copied().unwrap_or(0) as i32);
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
