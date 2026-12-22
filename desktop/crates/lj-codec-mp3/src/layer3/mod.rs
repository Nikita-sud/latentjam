// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Layer III (ISO/IEC 11172-3 2.4.1.7 / 2.4.3.4 and the lower sampling frequencies of
//! 13818-3): side information, the bit reservoir, scalefactors, Huffman data,
//! requantisation, MS and intensity stereo, reordering, the hybrid filterbank and synthesis.

pub(crate) mod huffman;
pub(crate) mod imdct;
pub(crate) mod tables;

use std::sync::OnceLock;

use crate::bits::BitReader;
use crate::crc::frame_crc;
use crate::header::{FrameHeader, Mode};
use crate::pair::{interleave, Lanes, Pair};
use crate::synth::Synth;
use huffman::decode_spectrum;
use tables::{bands, Bands, NR_OF_SFB, PRETAB, SLEN};

/// Largest `main_data_begin` (MPEG-1 has 9 bits, MPEG-2 8).
pub(crate) const MAX_RESERVOIR: usize = 511;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct GranuleInfo {
    pub part2_3_length: usize,
    pub big_values: usize,
    pub global_gain: i32,
    pub scalefac_compress: u32,
    pub window_switching: bool,
    pub block_type: u8,
    pub mixed: bool,
    pub table_select: [u8; 3],
    pub subblock_gain: [i32; 3],
    pub region0_count: usize,
    pub region1_count: usize,
    pub preflag: bool,
    pub scalefac_scale: bool,
    pub count1_table_b: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SideInfo {
    pub main_data_begin: usize,
    pub scfsi: [[bool; 4]; 2],
    pub gr: [[GranuleInfo; 2]; 2],
}

/// Parses the side information; `None` when it is self-contradictory (a forbidden block type).
pub(crate) fn parse_side_info(h: &FrameHeader, data: &[u8]) -> Option<SideInfo> {
    let mut br = BitReader::new(data);
    let nch = h.channels();
    let mut si = SideInfo::default();
    let lsf = h.lsf();
    if lsf {
        si.main_data_begin = br.read(8) as usize;
        br.skip(if nch == 1 { 1 } else { 2 });
    } else {
        si.main_data_begin = br.read(9) as usize;
        br.skip(if nch == 1 { 5 } else { 3 });
        for s in si.scfsi.iter_mut().take(nch) {
            for b in s.iter_mut() {
                *b = br.bit();
            }
        }
    }
    let ngr = if lsf { 1 } else { 2 };
    for gi in si.gr.iter_mut().take(ngr) {
        for g in gi.iter_mut().take(nch) {
            g.part2_3_length = br.read(12) as usize;
            g.big_values = br.read(9) as usize;
            g.global_gain = br.read(8) as i32;
            g.scalefac_compress = br.read(if lsf { 9 } else { 4 });
            g.window_switching = br.bit();
            if g.window_switching {
                g.block_type = br.read(2) as u8;
                g.mixed = br.bit();
                for t in g.table_select.iter_mut().take(2) {
                    *t = br.read(5) as u8;
                }
                for s in g.subblock_gain.iter_mut() {
                    *s = br.read(3) as i32;
                }
                if g.block_type == 0 {
                    // Window switching with a normal block is forbidden.
                    return None;
                }
                // Implicit region counts; see `regions`.
                g.region0_count = if g.block_type == 2 && !g.mixed { 8 } else { 7 };
                g.region1_count = 36;
            } else {
                for t in g.table_select.iter_mut() {
                    *t = br.read(5) as u8;
                }
                g.region0_count = br.read(4) as usize;
                g.region1_count = br.read(3) as usize;
            }
            if !lsf {
                g.preflag = br.bit();
            }
            g.scalefac_scale = br.bit();
            g.count1_table_b = br.bit();
        }
    }
    Some(si)
}

/// Scalefactors of one granule and channel. `long[21]` and `short[12]` exist so every band can
/// be indexed; they stay zero (no scalefactor is transmitted there).
#[derive(Clone, Copy, Default)]
struct Scalefactors {
    long: [u8; 22],
    short: [[u8; 3]; 13],
}

/// Where the long-block part of a mixed block ends: in scalefactor bands and in lines.
fn mixed_split(h: &FrameHeader, b: &Bands) -> (usize, usize) {
    let long_bands = if h.lsf() { 6 } else { 8 };
    (long_bands, b.long[long_bands] as usize)
}

fn read_scalefactors_mpeg1(
    br: &mut BitReader,
    g: &GranuleInfo,
    scfsi: &[bool; 4],
    gr: usize,
    prev: &Scalefactors,
    out: &mut Scalefactors,
) {
    let (s1, s2) = SLEN[g.scalefac_compress as usize & 15];
    let (s1, s2) = (s1 as u32, s2 as u32);
    *out = Scalefactors::default();
    if g.window_switching && g.block_type == 2 {
        let first_short = if g.mixed {
            for v in out.long.iter_mut().take(8) {
                *v = br.read(s1) as u8;
            }
            3
        } else {
            0
        };
        for (sfb, band) in out.short.iter_mut().enumerate().take(12).skip(first_short) {
            let n = if sfb < 6 { s1 } else { s2 };
            for v in band.iter_mut() {
                *v = br.read(n) as u8;
            }
        }
    } else {
        const GROUPS: [(usize, usize); 4] = [(0, 6), (6, 11), (11, 16), (16, 21)];
        for (gi, &(a, b)) in GROUPS.iter().enumerate() {
            let n = if gi < 2 { s1 } else { s2 };
            for sfb in a..b {
                out.long[sfb] = if gr == 1 && scfsi[gi] {
                    prev.long[sfb]
                } else {
                    br.read(n) as u8
                };
            }
        }
    }
}

/// Field widths of an MPEG-2 `scalefac_compress` value (13818-3 2.4.3.2): the four slen
/// values, the `nr_of_sfb` partition, preflag, and the intensity scale bit (right channel of
/// an intensity-stereo frame only).
pub(crate) fn lsf_slen(sfc: u32, intensity_channel: bool) -> ([u32; 4], usize, bool, bool) {
    if intensity_channel {
        let x = sfc >> 1;
        let (s, p) = if x < 180 {
            ([x / 36, (x % 36) / 6, (x % 36) % 6, 0], 3)
        } else if x < 244 {
            let x = x - 180;
            ([(x % 64) >> 4, (x % 16) >> 2, x % 4, 0], 4)
        } else {
            let x = x.saturating_sub(244);
            ([x / 3, x % 3, 0, 0], 5)
        };
        (s, p, false, sfc & 1 == 1)
    } else if sfc < 400 {
        (
            [(sfc >> 4) / 5, (sfc >> 4) % 5, (sfc & 15) >> 2, sfc & 3],
            0,
            false,
            false,
        )
    } else if sfc < 500 {
        let x = sfc - 400;
        ([(x >> 2) / 5, (x >> 2) % 5, x & 3, 0], 1, false, false)
    } else {
        let x = sfc - 500;
        ([x / 3, x % 3, 0, 0], 2, true, false)
    }
}

/// Which `nr_of_sfb` column a granule uses: long, short or mixed.
pub(crate) fn lsf_kind(g: &GranuleInfo) -> usize {
    if g.window_switching && g.block_type == 2 {
        if g.mixed {
            2
        } else {
            1
        }
    } else {
        0
    }
}

/// MPEG-2 scalefactors (13818-3 2.4.3.2). Returns the intensity scale bit for the right channel
/// of an intensity-stereo frame.
fn read_scalefactors_lsf(
    br: &mut BitReader,
    g: &mut GranuleInfo,
    intensity_channel: bool,
    out: &mut Scalefactors,
) -> bool {
    let (slen, part, preflag, intensity_scale) = lsf_slen(g.scalefac_compress, intensity_channel);
    g.preflag = preflag;
    let kind = lsf_kind(g);
    let counts = NR_OF_SFB[part][kind];
    *out = Scalefactors::default();
    // Scalefactors fill bands in order: long bands, or (band, window) for short bands; a mixed
    // block has six long bands first, then short bands from band 3.
    let mut long_sfb = 0usize;
    let mut short_idx = if kind == 2 { 9usize } else { 0 };
    let mut long_left = if kind == 2 {
        6usize
    } else if kind == 0 {
        21
    } else {
        0
    };
    for (gi, &count) in counts.iter().enumerate() {
        // A slen above 15 bits cannot come from these tables; clamp so the reader never gets an
        // out-of-range width.
        let n = slen[gi].min(15);
        for _ in 0..count {
            let v = br.read(n) as u8;
            if long_left > 0 {
                if long_sfb < 22 {
                    out.long[long_sfb] = v;
                }
                long_sfb += 1;
                long_left -= 1;
            } else {
                let sfb = short_idx / 3;
                let w = short_idx % 3;
                if sfb < 13 {
                    out.short[sfb][w] = v;
                }
                short_idx += 1;
            }
        }
    }
    intensity_scale
}

/// Big-values region ends in lines for one granule.
pub(crate) fn regions(g: &GranuleInfo, b: &Bands) -> [usize; 3] {
    let bv = (g.big_values * 2).min(576);
    let (r1, r2) = if g.window_switching {
        // Region 1 starts after short band 3 for short blocks, at line 36 for mixed blocks
        // (in MPEG-1 that is long band 8 too; for MPEG-2 both reference decoders use 36, not
        // long band 8) and at long band 8 for start and stop blocks.
        let r1 = if g.block_type == 2 && !g.mixed {
            b.short[3] as usize * 3
        } else if g.block_type == 2 {
            36
        } else {
            b.long[8] as usize
        };
        (r1, 576)
    } else {
        let i1 = (g.region0_count + 1).min(22);
        let i2 = (g.region0_count + g.region1_count + 2).min(22);
        (b.long[i1] as usize, b.long[i2] as usize)
    };
    [r1.min(bv), r2.min(bv), bv]
}

/// `|x|^(4/3)` for every value the Huffman data can produce (15 + 2^13 - 1).
fn pow43() -> &'static [f64; 8207] {
    static T: OnceLock<Box<[f64; 8207]>> = OnceLock::new();
    T.get_or_init(|| {
        Box::new(std::array::from_fn(|i| {
            let x = i as f64;
            x * x.cbrt()
        }))
    })
}

/// 2^(q / 4) for any integer q, exactly rounded from the four fourth-root values.
#[inline]
fn pow2_quarter(q: i32) -> f64 {
    const FRAC: [f64; 4] = [
        1.0,
        1.189_207_115_002_721,
        std::f64::consts::SQRT_2,
        1.681_792_830_507_429,
    ];
    let e = q >> 2; // floor division
    let e = e.clamp(-1000, 1000);
    FRAC[(q & 3) as usize] * f64::from_bits(((1023 + e) as u64) << 52)
}

/// Spectral values for one granule and channel, in Huffman order.
fn requantize(
    is: &[i32; 576],
    nonzero: usize,
    g: &GranuleInfo,
    sf: &Scalefactors,
    b: &Bands,
    split: (usize, usize),
    xr: &mut [f64; 576],
) {
    let p43 = pow43();
    let shift = 1 + g.scalefac_scale as u32;
    let base = g.global_gain - 210;
    xr.iter_mut().for_each(|v| *v = 0.0);
    // One band: |q|^(4/3) times the band's gain, with q's sign.
    let band = |is: &[i32], xr: &mut [f64], exp: i32| {
        let gain = pow2_quarter(exp);
        for (x, &q) in xr.iter_mut().zip(is) {
            let a = p43[(q.unsigned_abs() as usize).min(8206)] * gain;
            // `-a` for a negative q, without a branch nobody can predict.
            *x = f64::from_bits(a.to_bits() ^ ((q as u32 >> 31) as u64) << 63);
        }
    };
    let short = g.window_switching && g.block_type == 2;
    let long_end = if !short {
        576
    } else if g.mixed {
        split.1
    } else {
        0
    };
    // Long part.
    let mut i = 0;
    let mut sfb = 0;
    while i < long_end.min(nonzero) && sfb < 22 {
        let end = (b.long[sfb + 1] as usize).min(long_end);
        let mut s = sf.long[sfb] as i32;
        if g.preflag {
            s += PRETAB[sfb] as i32;
        }
        let exp = base - (s << shift);
        let filled = i..end.min(nonzero);
        band(&is[filled.clone()], &mut xr[filled], exp);
        i = end;
        sfb += 1;
    }
    if !short {
        return;
    }
    // Short part, bands from 0 (or 3 in a mixed block), three windows per band.
    let mut i = long_end;
    let first = if g.mixed { 3 } else { 0 };
    for sfb in first..13 {
        let width = (b.short[sfb + 1] - b.short[sfb]) as usize;
        for w in 0..3 {
            if i >= nonzero {
                return;
            }
            let exp = base - 8 * g.subblock_gain[w] - ((sf.short[sfb][w] as i32) << shift);
            let end = (i + width).min(576);
            let filled = i..end.min(nonzero);
            band(&is[filled.clone()], &mut xr[filled], exp);
            i = end;
        }
    }
}

/// Reorders the short part of a granule from Huffman order (band, window, line) into
/// `[sb * 18 + w * 6 + k]` for the short IMDCTs.
fn reorder_short(xr: &mut [f64; 576], b: &Bands, mixed: bool, split_lines: usize) {
    let mut tmp = [0f64; 576];
    let start = if mixed { split_lines } else { 0 };
    let first = if mixed { 3 } else { 0 };
    let mut i = start;
    for sfb in first..13 {
        let lo = b.short[sfb] as usize;
        let width = (b.short[sfb + 1] as usize) - lo;
        for w in 0..3 {
            for k in 0..width {
                let f = lo + k;
                let dst = (f / 6) * 18 + w * 6 + f % 6;
                if let (Some(d), Some(&s)) = (tmp.get_mut(dst), xr.get(i)) {
                    *d = s;
                }
                i += 1;
            }
        }
    }
    xr[start..].copy_from_slice(&tmp[start..]);
}

/// Middle and side back to left and right in the first `lines` lines; the rest are zeros, which
/// stay zeros.
fn mid_side(xr: &mut [[f64; 576]; 2], lines: usize) {
    let inv = Pair::splat(std::f64::consts::FRAC_1_SQRT_2);
    let [left, right] = xr;
    let pairs = left.as_chunks_mut::<2>().0.iter_mut();
    let pairs = pairs.zip(right.as_chunks_mut::<2>().0);
    for (l, r) in pairs.take(lines.div_ceil(2)) {
        let (m, s) = (Pair::read(l), Pair::read(r));
        m.add(s).mul(inv).write(l);
        m.sub(s).mul(inv).write(r);
    }
}

/// Per-line stereo processing of one granule (both channels in Huffman order; `nonzero` is where
/// the zeros at each channel's end begin).
#[allow(clippy::too_many_arguments)]
fn stereo(
    h: &FrameHeader,
    g: &GranuleInfo,
    b: &Bands,
    sf_r: &Scalefactors,
    nonzero: [usize; 2],
    intensity_scale: bool,
    split: (usize, usize),
    xr: &mut [[f64; 576]; 2],
) {
    let ms = h.mode_extension & 2 != 0;
    let intensity = h.mode_extension & 1 != 0;
    if !intensity {
        if ms {
            mid_side(xr, nonzero[0].max(nonzero[1]));
        }
        return;
    }
    let nonzero_r = nonzero[1];
    let mut is_band = [false; 576];
    let mut kl = [0f64; 576];
    let mut kr = [0f64; 576];
    {
        let lsf = h.lsf();
        // Gains for an intensity position, or None when the position is the illegal one.
        // MPEG-2 positions are all used as the formula gives them. The "largest value is
        // illegal" reading was tried and both reference decoders reject it (they use the largest
        // value of 1-, 2- and 4-bit fields as a position); they differ from each other only on
        // position 7 (mpg123 treats it as illegal, as in MPEG-1) and 16..=31 (ffmpeg clamps).
        let gains = |pos: u8| -> Option<(f64, f64)> {
            if lsf {
                let io: f64 = if intensity_scale {
                    std::f64::consts::FRAC_1_SQRT_2
                } else {
                    0.840_896_415_253_714_5
                };
                Some(if pos == 0 {
                    (1.0, 1.0)
                } else if pos % 2 == 1 {
                    (io.powi(((pos as i32) + 1) / 2), 1.0)
                } else {
                    (1.0, io.powi(pos as i32 / 2))
                })
            } else {
                if pos >= 7 {
                    return None;
                }
                let a = pos as f64 * std::f64::consts::PI / 12.0;
                let (s, c) = (a.sin(), a.cos());
                Some((s / (s + c), c / (s + c)))
            }
        };
        let short = g.window_switching && g.block_type == 2;
        let long_end = if !short {
            576
        } else if g.mixed {
            split.1
        } else {
            0
        };
        // Short part: per window, intensity starts above the window's last nonzero band.
        let mut short_has_data = false;
        if short {
            let first = if g.mixed { 3 } else { 0 };
            // Huffman-order start of each (band, window).
            let mut start = [[0usize; 3]; 13];
            let mut i = long_end;
            for sfb in first..13 {
                let width = (b.short[sfb + 1] - b.short[sfb]) as usize;
                for s in start[sfb].iter_mut() {
                    *s = i;
                    i += width;
                }
            }
            for w in 0..3 {
                let mut last_nz: Option<usize> = None;
                for sfb in first..13 {
                    let width = (b.short[sfb + 1] - b.short[sfb]) as usize;
                    let s = start[sfb][w];
                    if (s..s + width).any(|k| k < nonzero_r && xr[1][k] != 0.0) {
                        last_nz = Some(sfb);
                    }
                }
                if last_nz.is_some() {
                    short_has_data = true;
                }
                let from = last_nz.map_or(first, |s| s + 1);
                for sfb in from..13 {
                    // The last band has no scalefactor and takes the one below.
                    let src = sfb.min(11);
                    if let Some((l, r)) = gains(sf_r.short[src][w]) {
                        let width = (b.short[sfb + 1] - b.short[sfb]) as usize;
                        let s = start[sfb][w];
                        for k in s..(s + width).min(576) {
                            is_band[k] = true;
                            kl[k] = l;
                            kr[k] = r;
                        }
                    }
                }
            }
        }
        // Long part (all of a long block, or the low bands of a mixed block when the short
        // part of the right channel carries nothing).
        if long_end > 0 && !short_has_data {
            let mut last = None;
            for k in (0..long_end.min(nonzero_r)).rev() {
                if xr[1][k] != 0.0 {
                    last = Some(k);
                    break;
                }
            }
            let nbands = if long_end == 576 { 22 } else { split.0 };
            let from = match last {
                None => 0,
                Some(k) => (0..nbands)
                    .find(|&s| (b.long[s + 1] as usize) > k)
                    .map_or(nbands, |s| s + 1),
            };
            for sfb in from..nbands {
                let src = sfb.min(20);
                if let Some((l, r)) = gains(sf_r.long[src]) {
                    let lo = b.long[sfb] as usize;
                    let hi = (b.long[sfb + 1] as usize).min(long_end);
                    for k in lo..hi {
                        is_band[k] = true;
                        kl[k] = l;
                        kr[k] = r;
                    }
                }
            }
        }
    }
    let inv = std::f64::consts::FRAC_1_SQRT_2;
    for k in 0..576 {
        let l = xr[0][k];
        if is_band[k] {
            xr[0][k] = l * kl[k];
            xr[1][k] = l * kr[k];
        } else if ms {
            let r = xr[1][k];
            xr[0][k] = (l + r) * inv;
            xr[1][k] = (l - r) * inv;
        }
    }
}

/// Why a frame produced silence instead of audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Damage {
    /// Shorter than its header and side information.
    Truncated,
    /// The CRC did not match.
    Crc,
    /// The side information is invalid.
    SideInfo,
    /// A granule's lengths or Huffman data do not fit.
    Granule,
}

/// What decoding one frame did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Ok,
    /// The bit reservoir does not reach back far enough: normal for the first frames after a
    /// seek or a cut, so it is not counted as damage.
    NoReservoir,
    Damaged(Damage),
}

/// Layer III decoder state for one stream.
pub(crate) struct Layer3 {
    reservoir: Vec<u8>,
    main: Vec<u8>,
    overlap: Box<[[f64; 576]; 2]>,
    synth: [Synth; 2],
    prev_sf: [Scalefactors; 2],
    xr: Box<[[f64; 576]; 2]>,
    is: Box<[[i32; 576]; 2]>,
}

impl Default for Layer3 {
    fn default() -> Self {
        Layer3 {
            reservoir: Vec::with_capacity(MAX_RESERVOIR + 4096),
            main: Vec::with_capacity(MAX_RESERVOIR + 4096),
            overlap: Box::new([[0.0; 576]; 2]),
            synth: [Synth::default(), Synth::default()],
            prev_sf: [Scalefactors::default(); 2],
            xr: Box::new([[0.0; 576]; 2]),
            is: Box::new([[0; 576]; 2]),
        }
    }
}

impl Layer3 {
    /// Forgets everything (before decoding from a new position).
    pub(crate) fn reset(&mut self) {
        self.reservoir.clear();
        for o in self.overlap.iter_mut() {
            o.iter_mut().for_each(|v| *v = 0.0);
        }
        for s in self.synth.iter_mut() {
            s.reset();
        }
    }

    /// Bytes of earlier main data available to the next frame.
    pub(crate) fn reservoir_len(&self) -> usize {
        self.reservoir.len()
    }

    /// Decodes one whole frame (header included) into `pcm`, interleaved by the frame's channel
    /// count, `samples_per_frame * channels` values.
    pub(crate) fn decode(&mut self, h: &FrameHeader, frame: &[u8], pcm: &mut Vec<f32>) -> Outcome {
        let nch = h.channels();
        let spf = h.samples_per_frame();
        pcm.clear();
        pcm.resize(spf * nch, 0.0);
        let side_start = h.data_start();
        let side_len = h.side_info_len();
        let main_start = side_start + side_len;
        let Some(side) = frame.get(side_start..main_start) else {
            self.flush_silence(h, pcm);
            return Outcome::Damaged(Damage::Truncated);
        };
        let this_main = frame.get(main_start..).unwrap_or(&[]);
        let mut outcome = Outcome::Ok;
        if h.protected {
            let stored = u16::from_be_bytes([frame[4], frame[5]]);
            if frame_crc(&h.raw, side, side_len * 8) != stored {
                outcome = Outcome::Damaged(Damage::Crc);
            }
        }
        let si = if outcome == Outcome::Ok {
            parse_side_info(h, side)
        } else {
            None
        };
        if si.is_none() && outcome == Outcome::Ok {
            outcome = Outcome::Damaged(Damage::SideInfo);
        }
        if let Some(si) = si {
            if si.main_data_begin > self.reservoir.len() {
                outcome = Outcome::NoReservoir;
            } else {
                self.main.clear();
                let r = self.reservoir.len();
                self.main
                    .extend_from_slice(&self.reservoir[r - si.main_data_begin..]);
                self.main.extend_from_slice(this_main);
                if !self.decode_granules(h, &si, pcm) {
                    outcome = Outcome::Damaged(Damage::Granule);
                }
            }
        }
        // A granule error has already decoded that granule as zeros; anything else gives no
        // usable spectrum at all.
        if outcome != Outcome::Ok && !matches!(outcome, Outcome::Damaged(Damage::Granule)) {
            self.flush_silence(h, pcm);
        }
        // This frame's main data serves later frames whatever happened to this one.
        self.reservoir.extend_from_slice(this_main);
        if self.reservoir.len() > MAX_RESERVOIR {
            let cut = self.reservoir.len() - MAX_RESERVOIR;
            self.reservoir.drain(..cut);
        }
        outcome
    }

    /// Output for a frame whose spectrum is unknown: the filterbanks run on zeros, so what
    /// comes out is the decaying tail of the last good audio, never noise.
    fn flush_silence(&mut self, h: &FrameHeader, pcm: &mut [f32]) {
        let nch = h.channels();
        let ngr = if h.lsf() { 1 } else { 2 };
        for gr in 0..ngr {
            for ch in 0..nch {
                let xr = &mut self.xr[ch];
                xr.iter_mut().for_each(|v| *v = 0.0);
                imdct::hybrid(xr, &mut self.overlap[ch], 0, 32, 0);
            }
            self.synthesize(nch, gr, pcm);
        }
    }

    /// Runs synthesis on `self.xr` (hybrid output) for granule `gr`.
    fn synthesize(&mut self, nch: usize, gr: usize, pcm: &mut [f32]) {
        let mut out = [[[0f32; 32]; 18]; 2];
        for ch in 0..nch {
            self.synth[ch].run_granule(&self.xr[ch], &mut out[ch]);
        }
        let base = gr * 576 * nch;
        let Some(pcm) = pcm.get_mut(base..base + 576 * nch) else {
            return;
        };
        if nch == 2 {
            let [l, r] = &out;
            let l = l.as_flattened().as_chunks().0;
            let r = r.as_flattened().as_chunks().0;
            for ((pcm, l), r) in pcm.as_chunks_mut().0.iter_mut().zip(l).zip(r) {
                interleave(l, r, pcm);
            }
        } else {
            pcm.copy_from_slice(out[0].as_flattened());
        }
    }

    /// Decodes the granules from `self.main`. Returns false when any granule was unusable (it
    /// is then decoded as zeros).
    fn decode_granules(&mut self, h: &FrameHeader, si: &SideInfo, pcm: &mut [f32]) -> bool {
        let nch = h.channels();
        let lsf = h.lsf();
        let ngr = if lsf { 1 } else { 2 };
        let b = bands(h);
        let split = mixed_split(h, b);
        let total_bits = self.main.len() * 8;
        let mut pos = 0usize;
        let mut all_ok = true;
        let intensity_frame = h.mode == Mode::JointStereo && h.mode_extension & 1 != 0;
        for gr in 0..ngr {
            let mut sfs = [Scalefactors::default(); 2];
            let mut nonzero = [0usize; 2];
            let mut intensity_scale = false;
            let mut ginfo = si.gr[gr];
            for ch in 0..nch {
                let g = &mut ginfo[ch];
                let start = pos;
                let end = start + g.part2_3_length;
                pos = end;
                let ok = end <= total_bits && g.big_values <= 288;
                let mut good = false;
                if ok {
                    let mut br = BitReader::at(&self.main, start);
                    if lsf {
                        let isc = read_scalefactors_lsf(
                            &mut br,
                            g,
                            intensity_frame && ch == 1,
                            &mut sfs[ch],
                        );
                        if ch == 1 {
                            intensity_scale = isc;
                        }
                    } else {
                        let prev = self.prev_sf[ch];
                        read_scalefactors_mpeg1(&mut br, g, &si.scfsi[ch], gr, &prev, &mut sfs[ch]);
                    }
                    if br.pos() <= end {
                        let regs = regions(g, b);
                        if let Ok(n) = decode_spectrum(
                            &mut br,
                            end,
                            g.table_select,
                            regs,
                            g.count1_table_b,
                            &mut self.is[ch],
                        ) {
                            nonzero[ch] = n;
                            good = true;
                        }
                    }
                }
                if !good {
                    all_ok = false;
                    self.is[ch].iter_mut().for_each(|v| *v = 0);
                    nonzero[ch] = 0;
                }
                self.prev_sf[ch] = sfs[ch];
                requantize(
                    &self.is[ch],
                    nonzero[ch],
                    g,
                    &sfs[ch],
                    b,
                    split,
                    &mut self.xr[ch],
                );
            }
            if nch == 2 && h.mode == Mode::JointStereo && h.mode_extension != 0 {
                stereo(
                    h,
                    &ginfo[1],
                    b,
                    &sfs[1],
                    nonzero,
                    intensity_scale,
                    split,
                    &mut self.xr,
                );
                // Stereo processing can make either channel nonzero up to the larger extent.
                let m = if h.mode_extension & 1 != 0 {
                    576
                } else {
                    nonzero[0].max(nonzero[1])
                };
                nonzero = [m, m];
            }
            for ch in 0..nch {
                let g = &ginfo[ch];
                let short = g.window_switching && g.block_type == 2;
                let xr = &mut self.xr[ch];
                let long_sbs = if short {
                    if g.mixed {
                        split.1 / 18
                    } else {
                        0
                    }
                } else {
                    32
                };
                if short {
                    reorder_short(xr, b, g.mixed, split.1);
                }
                let used = if short { 576 } else { nonzero[ch] };
                imdct::antialias(xr, long_sbs, used);
                // Alias reduction reaches 8 lines into the next subband.
                let active = (used.div_ceil(18) + 1).min(32);
                let bt = if g.window_switching { g.block_type } else { 0 };
                imdct::hybrid(xr, &mut self.overlap[ch], bt, long_sbs, active);
            }
            self.synthesize(nch, gr, pcm);
        }
        all_ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quarter_powers_are_exact_enough() {
        for q in -400..200 {
            let want = 2f64.powf(q as f64 / 4.0);
            assert!((pow2_quarter(q) / want - 1.0).abs() < 1e-15, "q {q}");
        }
        assert_eq!(pow2_quarter(0), 1.0);
        assert_eq!(pow2_quarter(-8), 0.25);
    }

    #[test]
    fn pow43_table() {
        let t = pow43();
        assert_eq!(t[0], 0.0);
        assert_eq!(t[1], 1.0);
        assert!((t[8] - 16.0).abs() < 1e-12);
        assert!((t[8206] - 8206f64.powf(4.0 / 3.0)).abs() / t[8206] < 1e-15);
    }

    #[test]
    fn region_boundaries() {
        let h = FrameHeader::parse(&[0xFF, 0xFB, 0x90, 0x64]).unwrap();
        let b = bands(&h);
        let mut g = GranuleInfo {
            big_values: 288,
            region0_count: 7,
            region1_count: 7,
            ..Default::default()
        };
        assert_eq!(regions(&g, b), [36, 162, 576]);
        g.big_values = 10;
        assert_eq!(regions(&g, b), [20, 20, 20]);
        g.big_values = 288;
        g.window_switching = true;
        g.block_type = 2;
        assert_eq!(regions(&g, b), [36, 576, 576]);
        g.region0_count = 15;
        g.region1_count = 7;
        g.window_switching = false;
        // Indices past the table clamp to the last edge.
        assert_eq!(regions(&g, b), [162, 576, 576]);
    }

    #[test]
    fn lsf_scalefactor_partitions() {
        // scalefac_compress 0 is partition 0 with all lengths zero; a 4-bit long band read
        // takes nothing.
        let data = [0u8; 16];
        let mut br = BitReader::new(&data);
        let mut g = GranuleInfo::default();
        let mut sf = Scalefactors::default();
        read_scalefactors_lsf(&mut br, &mut g, false, &mut sf);
        assert_eq!(br.pos(), 0);
        // 500 + 3*2 + 1: slen (2, 1), preflag set, 11 + 10 bands.
        g.scalefac_compress = 507;
        let data = [0xFFu8; 16];
        let mut br = BitReader::new(&data);
        read_scalefactors_lsf(&mut br, &mut g, false, &mut sf);
        assert!(g.preflag);
        assert_eq!(br.pos(), 11 * 2 + 10);
        assert_eq!(sf.long[0], 3);
        assert_eq!(sf.long[11], 1);
        assert_eq!(sf.long[20], 1);
    }
}
