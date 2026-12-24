// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A small test-only encoder: it writes Vorbis streams that use what modern encoders never
//! write (floor 0, residue type 0) besides residue types 1 and 2 and channel coupling, and
//! computes the audio they must decode to with its own slow code: the floor 0 formula, the
//! residue layout of each format, inverse coupling, an O(N^2) inverse MDCT and the windows,
//! all in f64. Both sides follow our own reading of the spec, so this verifies the decoder
//! against that reading, not against another implementation.

use std::f64::consts::PI;

use crate::bits::tests::BitWriter;
use crate::codebook::tests::{write_book, write_code};

pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

#[derive(Clone, Copy)]
pub struct Config {
    pub channels: usize,
    pub rate: u32,
    /// Block size exponents.
    pub exps: [u32; 2],
    pub residue_type: u16,
    pub couple: bool,
}

impl Config {
    pub fn bs(&self) -> [usize; 2] {
        [1 << self.exps[0], 1 << self.exps[1]]
    }
}

// Floor 0 settings.
const ORDER: usize = 4;
const F0_RATE: u32 = 8000;
const BARK_SIZE: u32 = 64;
const AMP_BITS: u32 = 6;
const AMP_OFFSET: u32 = 20;
// Residue settings: the range is clipped by the block size for short packets.
const BEGIN: usize = 8;
const END: usize = 8 + 8 * 20;
const PART: usize = 8;

// Book 0: floor 0 LSP vectors, 2 dims, 16 entries, lookup type 2 with sequence_p.
const B0_LEN: [u8; 16] = [4; 16];
const B0_DELTA: f32 = 5.0 / 32.0;
// Book 1: residue classes, 2 dims (two classes per codeword), 4 entries, scalar only.
const B1_LEN: [u8; 4] = [2; 4];
// Book 2: lattice values -1 0 1 in 2 dims.
const B2_LEN: [u8; 9] = [3, 3, 3, 3, 3, 3, 4, 4, 3];
// Book 3: lattice values -0.5 0.5 in 4 dims.
const B3_LEN: [u8; 16] = [4; 16];

fn b0_mults() -> Vec<u32> {
    (0..32).map(|i| 1 + (i * 5) % 8).collect()
}

/// Value vector of an entry, as the spec's lookup rules give it.
fn b0_vector(e: usize) -> [f64; 2] {
    let m = b0_mults();
    let a = m[2 * e] as f64 * B0_DELTA as f64;
    let b = m[2 * e + 1] as f64 * B0_DELTA as f64 + a;
    [a, b]
}
fn b2_vector(e: usize) -> Vec<f64> {
    vec![(e % 3) as f64 - 1.0, (e / 3) as f64 - 1.0]
}
fn b3_vector(e: usize) -> Vec<f64> {
    (0..4).map(|i| ((e >> i) & 1) as f64 - 0.5).collect()
}

pub fn ident_packet(c: &Config) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.put(1, 8);
    for &b in b"vorbis" {
        w.put(b as u64, 8);
    }
    w.put(0, 32);
    w.put(c.channels as u64, 8);
    w.put(c.rate as u64, 32);
    w.put(0, 32);
    w.put(0, 32);
    w.put(0, 32);
    w.put(c.exps[0] as u64, 4);
    w.put(c.exps[1] as u64, 4);
    w.put_bool(true);
    w.bytes
}

pub fn comment_packet() -> Vec<u8> {
    let mut p = b"\x03vorbis".to_vec();
    p.extend(4u32.to_le_bytes());
    p.extend(b"test");
    p.extend(0u32.to_le_bytes());
    p.push(1);
    p
}

pub fn setup_packet(c: &Config) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.put(5, 8);
    for &b in b"vorbis" {
        w.put(b as u64, 8);
    }
    w.put(3, 8);
    write_book(
        &mut w,
        2,
        &B0_LEN,
        Some((2, 0.0, B0_DELTA, 4, true, &b0_mults())),
    );
    write_book(&mut w, 2, &B1_LEN, None);
    write_book(
        &mut w,
        2,
        &B2_LEN,
        Some((1, -1.0, 1.0, 2, false, &[0, 1, 2])),
    );
    write_book(&mut w, 4, &B3_LEN, Some((1, -0.5, 1.0, 1, false, &[0, 1])));
    // One time placeholder.
    w.put(0, 6);
    w.put(0, 16);
    // One floor 0.
    w.put(0, 6);
    w.put(0, 16);
    w.put(ORDER as u64, 8);
    w.put(F0_RATE as u64, 16);
    w.put(BARK_SIZE as u64, 16);
    w.put(AMP_BITS as u64, 6);
    w.put(AMP_OFFSET as u64, 8);
    w.put(0, 4);
    w.put(0, 8);
    // One residue: class 0 uses book 2 in pass 0; class 1 adds book 3 in pass 1.
    w.put(0, 6);
    w.put(c.residue_type as u64, 16);
    w.put(BEGIN as u64, 24);
    w.put(END as u64, 24);
    w.put(PART as u64 - 1, 24);
    w.put(1, 6);
    w.put(1, 8);
    w.put(0b001, 3);
    w.put_bool(false);
    w.put(0b011, 3);
    w.put_bool(false);
    w.put(2, 8);
    w.put(2, 8);
    w.put(3, 8);
    // One mapping.
    w.put(0, 6);
    w.put(0, 16);
    w.put_bool(false);
    w.put_bool(c.couple);
    if c.couple {
        let bits = 64 - ((c.channels as u64) - 1).leading_zeros();
        w.put(0, 8);
        w.put(0, bits);
        w.put(1, bits);
    }
    w.put(0, 2);
    w.put(0, 8);
    w.put(0, 8);
    w.put(0, 8);
    // Two modes: short and long.
    w.put(1, 6);
    for long in [false, true] {
        w.put_bool(long);
        w.put(0, 16);
        w.put(0, 16);
        w.put(0, 8);
    }
    w.put_bool(true);
    w.bytes
}

fn bark(x: f64) -> f64 {
    13.1 * (0.00074 * x).atan() + 2.24 * (0.000_000_018_5 * x * x).atan() + 0.0001 * x
}

/// Floor 0 curve, straight from spec 6.2.3, for `n2` bins.
fn floor0_curve(amp: u32, coefs: &[f64], n2: usize) -> Vec<f64> {
    let max_amp = ((1u64 << AMP_BITS) - 1) as f64;
    let off = AMP_OFFSET as f64;
    (0..n2)
        .map(|i| {
            let foobar = (bark(F0_RATE as f64 * i as f64 / (2.0 * n2 as f64)) * BARK_SIZE as f64
                / bark(0.5 * F0_RATE as f64))
            .floor();
            let map = foobar.min(BARK_SIZE as f64 - 1.0);
            let w = PI * map / BARK_SIZE as f64;
            let cw = w.cos();
            // ORDER is even.
            let mut p = (1.0 - cw) / 2.0;
            let mut q = (1.0 + cw) / 2.0;
            for j in 0..ORDER / 2 {
                p *= 4.0 * (coefs[2 * j + 1].cos() - cw).powi(2);
                q *= 4.0 * (coefs[2 * j].cos() - cw).powi(2);
            }
            (0.115_129_25 * (amp as f64 * off / (max_amp * (p + q).sqrt()) - off)).exp()
        })
        .collect()
}

/// One encoded audio packet and the spectrum it must decode to, per channel.
struct AudioPacket {
    data: Vec<u8>,
    spectrum: Vec<Vec<f64>>,
}

#[allow(clippy::needless_range_loop)]
fn audio_packet(c: &Config, rng: &mut Rng, long: bool, prev: bool, next: bool) -> AudioPacket {
    let ch = c.channels;
    let n2 = c.bs()[long as usize] / 2;
    let mut w = BitWriter::default();
    w.put(0, 1);
    w.put(long as u64, 1);
    if long {
        w.put_bool(prev);
        w.put_bool(next);
    }
    // Floors; about one in six channels is unused.
    let mut floors: Vec<Option<Vec<f64>>> = Vec::new();
    for _ in 0..ch {
        let amp = if rng.below(6) == 0 {
            0
        } else {
            4 + rng.below(28) as u32
        };
        // Random LSP values can put a zero of p + q right on a bin and blow the curve up;
        // keep drawing until the curve stays moderate (real encoders write sane values).
        let mut pick = None;
        if amp > 0 {
            for _ in 0..200 {
                let mut entries = Vec::new();
                let mut coefs = Vec::new();
                let mut last = 0.0;
                while coefs.len() < ORDER {
                    let e = rng.below(16) as usize;
                    entries.push(e);
                    for v in b0_vector(e) {
                        coefs.push(v + last);
                    }
                    last = *coefs.last().unwrap();
                }
                let curve = floor0_curve(amp, &coefs, n2);
                if curve.iter().all(|&v| v.is_finite() && v < 1000.0) {
                    pick = Some((entries, curve));
                    break;
                }
            }
        }
        let Some((entries, curve)) = pick else {
            w.put(0, AMP_BITS);
            floors.push(None);
            continue;
        };
        w.put(amp as u64, AMP_BITS);
        w.put(0, 1);
        for e in entries {
            write_code(&mut w, &B0_LEN, e as u32);
        }
        floors.push(Some(curve));
    }
    // Which vectors carry a residue (spec 4.3.3).
    let mut no_res: Vec<bool> = floors.iter().map(|f| f.is_none()).collect();
    if c.couple && (!no_res[0] || !no_res[1]) {
        no_res[0] = false;
        no_res[1] = false;
    }
    // Residue: the coded vectors, then their layout per format.
    let (nvec, actual, skip): (usize, usize, Vec<bool>) = if c.residue_type == 2 {
        (1, n2 * ch, vec![no_res.iter().all(|&s| s)])
    } else {
        (ch, n2, no_res.clone())
    };
    let mut vecs = vec![vec![0f64; actual]; nvec];
    let begin = BEGIN.min(actual);
    let end = END.min(actual);
    let parts = (end - begin) / PART;
    let classes: Vec<Vec<usize>> = (0..nvec)
        .map(|_| (0..parts + 1).map(|_| rng.below(2) as usize).collect())
        .collect();
    let books: [[Option<usize>; 2]; 2] = [[Some(2), None], [Some(2), Some(3)]];
    for pass in 0..2 {
        let mut pc = 0;
        while pc < parts {
            if pass == 0 {
                for j in 0..nvec {
                    if !skip[j] {
                        let word = classes[j][pc] * 2 + classes[j][pc + 1];
                        write_code(&mut w, &B1_LEN, word as u32);
                    }
                }
            }
            for _ in 0..2 {
                if pc >= parts {
                    break;
                }
                for j in 0..nvec {
                    if skip[j] {
                        continue;
                    }
                    let Some(book) = books[classes[j][pc]][pass] else {
                        continue;
                    };
                    let (len, dims): (&[u8], usize) = if book == 2 {
                        (&B2_LEN, 2)
                    } else {
                        (&B3_LEN, 4)
                    };
                    let off = begin + pc * PART;
                    let steps = PART / dims;
                    for i in 0..steps {
                        let e = rng.below(len.len() as u64) as usize;
                        write_code(&mut w, len, e as u32);
                        let v = if book == 2 {
                            b2_vector(e)
                        } else {
                            b3_vector(e)
                        };
                        for (k, x) in v.iter().enumerate() {
                            let at = if c.residue_type == 0 {
                                off + i + k * steps
                            } else {
                                off + i * dims + k
                            };
                            vecs[j][at] += x;
                        }
                    }
                }
                pc += 1;
            }
        }
    }
    // Back to one vector per channel.
    let mut res: Vec<Vec<f64>> = if c.residue_type == 2 {
        (0..ch)
            .map(|j| (0..n2).map(|i| vecs[0][i * ch + j]).collect())
            .collect()
    } else {
        vecs
    };
    // Inverse coupling (spec 4.3.5).
    if c.couple {
        for i in 0..n2 {
            let (m, a) = (res[0][i], res[1][i]);
            let (nm, na) = if m > 0.0 {
                if a > 0.0 {
                    (m, m - a)
                } else {
                    (m + a, m)
                }
            } else if a > 0.0 {
                (m, m + a)
            } else {
                (m - a, m)
            };
            res[0][i] = nm;
            res[1][i] = na;
        }
    }
    let spectrum = (0..ch)
        .map(|j| match &floors[j] {
            Some(f) => f.iter().zip(&res[j]).map(|(a, b)| a * b).collect(),
            None => vec![0.0; n2],
        })
        .collect();
    AudioPacket {
        data: w.bytes,
        spectrum,
    }
}

/// The window of a block from the spec's formulas.
fn window(n: usize, b0: usize, long: bool, prev: bool, next: bool) -> Vec<f64> {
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
    let slope = |x: f64| (PI / 2.0 * x.sin().powi(2)).sin();
    (0..n)
        .map(|i| {
            if i < ls {
                0.0
            } else if i < le {
                slope(((i - ls) as f64 + 0.5) / ln as f64 * PI / 2.0)
            } else if i < rs {
                1.0
            } else if i < re {
                slope(((i - rs) as f64 + 0.5) / rn as f64 * PI / 2.0 + PI / 2.0)
            } else {
                0.0
            }
        })
        .collect()
}

fn naive_imdct(x: &[f64]) -> Vec<f64> {
    let m = x.len();
    (0..2 * m)
        .map(|i| {
            x.iter()
                .enumerate()
                .map(|(k, &v)| {
                    v * (PI / m as f64 * (i as f64 + 0.5 + m as f64 / 2.0) * (k as f64 + 0.5)).cos()
                })
                .sum()
        })
        .collect()
}

/// A whole stream: packets and the PCM (per channel) a decoder must produce from them, with
/// packet `k`'s output ending at `ends[k]` (the granule position of packet `k`).
pub struct Stream {
    pub cfg: Config,
    pub packets: Vec<Vec<u8>>,
    pub ends: Vec<i64>,
    pub pcm: Vec<Vec<f64>>,
}

pub fn stream(cfg: Config, seed: u64, blocks: &[bool]) -> Stream {
    let mut rng = Rng(seed);
    let bs = cfg.bs();
    let ch = cfg.channels;
    let mut packets = Vec::new();
    let mut ends = Vec::new();
    let mut pcm = vec![Vec::new(); ch];
    let mut overlap: Vec<Vec<f64>> = vec![Vec::new(); ch];
    let mut prev_n = 0;
    let mut pos = 0i64;
    for (k, &long) in blocks.iter().enumerate() {
        let prev = k > 0 && blocks[k - 1];
        let next = k + 1 < blocks.len() && blocks[k + 1];
        let p = audio_packet(&cfg, &mut rng, long, prev, next);
        let n = bs[long as usize];
        let win = window(n, bs[0], long, prev, next);
        for c in 0..ch {
            let y: Vec<f64> = naive_imdct(&p.spectrum[c])
                .iter()
                .zip(&win)
                .map(|(a, b)| a * b)
                .collect();
            if k > 0 {
                // Output runs from the previous block's centre to this one's; the overlap
                // regions of the two windows share their centre.
                for j in 0..prev_n / 4 + n / 4 {
                    let a = overlap[c].get(j).copied().unwrap_or(0.0);
                    let ci = j as i64 + n as i64 / 4 - prev_n as i64 / 4;
                    let b = if ci >= 0 && (ci as usize) < n / 2 {
                        y[ci as usize]
                    } else {
                        0.0
                    };
                    pcm[c].push(a + b);
                }
            }
            overlap[c] = y[n / 2..].to_vec();
        }
        if k > 0 {
            pos += (prev_n / 4 + n / 4) as i64;
        }
        prev_n = n;
        ends.push(pos);
        packets.push(p.data);
    }
    Stream {
        cfg,
        packets,
        ends,
        pcm,
    }
}

/// CRC of Ogg pages (polynomial 0x04C11DB7, no reflection).
pub fn ogg_crc(data: &[u8]) -> u32 {
    let mut c = 0u32;
    for &b in data {
        c ^= (b as u32) << 24;
        for _ in 0..8 {
            c = if c & 0x8000_0000 != 0 {
                (c << 1) ^ 0x04C1_1DB7
            } else {
                c << 1
            };
        }
    }
    c
}

/// One page with the lacing values and body as given.
pub fn raw_page(
    flags: u8,
    granule: i64,
    serial: u32,
    seq: u32,
    lacing: &[u8],
    body: &[u8],
) -> Vec<u8> {
    assert!(lacing.len() <= 255);
    let mut out = b"OggS".to_vec();
    out.push(0);
    out.push(flags);
    out.extend(granule.to_le_bytes());
    out.extend(serial.to_le_bytes());
    out.extend(seq.to_le_bytes());
    out.extend([0; 4]);
    out.push(lacing.len() as u8);
    out.extend(lacing);
    out.extend(body);
    let c = ogg_crc(&out);
    out[22..26].copy_from_slice(&c.to_le_bytes());
    out
}

/// One page holding whole packets.
pub fn page(flags: u8, granule: i64, serial: u32, seq: u32, packets: &[&[u8]]) -> Vec<u8> {
    let mut lacing = Vec::new();
    let mut body = Vec::new();
    for p in packets {
        let mut n = p.len();
        while n >= 255 {
            lacing.push(255u8);
            n -= 255;
        }
        lacing.push(n as u8);
        body.extend_from_slice(p);
    }
    raw_page(flags, granule, serial, seq, &lacing, &body)
}

/// Byte ranges of the well-formed pages at the start of `file`.
pub fn page_ranges(file: &[u8]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 27 <= file.len() && &file[i..i + 4] == b"OggS" {
        let nseg = file[i + 26] as usize;
        let Some(lacing) = file.get(i + 27..i + 27 + nseg) else {
            break;
        };
        let size = 27 + nseg + lacing.iter().map(|&l| l as usize).sum::<usize>();
        if i + size > file.len() {
            break;
        }
        out.push((i, i + size));
        i += size;
    }
    out
}

/// Recomputes the CRC of every page in `file` (after a test changed bytes inside).
pub fn fix_crcs(file: &mut [u8]) {
    for (a, b) in page_ranges(file) {
        file[a + 22..a + 26].fill(0);
        let c = ogg_crc(&file[a..b]);
        file[a + 22..a + 26].copy_from_slice(&c.to_le_bytes());
    }
}

pub const FLAG_BOS: u8 = 2;
pub const FLAG_EOS: u8 = 4;

/// An Ogg file: headers, then `per_page` audio packets per page with granule positions
/// `ends[k] + shift`; the last page is marked end-of-stream, with granule `eos_granule` if
/// given.
pub fn mux(
    s: &Stream,
    serial: u32,
    per_page: usize,
    shift: i64,
    eos_granule: Option<i64>,
) -> Vec<u8> {
    let id = ident_packet(&s.cfg);
    let cm = comment_packet();
    let st = setup_packet(&s.cfg);
    let mut out = page(FLAG_BOS, 0, serial, 0, &[&id]);
    out.extend(page(0, 0, serial, 1, &[&cm, &st]));
    let mut seq = 2;
    let n = s.packets.len();
    let mut k = 0;
    while k < n {
        let e = (k + per_page).min(n);
        let last = e == n;
        let mut g = s.ends[e - 1] + shift;
        if last {
            g = eos_granule.unwrap_or(g);
        }
        let pk: Vec<&[u8]> = s.packets[k..e].iter().map(|p| &p[..]).collect();
        out.extend(page(if last { FLAG_EOS } else { 0 }, g, serial, seq, &pk));
        seq += 1;
        k = e;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::VorbisReader;
    use std::io::Cursor;

    fn blocks(seed: u64, n: usize) -> Vec<bool> {
        let mut r = Rng(seed);
        (0..n).map(|_| r.below(3) != 0).collect()
    }

    fn decode(file: Vec<u8>) -> (Vec<f32>, VorbisReader<Cursor<Vec<u8>>>) {
        let mut r = VorbisReader::new(Cursor::new(file)).expect("open");
        let mut all = Vec::new();
        let mut out = Vec::new();
        let mut expect_pos = 0u64;
        while let Some(f) = r.read_frames(&mut out).expect("read") {
            assert_eq!(f.start, expect_pos, "positions are contiguous");
            expect_pos += f.frames as u64;
            all.extend_from_slice(&out);
        }
        (all, r)
    }

    fn interleaved(pcm: &[Vec<f64>], from: usize, to: usize) -> Vec<f64> {
        let mut v = Vec::new();
        for i in from..to {
            for c in pcm {
                v.push(c[i]);
            }
        }
        v
    }

    fn assert_close(got: &[f32], want: &[f64], what: &str) {
        assert_eq!(got.len(), want.len(), "{what}: length");
        let peak = want.iter().fold(0f64, |m, &v| m.max(v.abs()));
        let worst = got
            .iter()
            .zip(want)
            .map(|(&a, &b)| (a as f64 - b).abs())
            .fold(0f64, f64::max);
        assert!(peak > 0.0, "{what}: silent test signal");
        assert!(
            worst <= 2e-5 * peak + 1e-6,
            "{what}: worst {worst}, peak {peak}"
        );
    }

    const MONO: Config = Config {
        channels: 1,
        rate: 8000,
        exps: [6, 8],
        residue_type: 0,
        couple: false,
    };

    const STEREO2: Config = Config {
        channels: 2,
        couple: true,
        residue_type: 2,
        ..MONO
    };

    #[test]
    fn floor0_and_all_residue_types_decode_as_specified() {
        for residue_type in 0..3u16 {
            for (channels, couple) in [(1, false), (2, true), (3, true), (2, false)] {
                let cfg = Config {
                    channels,
                    residue_type,
                    couple,
                    ..MONO
                };
                let seed = 11 + residue_type as u64 * 7 + channels as u64;
                let s = stream(cfg, seed, &blocks(5, 40));
                let total = *s.ends.last().unwrap() as usize;
                let (got, r) = decode(mux(&s, 77, 3, 0, None));
                let what = format!("residue {residue_type}, {channels} ch, coupled {couple}");
                assert_eq!(r.total_frames(), total as u64, "{what}");
                // Three channels come out reordered L R C.
                let mut pcm = s.pcm.clone();
                if channels == 3 {
                    pcm.swap(1, 2);
                }
                assert_close(&got, &interleaved(&pcm, 0, total), &what);
            }
        }
    }

    /// The packet decoder gives what the Ogg reader gives for the same packets.
    #[test]
    fn packet_decoder_matches_the_ogg_reader() {
        let cfg = Config {
            channels: 3,
            ..STEREO2
        };
        let s = stream(cfg, 21, &blocks(4, 50));
        let (want, _) = decode(mux(&s, 5, 3, 0, None));
        let mut d = crate::PacketDecoder::new(&ident_packet(&cfg), &setup_packet(&cfg)).unwrap();
        assert_eq!(d.info().channels, 3);
        let mut got = Vec::new();
        let mut out = Vec::new();
        for (k, p) in s.packets.iter().enumerate() {
            let n = d.decode(p, &mut out);
            assert_eq!(n * 3, out.len());
            if k == 0 {
                assert_eq!(n, 0, "the first packet only primes");
            }
            got.extend_from_slice(&out);
        }
        assert_eq!(got, want);
        // After a reset the next packet primes again.
        d.reset();
        assert_eq!(d.decode(&s.packets[5], &mut out), 0);
        assert!(crate::PacketDecoder::new(&ident_packet(&cfg), &comment_packet()).is_err());
    }

    #[test]
    fn surround_streams_come_out_in_the_canonical_order() {
        // Vorbis I section 4.3.9: six channels are FL C FR RL RR LFE, eight FL C FR SL SR RL RR
        // LFE; the decoder gives FL FR C LFE RL RR (SL SR), the WAVE speaker order.
        for (channels, stream_channel_of_output) in [
            (6usize, &[0usize, 2, 1, 5, 3, 4][..]),
            (8, &[0, 2, 1, 7, 5, 6, 3, 4][..]),
        ] {
            let cfg = Config { channels, ..MONO };
            let s = stream(cfg, 5 + channels as u64, &blocks(3, 12));
            let total = *s.ends.last().unwrap() as usize;
            let (got, _) = decode(mux(&s, 9, 3, 0, None));
            let want: Vec<Vec<f64>> = stream_channel_of_output
                .iter()
                .map(|&c| s.pcm[c].clone())
                .collect();
            assert_close(
                &got,
                &interleaved(&want, 0, total),
                &format!("{channels} ch"),
            );
            let d = crate::reader::VorbisDecoder::new(
                VorbisReader::new(Cursor::new(mux(&s, 9, 3, 0, None))).unwrap(),
            );
            use lj_core::Decoder;
            assert_eq!(
                d.channel_layout(),
                lj_core::ChannelLayout::default_for(channels as u16)
            );
        }
    }

    #[test]
    fn granule_positions_trim_start_and_end() {
        let s = stream(MONO, 3, &blocks(9, 30));
        let total = *s.ends.last().unwrap();
        // Negative start: the first 50 samples are before time zero; the end is cut by 30.
        let (got, r) = decode(mux(&s, 1, 4, -50, Some(total - 50 - 30)));
        assert_eq!(r.total_frames(), (total - 80) as u64);
        assert_close(
            &got,
            &interleaved(&s.pcm, 50, total as usize - 30),
            "trimmed",
        );
        // Positive start: everything plays, numbered from 0.
        let (got, r) = decode(mux(&s, 1, 4, 1000, None));
        assert_eq!(r.total_frames(), total as u64);
        assert_close(&got, &interleaved(&s.pcm, 0, total as usize), "offset");
        // An end-of-stream granule past the audio cannot add samples.
        let (got, _) = decode(mux(&s, 1, 4, 0, Some(total + 5000)));
        assert_eq!(got.len(), total as usize);
    }

    #[test]
    fn whole_stream_on_one_end_of_stream_page() {
        // A file shorter than its first page: it starts at 0 and the end-of-stream granule
        // cuts the end, even inside an earlier packet's output.
        let s = stream(MONO, 4, &[true, false, false, true]);
        assert!(*s.ends.last().unwrap() > 37);
        let (got, r) = decode(mux(&s, 1, 10, 0, Some(37)));
        assert_eq!(r.total_frames(), 37);
        assert_close(&got, &interleaved(&s.pcm, 0, 37), "short");
    }

    #[test]
    fn chained_links_play_through_and_a_format_change_stops() {
        let a = stream(MONO, 5, &blocks(1, 20));
        let b_cfg = Config {
            residue_type: 1,
            ..MONO
        };
        let b = stream(b_cfg, 6, &blocks(2, 25));
        let mut file = mux(&a, 10, 3, 0, None);
        file.extend(mux(&b, 20, 5, 0, None));
        file.extend(mux(&a, 30, 2, 0, None));
        let (got, r) = decode(file.clone());
        let ta = *a.ends.last().unwrap() as usize;
        let tb = *b.ends.last().unwrap() as usize;
        assert_eq!(r.links(), 3);
        assert_eq!(r.total_frames(), (2 * ta + tb) as u64);
        let mut want = interleaved(&a.pcm, 0, ta);
        want.extend(interleaved(&b.pcm, 0, tb));
        want.extend(interleaved(&a.pcm, 0, ta));
        assert_close(&got, &want, "chain");
        // Seeking into each link lands exactly.
        let mut r = VorbisReader::new(Cursor::new(file)).unwrap();
        let mut out = Vec::new();
        let ends = [0, ta - 1, ta, ta + tb + 3, 2 * ta + tb - 1];
        for t in ends.map(|t| t as u64) {
            assert_eq!(r.seek_frame(t).unwrap(), t);
            let f = r.read_frames(&mut out).unwrap().unwrap();
            assert_eq!(f.start, t);
            assert_eq!(out[0].to_bits(), got[t as usize].to_bits(), "seek {t}");
        }
        // A link at another sample rate ends playback with one error.
        let c_cfg = Config {
            rate: 16000,
            ..MONO
        };
        let c = stream(c_cfg, 7, &blocks(3, 10));
        let mut file = mux(&a, 10, 3, 0, None);
        file.extend(mux(&c, 20, 3, 0, None));
        let mut r = VorbisReader::new(Cursor::new(file)).unwrap();
        assert_eq!(r.links(), 1);
        assert!(r.stop_reason().is_some());
        let mut n = 0;
        let err = loop {
            match r.read_frames(&mut out) {
                Ok(Some(f)) => n += f.frames,
                Ok(None) => panic!("no error at the format change"),
                Err(e) => break e,
            }
        };
        assert!(matches!(err, lj_core::Error::Unsupported(_)), "{err}");
        assert_eq!(n, ta);
        assert!(r.read_frames(&mut out).unwrap().is_none());
    }

    #[test]
    fn lost_page_becomes_silence_of_the_right_length() {
        let s = stream(STEREO2, 8, &blocks(4, 60));
        let total = *s.ends.last().unwrap() as usize;
        let file = mux(&s, 3, 4, 0, None);
        let (clean, _) = decode(file.clone());
        let pages = page_ranges(&file);
        // Drop the page with packets 20..23 (pages: ident, comment + setup, then 4 each).
        let (a, b) = pages[2 + 5];
        let mut cut = file[..a].to_vec();
        cut.extend(&file[b..]);
        let (got, r) = decode(cut);
        assert_eq!(r.gaps(), 1);
        assert_eq!(got.len(), clean.len(), "timeline kept");
        assert_eq!(got.len(), total * 2);
        // Packet 19 is the last good one before the loss; packet 24 only primes, so output
        // is identical again from ends[24] on, and silent in between.
        let lost_from = s.ends[19] as usize * 2;
        let back_at = s.ends[24] as usize * 2;
        assert_eq!(got[..lost_from], clean[..lost_from]);
        assert!(got[lost_from..back_at].iter().all(|&v| v == 0.0));
        assert!(got[back_at..]
            .iter()
            .zip(&clean[back_at..])
            .all(|(a, b)| a.to_bits() == b.to_bits()));
    }

    #[test]
    fn lost_first_audio_page_is_silence_from_zero() {
        let s = stream(STEREO2, 9, &blocks(7, 40));
        let file = mux(&s, 3, 4, 0, None);
        let (clean, _) = decode(file.clone());
        let pages = page_ranges(&file);
        let (a, b) = pages[2];
        let mut cut = file[..a].to_vec();
        cut.extend(&file[b..]);
        let (got, r) = decode(cut.clone());
        assert_eq!(r.total_frames() as usize * 2, clean.len());
        assert_eq!(got.len(), clean.len());
        // Packets 0..3 are lost and packet 4 only primes: silence up to ends[4].
        let back_at = s.ends[4] as usize * 2;
        assert!(got[..back_at].iter().all(|&v| v == 0.0));
        assert!(got[back_at..]
            .iter()
            .zip(&clean[back_at..])
            .all(|(a, b)| a.to_bits() == b.to_bits()));
        // Seeking into the silence and past it.
        let mut r = VorbisReader::new(Cursor::new(cut)).unwrap();
        let mut out = Vec::new();
        for t in [
            0,
            10,
            s.ends[4] as u64 - 1,
            s.ends[4] as u64,
            s.ends[4] as u64 + 3,
        ] {
            assert_eq!(r.seek_frame(t).unwrap(), t);
            let f = r.read_frames(&mut out).unwrap().unwrap();
            assert_eq!(f.start, t);
            let at = t as usize * 2;
            assert!(out
                .iter()
                .zip(&got[at..])
                .all(|(a, b)| a.to_bits() == b.to_bits()));
        }
    }

    #[test]
    fn empty_and_header_packets_mid_stream_are_ignored() {
        let mut s = stream(MONO, 12, &blocks(6, 24));
        let total = *s.ends.last().unwrap() as usize;
        let want = interleaved(&s.pcm, 0, total);
        // An empty packet and a stray comment header after packet 10.
        s.packets.insert(11, Vec::new());
        s.packets.insert(12, comment_packet());
        let e = s.ends[10];
        s.ends.insert(11, e);
        s.ends.insert(12, e);
        let (got, r) = decode(mux(&s, 4, 3, 0, None));
        assert_eq!(r.discarded_packets(), 1);
        assert_close(&got, &want, "ignored packets");
    }

    #[test]
    fn seek_gives_the_same_samples_as_decoding_through() {
        let s = stream(STEREO2, 13, &blocks(8, 120));
        let file = mux(&s, 5, 3, -20, None);
        let (all, _) = decode(file.clone());
        let total = all.len() as u64 / 2;
        let mut r = VorbisReader::new(Cursor::new(file)).unwrap();
        let mut rng = Rng(3);
        let mut targets: Vec<u64> = (0..60).map(|_| rng.below(total)).collect();
        targets.extend([0, 1, 2, 63, 64, 100, total - 1, total - 2, total - 100]);
        targets.extend([total, total + 7, 5]);
        let mut out = Vec::new();
        for t in targets {
            assert_eq!(r.seek_frame(t).unwrap(), t.min(total), "seek {t}");
            let mut got = Vec::new();
            while got.len() < 2000 {
                match r.read_frames(&mut out).unwrap() {
                    Some(f) => {
                        assert_eq!(f.start, t + got.len() as u64 / 2);
                        got.extend_from_slice(&out);
                    }
                    None => break,
                }
            }
            let s0 = (t.min(total) * 2) as usize;
            let want = &all[s0..(s0 + got.len()).min(all.len())];
            assert_eq!(got.len(), want.len(), "seek {t}: length");
            assert!(
                got.iter()
                    .zip(want)
                    .all(|(a, b)| a.to_bits() == b.to_bits()),
                "seek {t}"
            );
        }
    }

    /// Thousands of setup headers with random bit flips (CRC fixed so the pages are kept):
    /// the count and index checks get exercised; nothing may panic, hang or allocate wildly.
    #[test]
    fn a_seek_reads_no_page_past_the_sound_it_lands_on() {
        let s = stream(STEREO2, 7, &blocks(4, 60));
        let mut file = mux(&s, 5, 1, 0, None);
        // The page of packet 40 is damaged; packet 39 holds the target.
        let (a, b) = page_ranges(&file)[2 + 40];
        file[(a + b) / 2] ^= 1;
        let mut r = VorbisReader::new(Cursor::new(file)).unwrap();
        let before = r.bad_pages();
        let target = s.ends[39] as u64 - 1;
        assert_eq!(r.seek_frame(target).unwrap(), target);
        assert_eq!(r.bad_pages(), before);
    }

    /// Reads a few bytes at a time; the read that brings `left` to 0 fails.
    struct FailsOnce {
        file: Cursor<Vec<u8>>,
        left: std::rc::Rc<std::cell::Cell<u32>>,
    }

    impl std::io::Read for FailsOnce {
        fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
            let left = self.left.get();
            self.left.set(left.saturating_sub(1));
            if left == 1 {
                return Err(std::io::Error::other("a bad moment"));
            }
            let n = to.len().min(48);
            self.file.read(&mut to[..n])
        }
    }

    impl std::io::Seek for FailsOnce {
        fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
            self.file.seek(to)
        }
    }

    #[test]
    fn reading_goes_on_at_the_right_place_after_a_read_failed_in_a_seek() {
        let s = stream(STEREO2, 8, &blocks(6, 60));
        let file = mux(&s, 5, 1, 0, None);
        let (all, _) = decode(file.clone());
        let left = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut failed = 0;
        for at in 1..400 {
            let mut r = VorbisReader::new(FailsOnce {
                file: Cursor::new(file.clone()),
                left: left.clone(),
            })
            .unwrap();
            left.set(at);
            let seek = r.seek_frame(s.ends[50] as u64 - 1);
            left.set(0);
            if seek.is_ok() {
                continue;
            }
            failed += 1;
            let mut out = Vec::new();
            while let Some(f) = r.read_frames(&mut out).unwrap() {
                let from = f.start as usize * 2;
                assert!(out == all[from..from + out.len()], "read {at}: {f:?}");
            }
        }
        assert!(failed > 20, "{failed}");
    }

    #[test]
    fn damaged_setup_headers_never_panic() {
        let s = stream(STEREO2, 14, &blocks(1, 12));
        let file = mux(&s, 6, 4, 0, None);
        let (a, b) = page_ranges(&file)[1];
        let mut rng = Rng(77);
        let mut opened = 0;
        for k in 0..4000 {
            let mut d = file.clone();
            let flips = 1 + rng.below(if k % 2 == 0 { 3 } else { 12 });
            for _ in 0..flips {
                let i = a + 28 + rng.below((b - a - 28) as u64) as usize;
                d[i] ^= 1 << rng.below(8);
            }
            fix_crcs(&mut d);
            if let Ok(mut r) = VorbisReader::new(Cursor::new(d)) {
                opened += 1;
                let mut out = Vec::new();
                let mut n = 0;
                while let Ok(Some(f)) = r.read_frames(&mut out) {
                    n += f.frames;
                    assert!(n < 1_000_000);
                }
                let _ = r.seek_frame(500);
                let _ = r.read_frames(&mut out);
            }
        }
        assert!(opened > 0);
    }

    /// Random flips anywhere in the audio pages, CRCs fixed: decoding garbage stays sane.
    #[test]
    fn damaged_audio_packets_never_panic() {
        for residue_type in 0..3 {
            let cfg = Config {
                channels: 2,
                couple: residue_type != 1,
                residue_type,
                ..MONO
            };
            let s = stream(cfg, 15, &blocks(2, 30));
            let file = mux(&s, 7, 4, 0, None);
            let start = page_ranges(&file)[2].0;
            let mut rng = Rng(5 + residue_type as u64);
            for _ in 0..600 {
                let mut d = file.clone();
                for _ in 0..1 + rng.below(20) {
                    let i = start + rng.below((d.len() - start) as u64) as usize;
                    d[i] ^= 1 << rng.below(8);
                }
                fix_crcs(&mut d);
                if let Ok(mut r) = VorbisReader::new(Cursor::new(d)) {
                    let mut out = Vec::new();
                    let mut n = 0;
                    while let Ok(Some(f)) = r.read_frames(&mut out) {
                        n += f.frames;
                        assert!(n < 2_000_000);
                        assert!(out.iter().all(|v| v.is_finite()));
                    }
                }
            }
        }
    }

    /// Writes `seq` into the page at `at`.
    fn renumber(file: &mut [u8], at: usize, seq: u32) {
        file[at + 18..at + 22].copy_from_slice(&seq.to_le_bytes());
    }

    #[test]
    fn a_comment_header_too_long_to_keep_is_skipped() {
        let s = stream(STEREO2, 9, &blocks(7, 40));
        let plain = mux(&s, 3, 4, 0, None);
        let (want, _) = decode(plain.clone());
        let ranges = page_ranges(&plain);
        // The identification page, a comment of more than 16 MiB, its end with the setup.
        let mut file = plain[..ranges[0].1].to_vec();
        let mut chunk = vec![0u8; 255 * 255];
        chunk[..7].copy_from_slice(b"\x03vorbis");
        let long = (lj_codecs::ogg::MAX_PACKET / chunk.len() + 2) as u32;
        for k in 0..long {
            file.extend(raw_page((k > 0) as u8, -1, 3, 1 + k, &[255; 255], &chunk));
        }
        let setup = setup_packet(&s.cfg);
        let mut lacing = vec![9u8];
        lacing.extend(std::iter::repeat_n(255, setup.len() / 255));
        lacing.push((setup.len() % 255) as u8);
        let body = [&[1u8; 9][..], &setup].concat();
        file.extend(raw_page(1, 0, 3, 1 + long, &lacing, &body));
        let audio = file.len();
        file.extend(&plain[ranges[2].0..]);
        for (k, &(a, _)) in ranges[2..].iter().enumerate() {
            renumber(&mut file, audio + a - ranges[2].0, 2 + long + k as u32);
        }
        fix_crcs(&mut file[audio..]);
        let (got, mut r) = decode(file);
        assert!(got == want);
        assert_eq!(r.seek_frame(500).unwrap(), 500);
    }

    #[test]
    fn a_sample_rate_no_sound_has_is_refused() {
        let at = |rate| {
            let c = Config { rate, ..MONO };
            crate::header::parse_ident(&ident_packet(&c)).is_ok()
        };
        assert!(at(768_000));
        assert!(!at(u32::MAX));
    }
}
