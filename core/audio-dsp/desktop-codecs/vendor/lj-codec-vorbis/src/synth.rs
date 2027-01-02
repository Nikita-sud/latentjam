// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Audio packet decode and synthesis (spec 4.3): mode and window, floors, residues, inverse
//! coupling, floor times residue, inverse MDCT, window and overlap-add.
//!
//! Everything is `f32`, like the reference decoder; only the setup-time tables (window, MDCT
//! twiddles, floor 0 curve) are computed in `f64` and rounded once.

use crate::bits::BitReader;
use crate::floor::FloorState;
use crate::header::{Ident, Setup};
use crate::mdct::Imdct;
use crate::residue::ResidueScratch;

/// What one packet turned out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Audio; this many finished frames are in [`BlockDecoder::pcm`] (0 for the first packet
    /// after a reset, which only primes the overlap).
    Audio(usize),
    /// A header packet where audio was expected: ignored (spec 4.3).
    NotAudio,
    /// Undecodable before the window was known (end of packet or a bad mode number): dropped
    /// as if it was never there (spec 4.3.1).
    Discarded,
}

/// Block size of an audio packet, from its first bits only; `None` for packets that decode
/// would ignore or discard.
pub(crate) fn packet_blocksize(setup: &Setup, id: &Ident, data: &[u8]) -> Option<usize> {
    let mut br = BitReader::new(data);
    if br.read(1).ok()? != 0 {
        return None;
    }
    let mode = setup.modes.get(br.read(setup.mode_bits).ok()? as usize)?;
    if mode.long {
        // The window flags must be readable too, or decode discards the packet.
        br.read(2).ok()?;
    }
    Some(id.blocksize[mode.long as usize])
}

/// The rising half of the Vorbis window for a block of `n` (spec 4.3.1), `n / 2` values.
pub(crate) fn slope(n: usize) -> Vec<f32> {
    let half = n / 2;
    let pi = std::f64::consts::PI;
    (0..half)
        .map(|i| {
            let s = ((i as f64 + 0.5) / half as f64 * pi / 2.0).sin();
            (pi / 2.0 * s * s).sin() as f32
        })
        .collect()
}

/// Decoding state of one logical stream: per-channel buffers and the overlap carried from the
/// previous packet.
pub(crate) struct BlockDecoder {
    channels: usize,
    bs: [usize; 2],
    imdct: [Imdct; 2],
    slopes: [Vec<f32>; 2],
    floors: Vec<FloorState>,
    used: Vec<bool>,
    no_residue: Vec<bool>,
    spectra: Vec<Vec<f32>>,
    time: Vec<f32>,
    /// Windowed right half of the previous block, per channel.
    overlap: Vec<Vec<f32>>,
    prev_n: usize,
    have_prev: bool,
    scratch: ResidueScratch,
    /// Finished samples of the last packet, per channel, `pcm_len` long.
    pub(crate) pcm: Vec<Vec<f32>>,
    pub(crate) pcm_len: usize,
}

impl BlockDecoder {
    pub(crate) fn new(id: &Ident) -> BlockDecoder {
        let ch = id.channels as usize;
        let [b0, b1] = id.blocksize;
        BlockDecoder {
            channels: ch,
            bs: id.blocksize,
            imdct: [Imdct::new(b0), Imdct::new(b1)],
            slopes: [slope(b0), slope(b1)],
            floors: (0..ch).map(|_| FloorState::default()).collect(),
            used: vec![false; ch],
            no_residue: vec![false; ch],
            spectra: vec![vec![0.0; b1 / 2]; ch],
            time: vec![0.0; b1],
            overlap: vec![vec![0.0; b1 / 2]; ch],
            prev_n: 0,
            have_prev: false,
            scratch: ResidueScratch::default(),
            pcm: vec![vec![0.0; b1 / 2]; ch],
            pcm_len: 0,
        }
    }

    /// Forgets the overlap: the next audio packet only primes (after a gap or a seek).
    pub(crate) fn reset(&mut self) {
        self.have_prev = false;
        self.pcm_len = 0;
    }

    /// Takes a packet of block size `n` as decoded, for one whose sound and overlap nobody will
    /// use: what the next packet gives is then only right in its length.
    pub(crate) fn skip(&mut self, n: usize) -> usize {
        self.pcm_len = 0;
        let frames = if self.have_prev {
            self.prev_n / 4 + n / 4
        } else {
            0
        };
        self.prev_n = n;
        self.have_prev = true;
        frames
    }

    pub(crate) fn decode(&mut self, setup: &Setup, data: &[u8]) -> Outcome {
        self.pcm_len = 0;
        let mut br = BitReader::new(data);
        match br.read(1) {
            Ok(0) => {}
            Ok(_) => return Outcome::NotAudio,
            Err(_) => return Outcome::Discarded,
        }
        let Some(&mode) = br
            .read(setup.mode_bits)
            .ok()
            .and_then(|m| setup.modes.get(m as usize))
        else {
            return Outcome::Discarded;
        };
        let long = mode.long;
        let n = self.bs[long as usize];
        let (prev_flag, next_flag) = if long {
            match (br.read_bool(), br.read_bool()) {
                (Ok(p), Ok(q)) => (p, q),
                _ => return Outcome::Discarded,
            }
        } else {
            (false, false)
        };
        let Some(map) = setup.mappings.get(mode.mapping as usize) else {
            return Outcome::Discarded;
        };
        let half = n / 2;

        // Floors, in channel order. An end of packet here silences the whole packet (4.3.2).
        let mut floor_eop = false;
        for ch in 0..self.channels {
            let sub = map.mux.get(ch).copied().unwrap_or(0) as usize;
            let fl = map
                .submap_floor
                .get(sub)
                .and_then(|&f| setup.floors.get(f as usize));
            self.used[ch] = match fl {
                Some(f) => f.decode(&mut br, &setup.books, &mut self.floors[ch]),
                None => false,
            };
            if br.eop() {
                floor_eop = true;
                break;
            }
        }
        if floor_eop {
            self.used.fill(false);
        }
        for ch in 0..self.channels {
            self.no_residue[ch] = !self.used[ch];
            // The residues write whole spectra; with no floor they are not decoded, but then
            // no spectrum is used.
            let sub = map.mux.get(ch).copied().unwrap_or(0) as usize;
            let residue = map.submap_residue.get(sub);
            if residue.is_none_or(|&r| setup.residues.get(r as usize).is_none()) {
                self.spectra[ch][..half].fill(0.0);
            }
        }
        // A coupled pair is decoded if either side is (4.3.3).
        for &(m, a) in &map.coupling {
            let (m, a) = (m as usize, a as usize);
            if !self.no_residue[m] || !self.no_residue[a] {
                self.no_residue[m] = false;
                self.no_residue[a] = false;
            }
        }

        // Residues, by submap (4.3.4).
        if !floor_eop {
            let mut skip = Vec::with_capacity(self.channels);
            for (s, &r) in map.submap_residue.iter().enumerate() {
                let Some(res) = setup.residues.get(r as usize) else {
                    continue;
                };
                skip.clear();
                let mut vecs: Vec<&mut [f32]> = Vec::with_capacity(self.channels);
                for (ch, v) in self.spectra.iter_mut().enumerate() {
                    if map.mux.get(ch).copied().unwrap_or(0) as usize == s {
                        vecs.push(&mut v[..half]);
                        skip.push(self.no_residue[ch]);
                    }
                }
                if vecs.is_empty() {
                    continue;
                }
                res.decode(
                    &mut br,
                    &setup.books,
                    &mut vecs,
                    &skip,
                    half,
                    &mut self.scratch,
                );
            }
        }

        // Inverse coupling, last step first (4.3.5).
        for &(m, a) in map.coupling.iter().rev() {
            let (m, a) = (m as usize, a as usize);
            let (mv, av) = if m < a {
                let (lo, hi) = self.spectra.split_at_mut(a);
                (&mut lo[m], &mut hi[0])
            } else {
                let (lo, hi) = self.spectra.split_at_mut(m);
                (&mut hi[0], &mut lo[a])
            };
            uncouple(&mut mv[..half], &mut av[..half]);
        }

        // Floor times residue; an unused floor means silence even if coupling decoded a
        // residue for the channel (4.3.6).
        for ch in 0..self.channels {
            let spec = &mut self.spectra[ch][..half];
            if !self.used[ch] {
                spec.fill(0.0);
                continue;
            }
            let sub = map.mux.get(ch).copied().unwrap_or(0) as usize;
            if let Some(f) = map
                .submap_floor
                .get(sub)
                .and_then(|&f| setup.floors.get(f as usize))
            {
                f.apply(&self.floors[ch], long, spec);
            }
            // Damaged data can give huge or non-finite values; past this bound the inverse
            // MDCT could overflow, so they become silence. Real spectra stay far below it.
            keep_in_bounds(spec);
        }

        Outcome::Audio(self.synthesize(long, prev_flag, next_flag))
    }

    /// Inverse MDCT of `spectra`, window, overlap-add with the previous block into `pcm`, and
    /// keep this block's right half. Returns the number of finished frames.
    fn synthesize(&mut self, long: bool, prev_flag: bool, next_flag: bool) -> usize {
        let n = self.bs[long as usize];
        let half = n / 2;
        // Window shape (4.3.1): long blocks next to short ones use the short slope.
        let b0 = self.bs[0];
        let (lws, lwe, lslope) = if long && !prev_flag {
            (n / 4 - b0 / 4, n / 4 + b0 / 4, 0)
        } else {
            (0, half, long as usize)
        };
        let (rws, rwe, rslope) = if long && !next_flag {
            (n * 3 / 4 - b0 / 4, n * 3 / 4 + b0 / 4, 0)
        } else {
            (half, n, long as usize)
        };

        let out_len = if self.have_prev {
            self.prev_n / 4 + n / 4
        } else {
            0
        };
        let imdct = &mut self.imdct[long as usize];
        for ch in 0..self.channels {
            let t = &mut self.time[..n];
            imdct.inverse(&self.spectra[ch][..half], t);
            // Window the left half in place.
            t[..lws].fill(0.0);
            scale(&mut t[lws..lwe], &self.slopes[lslope]);
            // Overlap-add: output j is the previous block's sample prev_n/2 + j plus this
            // block's sample j + n/4 - prev_n/4 (spec 4.3.8).
            if self.have_prev {
                let ov = &self.overlap[ch][..];
                let pcm = &mut self.pcm[ch][..out_len];
                let (now, before) = (n / 4, self.prev_n / 4);
                if now >= before {
                    // The previous block ends first.
                    let (both, rest) = pcm.split_at_mut(2 * before);
                    let (t, t_rest) = t[now - before..half].split_at(2 * before);
                    add(both, ov, t);
                    for (out, &b) in rest.iter_mut().zip(t_rest) {
                        *out = 0.0 + b;
                    }
                } else {
                    // This block starts later.
                    let (first, both) = pcm.split_at_mut(before - now);
                    let (ov, ov_rest) = ov.split_at(before - now);
                    for (out, &a) in first.iter_mut().zip(ov) {
                        *out = a + 0.0;
                    }
                    add(both, ov_rest, &t[..half]);
                }
            }
            // Window the right half into the overlap for the next packet.
            let ov = &mut self.overlap[ch][..half];
            let t = &t[half..n];
            let (from, to) = (rws - half, rwe - half);
            ov[..from].copy_from_slice(&t[..from]);
            let fall = &self.slopes[rslope];
            scale_backwards(&mut ov[from..to], &t[from..to], fall);
            for (o, &t) in ov[to..].iter_mut().zip(&t[to..]) {
                *o = t * 0.0;
            }
        }
        self.prev_n = n;
        self.have_prev = true;
        self.pcm_len = out_len;
        out_len
    }
}

lj_codecs::widest! {
    /// Magnitude and angle back to two channels (4.3.5).
    #[inline(never)]
    fn uncouple(magnitude: &mut [f32], angle: &mut [f32]) = uncouple_any
}

#[inline(always)]
fn uncouple_any(magnitude: &mut [f32], angle: &mut [f32]) {
    for (m, a) in magnitude.iter_mut().zip(angle) {
        let (x, y) = (*m, *a);
        let (sum, difference) = (x + y, x - y);
        let (low, high) = if x > 0.0 {
            (difference, sum)
        } else {
            (sum, difference)
        };
        *a = if y > 0.0 { low } else { x };
        *m = if y > 0.0 { x } else { high };
    }
}

lj_codecs::widest! {
    #[inline(never)]
    fn keep_in_bounds(values: &mut [f32]) = keep_in_bounds_any
}

#[inline(always)]
fn keep_in_bounds_any(values: &mut [f32]) {
    for v in values {
        // False for a NaN, too.
        *v = if v.abs() <= 1e30 { *v } else { 0.0 };
    }
}

lj_codecs::widest! {
    /// `out` = `a` + `b`, as long as `out`.
    #[inline(never)]
    fn add(out: &mut [f32], a: &[f32], b: &[f32]) = add_any
}

#[inline(always)]
fn add_any(out: &mut [f32], a: &[f32], b: &[f32]) {
    for ((out, &a), &b) in out.iter_mut().zip(a).zip(b) {
        *out = a + b;
    }
}

lj_codecs::widest! {
    #[inline(never)]
    fn scale(values: &mut [f32], by: &[f32]) = scale_any
}

#[inline(always)]
fn scale_any(values: &mut [f32], by: &[f32]) {
    for (v, by) in values.iter_mut().zip(by) {
        *v *= by;
    }
}

lj_codecs::widest! {
    /// `out` = `a` times `b` from its end.
    #[inline(never)]
    fn scale_backwards(out: &mut [f32], a: &[f32], b: &[f32]) = scale_backwards_any
}

#[inline(always)]
fn scale_backwards_any(out: &mut [f32], a: &[f32], b: &[f32]) {
    for ((out, &a), &b) in out.iter_mut().zip(a).zip(b.iter().rev()) {
        *out = a * b;
    }
}

lj_codecs::widest! {
    /// Pairs of the values of `a` and `b`.
    #[inline(never)]
    pub(crate) fn pair_up(out: &mut [f32], a: &[f32], b: &[f32]) = pair_up_any
}

#[inline(always)]
fn pair_up_any(out: &mut [f32], a: &[f32], b: &[f32]) {
    for ((pair, &a), &b) in out.as_chunks_mut::<2>().0.iter_mut().zip(a).zip(b) {
        *pair = [a, b];
    }
}

lj_codecs::widest! {
    /// The values of `a` and `b` from pairs of them.
    #[inline(never)]
    pub(crate) fn part_pairs(a: &mut [f32], b: &mut [f32], pairs: &[f32]) = part_pairs_any
}

#[inline(always)]
fn part_pairs_any(a: &mut [f32], b: &mut [f32], pairs: &[f32]) {
    for ((pair, a), b) in pairs.as_chunks::<2>().0.iter().zip(a).zip(b) {
        [*a, *b] = *pair;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The full window of a block, written straight from the spec's formulas (4.3.1).
    fn window(n: usize, b0: usize, long: bool, prev: bool, next: bool) -> Vec<f64> {
        let pi = std::f64::consts::PI;
        let (ls, le, ln) = if long && !prev {
            (n / 4 - b0 / 4, n / 4 + b0 / 4, b0 / 2)
        } else {
            (0, n / 2, n / 2)
        };
        let (rs, re, rn) = if long && !next {
            (n * 3 / 4 - b0 / 4, n * 3 / 4 + b0 / 4, b0 / 2)
        } else {
            (n / 2, n, n / 2)
        };
        (0..n)
            .map(|i| {
                if i < ls {
                    0.0
                } else if i < le {
                    let s = ((i - ls) as f64 + 0.5) / ln as f64 * pi / 2.0;
                    (pi / 2.0 * s.sin().powi(2)).sin()
                } else if i < rs {
                    1.0
                } else if i < re {
                    let s = ((i - rs) as f64 + 0.5) / rn as f64 * pi / 2.0 + pi / 2.0;
                    (pi / 2.0 * s.sin().powi(2)).sin()
                } else {
                    0.0
                }
            })
            .collect()
    }

    /// Forward MDCT by its definition, scaled by 4/N so that our inverse (no scale) plus
    /// windowed overlap-add gives the signal back.
    fn forward(z: &[f64]) -> Vec<f64> {
        let n = z.len();
        let m = n / 2;
        let pi = std::f64::consts::PI;
        (0..m)
            .map(|k| {
                4.0 / n as f64
                    * (0..n)
                        .map(|i| {
                            z[i] * (pi / m as f64
                                * (i as f64 + 0.5 + m as f64 / 2.0)
                                * (k as f64 + 0.5))
                                .cos()
                        })
                        .sum::<f64>()
            })
            .collect()
    }

    /// The kernels at the width the processor has and at the plain one.
    #[test]
    fn both_widths_give_the_same_bits() {
        let mut seed = 3u64;
        let mut values = |n: usize| -> Vec<f32> {
            let mut next = || {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                (seed >> 32) as u32
            };
            (0..n)
                .map(|_| match next() % 9 {
                    0 => [0.0, -0.0, f32::INFINITY, -1e30, 1.1e30][next() as usize % 5],
                    _ => (next() as i32 as f32) * 2f32.powi((next() % 60) as i32 - 60),
                })
                .collect()
        };
        let bits = |v: &[f32]| v.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        for n in (0..70).chain([128, 1000]) {
            let (x, y) = (values(n), values(n));
            let two = |f: fn(&mut [f32], &mut [f32])| {
                let (mut a, mut b) = (x.clone(), y.clone());
                f(&mut a, &mut b);
                [bits(&a), bits(&b)]
            };
            assert_eq!(two(uncouple), two(uncouple_any), "{n}");
            assert_eq!(
                two(|a, _| keep_in_bounds(a)),
                two(|a, _| keep_in_bounds_any(a))
            );
            assert_eq!(two(|a, b| scale(a, b)), two(|a, b| scale_any(a, b)));
            let three = |f: fn(&mut [f32], &[f32], &[f32])| {
                let mut out = vec![0.0; 2 * n];
                f(&mut out[..n], &x, &y);
                bits(&out)
            };
            assert_eq!(three(add), three(add_any), "{n}");
            assert_eq!(three(scale_backwards), three(scale_backwards_any), "{n}");
            let pairs = |up: fn(&mut [f32], &[f32], &[f32])| {
                let mut out = vec![0.0; 2 * n];
                up(&mut out, &x, &y);
                out
            };
            let paired = pairs(pair_up);
            assert_eq!(bits(&paired), bits(&pairs(pair_up_any)), "{n}");
            let (mut a, mut b) = (vec![0.0; n], vec![0.0; n]);
            part_pairs(&mut a, &mut b, &paired);
            assert_eq!([bits(&a), bits(&b)], [bits(&x), bits(&y)], "{n}");
        }
    }

    /// Perfect reconstruction across every pair of block sizes, so every window shape and
    /// overlap-add range is exercised.
    #[test]
    fn overlap_add_reconstructs_all_transitions() {
        let id = Ident {
            channels: 1,
            sample_rate: 8000,
            bitrate_maximum: 0,
            bitrate_nominal: 0,
            bitrate_minimum: 0,
            blocksize: [64, 512],
        };
        let b = id.blocksize;
        // long-long, long-short, short-short, short-long, and repeats.
        let seq = [
            true, true, false, false, true, false, true, true, false, true, true,
        ];
        let mut centers = vec![b[seq[0] as usize] / 2];
        for k in 1..seq.len() {
            let c = centers[k - 1] + b[seq[k - 1] as usize] / 4 + b[seq[k] as usize] / 4;
            centers.push(c);
        }
        let len = centers.last().unwrap() + b[1];
        let x: Vec<f64> = (0..len)
            .map(|i| (i as f64 * 0.37).sin() * 0.6 + ((i * 7919) % 101) as f64 / 300.0)
            .collect();
        let mut dec = BlockDecoder::new(&id);
        let mut got = Vec::new();
        for (k, &long) in seq.iter().enumerate() {
            let n = b[long as usize];
            let prev = k > 0 && seq[k - 1];
            let next = k + 1 < seq.len() && seq[k + 1];
            let w = window(n, b[0], long, prev, next);
            let start = centers[k] - n / 2;
            let z: Vec<f64> = (0..n).map(|i| w[i] * x[start + i]).collect();
            let spec = forward(&z);
            for (d, s) in dec.spectra[0].iter_mut().zip(&spec) {
                *d = *s as f32;
            }
            let frames = dec.synthesize(long, prev, next);
            if k == 0 {
                assert_eq!(frames, 0);
                continue;
            }
            assert_eq!(frames, centers[k] - centers[k - 1], "block {k}");
            got.extend_from_slice(&dec.pcm[0][..frames]);
        }
        let want = &x[centers[0]..*centers.last().unwrap()];
        assert_eq!(got.len(), want.len());
        let worst = got
            .iter()
            .zip(want)
            .map(|(&a, &b)| (a as f64 - b).abs())
            .fold(0.0, f64::max);
        assert!(worst < 1e-5, "worst {worst}");
    }

    #[test]
    fn slope_is_power_complementary() {
        for n in [64usize, 256, 2048, 8192] {
            let s = slope(n);
            let h = s.len();
            for i in 0..h {
                let a = s[i] as f64;
                let b = s[h - 1 - i] as f64;
                assert!((a * a + b * b - 1.0).abs() < 1e-6, "n {n} i {i}");
            }
        }
    }

    /// `uncouple` against the four cases as the spec lists them.
    #[test]
    fn uncoupling_keeps_the_bits_of_the_specs_cases() {
        let some = [
            0.0f32, -0.0, 1.0, -1.0, 0.3, -0.7, 1e-40, -1e-40, 3e29, -3e29, 1.5e-7,
        ];
        let (mut m, mut a): (Vec<f32>, Vec<f32>) = some
            .iter()
            .flat_map(|&x| some.iter().map(move |&y| (x, y)))
            .unzip();
        let want: Vec<(f32, f32)> = m
            .iter()
            .zip(&a)
            .map(|(&x, &y)| match (x > 0.0, y > 0.0) {
                (true, true) => (x, x - y),
                (true, false) => (x + y, x),
                (false, true) => (x, x + y),
                (false, false) => (x - y, x),
            })
            .collect();
        uncouple(&mut m, &mut a);
        for ((m, a), w) in m.iter().zip(&a).zip(&want) {
            assert_eq!((m.to_bits(), a.to_bits()), (w.0.to_bits(), w.1.to_bits()));
        }
    }
}
