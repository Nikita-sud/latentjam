// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The frame decoder's fast paths against the plain decoding they replace: the same samples, the
//! same errors and the same length for every frame, damaged ones included.

use super::frame::{decode_frame, interleave, FrameBuffers, FrameError, StreamParams};
use super::testenc::BitWriter;
use crate::crc::{crc16, crc8};

/// Subframes one sample and one code at a time, in `i64` throughout.
mod plain {
    use super::super::frame::{parse_header, wrap, Assignment, FrameError, StreamParams};
    use crate::bits::BitReader;

    type FResult<T> = std::result::Result<T, FrameError>;

    fn decode_residual(
        br: &mut BitReader,
        out: &mut [i64],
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

    /// The samples of every channel and where the frame's CRC-16 belongs.
    pub(super) fn decode_frame(data: &[u8], sp: &StreamParams) -> FResult<(Vec<Vec<i64>>, usize)> {
        let h = parse_header(data, sp)?;
        let block = h.block_size as usize;
        let mut chans = vec![vec![0i64; block]; h.channels as usize];
        let mut br = BitReader::new(&data[h.header_len..]);
        for (ch, buf) in chans.iter_mut().enumerate() {
            let side = match h.assignment {
                Assignment::Independent => false,
                Assignment::LeftSide | Assignment::MidSide => ch == 1,
                Assignment::SideRight => ch == 0,
            };
            decode_subframe(&mut br, buf, h.bits + side as u32)?;
        }
        br.align();
        let crc_at = h.header_len + br.byte_pos();
        if let [a, b, ..] = chans.as_mut_slice() {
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
        Ok((chans, crc_at))
    }
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 >> 11
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len() as u64) as usize]
    }
}

/// A subframe of random content: any type and order, loud or quiet residuals, long and escaped
/// codes. What it decodes to does not matter, so predictors run wild, which no encoder allows.
fn subframe(w: &mut BitWriter, r: &mut Rng, block: usize, bits: u32) {
    // Mostly the orders encoders use.
    let orders = r.pick(&[8, 12, 12, 32]);
    let kind = match r.below(12) {
        0 => 0,
        1 => 1,
        2..=4 => 8 + r.below(5) as u32,
        _ => 32 + r.below(orders) as u32,
    };
    w.write(0, 1);
    w.write(kind as u64, 6);
    let wasted = if r.below(6) == 0 {
        r.below(3) as u32 + 1
    } else {
        0
    };
    w.write((wasted > 0) as u64, 1);
    if wasted > 0 {
        w.write_unary(wasted as u64 - 1);
    }
    let sbits = bits - wasted;
    let extreme = r.below(3) == 0;
    let sample = |w: &mut BitWriter, r: &mut Rng| {
        let v = if extreme {
            (1u64 << (sbits - 1)) - r.below(2)
        } else {
            r.next()
        };
        w.write(v, sbits);
    };
    let order = match kind {
        0 => return sample(w, r),
        1 => {
            for _ in 0..block {
                sample(w, r);
            }
            return;
        }
        8..=12 => kind as usize - 8,
        _ => kind as usize - 31,
    };
    for _ in 0..order.min(block) {
        sample(w, r);
    }
    if kind >= 32 {
        let precision = r.pick(&[1, 5, 12, 14, 15]);
        w.write(precision - 1, 4);
        w.write(r.pick(&[0, 1, 9, 13, 15]), 5);
        for _ in 0..order {
            w.write(
                if extreme {
                    1 << (precision - 1)
                } else {
                    r.next()
                },
                precision as u32,
            );
        }
    }
    let method = r.below(2);
    w.write(method, 2);
    let mut parts = r.below(5) as u32;
    while !block.is_multiple_of(1 << parts) || block >> parts < order {
        if parts == 0 {
            break;
        }
        parts -= 1;
    }
    w.write(parts as u64, 4);
    for p in 0..1usize << parts {
        let n = (block >> parts).saturating_sub(if p == 0 { order } else { 0 });
        let width = 4 + method as u32;
        if r.below(8) == 0 {
            w.write((1 << width) - 1, width);
            let size = r.below(32);
            w.write(size, 5);
            for _ in 0..n {
                w.write(r.next(), size as u32);
            }
            continue;
        }
        let k = r.below((1 << width) - 1);
        w.write(k, width);
        let long = r.pick(&[2, 4, 90]);
        for _ in 0..n {
            let q = if r.below(9) == 0 {
                r.below(long)
            } else {
                r.below(3)
            };
            w.write_unary(q);
            w.write(r.next(), k as u32);
        }
    }
}

#[test]
fn frames_agree_with_the_plain_decoding() {
    let mut r = Rng(0x00F1_AC5E_ED00_0001);
    let mut bufs = FrameBuffers::default();
    let (mut good, mut bad) = (0, 0);
    for round in 0..6000 {
        let block = r.pick(&[1usize, 2, 5, 16, 33, 64, 191, 192, 576, 577]);
        let assignment = r.pick(&[0u64, 1, 1, 2, 5, 8, 8, 9, 9, 10, 10, 10]);
        let channels = if assignment < 8 {
            assignment as usize + 1
        } else {
            2
        };
        let bits = r.pick(&[4u32, 8, 12, 16, 16, 17, 20, 24, 31, 32, 32]);
        let sp = StreamParams {
            sample_rate: 44100,
            channels: channels as u32,
            bits,
        };
        let mut w = BitWriter::default();
        w.write(0xFFF8, 16);
        w.write(0x70, 8);
        w.write(assignment << 4, 8);
        w.write(0, 8);
        w.write(block as u64 - 1, 16);
        let crc = crc8(&w.bytes);
        w.write(crc as u64, 8);
        for ch in 0..channels {
            let side = matches!((assignment, ch), (8 | 10, 1) | (9, 0));
            subframe(&mut w, &mut r, block, bits + side as u32);
        }
        w.align();
        let mut data = w.bytes;
        let body = data.len() as u64 - 8;
        match r.below(5) {
            0 => data.truncate(8 + r.below(body) as usize),
            1 => {
                for _ in 0..3 {
                    let at = 8 + r.below(body) as usize;
                    data[at] = r.next() as u8;
                }
            }
            _ => {}
        }
        // What follows a frame is the next one, or nothing.
        data.extend([0; 2]);
        if r.below(2) == 0 {
            data.extend((0..20).map(|_| r.next() as u8));
        }
        let what = format!("round {round}: {block} x {channels}, {bits} bits, {assignment}");
        match plain::decode_frame(&data, &sp) {
            Ok((chans, crc_at)) if crc_at + 2 <= data.len() => {
                let crc = crc16(&data[..crc_at]).to_be_bytes();
                data[crc_at..crc_at + 2].copy_from_slice(&crc);
                // The CRC itself is never decoded.
                let (h, len) = decode_frame(&data, &sp, &mut bufs).expect(&what);
                assert_eq!(len, crc_at + 2, "{what}");
                assert_eq!(h.block_size as usize, block, "{what}");
                let mut got = vec![7];
                interleave(&bufs, channels, block, &mut got);
                let want = (0..block).flat_map(|i| chans.iter().map(move |c| c[i] as i32));
                assert!(got[1..].iter().copied().eq(want), "{what}");
                good += 1;
            }
            Ok(_) => {
                let got = decode_frame(&data, &sp, &mut bufs).map(|_| ());
                assert_eq!(got, Err(FrameError::NeedMore), "{what}");
                bad += 1;
            }
            Err(e) => {
                let got = decode_frame(&data, &sp, &mut bufs).map(|_| ());
                assert_eq!(got, Err(e), "{what}");
                bad += 1;
            }
        }
    }
    assert!(good > 3000 && bad > 500, "{good} good, {bad} bad");
}
