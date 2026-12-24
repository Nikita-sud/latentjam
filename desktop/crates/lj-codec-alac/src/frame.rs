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
//!
//! ffmpeg's encoder leaves the format at one rare value (see `rice`), after which the rest of the
//! packet reads as noise. ALAC has no checksum, but a packet read rightly ends in its END element
//! and holds no sample wider than the stream's depth. Only when such a value came and one of
//! these fails is the packet read once more ffmpeg's way, and that reading is taken only when
//! both hold for it and it ends with the packet's last byte. So a packet that is right by the
//! format is never read another way, and a damaged one costs at most one more reading.

use std::hint::cold_path;

use crate::bits::BitReader;
use crate::config::AlacConfig;
use crate::predictor::{integrate, sext, unpc_block, Ready, Source};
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
    /// The packet was right only when read the way ffmpeg's encoder writes.
    pub ffmpeg_mean: u32,
}

/// Decodes packets of one stream.
pub struct FrameDecoder {
    cfg: AlacConfig,
    mix_u: Vec<i32>,
    mix_v: Vec<i32>,
    pred: Vec<i32>,
    shift_buf: Vec<u16>,
    features: Features,
    /// Samples of the reading ffmpeg's way; empty until one is needed.
    second: Vec<i32>,
    /// The last reading came to a value where the format and ffmpeg's encoder part.
    parted: bool,
}

/// What a reading of a packet shows of being right. Looked for only where the two ways to read
/// may part; otherwise nothing here is true.
#[derive(Clone, Copy, Default)]
struct Signs {
    /// The END element is where it belongs, with zeros up to the full byte, and no sample is
    /// wider than the stream's depth.
    sound: bool,
    /// Nothing follows the END element.
    to_the_end: bool,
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
            second: Vec::new(),
            parted: false,
        }
    }

    pub fn config(&self) -> &AlacConfig {
        &self.cfg
    }

    /// Features of the last decoded packet.
    pub fn features(&self) -> Features {
        self.features
    }

    /// Whether the last packet held any channel: one that ends before that decodes as silence.
    pub(crate) fn found_sound(&self) -> bool {
        self.features.sce + self.features.cpe + self.features.lfe > 0
    }

    fn ag(&self, pb_factor: u32) -> AgParams {
        AgParams {
            mb: self.cfg.mb as u32,
            pb: (self.cfg.pb as u32 * pb_factor) / 4,
            kb: self.cfg.kb as u32,
        }
    }

    /// Entropy decoding and prediction of one channel into `dst` (`mix_u` or `mix_v`).
    fn predict<const FFMPEG: bool>(
        &mut self,
        br: &mut BitReader<'_>,
        p: &ChannelParams,
        n: usize,
        chan_bits: u32,
        to_v: bool,
    ) -> Result<(), FrameError> {
        let mut residuals = Residuals::<FFMPEG>::new(*br, self.ag(p.pb_factor), n, chan_bits);
        let dst = if to_v {
            &mut self.mix_v[..n]
        } else {
            &mut self.mix_u[..n]
        };
        let mut coefs = p.coefs;
        let (coefs, num, den) = (&mut coefs, p.num, p.den_shift);
        if p.mode == 0 && !FFMPEG {
            unpc_block(&mut residuals, dst, coefs, num, chan_bits, den);
        } else {
            let pred = &mut self.pred[..n];
            pred.iter_mut().for_each(|v| *v = residuals.next());
            // The extra first-order stage ("numActive == 31" run in place) comes first.
            if p.mode != 0 {
                integrate(pred, chan_bits);
                self.features.mode_nonzero += 1;
            }
            unpc_block(&mut Ready(pred), dst, coefs, num, chan_bits, den);
        }
        self.parted |= residuals.parted();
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
        let (first, signs) = self.read::<false>(packet, out);
        if !self.parted || signs.sound {
            return first;
        }
        cold_path();
        let features = self.features;
        let mut second = std::mem::take(&mut self.second);
        let (again, signs) = self.read::<true>(packet, &mut second);
        let better = again.is_ok() && signs.sound && signs.to_the_end;
        if better {
            std::mem::swap(out, &mut second);
            self.features.ffmpeg_mean = 1;
        } else {
            self.features = features;
        }
        self.second = second;
        if better {
            again
        } else {
            first
        }
    }

    /// One reading of a packet, by the format or ffmpeg's way.
    fn read<const FFMPEG: bool>(
        &mut self,
        packet: &[u8],
        out: &mut Vec<i32>,
    ) -> (Result<usize, FrameError>, Signs) {
        self.parted = false;
        let mut signs = Signs::default();
        let result = self.elements::<FFMPEG>(packet, out, &mut signs);
        (result, signs)
    }

    fn elements<const FFMPEG: bool>(
        &mut self,
        packet: &[u8],
        out: &mut Vec<i32>,
        signs: &mut Signs,
    ) -> Result<usize, FrameError> {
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
        let mut fits = true;

        loop {
            if !br.inside() {
                return Err(FrameError("packet ended before its END element"));
            }
            let start = br.pos();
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
                        self.predict::<FFMPEG>(&mut br, &p, n, chan_bits, false)?;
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
                        br.set_pos(start);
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
                        self.predict::<FFMPEG>(&mut br, &pu, n, chan_bits, false)?;
                        self.predict::<FFMPEG>(&mut br, &pv, n, chan_bits, true)?;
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
                    let unmix = |u: i32, v: i32| {
                        if mix_res != 0 {
                            let l = u
                                .wrapping_add(v)
                                .wrapping_sub(mix_res.wrapping_mul(v) >> mb);
                            (l, l.wrapping_sub(v))
                        } else {
                            (u, v)
                        }
                    };
                    if self.parted && escape == 0 {
                        // One bit more than the depth was there for the difference of the two.
                        fits &= self.mix_u[..n].iter().zip(&self.mix_v).all(|(&u, &v)| {
                            let (l, r) = unmix(u, v);
                            sext(l, chan_bits - 1) == l && sext(r, chan_bits - 1) == r
                        });
                    }
                    for i in 0..n {
                        let (mut l, mut r) = unmix(self.mix_u[i], self.mix_v[i]);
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
                    skip_data(&mut br);
                    if !br.not_past_end() {
                        return Err(FrameError("data stream element runs past the packet"));
                    }
                }
                ID_FIL => {
                    self.features.fil += 1;
                    skip_fill(&mut br);
                    if !br.not_past_end() {
                        return Err(FrameError("fill element runs past the packet"));
                    }
                }
                _ => {
                    // The tag has 3 bits; what is left is ID_END.
                    debug_assert_eq!(tag, ID_END);
                    br.set_pos(start);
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
        if self.parted {
            if let Some(end) = end_of(br) {
                signs.sound = fits;
                signs.to_the_end = end == br.len_bits();
            }
        }
        self.features.silent_channels = (nch - channel.min(nch)) as u32;
        out.truncate(num_samples * nch);
        Ok(num_samples)
    }
}

/// Moves past a data stream element whose tag is read.
fn skip_data(br: &mut BitReader<'_>) {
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
}

/// Moves past a fill element whose tag is read.
fn skip_fill(br: &mut BitReader<'_>) {
    let mut count = br.read(4) as usize;
    if count == 15 {
        count = count + br.read(8) as usize - 1;
    }
    br.advance(count * 8);
}

/// Where the END element's last byte ends when nothing but skipped elements comes before it and
/// zeros fill that byte.
fn end_of(mut br: BitReader<'_>) -> Option<usize> {
    while br.inside() {
        match br.read(3) {
            ID_DSE => skip_data(&mut br),
            ID_FIL => skip_fill(&mut br),
            ID_END => {
                let rest = (br.pos().wrapping_neg() & 7) as u32;
                return (br.read(rest) == 0 && br.not_past_end()).then_some(br.pos());
            }
            _ => return None,
        }
    }
    None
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testenc::{config, standard_layout, ChanOpts, ElemOpts, Encoder};

    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) % n
        }
    }

    /// The first reading alone.
    fn by_the_format(d: &mut FrameDecoder, packet: &[u8]) -> (Result<Vec<i32>, FrameError>, Signs) {
        let mut out = Vec::new();
        let (result, signs) = d.read::<false>(packet, &mut out);
        (result.map(|_| out), signs)
    }

    fn decode(d: &mut FrameDecoder, packet: &[u8]) -> Result<Vec<i32>, FrameError> {
        let mut out = Vec::new();
        d.decode(packet, &mut out).map(|_| out)
    }

    /// Levels held for a while and jumps of half the range between them: a run of zeros, then
    /// 0x10000 as a residual, in 17 bits (a pair at 16 bits, or at 24 with one byte shifted off).
    fn jumps(n: usize, ch: usize, depth: u32, rng: &mut Rng) -> Vec<i32> {
        let hold = 2 + rng.below(60);
        let mut now = vec![0i32; ch];
        let mut x = Vec::with_capacity(n * ch);
        for _ in 0..n {
            for v in &mut now {
                if rng.below(hold) == 0 {
                    *v = [-16384, 0, 16384, -32768, 32767, -16385][rng.below(6) as usize];
                }
                let low = if depth == 24 {
                    rng.below(256) as i32
                } else {
                    0
                };
                x.push((*v << (depth - 16)) | low);
            }
        }
        x
    }

    fn options(depth: u32, rng: &mut Rng) -> ElemOpts {
        let mut channel = || ChanOpts {
            mode: (rng.below(4) == 0) as u32,
            coefs: vec![[0i16, 40, 512][rng.below(3) as usize]; rng.below(9) as usize],
            ..ChanOpts::default()
        };
        let (u, v) = (channel(), channel());
        ElemOpts {
            shift: (depth == 24) as u32,
            mix_bits: 2,
            mix_res: rng.below(3) as i32,
            u,
            v,
            ..ElemOpts::default()
        }
    }

    /// 80 frames written by ffmpeg 8.0 (`-c:a alac`, 16 bits): both channels at -16384, from
    /// frame 24 on at 16384, the right one from frame 48 on at -16384 again.
    const FROM_FFMPEG: &str = "200010000000a000020f080113fffe0001ffea110801e3fffe0001fff9ff3fff80\
        00000000000000000000000000000000000000000000000000000ffc0003fe11ffff837ffe02ff812000000000\
        00000000000000000000000000000000000000000000000000000000000000000000000000001c7ff7fffffc1e\
        01ff07807e83ff0200000000000000000000000000000000000000000000000000000007";

    #[test]
    fn a_packet_of_ffmpegs_that_leaves_the_format() {
        let packet: Vec<u8> = (0..FROM_FFMPEG.len() / 2)
            .map(|i| u8::from_str_radix(&FROM_FFMPEG[2 * i..2 * i + 2], 16).unwrap())
            .collect();
        let want: Vec<i32> = (0..80)
            .flat_map(|i| [i >= 24, (24..48).contains(&i)])
            .map(|high| if high { 16384 } else { -16384 })
            .collect();
        let mut d = FrameDecoder::new(config(4096, 16, 2, 44100));
        assert_ne!(by_the_format(&mut d, &packet).0, Ok(want.clone()));
        assert_eq!(decode(&mut d, &packet), Ok(want));
        assert_eq!(d.features().ffmpeg_mean, 1);
    }

    /// The same sound written both ways comes out right both times, and a packet written by the
    /// format is never read the other way, whatever follows it.
    #[test]
    fn both_ways_to_write_are_read() {
        let mut rng = Rng(0xA1AC_0001);
        let (mut parted, mut ffmpegs) = (0, 0);
        for round in 0..1200 {
            let depth = [16, 24][round % 2];
            let ch = [2, 2, 1, 5][round / 2 % 4];
            let cfg = config(1024, depth as u8, ch as u8, 44100);
            let n = if rng.below(4) == 0 {
                1 + rng.below(1024) as usize
            } else {
                1024
            };
            let x = jumps(n, ch, depth, &mut rng);
            let elems: Vec<_> = (0..3).map(|_| options(depth, &mut rng)).collect();
            let mut enc = Encoder::new(cfg);
            let mut d = FrameDecoder::new(cfg);

            let mut right = enc.frame(&x, &standard_layout(ch), &|i| elems[i].clone());
            let (first, signs) = by_the_format(&mut d, &right);
            assert_eq!(first.as_ref(), Ok(&x), "round {round}");
            assert_eq!(signs.sound && signs.to_the_end, d.parted, "round {round}");
            parted += d.parted as u32;
            assert_eq!(decode(&mut d, &right).as_ref(), Ok(&x), "round {round}");
            assert_eq!(d.features().ffmpeg_mean, 0, "round {round}");
            right.extend((0..rng.below(40)).map(|_| rng.below(256) as u8));
            assert_eq!(decode(&mut d, &right).as_ref(), Ok(&x), "round {round}");
            assert_eq!(d.features().ffmpeg_mean, 0, "round {round}");

            enc.ffmpeg_mean = true;
            let other = enc.frame(&x, &standard_layout(ch), &|i| elems[i].clone());
            let first = by_the_format(&mut d, &other).0;
            assert_eq!(decode(&mut d, &other).as_ref(), Ok(&x), "round {round}");
            assert_eq!(
                d.features().ffmpeg_mean == 1,
                first != Ok(x),
                "round {round}"
            );
            ffmpegs += d.features().ffmpeg_mean;
        }
        assert!(
            parted > 100 && ffmpegs > 80,
            "{parted} parted, {ffmpegs} ffmpeg's"
        );
    }

    /// A damaged packet gives what the format makes of it, unless the other reading holds.
    #[test]
    fn a_damaged_packet_stays_as_the_format_reads_it() {
        let mut rng = Rng(0xA1AC_0002);
        let cfg = config(1024, 16, 2, 44100);
        let mut d = FrameDecoder::new(cfg);
        let mut kept = 0;
        for round in 0..1500 {
            let x = jumps(1024, 2, 16, &mut rng);
            let o = options(16, &mut rng);
            let mut enc = Encoder::new(cfg);
            enc.ffmpeg_mean = round % 2 == 0;
            let mut packet = enc.frame(&x, &standard_layout(2), &|_| o.clone());
            for _ in 0..1 + rng.below(3) {
                let at = rng.below(packet.len() as u64) as usize;
                packet[at] ^= 1 << rng.below(8);
            }
            if rng.below(4) == 0 {
                packet.truncate(rng.below(packet.len() as u64) as usize);
            }
            let (first, signs) = by_the_format(&mut d, &packet);
            let parted = d.parted;
            let features = d.features();
            let got = decode(&mut d, &packet);
            if d.features().ffmpeg_mean == 1 {
                assert!(parted && !signs.sound, "round {round}");
            } else {
                assert_eq!(got, first, "round {round}");
                assert_eq!(d.features(), features, "round {round}");
                kept += parted as u32;
            }
        }
        assert!(kept > 80, "{kept}");
    }
}
