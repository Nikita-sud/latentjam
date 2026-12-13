// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A small FLAC writer for tests only: builds streams that use every coding feature on purpose
//! (each subframe type, both Rice methods, escapes, wasted bits, every channel assignment,
//! uncommon header codes) so the decoder is exercised without external files.

use crate::crc::{crc16, crc8};
use crate::md5::{update_samples, Md5};

#[derive(Default)]
pub struct BitWriter {
    pub bytes: Vec<u8>,
    acc: u64,
    n: u32,
}

impl BitWriter {
    pub fn write(&mut self, v: u64, bits: u32) {
        for i in (0..bits).rev() {
            self.acc = (self.acc << 1) | ((v >> i) & 1);
            self.n += 1;
            if self.n == 8 {
                self.bytes.push(self.acc as u8);
                self.acc = 0;
                self.n = 0;
            }
        }
    }
    pub fn write_signed(&mut self, v: i64, bits: u32) {
        let mask = if bits == 64 {
            u64::MAX
        } else {
            (1u64 << bits) - 1
        };
        self.write(v as u64 & mask, bits);
    }
    pub fn write_unary(&mut self, q: u64) {
        for _ in 0..q {
            self.write(0, 1);
        }
        self.write(1, 1);
    }
    pub fn align(&mut self) {
        while self.n != 0 {
            self.write(0, 1);
        }
    }
}

/// Codes `v` the way frame headers code frame and sample numbers.
pub fn coded_number(v: u64) -> Vec<u8> {
    if v < 0x80 {
        return vec![v as u8];
    }
    let mut len = 2;
    while len < 7 && v >= 1u64 << (5 * len + 1) {
        len += 1;
    }
    let mut out = vec![0u8; len];
    let mut x = v;
    for i in (1..len).rev() {
        out[i] = 0x80 | (x & 0x3F) as u8;
        x >>= 6;
    }
    let lead: u8 = if len == 7 { 0xFE } else { !(0xFFu8 >> len) };
    out[0] = lead | x as u8;
    out
}

#[derive(Clone, Debug)]
pub enum Kind {
    Constant,
    Verbatim,
    Fixed(usize),
    Lpc {
        coefs: Vec<i64>,
        precision: u32,
        shift: u32,
    },
}

#[derive(Clone, Debug)]
pub struct Sub {
    pub kind: Kind,
    pub wasted: u32,
    /// Use 5-bit Rice parameters.
    pub rice5: bool,
    pub part_order: u32,
    /// Partitions coded with the escape code (raw residuals).
    pub escape_parts: Vec<usize>,
}

impl Sub {
    pub fn new(kind: Kind) -> Self {
        Sub {
            kind,
            wasted: 0,
            rice5: false,
            part_order: 0,
            escape_parts: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Assign {
    Independent,
    LeftSide,
    SideRight,
    MidSide,
}

fn residual(kind: &Kind, s: &[i64]) -> Vec<i64> {
    match kind {
        Kind::Fixed(order) => (*order..s.len())
            .map(|i| {
                let p = match order {
                    0 => 0,
                    1 => s[i - 1],
                    2 => 2 * s[i - 1] - s[i - 2],
                    3 => 3 * s[i - 1] - 3 * s[i - 2] + s[i - 3],
                    _ => 4 * s[i - 1] - 6 * s[i - 2] + 4 * s[i - 3] - s[i - 4],
                };
                s[i] - p
            })
            .collect(),
        Kind::Lpc { coefs, shift, .. } => (coefs.len()..s.len())
            .map(|i| {
                let sum: i64 = coefs
                    .iter()
                    .enumerate()
                    .map(|(j, c)| c * s[i - 1 - j])
                    .sum();
                s[i] - (sum >> shift)
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn zigzag(r: i64) -> u64 {
    ((r << 1) ^ (r >> 63)) as u64
}

fn write_residual(w: &mut BitWriter, sub: &Sub, res: &[i64], order: usize, block: usize) {
    let parts = 1usize << sub.part_order;
    let part_len = block >> sub.part_order;
    let mut chunks = Vec::new();
    let mut idx = 0;
    for p in 0..parts {
        let n = if p == 0 { part_len - order } else { part_len };
        chunks.push(&res[idx..idx + n]);
        idx += n;
    }
    // Rice parameter per partition from the mean coded value.
    let ks: Vec<u32> = chunks
        .iter()
        .map(|c| {
            let mean = if c.is_empty() {
                0
            } else {
                c.iter().map(|&r| zigzag(r)).sum::<u64>() / c.len() as u64
            };
            64 - mean.leading_zeros()
        })
        .collect();
    // Parameters above 14 need the 5-bit method.
    let rice5 = sub.rice5 || ks.iter().any(|&k| k > 14);
    let (pbits, escape) = if rice5 { (5, 31u32) } else { (4, 15u32) };
    w.write(rice5 as u64, 2);
    w.write(sub.part_order as u64, 4);
    for (p, chunk) in chunks.iter().enumerate() {
        let need = chunk
            .iter()
            .map(|&r| 65 - (if r < 0 { !r } else { r }).leading_zeros())
            .max()
            .unwrap_or(0);
        if sub.escape_parts.contains(&p) && need <= 31 {
            w.write(escape as u64, pbits);
            let width = if chunk.iter().all(|&r| r == 0) {
                0
            } else {
                need
            };
            w.write(width as u64, 5);
            for &r in chunk.iter() {
                if width > 0 {
                    w.write_signed(r, width);
                }
            }
            continue;
        }
        let k = ks[p].min(escape - 1);
        w.write(k as u64, pbits);
        for &r in chunk.iter() {
            let u = zigzag(r);
            w.write_unary(u >> k);
            if k > 0 {
                w.write(u & ((1 << k) - 1), k);
            }
        }
    }
}

fn write_subframe(w: &mut BitWriter, sub: &Sub, samples: &[i64], bits: u32) {
    let block = samples.len();
    let s: Vec<i64> = samples.iter().map(|&x| x >> sub.wasted).collect();
    let sbits = bits - sub.wasted;
    w.write(0, 1);
    let code = match &sub.kind {
        Kind::Constant => 0,
        Kind::Verbatim => 1,
        Kind::Fixed(o) => 8 + *o as u64,
        Kind::Lpc { coefs, .. } => 31 + coefs.len() as u64,
    };
    w.write(code, 6);
    if sub.wasted > 0 {
        w.write(1, 1);
        w.write_unary(sub.wasted as u64 - 1);
    } else {
        w.write(0, 1);
    }
    match &sub.kind {
        Kind::Constant => w.write_signed(s[0], sbits),
        Kind::Verbatim => s.iter().for_each(|&x| w.write_signed(x, sbits)),
        Kind::Fixed(o) => {
            s[..*o].iter().for_each(|&x| w.write_signed(x, sbits));
            write_residual(w, sub, &residual(&sub.kind, &s), *o, block);
        }
        Kind::Lpc {
            coefs,
            precision,
            shift,
        } => {
            s[..coefs.len()]
                .iter()
                .for_each(|&x| w.write_signed(x, sbits));
            w.write(*precision as u64 - 1, 4);
            w.write_signed(*shift as i64, 5);
            coefs.iter().for_each(|&c| w.write_signed(c, *precision));
            write_residual(w, sub, &residual(&sub.kind, &s), coefs.len(), block);
        }
    }
}

/// Frame header choices.
#[derive(Clone, Debug)]
pub struct Header {
    pub variable: bool,
    /// Frame number (fixed) or first sample number (variable).
    pub number: u64,
    /// Sample rate code 0..=14; 12..=14 take `rate` from the header.
    pub rate_code: u8,
    pub rate: u32,
    /// Sample size code (0 = from STREAMINFO).
    pub size_code: u8,
    /// Force the 8-bit (6) or 16-bit (7) uncommon block size code.
    pub block_code: Option<u8>,
}

fn block_code(block: usize, force: Option<u8>) -> (u8, Vec<u8>) {
    if let Some(c) = force {
        return match c {
            6 => (6, vec![(block - 1) as u8]),
            _ => (7, ((block - 1) as u16).to_be_bytes().to_vec()),
        };
    }
    match block {
        192 => (1, vec![]),
        576 => (2, vec![]),
        1152 => (3, vec![]),
        2304 => (4, vec![]),
        4608 => (5, vec![]),
        256 | 512 | 1024 | 2048 | 4096 | 8192 | 16384 | 32768 => {
            (8 + (block / 256).trailing_zeros() as u8, vec![])
        }
        b if b <= 256 => (6, vec![(b - 1) as u8]),
        b => (7, ((b - 1) as u16).to_be_bytes().to_vec()),
    }
}

/// Encodes one frame. `chans` are the real channel samples; the assignment decides what is
/// stored. `subs` gives one coding per stored subframe.
pub fn frame(h: &Header, assign: Assign, bits: u32, chans: &[Vec<i64>], subs: &[Sub]) -> Vec<u8> {
    let block = chans[0].len();
    let stored: Vec<Vec<i64>> = match assign {
        Assign::Independent => chans.to_vec(),
        Assign::LeftSide => vec![
            chans[0].clone(),
            chans[0].iter().zip(&chans[1]).map(|(l, r)| l - r).collect(),
        ],
        Assign::SideRight => vec![
            chans[0].iter().zip(&chans[1]).map(|(l, r)| l - r).collect(),
            chans[1].clone(),
        ],
        Assign::MidSide => vec![
            chans[0]
                .iter()
                .zip(&chans[1])
                .map(|(l, r)| (l + r) >> 1)
                .collect(),
            chans[0].iter().zip(&chans[1]).map(|(l, r)| l - r).collect(),
        ],
    };
    let mut hb = vec![0xFF, 0xF8 | h.variable as u8];
    let (bc, bextra) = block_code(block, h.block_code);
    hb.push((bc << 4) | h.rate_code);
    let ch_code = match assign {
        Assign::Independent => chans.len() as u8 - 1,
        Assign::LeftSide => 8,
        Assign::SideRight => 9,
        Assign::MidSide => 10,
    };
    hb.push((ch_code << 4) | (h.size_code << 1));
    hb.extend(coded_number(h.number));
    hb.extend(bextra);
    match h.rate_code {
        12 => hb.push((h.rate / 1000) as u8),
        13 => hb.extend((h.rate as u16).to_be_bytes()),
        14 => hb.extend(((h.rate / 10) as u16).to_be_bytes()),
        _ => {}
    }
    hb.push(crc8(&hb));
    let mut w = BitWriter {
        bytes: hb,
        ..Default::default()
    };
    for (i, (s, sub)) in stored.iter().zip(subs).enumerate() {
        let side = match assign {
            Assign::Independent => false,
            Assign::LeftSide | Assign::MidSide => i == 1,
            Assign::SideRight => i == 0,
        };
        write_subframe(&mut w, sub, s, bits + side as u32);
    }
    w.align();
    let c = crc16(&w.bytes);
    w.bytes.extend(c.to_be_bytes());
    w.bytes
}

pub struct Info {
    pub rate: u32,
    pub channels: u32,
    pub bits: u32,
    pub total: u64,
    pub min_block: u16,
    pub max_block: u16,
    pub md5: [u8; 16],
}

/// STREAMINFO body.
pub fn streaminfo(i: &Info) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.write(i.min_block as u64, 16);
    w.write(i.max_block as u64, 16);
    w.write(0, 24);
    w.write(0, 24);
    w.write(i.rate as u64, 20);
    w.write(i.channels as u64 - 1, 3);
    w.write(i.bits as u64 - 1, 5);
    w.write(i.total, 36);
    w.bytes.extend(i.md5);
    w.bytes
}

/// A whole native stream: marker, STREAMINFO, optional extra metadata blocks
/// `(type, body)`, then the frames.
pub fn stream(i: &Info, extra: &[(u8, Vec<u8>)], frames: &[Vec<u8>]) -> Vec<u8> {
    let mut v = b"fLaC".to_vec();
    let si = streaminfo(i);
    v.push(if extra.is_empty() { 0x80 } else { 0 });
    v.extend(&(si.len() as u32).to_be_bytes()[1..]);
    v.extend(si);
    for (n, (t, body)) in extra.iter().enumerate() {
        let last = n + 1 == extra.len();
        v.push(t | if last { 0x80 } else { 0 });
        v.extend(&(body.len() as u32).to_be_bytes()[1..]);
        v.extend(body);
    }
    for f in frames {
        v.extend(f);
    }
    v
}

/// FLAC's MD5 of interleaved channels.
pub fn md5_of(chans: &[Vec<i64>], bits: u32) -> [u8; 16] {
    let mut inter = Vec::new();
    for i in 0..chans[0].len() {
        for c in chans {
            inter.push(c[i] as i32);
        }
    }
    let mut m = Md5::new();
    let mut scratch = Vec::new();
    update_samples(&mut m, &inter, bits, &mut scratch);
    m.finish()
}

/// Deterministic pseudo-random numbers (xorshift64*), for reproducible test signals.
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

/// A test signal in `bits` bits: a sine-like wave plus noise, with low `wasted` bits clear.
pub fn signal(rng: &mut Rng, len: usize, bits: u32, wasted: u32, phase: f64) -> Vec<i64> {
    let max = ((1i64 << (bits - 1)) - 1) as f64;
    (0..len)
        .map(|i| {
            let t = phase + i as f64 * 0.01;
            let noise = (rng.below(1000) as f64 / 1000.0 - 0.5) * 0.1;
            let v = ((t.sin() * 0.8 + noise) * max) as i64;
            let v = v.clamp(-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1);
            (v >> wasted) << wasted
        })
        .collect()
}
