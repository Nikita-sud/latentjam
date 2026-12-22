// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from Apple Lossless Audio Codec sources (ALACDecoder.cpp, matrix_dec.c), Copyright (c)
// 2011 Apple Inc., Apache License 2.0.

//! One ALAC packet ("frame") to integer samples.
//!
//! A packet is a sequence of elements, each with a 3-bit tag: SCE (one channel), CPE (a channel
//! pair, optionally matrixed), LFE (one channel, coded like SCE), DSE and FIL (skipped), END.
//! CCE and PCE are not part of ALAC and are refused, as Apple's decoder does. Channels are filled
//! in the order the elements arrive; channels the packet does not reach are silent.
//!
//! Every value in the output is the exact integer the encoder was given, sign-extended from the
//! stream's bit depth.
//!
//! Where this differs from Apple's decoder, only for streams no known encoder writes: shifted-off
//! low bytes (`bytesShifted`) are put back for every bit depth (Apple's 16- and 20-bit output
//! paths drop them), a packet whose elements run past its end is an error (Apple reads on), a
//! shift that leaves a channel no bits is an error, and a matrixing shift of 32 or more is taken
//! as 31.

use crate::bits::BitReader;
use crate::config::AlacConfig;
use crate::predictor::{integrate, sext, unpc_block};
use crate::rice::{AgParams, Residuals};

const ID_SCE: u32 = 0;
const ID_CPE: u32 = 1;
const ID_CCE: u32 = 2;
const ID_LFE: u32 = 3;
const ID_DSE: u32 = 4;
const ID_PCE: u32 = 5;
const ID_FIL: u32 = 6;
const ID_END: u32 = 7;

/// What a packet used, for tests and diagnostics: one bit per feature.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Features {
    pub sce: u32,
    pub cpe: u32,
    pub lfe: u32,
    pub dse: u32,
    pub fil: u32,
    pub partial: u32,
    pub escape: u32,
    pub shifted: u32,
    pub matrixed: u32,
    /// Channels with `mode != 0` (the extra first-order stage).
    pub mode_nonzero: u32,
    /// Channels with 31 coefficients (pure integrator).
    pub order31: u32,
    /// Largest predictor order seen (other than 31).
    pub max_order: u32,
    /// Missing channels filled with silence.
    pub silent_channels: u32,
}

/// Decodes packets of one stream.
pub struct FrameDecoder {
    cfg: AlacConfig,
    mix_u: Vec<i32>,
    mix_v: Vec<i32>,
    pred: Vec<i32>,
    shift_buf: Vec<u16>,
    features: Features,
}

/// A packet that could not be decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameError(pub &'static str);

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

/// Per-channel prediction parameters from the element header.
#[derive(Clone, Copy)]
struct ChannelParams {
    mode: u32,
    den_shift: u32,
    pb_factor: u32,
    num: usize,
    coefs: [i16; 32],
}

fn read_channel_params(br: &mut BitReader<'_>) -> ChannelParams {
    let h = br.read(8);
    let mode = h >> 4;
    let den_shift = h & 0xF;
    let h = br.read(8);
    let pb_factor = h >> 5;
    let num = (h & 0x1F) as usize;
    let mut coefs = [0i16; 32];
    for c in coefs.iter_mut().take(num) {
        *c = br.read(16) as u16 as i16;
    }
    ChannelParams {
        mode,
        den_shift,
        pb_factor,
        num,
        coefs,
    }
}

impl FrameDecoder {
    pub fn new(cfg: AlacConfig) -> Self {
        let n = cfg.frame_length as usize;
        FrameDecoder {
            cfg,
            mix_u: vec![0; n],
            mix_v: vec![0; n],
            pred: vec![0; n],
            shift_buf: vec![0; 2 * n],
            features: Features::default(),
        }
    }

    pub fn config(&self) -> &AlacConfig {
        &self.cfg
    }

    /// Features of the last decoded packet.
    pub fn features(&self) -> Features {
        self.features
    }

    fn ag(&self, pb_factor: u32) -> AgParams {
        AgParams {
            mb: self.cfg.mb as u32,
            pb: (self.cfg.pb as u32 * pb_factor) / 4,
            kb: self.cfg.kb as u32,
        }
    }

    /// Entropy decoding and prediction of one channel into `dst` (`mix_u` or `mix_v`).
    fn predict(
        &mut self,
        br: &mut BitReader<'_>,
        p: &ChannelParams,
        n: usize,
        chan_bits: u32,
        to_v: bool,
    ) -> Result<(), FrameError> {
        let mut residuals = Residuals::new(*br, self.ag(p.pb_factor), n, chan_bits);
        let dst = if to_v {
            &mut self.mix_v[..n]
        } else {
            &mut self.mix_u[..n]
        };
        let mut coefs = p.coefs;
        let (coefs, num, den) = (&mut coefs, p.num, p.den_shift);
        if p.mode == 0 {
            unpc_block(|| residuals.next(), dst, coefs, num, chan_bits, den);
        } else {
            // The extra first-order stage ("numActive == 31" run in place) comes first.
            let pred = &mut self.pred[..n];
            pred.iter_mut().for_each(|v| *v = residuals.next());
            integrate(pred, chan_bits);
            let mut pred = pred.iter().copied();
            let next = || pred.next().unwrap_or(0);
            unpc_block(next, dst, coefs, num, chan_bits, den);
            self.features.mode_nonzero += 1;
        }
        br.set_pos(residuals.finish().map_err(FrameError)?);
        if p.num == 31 {
            self.features.order31 += 1;
        } else {
            self.features.max_order = self.features.max_order.max(p.num as u32);
        }
        Ok(())
    }

    /// Decodes one packet into `out`: interleaved, `num_channels` channels in bitstream order,
    /// exact integers. Returns the number of frames (samples per channel).
    pub fn decode(&mut self, packet: &[u8], out: &mut Vec<i32>) -> Result<usize, FrameError> {
        let cfg = self.cfg;
        let nch = cfg.num_channels as usize;
        let depth = cfg.bit_depth as u32;
        let frame_len = cfg.frame_length as usize;
        out.clear();
        out.resize(frame_len * nch, 0);
        self.features = Features::default();
        let mut br = BitReader::new(packet);
        let mut num_samples = frame_len;
        let mut channel = 0usize;

        loop {
            if !br.inside() {
                return Err(FrameError("packet ended before its END element"));
            }
            let tag = br.read(3);
            match tag {
                ID_SCE | ID_LFE => {
                    if tag == ID_SCE {
                        self.features.sce += 1;
                    } else {
                        self.features.lfe += 1;
                    }
                    let _instance = br.read(4);
                    if br.read(12) != 0 {
                        return Err(FrameError("nonzero unused header bits"));
                    }
                    let h = br.read(4);
                    let partial = h >> 3;
                    let mut bytes_shifted = (h >> 1) & 3;
                    if bytes_shifted == 3 {
                        return Err(FrameError("three bytes shifted"));
                    }
                    let escape = h & 1;
                    if bytes_shifted * 8 >= depth {
                        return Err(FrameError("shift leaves no bits"));
                    }
                    let chan_bits = depth - bytes_shifted * 8;
                    if partial != 0 {
                        num_samples = ((br.read(16) << 16) | br.read(16)) as usize;
                        if num_samples > frame_len {
                            return Err(FrameError("partial frame longer than the frame"));
                        }
                        self.features.partial += 1;
                    }
                    let n = num_samples;
                    let mut shift_pos = 0usize;
                    if escape == 0 {
                        let _mix_bits = br.read(8);
                        let _mix_res = br.read(8);
                        let p = read_channel_params(&mut br);
                        if bytes_shifted != 0 {
                            shift_pos = br.pos();
                            br.advance((bytes_shifted * 8) as usize * n);
                        }
                        self.predict(&mut br, &p, n, chan_bits, false)?;
                    } else {
                        // Uncompressed: `chan_bits` per sample. Like Apple, the shift field
                        // narrows the samples and is then ignored.
                        read_raw(&mut br, &mut self.mix_u[..n], chan_bits);
                        bytes_shifted = 0;
                        self.features.escape += 1;
                    }
                    let shift = bytes_shifted * 8;
                    if bytes_shifted != 0 {
                        self.features.shifted += 1;
                        let mut sb = BitReader::new(packet);
                        sb.set_pos(shift_pos);
                        for s in &mut self.shift_buf[..n] {
                            *s = sb.read(shift) as u16;
                        }
                    }
                    for i in 0..n {
                        let mut v = self.mix_u[i];
                        if shift != 0 {
                            v = v.wrapping_shl(shift) | self.shift_buf[i] as i32;
                        }
                        out[i * nch + channel] = sext(v, depth);
                    }
                    channel += 1;
                }
                ID_CPE => {
                    if channel + 2 > nch {
                        break;
                    }
                    self.features.cpe += 1;
                    let _instance = br.read(4);
                    if br.read(12) != 0 {
                        return Err(FrameError("nonzero unused header bits"));
                    }
                    let h = br.read(4);
                    let partial = h >> 3;
                    let mut bytes_shifted = (h >> 1) & 3;
                    if bytes_shifted == 3 {
                        return Err(FrameError("three bytes shifted"));
                    }
                    let escape = h & 1;
                    if bytes_shifted * 8 >= depth {
                        return Err(FrameError("shift leaves no bits"));
                    }
                    let chan_bits = depth - bytes_shifted * 8 + 1;
                    if partial != 0 {
                        num_samples = ((br.read(16) << 16) | br.read(16)) as usize;
                        if num_samples > frame_len {
                            return Err(FrameError("partial frame longer than the frame"));
                        }
                        self.features.partial += 1;
                    }
                    let n = num_samples;
                    let mut mix_bits = 0u32;
                    let mut mix_res = 0i32;
                    let mut shift_pos = 0usize;
                    if escape == 0 {
                        mix_bits = br.read(8);
                        mix_res = br.read(8) as u8 as i8 as i32;
                        let pu = read_channel_params(&mut br);
                        let pv = read_channel_params(&mut br);
                        if bytes_shifted != 0 {
                            shift_pos = br.pos();
                            br.advance((bytes_shifted * 8) as usize * 2 * n);
                        }
                        self.predict(&mut br, &pu, n, chan_bits, false)?;
                        self.predict(&mut br, &pv, n, chan_bits, true)?;
                    } else {
                        let bits = depth;
                        for i in 0..n {
                            self.mix_u[i] = read_one_raw(&mut br, bits);
                            self.mix_v[i] = read_one_raw(&mut br, bits);
                        }
                        bytes_shifted = 0;
                        self.features.escape += 1;
                    }
                    let shift = bytes_shifted * 8;
                    if bytes_shifted != 0 {
                        self.features.shifted += 1;
                        let mut sb = BitReader::new(packet);
                        sb.set_pos(shift_pos);
                        for s in &mut self.shift_buf[..2 * n] {
                            *s = sb.read(shift) as u16;
                        }
                    }
                    if mix_res != 0 {
                        self.features.matrixed += 1;
                    }
                    let mb = mix_bits.min(31);
                    for i in 0..n {
                        let u = self.mix_u[i];
                        let v = self.mix_v[i];
                        let (mut l, mut r) = if mix_res != 0 {
                            let l = u
                                .wrapping_add(v)
                                .wrapping_sub(mix_res.wrapping_mul(v) >> mb);
                            (l, l.wrapping_sub(v))
                        } else {
                            (u, v)
                        };
                        if shift != 0 {
                            l = l.wrapping_shl(shift) | self.shift_buf[2 * i] as i32;
                            r = r.wrapping_shl(shift) | self.shift_buf[2 * i + 1] as i32;
                        }
                        out[i * nch + channel] = sext(l, depth);
                        out[i * nch + channel + 1] = sext(r, depth);
                    }
                    channel += 2;
                }
                ID_CCE | ID_PCE => return Err(FrameError("CCE/PCE element (not ALAC)")),
                ID_DSE => {
                    self.features.dse += 1;
                    let _instance = br.read(4);
                    let align = br.read(1);
                    let mut count = br.read(8) as usize;
                    if count == 255 {
                        count += br.read(8) as usize;
                    }
                    if align != 0 {
                        br.byte_align();
                    }
                    br.advance(count * 8);
                    if !br.not_past_end() {
                        return Err(FrameError("data stream element runs past the packet"));
                    }
                }
                ID_FIL => {
                    self.features.fil += 1;
                    let mut count = br.read(4) as usize;
                    if count == 15 {
                        count = count + br.read(8) as usize - 1;
                    }
                    br.advance(count * 8);
                    if !br.not_past_end() {
                        return Err(FrameError("fill element runs past the packet"));
                    }
                }
                _ => {
                    // The tag has 3 bits; what is left is ID_END.
                    debug_assert_eq!(tag, ID_END);
                    br.byte_align();
                    break;
                }
            }
            if !br.not_past_end() {
                return Err(FrameError("element runs past the packet"));
            }
            if channel >= nch {
                break;
            }
        }
        self.features.silent_channels = (nch - channel.min(nch)) as u32;
        out.truncate(num_samples * nch);
        Ok(num_samples)
    }
}

/// One uncompressed sample of `bits` bits (Apple reads the top 16 bits sign-extended, then the
/// rest).
#[inline]
fn read_one_raw(br: &mut BitReader<'_>, bits: u32) -> i32 {
    if bits <= 16 {
        sext(br.read(bits) as i32, bits)
    } else {
        let hi = ((br.read(16) << 16) as i32) >> (32 - bits);
        hi | br.read(bits - 16) as i32
    }
}

fn read_raw(br: &mut BitReader<'_>, dst: &mut [i32], bits: u32) {
    for d in dst {
        *d = read_one_raw(br, bits);
    }
}
