// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The AAC-LC core and the access-unit decoder: a line-by-line port of the phone decoder's
//! lj_aac.cpp (bitstream syntax, Huffman decoding, inverse quantisation, the stereo and noise
//! tools, temporal noise shaping and the filterbank of ISO/IEC 14496-3 subpart 4).
//!
//! Every floating-point expression keeps the C++ operand order and type (f32 where the C++ uses
//! `float`, f64 where it uses `double`), and Rust never fuses a multiply and an add, as the
//! phone build does not (`-ffp-contract=off`): the output is the C++ output, bit for bit, on the
//! same C library.

use std::f64::consts::PI;
use std::sync::OnceLock;

use lj_core::ChannelLayout;

use crate::bits::BitReader;
use crate::config::{self, StreamConfig};
use crate::huffman::{HuffTable, SpectralTable};
use crate::program::{Kind, Program, Slot};
use crate::sbr::Sbr;
use crate::tables::*;

pub const FRAME: usize = 1024;
pub(crate) const SHORT: usize = 128;
pub(crate) const MAX_SFB: usize = 64;
const ZERO_BOOK: u8 = 0;
const ESCAPE_BOOK: u8 = 11;
const NOISE_BOOK: u8 = 13;
const INTENSITY_OUT_BOOK: u8 = 14;
const INTENSITY_IN_BOOK: u8 = 15;
pub(crate) const ONLY_LONG: i32 = 0;
pub(crate) const LONG_START: i32 = 1;
pub(crate) const EIGHT_SHORT: i32 = 2;
pub(crate) const LONG_STOP: i32 = 3;
/// Full scale is 1. Decoded sound overshoots it a little; nothing real is sixteen times as loud.
const SANE_LEVEL: f32 = 16.0;

/// The noise generator's first state (the phone decoder's).
const NOISE_SEED: u32 = 0x1f2e3d4c;

/// Room `decode` needs in its output: 2048 samples of the most channels a stream may have.
pub const MAX_OUTPUT: usize = 2 * FRAME * config::MAX_CHANNELS;

pub(crate) fn swb_long(i: usize) -> &'static [i16] {
    match i {
        0 | 1 => &SWB_OFFSET_1024_96,
        2 => &SWB_OFFSET_1024_64,
        3 | 4 => &SWB_OFFSET_1024_48,
        5 => &SWB_OFFSET_1024_32,
        6 | 7 => &SWB_OFFSET_1024_24,
        8..=10 => &SWB_OFFSET_1024_16,
        _ => &SWB_OFFSET_1024_8,
    }
}

pub(crate) fn swb_short(i: usize) -> &'static [i16] {
    match i {
        0 | 1 => &SWB_OFFSET_128_96,
        2 => &SWB_OFFSET_128_64,
        3..=5 => &SWB_OFFSET_128_48,
        6 | 7 => &SWB_OFFSET_128_24,
        8..=10 => &SWB_OFFSET_128_16,
        _ => &SWB_OFFSET_128_8,
    }
}

/// The highest scalefactor band temporal noise shaping may reach, by sample rate index (the
/// standard's table for the Low Complexity object type).
const TNS_MAX_BANDS_LONG: [i32; 12] = [31, 31, 34, 40, 42, 51, 46, 46, 42, 42, 42, 39];
const TNS_MAX_BANDS_SHORT: [i32; 12] = [9, 9, 10, 14, 14, 14, 14, 14, 14, 14, 14, 14];
const TNS_MAX_ORDER_LONG: usize = 12;
const TNS_MAX_ORDER_SHORT: usize = 7;

/// `std::min` / `std::max` of the C++ (NaN handling included): `(b < a) ? b : a`.
#[inline]
pub(crate) fn cmin(a: f32, b: f32) -> f32 {
    if b < a {
        b
    } else {
        a
    }
}

#[inline]
pub(crate) fn cmax(a: f32, b: f32) -> f32 {
    if a < b {
        b
    } else {
        a
    }
}

pub(crate) struct Tables {
    pub spectral: Vec<SpectralTable>,
    pub scalefactor: HuffTable,
    pub pow43: Box<[f32; 8192]>,
    /// 2^((i - 256) / 4)
    pub pow2quarter: Vec<f32>,
    pub sine_long: Vec<f32>,
    pub sine_short: Vec<f32>,
    pub kbd_long: Vec<f32>,
    pub kbd_short: Vec<f32>,
}

fn bessel0(x: f64) -> f64 {
    let mut sum = 1.0f64;
    let mut term = 1.0f64;
    for k in 1..60 {
        term *= (x / (2.0 * k as f64)) * (x / (2.0 * k as f64));
        sum += term;
    }
    sum
}

/// The rising half of a Kaiser-Bessel derived window of 2 * `half` samples.
fn kaiser_bessel(half: usize, alpha: f64) -> Vec<f32> {
    let mut kernel = vec![0.0f64; half + 1];
    let mut total = 0.0f64;
    for (n, k) in kernel.iter_mut().enumerate() {
        let r = 2.0 * n as f64 / half as f64 - 1.0;
        *k = bessel0(PI * alpha * (1.0 - r * r).sqrt());
        total += *k;
    }
    let mut running = 0.0f64;
    let mut out = vec![0.0f32; half];
    for n in 0..half {
        running += kernel[n];
        out[n] = (running / total).sqrt() as f32;
    }
    out
}

impl Tables {
    fn new() -> Self {
        let rows: [&'static [crate::tables::HuffRow]; 11] = [
            &HCB1, &HCB2, &HCB3, &HCB4, &HCB5, &HCB6, &HCB7, &HCB8, &HCB9, &HCB10, &HCB11,
        ];
        Tables {
            spectral: (1..)
                .zip(rows)
                .map(|(book, r)| SpectralTable::new(r, is_unsigned(book)))
                .collect(),
            scalefactor: HuffTable::new(&HCB_SF),
            pow43: Box::new(std::array::from_fn(|i| (i as f64).powf(4.0 / 3.0) as f32)),
            pow2quarter: (0..512)
                .map(|i| 2.0f64.powf((i - 256) as f64 / 4.0) as f32)
                .collect(),
            sine_long: (0..FRAME)
                .map(|i| (PI / (2 * FRAME) as f64 * (i as f64 + 0.5)).sin() as f32)
                .collect(),
            sine_short: (0..SHORT)
                .map(|i| (PI / (2 * SHORT) as f64 * (i as f64 + 0.5)).sin() as f32)
                .collect(),
            kbd_long: kaiser_bessel(FRAME, 4.0),
            kbd_short: kaiser_bessel(SHORT, 6.0),
        }
    }
}

pub(crate) fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(Tables::new)
}

// ------------------------------------------------------------------------------- transform

/// A complex FFT of a power-of-two size, forward (e^-i).
///
/// The phone's is the textbook one: reorder by bit reversal, then stages of butterflies whose
/// distance doubles from 1. Here the same butterflies (the same two inputs, the same factor, the
/// same operations: the same bits) are done in an order that keeps equal factors, or neighbours,
/// together in every stage. The first stages run before the reordering: there the pairs that end
/// up next to each other are still half the array apart, and a whole run of pairs has one
/// factor. The later ones run after it, at a distance of sixteen or more. Two stages are done at
/// a time where there are two, so that the arrays are gone through half as often.
struct Fft {
    size: usize,
    /// The factors (cos, sin) of the early stages, two stages at a time: for each block in turn
    /// that of its butterflies in the first, then those of its halves in the second.
    early: [Vec<[(f32, f32); 3]>; EARLY / 2],
    reverse: Vec<u16>,
    /// The later stages' factors: of the single stage that an odd number of them starts with,
    late_one: Option<Factors>,
    /// and of each two after it: the first stage's, then the second's for the first half of its
    /// butterflies and for the other half.
    late: Vec<[Factors; 3]>,
    early_re: Vec<f32>,
    early_im: Vec<f32>,
}

/// Stages done before the reordering.
const EARLY: usize = 4;

/// The factors of neighbouring butterflies.
struct Factors {
    cos: Vec<f32>,
    sin: Vec<f32>,
}

fn reverse_bits(i: usize, bits: usize) -> usize {
    (0..bits).fold(0, |r, b| r | ((i >> b) & 1) << (bits - 1 - b))
}

impl Fft {
    /// `size` is at least 64.
    fn new(size: usize) -> Self {
        let bits = size.trailing_zeros() as usize;
        // The factor of butterfly `k` of a block in stage `s`.
        let factor = |s: usize, k: usize| {
            let angle = 2.0 * PI * (k * (size >> (s + 1))) as f64 / size as f64;
            (angle.cos() as f32, angle.sin() as f32)
        };
        let factors = |s: usize, range: std::ops::Range<usize>| {
            let (cos, sin) = range.map(|k| factor(s, k)).unzip();
            Factors { cos, sin }
        };
        let odd = (bits - EARLY) % 2;
        Fft {
            size,
            early: std::array::from_fn(|i| {
                let s = 2 * i;
                (0..1usize << s)
                    .map(|block| {
                        [
                            factor(s, reverse_bits(block, s)),
                            factor(s + 1, reverse_bits(2 * block, s + 1)),
                            factor(s + 1, reverse_bits(2 * block + 1, s + 1)),
                        ]
                    })
                    .collect()
            }),
            reverse: (0..size).map(|i| reverse_bits(i, bits) as u16).collect(),
            late_one: (odd == 1).then(|| factors(EARLY, 0..1 << EARLY)),
            late: (EARLY + odd..bits)
                .step_by(2)
                .map(|s| {
                    let n = 1 << s;
                    [
                        factors(s, 0..n),
                        factors(s + 1, 0..n),
                        factors(s + 1, n..2 * n),
                    ]
                })
                .collect(),
            early_re: vec![0.0; size],
            early_im: vec![0.0; size],
        }
    }

    /// The transform of what is in `early_re` and `early_im`.
    fn run(&mut self, re: &mut [f32], im: &mut [f32]) {
        for (i, factors) in self.early.iter().enumerate() {
            let block = self.size >> (2 * i);
            let blocks = self.early_re.chunks_exact_mut(block);
            for ((r, i), &[f, f0, f1]) in blocks
                .zip(self.early_im.chunks_exact_mut(block))
                .zip(factors)
            {
                let ((ra, rb, rc, rd), (ia, ib, ic, id)) = (quarters(r), quarters(i));
                early_pair(ra, rb, rc, rd, ia, ib, ic, id, [f, f0, f1]);
            }
        }
        for ((r, i), &from) in re.iter_mut().zip(im.iter_mut()).zip(&self.reverse) {
            *r = self.early_re[from as usize];
            *i = self.early_im[from as usize];
        }
        if let Some(f) = &self.late_one {
            let span = f.cos.len();
            for (r, i) in re
                .chunks_exact_mut(2 * span)
                .zip(im.chunks_exact_mut(2 * span))
            {
                let ((ra, rb), (ia, ib)) = (r.split_at_mut(span), i.split_at_mut(span));
                late_single(ra, rb, ia, ib, f);
            }
        }
        for [f, f0, f1] in &self.late {
            let span = f.cos.len();
            for (r, i) in re
                .chunks_exact_mut(4 * span)
                .zip(im.chunks_exact_mut(4 * span))
            {
                let ((ra, rb, rc, rd), (ia, ib, ic, id)) = (quarters(r), quarters(i));
                late_pair(ra, rb, rc, rd, ia, ib, ic, id, [f, f0, f1]);
            }
        }
    }
}

type Quarters<'a> = (&'a mut [f32], &'a mut [f32], &'a mut [f32], &'a mut [f32]);

// The kernels are functions of their own, with every slice an argument of its own, so that the
// compiler knows the slices to be apart from each other; they cut them to one length first. With
// neither overlap nor bounds to check it makes vector loops of them.

/// Two stages before the reordering: quarters 0 and 2, 1 and 3 meet in the first (factor `f`),
/// 0 and 1 (`f0`), 2 and 3 (`f1`) in the second.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn early_pair(
    ra: &mut [f32],
    rb: &mut [f32],
    rc: &mut [f32],
    rd: &mut [f32],
    ia: &mut [f32],
    ib: &mut [f32],
    ic: &mut [f32],
    id: &mut [f32],
    [f, f0, f1]: [(f32, f32); 3],
) {
    let n = ra.len();
    let (rb, rc, rd) = (&mut rb[..n], &mut rc[..n], &mut rd[..n]);
    let (ia, ib) = (&mut ia[..n], &mut ib[..n]);
    let (ic, id) = (&mut ic[..n], &mut id[..n]);
    for k in 0..n {
        let (ra0, rc0, ia0, ic0) = butterfly(ra[k], rc[k], ia[k], ic[k], f.0, f.1);
        let (rb0, rd0, ib0, id0) = butterfly(rb[k], rd[k], ib[k], id[k], f.0, f.1);
        (ra[k], rb[k], ia[k], ib[k]) = butterfly(ra0, rb0, ia0, ib0, f0.0, f0.1);
        (rc[k], rd[k], ic[k], id[k]) = butterfly(rc0, rd0, ic0, id0, f1.0, f1.1);
    }
}

/// One stage after the reordering.
#[inline(never)]
fn late_single(ra: &mut [f32], rb: &mut [f32], ia: &mut [f32], ib: &mut [f32], f: &Factors) {
    let n = ra.len();
    let (rb, ia, ib) = (&mut rb[..n], &mut ia[..n], &mut ib[..n]);
    let (cos, sin) = (&f.cos[..n], &f.sin[..n]);
    for k in 0..n {
        (ra[k], rb[k], ia[k], ib[k]) = butterfly(ra[k], rb[k], ia[k], ib[k], cos[k], sin[k]);
    }
}

/// Two stages after the reordering: quarters 0 and 1, 2 and 3 meet in the first (factors `f`),
/// 0 and 2 (`f0`), 1 and 3 (`f1`) in the second.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn late_pair(
    ra: &mut [f32],
    rb: &mut [f32],
    rc: &mut [f32],
    rd: &mut [f32],
    ia: &mut [f32],
    ib: &mut [f32],
    ic: &mut [f32],
    id: &mut [f32],
    [f, f0, f1]: [&Factors; 3],
) {
    let n = ra.len();
    let (rb, rc, rd) = (&mut rb[..n], &mut rc[..n], &mut rd[..n]);
    let (ia, ib) = (&mut ia[..n], &mut ib[..n]);
    let (ic, id) = (&mut ic[..n], &mut id[..n]);
    let (c, s) = (&f.cos[..n], &f.sin[..n]);
    let (c0, s0) = (&f0.cos[..n], &f0.sin[..n]);
    let (c1, s1) = (&f1.cos[..n], &f1.sin[..n]);
    for k in 0..n {
        let (ra0, rb0, ia0, ib0) = butterfly(ra[k], rb[k], ia[k], ib[k], c[k], s[k]);
        let (rc0, rd0, ic0, id0) = butterfly(rc[k], rd[k], ic[k], id[k], c[k], s[k]);
        (ra[k], rc[k], ia[k], ic[k]) = butterfly(ra0, rc0, ia0, ic0, c0[k], s0[k]);
        (rb[k], rd[k], ib[k], id[k]) = butterfly(rb0, rd0, ib0, id0, c1[k], s1[k]);
    }
}

fn quarters(v: &mut [f32]) -> Quarters<'_> {
    let half = v.len() / 2;
    let (ab, cd) = v.split_at_mut(half);
    let (a, b) = ab.split_at_mut(half / 2);
    let (c, d) = cd.split_at_mut(half / 2);
    (a, b, c, d)
}

/// (re a, re b, im a, im b) after one butterfly.
#[inline(always)]
fn butterfly(ra: f32, rb: f32, ia: f32, ib: f32, c: f32, s: f32) -> (f32, f32, f32, f32) {
    let tr = rb * c + ib * s;
    let ti = ib * c - rb * s;
    (ra + tr, ra - tr, ia + ti, ia - ti)
}

/// The inverse MDCT of the standard for `half` coefficients: 2 * half samples,
/// x[n] = scale * sum X[k] cos(pi / half * (n + 1/2 + half/2) * (k + 1/2)), through a type-IV
/// DCT.
pub(crate) struct Imdct {
    half: usize,
    fft: Fft,
    cos: Vec<f32>,
    sin: Vec<f32>,
    post_cos: Vec<f32>,
    post_sin: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    dct: Vec<f32>,
}

impl Imdct {
    pub(crate) fn new(half: usize) -> Self {
        let q = half / 2;
        let mut m = Imdct {
            half,
            fft: Fft::new(q),
            cos: vec![0.0; q],
            sin: vec![0.0; q],
            post_cos: vec![0.0; q],
            post_sin: vec![0.0; q],
            re: vec![0.0; q],
            im: vec![0.0; q],
            dct: vec![0.0; half],
        };
        for k in 0..q {
            let angle = PI * (4 * k + 1) as f64 / (4.0 * half as f64);
            m.cos[k] = angle.cos() as f32;
            m.sin[k] = angle.sin() as f32;
            m.post_cos[k] = (PI * k as f64 / half as f64).cos() as f32;
            m.post_sin[k] = (PI * k as f64 / half as f64).sin() as f32;
        }
        m
    }

    pub(crate) fn run(&mut self, input: &[f32], out: &mut [f32], scale: f32) {
        let m = self.half;
        let q = m / 2;
        let (input, out) = (&input[..m], &mut out[..2 * m]);
        // a = input[2k], b = input[m - 1 - 2k].
        for ((a, b), pair) in self
            .re
            .iter_mut()
            .zip(self.im.iter_mut().rev())
            .zip(input.as_chunks::<2>().0)
        {
            [*a, *b] = *pair;
        }
        let factors = self.cos.iter().zip(&self.sin);
        for ((((re, im), &a), &b), (&c, &s)) in self
            .fft
            .early_re
            .iter_mut()
            .zip(self.fft.early_im.iter_mut())
            .zip(&self.re)
            .zip(&self.im)
            .zip(factors)
        {
            *re = a * c + b * s;
            *im = b * c - a * s;
        }
        self.fft.run(&mut self.re, &mut self.im);
        let factors = self.post_cos.iter().zip(&self.post_sin);
        for ((re, im), (&c, &s)) in self.re.iter_mut().zip(self.im.iter_mut()).zip(factors) {
            let (a, b) = (*re, *im);
            *re = (a * c + b * s) * scale;
            *im = -(b * c - a * s) * scale;
        }
        // The even values from the front, the odd ones from the back.
        for ((pair, &even), &odd) in self
            .dct
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(&self.re)
            .zip(self.im.iter().rev())
        {
            *pair = [even, odd];
        }
        out[..q].copy_from_slice(&self.dct[q..]);
        for (o, &d) in out[q..m + q].iter_mut().zip(self.dct.iter().rev()) {
            *o = -d;
        }
        for (o, &d) in out[m + q..].iter_mut().zip(&self.dct) {
            *o = -d;
        }
    }
}

// ---------------------------------------------------------------------------------- syntax

#[derive(Clone, Copy)]
pub(crate) struct Tns {
    pub filters: [i32; 8],
    pub length: [[i32; 4]; 8],
    pub order: [[i32; 4]; 8],
    pub direction: [[i32; 4]; 8],
    pub coefficient: [[[f32; TNS_MAX_ORDER_LONG]; 4]; 8],
}

impl Default for Tns {
    fn default() -> Self {
        Tns {
            filters: [0; 8],
            length: [[0; 4]; 8],
            order: [[0; 4]; 8],
            direction: [[0; 4]; 8],
            coefficient: [[[0.0; TNS_MAX_ORDER_LONG]; 4]; 8],
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Ics {
    pub sequence: i32,
    pub shape: i32,
    pub max_sfb: i32,
    pub windows: i32,
    pub groups: i32,
    pub group_length: [i32; 8],
    pub swb_count: i32,
    pub swb: &'static [i16],
    pub global_gain: i32,
    pub book: [[u8; MAX_SFB]; 8],
    pub scalefactor: [[i16; MAX_SFB]; 8],
    pub pulse_present: bool,
    pub tns_present: bool,
    pub pulse_count: i32,
    pub pulse_start: i32,
    pub pulse_offset: [i32; 4],
    pub pulse_amp: [i32; 4],
    pub tns: Tns,
}

impl Default for Ics {
    fn default() -> Self {
        Ics {
            sequence: ONLY_LONG,
            shape: 0,
            max_sfb: 0,
            windows: 1,
            groups: 1,
            group_length: [1, 0, 0, 0, 0, 0, 0, 0],
            swb_count: 0,
            swb: &SWB_OFFSET_1024_48,
            global_gain: 0,
            book: [[0; MAX_SFB]; 8],
            scalefactor: [[0; MAX_SFB]; 8],
            pulse_present: false,
            tns_present: false,
            pulse_count: 0,
            pulse_start: 0,
            pulse_offset: [0; 4],
            pulse_amp: [0; 4],
            tns: Tns::default(),
        }
    }
}

pub(crate) struct Channel {
    pub ics: Ics,
    pub coefficient: [f32; FRAME],
    pub overlap: [f32; FRAME],
    pub time: [f32; FRAME],
    pub previous_shape: i32,
    pub noise_seed: [[u32; MAX_SFB]; 8],
}

impl Channel {
    pub(crate) fn new() -> Self {
        Channel {
            ics: Ics::default(),
            coefficient: [0.0; FRAME],
            overlap: [0.0; FRAME],
            time: [0.0; FRAME],
            previous_shape: 0,
            noise_seed: [[0; MAX_SFB]; 8],
        }
    }
}

pub(crate) fn read_ics_info(bits: &mut BitReader, ics: &mut Ics, rate_index: i32) -> bool {
    bits.read(1);
    ics.sequence = bits.read_i(2);
    ics.shape = bits.read_i(1);
    let table_index = if rate_index > 11 { 11 } else { rate_index } as usize;
    if ics.sequence == EIGHT_SHORT {
        ics.max_sfb = bits.read_i(4);
        let grouping = bits.read(7);
        ics.windows = 8;
        ics.groups = 1;
        ics.group_length[0] = 1;
        for i in 0..7 {
            if grouping & (1u32 << (6 - i)) != 0 {
                ics.group_length[(ics.groups - 1) as usize] += 1;
            } else {
                ics.group_length[ics.groups as usize] = 1;
                ics.groups += 1;
            }
        }
        ics.swb = swb_short(table_index);
        ics.swb_count = SWB_SHORT_WINDOW_COUNT[table_index] as i32;
    } else {
        ics.max_sfb = bits.read_i(6);
        if bits.read(1) != 0 {
            return false; // prediction: not part of the Low Complexity object type
        }
        ics.windows = 1;
        ics.groups = 1;
        ics.group_length[0] = 1;
        ics.swb = swb_long(table_index);
        ics.swb_count = SWB_LONG_WINDOW_COUNT[table_index] as i32;
    }
    ics.max_sfb <= ics.swb_count && !bits.overrun()
}

pub(crate) fn read_sections(bits: &mut BitReader, ics: &mut Ics) -> bool {
    let length_bits = if ics.sequence == EIGHT_SHORT { 3 } else { 5 };
    let escape = (1 << length_bits) - 1;
    for g in 0..ics.groups as usize {
        let mut k = 0;
        while k < ics.max_sfb {
            let book = bits.read_i(4);
            if book == 12 {
                return false;
            }
            let mut length = 0;
            loop {
                let step = bits.read_i(length_bits);
                length += step;
                if bits.overrun() || length > ics.max_sfb {
                    return false;
                }
                if step != escape {
                    break;
                }
            }
            if length == 0 || k + length > ics.max_sfb {
                return false;
            }
            for _ in 0..length {
                ics.book[g][k as usize] = book as u8;
                k += 1;
            }
        }
    }
    true
}

pub(crate) fn read_scalefactors(bits: &mut BitReader, ics: &mut Ics) -> bool {
    let t = tables();
    let mut gain = ics.global_gain;
    let mut position = 0;
    let mut noise = ics.global_gain - 90;
    let mut first_noise = true;
    for g in 0..ics.groups as usize {
        for sfb in 0..ics.max_sfb as usize {
            let book = ics.book[g][sfb];
            let value = if book == ZERO_BOOK {
                0
            } else if book == INTENSITY_IN_BOOK || book == INTENSITY_OUT_BOOK {
                let Some(delta) = t.scalefactor.decode(bits) else {
                    return false;
                };
                position += delta[0] as i32 - 60;
                if !(-155..=100).contains(&position) {
                    return false;
                }
                position
            } else if book == NOISE_BOOK {
                if first_noise {
                    first_noise = false;
                    noise += bits.read_i(9) - 256;
                } else {
                    let Some(delta) = t.scalefactor.decode(bits) else {
                        return false;
                    };
                    noise += delta[0] as i32 - 60;
                }
                if !(-100..=155).contains(&noise) {
                    return false;
                }
                noise
            } else {
                let Some(delta) = t.scalefactor.decode(bits) else {
                    return false;
                };
                gain += delta[0] as i32 - 60;
                if !(0..=255).contains(&gain) {
                    return false;
                }
                gain
            };
            ics.scalefactor[g][sfb] = value as i16;
        }
    }
    !bits.overrun()
}

pub(crate) fn read_pulse(bits: &mut BitReader, ics: &mut Ics) -> bool {
    ics.pulse_count = bits.read_i(2) + 1;
    ics.pulse_start = bits.read_i(6);
    if ics.pulse_start >= ics.swb_count {
        return false;
    }
    for i in 0..ics.pulse_count as usize {
        ics.pulse_offset[i] = bits.read_i(5);
        ics.pulse_amp[i] = bits.read_i(4);
    }
    !bits.overrun()
}

pub(crate) fn read_tns(bits: &mut BitReader, ics: &mut Ics) -> bool {
    let is_short = ics.sequence == EIGHT_SHORT;
    let windows = ics.windows as usize;
    let tns = &mut ics.tns;
    for w in 0..windows {
        tns.filters[w] = bits.read_i(if is_short { 1 } else { 2 });
        if tns.filters[w] == 0 {
            continue;
        }
        let resolution = bits.read_i(1) + 3;
        for f in 0..tns.filters[w] as usize {
            tns.length[w][f] = bits.read_i(if is_short { 4 } else { 6 });
            let order = bits.read_i(if is_short { 3 } else { 5 });
            let max = if is_short {
                TNS_MAX_ORDER_SHORT
            } else {
                TNS_MAX_ORDER_LONG
            };
            if order > max as i32 {
                return false;
            }
            tns.order[w][f] = order;
            if order == 0 {
                continue;
            }
            tns.direction[w][f] = bits.read_i(1);
            let compress = bits.read_i(1);
            let width = resolution - compress;
            let positive = ((1i32 << (resolution - 1)) as f64 - 0.5) / (PI / 2.0);
            let negative = ((1i32 << (resolution - 1)) as f64 + 0.5) / (PI / 2.0);
            for i in 0..order as usize {
                let mut raw = bits.read_i(width as u32);
                if raw & (1 << (width - 1)) != 0 {
                    raw -= 1 << width;
                }
                let div = if raw >= 0 { positive } else { negative };
                tns.coefficient[w][f][i] = (raw as f64 / div).sin() as f32;
            }
        }
    }
    !bits.overrun()
}

/// Whether the values of spectral codebook `book` come without their signs.
fn is_unsigned(book: u8) -> bool {
    book == 3 || book == 4 || book >= 7
}

/// The coefficients of the codeword at the top of `word` with their signs, and the bits both
/// take. `None` when there is no codeword.
#[inline(always)]
fn read_code<const STEP: usize, const UNSIGNED: bool>(
    table: &SpectralTable,
    word: u64,
) -> Option<([i32; STEP], u32)> {
    let code = table.look_up(word)?;
    let mut signs = word << code.length;
    let mut v = [0i32; STEP];
    for (o, &x) in v.iter_mut().zip(&code.value) {
        let x = x as i32;
        *o = if UNSIGNED {
            // A value that is not 0 has a sign bit: all ones here when it is set.
            let some = x != 0;
            let minus = if some { (signs as i64 >> 63) as i32 } else { 0 };
            signs <<= some as u32;
            (x ^ minus) - minus
        } else {
            x
        };
    }
    Some((v, code.with_signs as u32))
}

/// Reads one band's coefficients of codebook `book` (1 to 11): the codewords, the signs and the
/// escapes all come from looks at the next 57 bits, two codewords from each where they are sure
/// to fit. It stops where it cannot go on so (near the end of the data, at bits that name no
/// codeword or an escape that is too long), and returns the coefficients it has read: a whole
/// number of codewords, the reader right after them.
#[inline]
fn read_band<const STEP: usize, const UNSIGNED: bool, const ESCAPE: bool>(
    bits: &mut BitReader,
    table: &SpectralTable,
    band: &mut [i32],
) -> usize {
    let escaped = |v: &[i32; STEP]| ESCAPE && v.iter().any(|x| x.unsigned_abs() == 16);
    let mut done = 0;
    while done < band.len() {
        // At most 16 bits of codeword and 4 signs, twice: 40; with escapes, one codeword of 12
        // bits, 2 signs and two escapes of 21: 56.
        let Some(word) = bits.peek() else {
            break;
        };
        let Some((mut v, mut taken)) = read_code::<STEP, UNSIGNED>(table, word) else {
            break;
        };
        if !escaped(&v) {
            if let Some(two) = band.get_mut(done..done + 2 * STEP) {
                if let Some((next, more)) = read_code::<STEP, UNSIGNED>(table, word << taken) {
                    if !escaped(&next) {
                        two[..STEP].copy_from_slice(&v);
                        two[STEP..].copy_from_slice(&next);
                        bits.take(taken + more);
                        done += 2 * STEP;
                        continue;
                    }
                }
            }
        } else {
            let mut rest = word << taken;
            let mut good = true;
            for x in v.iter_mut() {
                if x.unsigned_abs() != 16 {
                    continue;
                }
                let ones = rest.leading_ones();
                if ones > 8 {
                    good = false;
                    break;
                }
                rest <<= ones + 1;
                let magnitude = (1i32 << (ones + 4)) + (rest >> (60 - ones)) as i32;
                rest <<= ones + 4;
                taken += 2 * ones + 5;
                *x = if *x < 0 { -magnitude } else { magnitude };
            }
            if !good {
                break;
            }
        }
        let Some(one) = band.get_mut(done..done + STEP) else {
            break;
        };
        one.copy_from_slice(&v);
        bits.take(taken);
        done += STEP;
    }
    done
}

pub(crate) fn read_spectrum(bits: &mut BitReader, ics: &Ics, quantised: &mut [i32; FRAME]) -> bool {
    let t = tables();
    quantised.fill(0);
    let mut window = 0;
    for g in 0..ics.groups as usize {
        for sfb in 0..ics.max_sfb as usize {
            let book = ics.book[g][sfb];
            if book == ZERO_BOOK || book > ESCAPE_BOOK {
                continue;
            }
            let start = ics.swb[sfb] as usize;
            let width = ics.swb[sfb + 1] as usize - start;
            let step = if book < 5 { 4 } else { 2 };
            let is_unsigned = is_unsigned(book);
            let table = &t.spectral[book as usize - 1];
            for w in 0..ics.group_length[g] as usize {
                let base = if ics.sequence == EIGHT_SHORT {
                    (window + w) * SHORT
                } else {
                    0
                } + start;
                let band = &mut quantised[base..base + width];
                let mut k = match book {
                    1 | 2 => read_band::<4, false, false>(bits, table, band),
                    3 | 4 => read_band::<4, true, false>(bits, table, band),
                    5 | 6 => read_band::<2, false, false>(bits, table, band),
                    ESCAPE_BOOK => read_band::<2, true, true>(bits, table, band),
                    _ => read_band::<2, true, false>(bits, table, band),
                };
                // What is left, one bit at a time.
                while k < width {
                    let Some(value) = table.decode(bits) else {
                        return false;
                    };
                    let mut v = [0i32; 4];
                    for i in 0..step {
                        v[i] = value[i] as i32;
                    }
                    if is_unsigned {
                        for x in v.iter_mut().take(step) {
                            if *x != 0 && bits.bit() != 0 {
                                *x = -*x;
                            }
                        }
                    }
                    if book == ESCAPE_BOOK {
                        for x in v.iter_mut().take(2) {
                            if *x != 16 && *x != -16 {
                                continue;
                            }
                            let mut ones = 0;
                            while bits.bit() != 0 {
                                ones += 1;
                                if ones > 8 {
                                    return false;
                                }
                            }
                            let magnitude = (1i32 << (ones + 4)) + bits.read_i(ones + 4);
                            *x = if *x < 0 { -magnitude } else { magnitude };
                        }
                    }
                    let mut i = 0;
                    while i < step && k + i < width {
                        quantised[base + k + i] = v[i];
                        i += 1;
                    }
                    k += step;
                }
            }
        }
        window += ics.group_length[g] as usize;
    }
    !bits.overrun()
}

#[inline]
pub(crate) fn next_noise(seed: &mut u32) -> u32 {
    *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
    *seed
}

/// The left channel's books and noise seeds, for the right channel of a common-window pair.
pub(crate) type Correlated<'a> = (&'a [[u8; MAX_SFB]; 8], &'a [[u32; MAX_SFB]; 8]);

/// Inverse quantisation, scalefactors, pulses and perceptual noise substitution for one
/// channel. `correlated`: the left channel's book and noise seeds when this is the right
/// channel of a common-window pair.
pub(crate) fn reconstruct(
    channel: &mut Channel,
    quantised: &mut [i32; FRAME],
    seed: &mut u32,
    correlated: Option<Correlated>,
    ms_used: Option<&[u8; 8 * MAX_SFB]>,
) -> bool {
    let t = tables();
    let ics = &channel.ics;
    if ics.pulse_present {
        if ics.sequence == EIGHT_SHORT {
            return false;
        }
        let mut k = ics.swb[ics.pulse_start as usize] as i32;
        for i in 0..ics.pulse_count as usize {
            k += ics.pulse_offset[i];
            if k >= FRAME as i32 {
                return false;
            }
            let q = &mut quantised[k as usize];
            *q += if *q > 0 {
                ics.pulse_amp[i]
            } else {
                -ics.pulse_amp[i]
            };
        }
    }
    channel.coefficient.fill(0.0);
    let pow43: &[f32; 8192] = &t.pow43;
    let mut window = 0;
    for g in 0..ics.groups as usize {
        for sfb in 0..ics.max_sfb as usize {
            let book = ics.book[g][sfb];
            let start = ics.swb[sfb] as usize;
            let width = ics.swb[sfb + 1] as usize - start;
            if book == NOISE_BOOK {
                // The same noise in both channels where mid/side is flagged for a band that is
                // noise in both.
                let same = match (correlated, ms_used) {
                    (Some((books, _)), Some(ms)) => {
                        ms[g * MAX_SFB + sfb] != 0 && books[g][sfb] == NOISE_BOOK
                    }
                    _ => false,
                };
                let mut local = if same {
                    correlated.unwrap().1[g][sfb]
                } else {
                    *seed
                };
                channel.noise_seed[g][sfb] = local;
                let level = t.pow2quarter[(ics.scalefactor[g][sfb] as i32 + 256) as usize];
                for w in 0..ics.group_length[g] as usize {
                    let base = if ics.sequence == EIGHT_SHORT {
                        (window + w) * SHORT
                    } else {
                        0
                    } + start;
                    let out = &mut channel.coefficient[base..base + width];
                    let mut energy = 0.0f32;
                    for x in out.iter_mut() {
                        *x = next_noise(&mut local) as i32 as f32;
                        energy += *x * *x;
                    }
                    let scale = if energy > 0.0 {
                        level / energy.sqrt()
                    } else {
                        0.0
                    };
                    for x in out.iter_mut() {
                        *x *= scale;
                    }
                }
                if !same {
                    *seed = local;
                }
                continue;
            }
            if book == ZERO_BOOK || book > ESCAPE_BOOK {
                continue;
            }
            let gain = t.pow2quarter[(ics.scalefactor[g][sfb] as i32 - 100 + 256) as usize];
            for w in 0..ics.group_length[g] as usize {
                let base = if ics.sequence == EIGHT_SHORT {
                    (window + w) * SHORT
                } else {
                    0
                } + start;
                let out = &mut channel.coefficient[base..base + width];
                let band = &quantised[base..base + width];
                if band.iter().fold(0, |all, q| all | q.unsigned_abs()) >= 8192 {
                    return false;
                }
                for (o, &q) in out.iter_mut().zip(band) {
                    let value = pow43[q.unsigned_abs() as usize & 8191] * gain;
                    // The sign of `q` onto the value (which is not negative): `-value` below 0.
                    *o = f32::from_bits(value.to_bits() ^ (q as u32 & 0x8000_0000));
                }
            }
        }
        window += ics.group_length[g] as usize;
    }
    true
}

pub(crate) fn apply_stereo(
    left: &mut Channel,
    right: &mut Channel,
    ms_present: i32,
    ms_used: &[u8],
) {
    let t = tables();
    let ics = &right.ics;
    let mut window = 0;
    for g in 0..ics.groups as usize {
        for sfb in 0..ics.max_sfb as usize {
            let book_left = left.ics.book[g][sfb];
            let book_right = ics.book[g][sfb];
            let start = ics.swb[sfb] as usize;
            let width = ics.swb[sfb + 1] as usize - start;
            let used = ms_present != 0 && ms_used[g * MAX_SFB + sfb] != 0;
            for w in 0..ics.group_length[g] as usize {
                let base = if ics.sequence == EIGHT_SHORT {
                    (window + w) * SHORT
                } else {
                    0
                } + start;
                let l = &mut left.coefficient[base..base + width];
                let r = &mut right.coefficient[base..base + width];
                if book_right == INTENSITY_IN_BOOK || book_right == INTENSITY_OUT_BOOK {
                    let mut scale =
                        t.pow2quarter[(-(ics.scalefactor[g][sfb] as i32) + 256) as usize];
                    if book_right == INTENSITY_OUT_BOOK {
                        scale = -scale;
                    }
                    if ms_present == 1 && ms_used[g * MAX_SFB + sfb] != 0 {
                        scale = -scale;
                    }
                    for k in 0..width {
                        r[k] = l[k] * scale;
                    }
                } else if used && book_left < NOISE_BOOK && book_right < NOISE_BOOK {
                    for (l, r) in l.iter_mut().zip(r) {
                        (*l, *r) = (*l + *r, *l - *r);
                    }
                }
            }
        }
        window += ics.group_length[g] as usize;
    }
}

pub(crate) fn apply_tns(channel: &mut Channel, rate_index: i32) {
    let ics = &channel.ics;
    if !ics.tns_present {
        return;
    }
    let is_short = ics.sequence == EIGHT_SHORT;
    let table_index = if rate_index > 11 { 11 } else { rate_index } as usize;
    let max_band = if is_short {
        TNS_MAX_BANDS_SHORT[table_index]
    } else {
        TNS_MAX_BANDS_LONG[table_index]
    };
    let limit = if max_band < ics.max_sfb {
        max_band
    } else {
        ics.max_sfb
    };
    for w in 0..ics.windows as usize {
        let mut bottom = ics.swb_count;
        for f in 0..ics.tns.filters[w] as usize {
            let top = bottom;
            bottom = top - ics.tns.length[w][f];
            if bottom < 0 {
                bottom = 0;
            }
            let order = ics.tns.order[w][f] as usize;
            if order == 0 {
                continue;
            }
            // Reflection coefficients to the predictor's coefficients.
            let mut lpc = [0.0f32; TNS_MAX_ORDER_LONG + 1];
            let mut work = [0.0f32; TNS_MAX_ORDER_LONG + 1];
            lpc[0] = 1.0;
            for m in 1..=order {
                let reflection = ics.tns.coefficient[w][f][m - 1];
                for i in 1..m {
                    work[i] = lpc[i] + reflection * lpc[m - i];
                }
                lpc[1..m].copy_from_slice(&work[1..m]);
                lpc[m] = reflection;
            }
            let first = ics.swb[(if bottom < limit { bottom } else { limit }) as usize] as i32;
            let last = ics.swb[(if top < limit { top } else { limit }) as usize] as i32;
            let size = last - first;
            if size <= 0 {
                continue;
            }
            let offset = if is_short { w * SHORT } else { 0 };
            let spectrum = &mut channel.coefficient[offset..];
            let (mut at, step) = if ics.tns.direction[w][f] != 0 {
                (last - 1, -1i32)
            } else {
                (first, 1i32)
            };
            for m in 0..size as usize {
                let taps = if m < order { m } else { order };
                let mut value = spectrum[at as usize];
                for (i, &c) in lpc.iter().enumerate().take(taps + 1).skip(1) {
                    value -= c * spectrum[(at - i as i32 * step) as usize];
                }
                spectrum[at as usize] = value;
                at += step;
            }
        }
    }
}

pub(crate) fn read_channel(
    bits: &mut BitReader,
    channel: &mut Channel,
    common_window: bool,
    rate_index: i32,
    quantised: &mut [i32; FRAME],
) -> bool {
    let ics = &mut channel.ics;
    ics.global_gain = bits.read_i(8);
    if !common_window && !read_ics_info(bits, ics, rate_index) {
        return false;
    }
    if !read_sections(bits, ics) || !read_scalefactors(bits, ics) {
        return false;
    }
    ics.pulse_present = bits.read(1) != 0;
    if ics.pulse_present && !read_pulse(bits, ics) {
        return false;
    }
    ics.tns_present = bits.read(1) != 0;
    if ics.tns_present && !read_tns(bits, ics) {
        return false;
    }
    if bits.read(1) != 0 {
        return false; // gain control: not part of the Low Complexity object type
    }
    read_spectrum(bits, ics, quantised)
}

/// Windowing and overlap-add of one channel's coefficients into its 1024 time samples.
pub(crate) fn synthesise(
    c: &mut Channel,
    long_transform: &mut Imdct,
    short_transform: &mut Imdct,
    work: &mut [f32; 2 * FRAME],
    block: &mut [f32; 2 * SHORT],
) {
    let t = tables();
    let ics = &c.ics;
    let long_now: &[f32] = if ics.shape != 0 {
        &t.kbd_long
    } else {
        &t.sine_long
    };
    let long_before: &[f32] = if c.previous_shape != 0 {
        &t.kbd_long
    } else {
        &t.sine_long
    };
    let short_now: &[f32] = if ics.shape != 0 {
        &t.kbd_short
    } else {
        &t.sine_short
    };
    let short_before: &[f32] = if c.previous_shape != 0 {
        &t.kbd_short
    } else {
        &t.sine_short
    };
    let flat = (FRAME - SHORT) / 2; // 448
    if ics.sequence == EIGHT_SHORT {
        work.fill(0.0);
        for w in 0..8 {
            short_transform.run(
                &c.coefficient[w * SHORT..(w + 1) * SHORT],
                block,
                2.0f32 / (2 * SHORT) as f32 / 32768.0,
            );
            let rising = if w == 0 { short_before } else { short_now };
            let out = &mut work[flat + w * SHORT..flat + w * SHORT + 2 * SHORT];
            for n in 0..SHORT {
                out[n] += block[n] * rising[n];
                out[SHORT + n] += block[SHORT + n] * short_now[SHORT - 1 - n];
            }
        }
    } else {
        long_transform.run(&c.coefficient, work, 2.0f32 / (2 * FRAME) as f32 / 32768.0);
        if ics.sequence == LONG_STOP {
            work[..flat].fill(0.0);
            for n in 0..SHORT {
                work[flat + n] *= short_before[n];
            }
        } else {
            for (w, &x) in work.iter_mut().zip(long_before) {
                *w *= x;
            }
        }
        if ics.sequence == LONG_START {
            for n in 0..SHORT {
                work[FRAME + flat + n] *= short_now[SHORT - 1 - n];
            }
            work[FRAME + flat + SHORT..FRAME + flat + SHORT + flat].fill(0.0);
        } else {
            for (w, &x) in work[FRAME..].iter_mut().zip(long_now.iter().rev()) {
                *w *= x;
            }
        }
    }
    for n in 0..FRAME {
        c.time[n] = c.overlap[n] + work[n];
        c.overlap[n] = work[FRAME + n];
    }
    c.previous_shape = ics.shape;
}

// --------------------------------------------------------------------------------- decoder

/// Why `decode` gave no sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    /// `configure` has not taken a configuration.
    NotConfigured,
    /// The access unit is damaged (or would overflow); its frame is silence.
    Damaged,
}

/// Most elements one coupling channel element couples into (`num_coupled_elements` is 3 bits).
const MAX_COUPLED: usize = 8;
/// Most gain element lists: two per coupled channel pair.
const MAX_GAIN_LISTS: usize = 2 * MAX_COUPLED;
/// Distinct coupling channel elements an access unit may carry: one per element_instance_tag.
const MAX_COUPLING: usize = 16;

/// One element a coupling channel element couples into, and the gain element list of each of its
/// channels that is coupled.
#[derive(Clone, Copy, Default)]
pub(crate) struct CouplingTarget {
    /// `cc_target_is_cpe`: a channel pair element, else a single channel element.
    pub pair: bool,
    /// `cc_target_tag_select`
    pub tag: u8,
    /// The gain element list of the (first / only) channel, if it is coupled.
    pub left: Option<u8>,
    /// The gain element list of a pair's second channel, if it is coupled.
    pub right: Option<u8>,
}

/// A coupling_channel_element (ISO/IEC 14496-3, syntax 4.4.2.1, decoding 4.6.8.3): its own
/// channel, decoded as a single channel's would be (its own TNS included), its targets and the
/// gain of each target channel per window group and scalefactor band.
pub(crate) struct Coupling {
    pub channel: Channel,
    /// `ind_sw_cce_flag`: added to the targets' time signal after their filterbank, with one
    /// gain per target channel, rather than to their spectra.
    pub independent: bool,
    /// `cc_domain`: a dependently switched element is added after the targets' TNS (else
    /// before it).
    pub after_tns: bool,
    pub targets: [CouplingTarget; MAX_COUPLED],
    pub target_count: usize,
    /// `gain[list][group][sfb]` for lists 1 and on; list 0 is not sent and is 1.
    pub gain: [[[f32; MAX_SFB]; 8]; MAX_GAIN_LISTS],
    /// The common gain of each list (1 for list 0): the only gain of an independently switched
    /// element.
    pub common: [f32; MAX_GAIN_LISTS],
    /// The element came in this access unit.
    pub present: bool,
    /// An independently switched element whose time signal was made in the last frame: its
    /// overlap half is current.
    pub overlapping: bool,
}

impl Coupling {
    pub(crate) fn new() -> Self {
        Coupling {
            channel: Channel::new(),
            independent: false,
            after_tns: false,
            targets: [CouplingTarget::default(); MAX_COUPLED],
            target_count: 0,
            gain: [[[0.0; MAX_SFB]; 8]; MAX_GAIN_LISTS],
            common: [1.0; MAX_GAIN_LISTS],
            present: false,
            overlapping: false,
        }
    }

    /// The gain of `list` in window group `g`, band `sfb`.
    #[inline]
    pub(crate) fn gain(&self, list: u8, g: usize, sfb: usize) -> f32 {
        if list == 0 {
            1.0
        } else {
            self.gain[list as usize][g][sfb]
        }
    }
}

/// The gain a gain element `value` stands for: `cc_scale` to the power of minus the value, where
/// `cc_scale` is 2^(1/8), 2^(1/4), 2^(1/2) or 2 by `gain_element_scale`; with `signed` (the
/// element's `gain_element_sign`), the value's lowest bit is the sign (set: negative) and the
/// rest, shifted down, the exponent.
pub(crate) fn coupling_gain(value: i32, scale: u32, signed: bool) -> f32 {
    let (negative, exponent) = if signed {
        (value & 1 != 0, value >> 1)
    } else {
        (false, value)
    };
    let magnitude = 2.0f64.powf(-(exponent as f64) / (1u32 << (3 - scale)) as f64) as f32;
    if negative {
        -magnitude
    } else {
        magnitude
    }
}

/// Reads the rest of a coupling_channel_element (after its element_instance_tag) into `cc`: its
/// targets, its own channel (reconstructed, its TNS applied) and the gain element lists.
///
/// The gain element lists are sent for lists 1 and on: list 0, the first coupled channel's, is 1
/// in every band. A list's gain is either one common gain element, or one DPCM gain element per
/// band whose book is not the zero book, summed from 0 across the window groups and bands. A
/// common gain element is taken without a sign even where `gain_element_sign` is set; only the
/// band-wise gains carry one (as ffmpeg's decoder does; see the crate's coupling tests).
pub(crate) fn read_coupling(
    bits: &mut BitReader,
    cc: &mut Coupling,
    rate_index: i32,
    quantised: &mut [i32; FRAME],
    noise_seed: &mut u32,
) -> bool {
    let t = tables();
    cc.independent = bits.read(1) != 0;
    cc.target_count = bits.read(3) as usize + 1;
    let mut lists = 0u8;
    for target in cc.targets.iter_mut().take(cc.target_count) {
        target.pair = bits.read(1) != 0;
        target.tag = bits.read(4) as u8;
        let list = lists;
        lists += 1;
        if target.pair {
            let left = bits.read(1) != 0;
            let right = bits.read(1) != 0;
            (target.left, target.right) = match (left, right) {
                (true, true) => {
                    lists += 1;
                    (Some(list), Some(list + 1))
                }
                (true, false) => (Some(list), None),
                (false, true) => (None, Some(list)),
                // Neither flag: one gain element list is still sent for the pair, and it is
                // applied to both of its channels (as ffmpeg's decoder does).
                (false, false) => (Some(list), Some(list)),
            };
        } else {
            (target.left, target.right) = (Some(list), None);
        }
    }
    cc.after_tns = bits.read(1) != 0;
    let signed = bits.read(1) != 0;
    let scale = bits.read(2);
    if !read_channel(bits, &mut cc.channel, false, rate_index, quantised) {
        return false;
    }
    let ics = &cc.channel.ics;
    for list in 1..lists as usize {
        let common = cc.independent || bits.read(1) != 0;
        if common {
            let Some(delta) = t.scalefactor.decode(bits) else {
                return false;
            };
            let gain = coupling_gain(delta[0] as i32 - 60, scale, false);
            cc.common[list] = gain;
            for row in cc.gain[list].iter_mut().take(ics.groups as usize) {
                row[..ics.max_sfb as usize].fill(gain);
            }
            continue;
        }
        cc.common[list] = 0.0;
        let mut value = 0i32;
        for g in 0..ics.groups as usize {
            for sfb in 0..ics.max_sfb as usize {
                if ics.book[g][sfb] == ZERO_BOOK {
                    cc.gain[list][g][sfb] = 0.0;
                    continue;
                }
                let Some(delta) = t.scalefactor.decode(bits) else {
                    return false;
                };
                value += delta[0] as i32 - 60;
                cc.gain[list][g][sfb] = coupling_gain(value, scale, signed);
            }
        }
    }
    if bits.overrun() || !reconstruct(&mut cc.channel, quantised, noise_seed, None, None) {
        return false;
    }
    apply_tns(&mut cc.channel, rate_index);
    true
}

/// Adds a dependently switched coupling channel's spectrum to `target`'s at the gains of its gain
/// element list `list`, band by band over the coupling channel's window groups and bands
/// (ISO/IEC 14496-3, 4.6.8.3). False
/// when the two are not on the same grid of windows (one in eight short windows, the other not).
pub(crate) fn couple_spectrum(cc: &Coupling, list: u8, target: &mut Channel) -> bool {
    let ics = &cc.channel.ics;
    if (ics.sequence == EIGHT_SHORT) != (target.ics.sequence == EIGHT_SHORT) {
        return false;
    }
    let mut window = 0;
    for g in 0..ics.groups as usize {
        for sfb in 0..ics.max_sfb as usize {
            if ics.book[g][sfb] == ZERO_BOOK {
                continue;
            }
            let gain = cc.gain(list, g, sfb);
            let start = ics.swb[sfb] as usize;
            let end = ics.swb[sfb + 1] as usize;
            for w in 0..ics.group_length[g] as usize {
                let base = if ics.sequence == EIGHT_SHORT {
                    (window + w) * SHORT
                } else {
                    0
                };
                for k in base + start..base + end {
                    target.coefficient[k] += gain * cc.channel.coefficient[k];
                }
            }
        }
        window += ics.group_length[g] as usize;
    }
    true
}

/// The first channel of the element a coupling channel element's `target` names: the first
/// element of the access unit of its kind (single or pair) that carried its tag. `None` when no
/// such element came: the target is passed over (a coupling channel may name elements of another
/// programme).
fn coupled_slot(
    program: &Program,
    filled: &[bool],
    slot_tag: &[u8],
    target: &CouplingTarget,
) -> Option<usize> {
    let kind = if target.pair {
        Kind::Pair
    } else {
        Kind::Single
    };
    program
        .slots
        .iter()
        .enumerate()
        .find(|&(i, s)| s.kind == kind && filled[i] && slot_tag[i] == target.tag)
        .map(|(_, s)| s.first)
}

/// Element ids of a raw_data_block (ISO/IEC 14496-3 Table 4.85).
const ID_SCE: u32 = 0;
const ID_CPE: u32 = 1;
const ID_CCE: u32 = 2;
const ID_LFE: u32 = 3;
/// Spectral coefficients an LFE element may carry (see [`FrameDecoder::limit_lfe`]).
const LFE_LINES: usize = 12;
const ID_DSE: u32 = 4;
const ID_PCE: u32 = 5;
const ID_FIL: u32 = 6;
const ID_END: u32 = 7;

/// One AAC stream's decoder (`ljaac::Decoder`, extended): AAC-LC with 1024-sample frames in
/// mono, stereo and the multichannel configurations (or a program config element), with SBR
/// (HE-AAC, one SBR tool per channel element) and parametric stereo (HE-AAC v2, mono streams).
/// Mono and stereo decode exactly as the phone's decoder does.
pub struct FrameDecoder {
    config: StreamConfig,
    configured: bool,
    format_known: bool,
    doubled: bool,
    output_channels: usize,
    /// The channel elements and where they play; `None` until an in-band program config element
    /// names them.
    program: Option<Program>,
    /// The programme's channels, in element order.
    channel: Vec<Box<Channel>>,
    /// The coupling channel elements, by element_instance_tag, made when a tag first comes.
    coupling: Vec<Option<Box<Coupling>>>,
    /// The tags of this access unit's coupling channel elements, in the order they came.
    coupling_order: [u8; MAX_COUPLING],
    coupling_count: usize,
    long_transform: Imdct,
    short_transform: Imdct,
    /// One SBR tool per channel element (LFE included: it passes the core through the same
    /// filterbanks, so that every channel keeps the same delay), when the core's rate allows SBR.
    sbr: Vec<Sbr>,
    pub(crate) noise_seed: u32,
    ms_used: Box<[u8; 8 * MAX_SFB]>,
    quantised: Box<[i32; FRAME]>,
    window: Box<[f32; 2 * FRAME]>,
    block: Box<[f32; 2 * SHORT]>,
    sbr_out: Box<[[f32; 2 * FRAME]; 2]>,
    /// Per slot: the element came in this access unit; its SBR data came.
    filled: Vec<bool>,
    sbr_read: Vec<bool>,
    /// Per slot: the element_instance_tag its element carried in this access unit (what a
    /// coupling channel element names its targets by).
    slot_tag: Vec<u8>,
    /// Bits the last `decode` read, up to and including the END element.
    consumed_bits: usize,
    coupling_elements: u64,
}

impl Default for FrameDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameDecoder {
    pub fn new() -> Self {
        let mut d = FrameDecoder {
            config: StreamConfig::default(),
            configured: false,
            format_known: false,
            doubled: false,
            output_channels: 1,
            program: None,
            channel: Vec::new(),
            coupling: (0..MAX_COUPLING).map(|_| None).collect(),
            coupling_order: [0; MAX_COUPLING],
            coupling_count: 0,
            long_transform: Imdct::new(FRAME),
            short_transform: Imdct::new(SHORT),
            sbr: Vec::new(),
            noise_seed: NOISE_SEED,
            ms_used: Box::new([0; 8 * MAX_SFB]),
            quantised: Box::new([0; FRAME]),
            window: Box::new([0.0; 2 * FRAME]),
            block: Box::new([0.0; 2 * SHORT]),
            sbr_out: Box::new([[0.0; 2 * FRAME]; 2]),
            filled: Vec::new(),
            sbr_read: Vec::new(),
            slot_tag: Vec::new(),
            consumed_bits: 0,
            coupling_elements: 0,
        };
        d.reset();
        d
    }

    fn sbr_allowed(&self) -> bool {
        (8000..=48000).contains(&self.config.sample_rate)
    }

    /// Takes `program`: channel state and SBR tools for its elements, the output channel count.
    fn install(&mut self, program: Program) {
        let channels = program.channels();
        self.channel = (0..channels).map(|_| Box::new(Channel::new())).collect();
        self.sbr = if self.sbr_allowed() {
            let mono = program.is_mono();
            program
                .slots
                .iter()
                .filter_map(|s| Sbr::create(self.config.sample_rate, s.channels(), mono))
                .collect()
        } else {
            Vec::new()
        };
        self.filled = vec![false; program.slots.len()];
        self.sbr_read = vec![false; program.slots.len()];
        self.slot_tag = vec![0; program.slots.len()];
        // A mono stream with SBR always comes out as two channels: parametric stereo may start
        // with any frame, and many files with it name only SBR, or nothing.
        self.output_channels = if program.is_mono() && self.doubled {
            2
        } else {
            channels
        };
        self.program = Some(program);
    }

    /// Takes the stream of an AudioSpecificConfig. False when this decoder does not decode it.
    pub fn configure(&mut self, audio_specific_config: &[u8]) -> bool {
        self.configured = false;
        let Some(c) = config::parse(audio_specific_config) else {
            return false;
        };
        self.config = c;
        if c.sbr_signalled && !self.sbr_allowed() {
            return false;
        }
        // SBR that keeps the core's rate (the "downsampled" mode) is not taken: only the usual
        // doubling is.
        if c.sbr_signalled && c.extension_sample_rate != 2 * c.sample_rate {
            return false;
        }
        self.doubled = c.sbr_signalled;
        let program = match (c.channel_configuration, c.pce) {
            (0, Some(pce)) => Some(Program::from_pce(&pce)),
            (0, None) => None,
            (n, _) => Program::from_configuration(n),
        };
        if c.channel_configuration != 0 && program.is_none() {
            return false;
        }
        self.program = None;
        self.channel.clear();
        self.sbr.clear();
        self.output_channels = 0;
        if let Some(p) = program {
            self.install(p);
        }
        // Where the configuration says nothing either way, the first frame says whether SBR
        // data rides in its fill elements (it may, for a core of 24 kHz or less).
        let no_sbr =
            c.sbr_absent || !self.sbr_allowed() || (!c.sbr_signalled && c.sample_rate > 24000);
        self.format_known = (no_sbr || c.sbr_signalled) && self.program.is_some();
        self.configured = true;
        self.reset();
        true
    }

    /// Takes the programme `other` learnt from an in-band program config element, when this
    /// decoder has none yet (a second decoder over the same stream that will not see the access
    /// unit carrying it first, e.g. after a seek).
    pub fn adopt_program(&mut self, other: &FrameDecoder) {
        if self.program.is_none() && self.configured {
            if let Some(p) = other.program.clone() {
                self.install(p);
                self.format_known = other.format_known;
                self.doubled = other.doubled;
                if self.program.as_ref().is_some_and(Program::is_mono) && self.doubled {
                    self.output_channels = 2;
                }
            }
        }
    }

    /// The configuration [`configure`](Self::configure) took.
    pub fn stream_config(&self) -> &StreamConfig {
        &self.config
    }

    /// Whether output is at twice the core's rate (SBR).
    pub fn doubled_rate(&self) -> bool {
        self.doubled
    }

    /// Whether the high band is off until the stream's next SBR header (after a reset, or a
    /// frame without usable SBR data), in any channel element but LFE. Only for SBR streams.
    pub fn sbr_waiting_for_header(&self) -> bool {
        let Some(p) = self.program.as_ref() else {
            return false;
        };
        self.doubled
            && p.slots
                .iter()
                .zip(self.sbr.iter())
                .any(|(s, sbr)| s.kind != Kind::Lfe && sbr.waiting_for_header())
    }

    /// Whether the high band is off for want of a header that may lie before the place of the last
    /// [`forget_headers`](Self::forget_headers). False where [`sbr_waiting_for_header`] may be true
    /// but no earlier header helps: SBR data lost after a header, or none in the stream.
    ///
    /// [`sbr_waiting_for_header`]: Self::sbr_waiting_for_header
    pub fn sbr_wants_earlier_header(&self) -> bool {
        self.sbr_waiting_for_header() && self.sbr.iter().any(|s| s.wants_earlier_header())
    }

    /// Whether parametric stereo data has come (since the start or
    /// [`forget_headers`](Self::forget_headers)) but not yet the header it needs: the two channels
    /// are equal until it does. False for a stream without parametric stereo.
    pub fn stereo_waiting_for_header(&self) -> bool {
        self.sbr.iter().any(|s| s.stereo_waiting_for_header())
    }

    /// Output sample rate, as [`doubled_rate`](Self::doubled_rate) has it now.
    pub fn sample_rate(&self) -> u32 {
        (self.config.sample_rate * if self.doubled { 2 } else { 1 }) as u32
    }

    /// Output channels: 2 for a mono stream with SBR, which may carry parametric stereo; 0 while
    /// the programme is still to come in-band.
    pub fn channels(&self) -> usize {
        self.output_channels
    }

    /// Where the output channels play, in the desktop's canonical order (`lj_core`'s
    /// `channel_layout`); the conventional one for the count while no programme is known.
    pub fn channel_layout(&self) -> ChannelLayout {
        match self.program.as_ref() {
            Some(p) if p.channels() == self.output_channels => p.layout,
            _ => ChannelLayout::default_for(self.output_channels as u16),
        }
    }

    /// Samples per channel a frame decodes to: 1024, or 2048 with SBR.
    pub fn frame_samples(&self) -> usize {
        if self.doubled {
            2 * FRAME
        } else {
            FRAME
        }
    }

    /// Whether the first frame has been decoded, so that the values above no longer change.
    pub fn format_known(&self) -> bool {
        self.format_known
    }

    /// Whether the stream carried parametric stereo data so far.
    pub fn parametric_stereo(&self) -> bool {
        self.sbr.iter().any(|s| s.parametric_stereo())
    }

    /// Whether perceptual noise substitution has drawn from the stream's noise generator since
    /// the decoder was made. That generator runs through the whole stream and is not reset by
    /// [`reset`](Self::reset), so noise bands after a seek differ from a straight decode.
    pub fn noise_substituted(&self) -> bool {
        self.noise_seed != NOISE_SEED
    }

    /// Coupling channel elements decoded so far (each added to its target channels: see
    /// [`decode`](Self::decode)).
    pub fn coupling_elements(&self) -> u64 {
        self.coupling_elements
    }

    /// Bits the last [`decode`](Self::decode) read: up to and including the END element of a
    /// sound access unit (unspecified after a damaged one).
    pub fn consumed_bits(&self) -> usize {
        self.consumed_bits
    }

    /// Forgets the signal history, after a seek.
    pub fn reset(&mut self) {
        for c in self.channel.iter_mut() {
            c.overlap.fill(0.0);
            c.previous_shape = 0;
        }
        for s in self.sbr.iter_mut() {
            s.reset();
        }
        for cc in self.coupling.iter_mut().flatten() {
            cc.overlapping = false;
        }
    }

    /// Forgets which headers came and the parametric stereo parameters too, which
    /// [`reset`](Self::reset) keeps: they belong to the place the stream was left at.
    pub fn forget_headers(&mut self) {
        for s in self.sbr.iter_mut() {
            s.forget_headers();
        }
    }

    /// The slot an element of `kind` and `tag` fills in this access unit.
    /// The LFE element's band limit. From memory of ISO/IEC 13818-7 and 14496-3 (no copy of
    /// either is at hand, so this rests on memory, not the text): the LFE element has the
    /// syntax of a single channel element, with restrictions on the encoder: long windows only
    /// (enforced where the element is read: other windows damage the frame), and only its
    /// lowest 12 spectral coefficients may be non-zero, so max_sfb need only reach the band
    /// that holds coefficient 11. A stream that codes more bands is read to their end (the bit
    /// stream stays in step, and `max_sfb` is never past the rate's band count: the ICS info
    /// refuses that), and its lines from 12 up are dropped here, after TNS and coupling, before
    /// the filterbank: the LFE output is the one a conforming stream gives, and a stream that
    /// merely signals spare zero bands still plays.
    fn limit_lfe(&mut self) {
        let Some(program) = self.program.as_ref() else {
            return;
        };
        for slot in program.slots.iter().filter(|s| s.kind == Kind::Lfe) {
            if let Some(c) = self.channel.get_mut(slot.first) {
                c.coefficient[LFE_LINES..].fill(0.0);
            }
        }
    }

    fn slot(&self, kind: Kind, tag: u32) -> Option<Slot> {
        let p = self.program.as_ref()?;
        let i = p.slot_for(kind, tag as u8, &self.filled)?;
        Some(p.slots[i])
    }

    /// Decodes one access unit (a raw_data_block) to interleaved samples in the canonical
    /// channel order. `out` must hold [`MAX_OUTPUT`] values; `frame_samples() * channels()` of
    /// them are written. A damaged access unit gives `Err(Damaged)` and a frame of silence.
    ///
    /// Coupling channel elements (ISO/IEC 14496-3, 4.6.8.3) are applied once every element of
    /// the access unit has been read, so they may come before or after their targets. A target
    /// is the first single or pair element of the access unit with the tag the coupling element
    /// names; a tag no element carried is passed over. A dependently switched element is added
    /// to its targets' spectra, before their TNS or after it by its `cc_domain`, and must be on
    /// their grid of windows (long or eight short), else the frame is damaged. An independently
    /// switched element goes through a filterbank of its own and is added to its targets' time
    /// signal, which then goes through SBR with the rest of the target. Its overlap from one
    /// frame to the next is kept only while it comes in every frame (an access unit without it,
    /// a damaged one or a reset drops it). Two coupling elements of one tag in an access unit
    /// damage it.
    pub fn decode(&mut self, data: &[u8], out: &mut [f32]) -> Result<usize, FrameError> {
        if !self.configured {
            return Err(FrameError::NotConfigured);
        }
        let rate_index = self.config.sample_rate_index;
        let mut bits = BitReader::new(data);
        self.filled.fill(false);
        self.sbr_read.fill(false);
        self.coupling_count = 0;
        for cc in self.coupling.iter_mut().flatten() {
            cc.present = false;
        }
        // The element a fill element's SBR data belongs to: the channel element right before it.
        let mut last: Option<usize> = None;
        let mut failed = false;
        while !failed {
            let id = bits.read(3);
            if bits.overrun() {
                failed = true;
                break;
            }
            if id == ID_END {
                break;
            }
            if id == ID_SCE || id == ID_LFE {
                let tag = bits.read(4);
                let kind = if id == ID_LFE {
                    Kind::Lfe
                } else {
                    Kind::Single
                };
                let Some(slot) = self.slot(kind, tag) else {
                    failed = true;
                    break;
                };
                let c = &mut self.channel[slot.first];
                if !read_channel(&mut bits, c, false, rate_index, &mut self.quantised)
                    // The low-frequency channel has long windows only.
                    || (kind == Kind::Lfe && c.ics.sequence != ONLY_LONG)
                    || !reconstruct(c, &mut self.quantised, &mut self.noise_seed, None, None)
                {
                    failed = true;
                    break;
                }
                let index = self.index_of(slot);
                self.filled[index] = true;
                self.slot_tag[index] = tag as u8;
                last = Some(index);
            } else if id == ID_CPE {
                let tag = bits.read(4);
                let Some(slot) = self.slot(Kind::Pair, tag) else {
                    failed = true;
                    break;
                };
                let (head, tail) = self.channel.split_at_mut(slot.first + 1);
                let (l, r) = (&mut head[slot.first], &mut tail[0]);
                let common = bits.read(1) != 0;
                let mut ms_present = 0;
                self.ms_used.fill(0);
                if common {
                    if !read_ics_info(&mut bits, &mut l.ics, rate_index) {
                        failed = true;
                        break;
                    }
                    let keep = r.ics.tns;
                    r.ics = l.ics;
                    r.ics.tns = keep;
                    ms_present = bits.read_i(2);
                    if ms_present == 3 {
                        failed = true;
                        break;
                    }
                    for g in 0..l.ics.groups as usize {
                        for sfb in 0..l.ics.max_sfb as usize {
                            self.ms_used[g * MAX_SFB + sfb] = if ms_present == 2 {
                                1
                            } else if ms_present == 1 {
                                bits.read(1) as u8
                            } else {
                                0
                            };
                        }
                    }
                }
                if !read_channel(&mut bits, l, common, rate_index, &mut self.quantised)
                    || !reconstruct(l, &mut self.quantised, &mut self.noise_seed, None, None)
                {
                    failed = true;
                    break;
                }
                if !read_channel(&mut bits, r, common, rate_index, &mut self.quantised) {
                    failed = true;
                    break;
                }
                let correlated = if common {
                    Some((&l.ics.book, &l.noise_seed))
                } else {
                    None
                };
                if !reconstruct(
                    r,
                    &mut self.quantised,
                    &mut self.noise_seed,
                    correlated,
                    Some(&*self.ms_used),
                ) {
                    failed = true;
                    break;
                }
                // The stereo tools need both channels on one grid of windows and bands.
                if common {
                    apply_stereo(l, r, ms_present, &self.ms_used[..]);
                }
                let index = self.index_of(slot);
                self.filled[index] = true;
                self.slot_tag[index] = tag as u8;
                last = Some(index);
            } else if id == ID_CCE {
                let tag = bits.read(4) as usize;
                // Targets are named by tag, and so is the state an independently switched
                // element keeps: two elements of one tag in an access unit cannot both be meant.
                if self.coupling[tag].as_ref().is_some_and(|cc| cc.present) {
                    failed = true;
                    break;
                }
                let cc = self.coupling[tag].get_or_insert_with(|| Box::new(Coupling::new()));
                if !read_coupling(
                    &mut bits,
                    cc,
                    rate_index,
                    &mut self.quantised,
                    &mut self.noise_seed,
                ) {
                    failed = true;
                    break;
                }
                cc.present = true;
                self.coupling_order[self.coupling_count] = tag as u8;
                self.coupling_count += 1;
                self.coupling_elements += 1;
                last = None;
            } else if id == ID_DSE {
                bits.read(4);
                let aligned = bits.read(1) != 0;
                let mut count = bits.read_i(8);
                if count == 255 {
                    count += bits.read_i(8);
                }
                if aligned {
                    bits.align();
                }
                bits.skip(count as usize * 8);
            } else if id == ID_PCE {
                // In-band: it names the programme of a channel configuration 0 stream that has
                // none yet. Later ones (and any in a stream whose programme is known) are read
                // and passed over: the output's channels cannot change within a stream.
                let Some(pce) = config::read_pce(&mut bits) else {
                    failed = true;
                    break;
                };
                if self.program.is_none() && self.config.channel_configuration == 0 {
                    if pce.channels() == 0 || pce.channels() > config::MAX_CHANNELS {
                        failed = true;
                        break;
                    }
                    self.install(Program::from_pce(&pce));
                }
            } else if id == ID_FIL {
                let mut count = bits.read_i(4);
                if count == 15 {
                    count += bits.read_i(8) - 1;
                }
                if count > 0 {
                    let end = bits.position() + count as usize * 8;
                    let kind = bits.read(4);
                    if let Some(at) = last.filter(|&at| {
                        (kind == 13 || kind == 14) && !self.sbr_read[at] && at < self.sbr.len()
                    }) {
                        let wanted = self.doubled || !self.format_known;
                        if wanted {
                            self.sbr_read[at] = true;
                            self.sbr[at].parse(&mut bits, count as usize * 8 - 4, kind == 14);
                        }
                    }
                    if bits.position() > end {
                        failed = true;
                        break;
                    }
                    let p = bits.position();
                    bits.skip(end - p);
                }
            } else {
                failed = true;
            }
            if bits.overrun() {
                failed = true;
            }
        }
        self.consumed_bits = bits.position();
        // Every element of the programme must come.
        if self.program.is_none() || self.filled.iter().any(|&f| !f) {
            failed = true;
        }
        if !self.format_known && !failed {
            self.doubled = self.doubled || self.sbr_read.iter().any(|&r| r);
            self.format_known = true;
            if self.doubled && self.program.as_ref().is_some_and(Program::is_mono) {
                self.output_channels = 2;
            }
        }
        // Dependently switched coupling before TNS, TNS, dependently switched coupling after it
        // (ISO/IEC 14496-3, 4.6.8.3): with every element of the access unit read, wherever the
        // coupling channel elements came among them.
        if !failed {
            failed = !self.couple_spectra(false);
        }
        if !failed {
            for c in self.channel.iter_mut() {
                apply_tns(c, rate_index);
            }
            failed = !self.couple_spectra(true);
        }
        if !failed {
            self.limit_lfe();
        }
        let samples = self.frame_samples();
        let channels = self.output_channels;
        if failed {
            out[..samples * channels].fill(0.0);
            // What follows a damaged frame must not be overlapped with it.
            self.reset();
            return Err(FrameError::Damaged);
        }
        let program = self
            .program
            .as_ref()
            .expect("a decoded frame has a programme");
        let core_channels = program.channels();
        for ch in 0..core_channels {
            synthesise(
                &mut self.channel[ch],
                &mut self.long_transform,
                &mut self.short_transform,
                &mut self.window,
                &mut self.block,
            );
        }
        // Independently switched coupling: the coupling channel through its own filterbank,
        // added to its targets' time signal. That is the AAC core's output, which SBR takes in
        // (ISO/IEC 14496-3, 4.6.18): the coupled signal goes through the target's SBR tool like
        // the rest of the target channel.
        for i in 0..self.coupling_count {
            let Some(cc) = self.coupling[self.coupling_order[i] as usize].as_deref_mut() else {
                continue;
            };
            if !cc.independent {
                continue;
            }
            if !cc.overlapping {
                cc.channel.overlap.fill(0.0);
                cc.channel.previous_shape = 0;
            }
            synthesise(
                &mut cc.channel,
                &mut self.long_transform,
                &mut self.short_transform,
                &mut self.window,
                &mut self.block,
            );
            for t in &cc.targets[..cc.target_count] {
                let Some(first) = coupled_slot(program, &self.filled, &self.slot_tag, t) else {
                    continue;
                };
                for (offset, list) in [(0, t.left), (1, t.right)] {
                    let Some(list) = list else {
                        continue;
                    };
                    let gain = cc.common[list as usize];
                    let target = &mut self.channel[first + offset].time;
                    for n in 0..FRAME {
                        target[n] += gain * cc.channel.time[n];
                    }
                }
            }
        }
        for cc in self.coupling.iter_mut().flatten() {
            cc.overlapping = cc.present && cc.independent;
        }
        let mut sane = true;
        for ch in 0..core_channels {
            // A frame of valid syntax can still ask for a gain no sound has: its samples
            // overflow, and would stay in every filter that feeds back.
            for &x in self.channel[ch].time.iter() {
                if !(x.abs() < SANE_LEVEL) {
                    sane = false;
                }
            }
        }
        if !sane {
            out[..samples * channels].fill(0.0);
            self.reset();
            return Err(FrameError::Damaged);
        }
        if !self.doubled {
            for ch in 0..core_channels {
                let at = program.output[ch];
                let time = &self.channel[ch].time;
                for n in 0..FRAME {
                    out[n * channels + at] = time[n];
                }
            }
            return Ok(FRAME);
        }
        for (slot, sbr) in program.slots.iter().zip(self.sbr.iter_mut()) {
            let first = slot.first;
            let second = if slot.kind == Kind::Pair {
                first + 1
            } else {
                first
            };
            let produced = {
                let core: [&[f32; FRAME]; 2] =
                    [&self.channel[first].time, &self.channel[second].time];
                sbr.process(core, &mut self.sbr_out)
            };
            let wide = &self.sbr_out;
            if program.is_mono() {
                // The mono stream's two output channels (parametric stereo, or the same twice).
                for n in 0..2 * FRAME {
                    if channels == 2 {
                        out[2 * n] = wide[0][n];
                        out[2 * n + 1] = if produced == 2 {
                            wide[1][n]
                        } else {
                            wide[0][n]
                        };
                    } else {
                        out[n] = if produced == 2 {
                            0.5f32 * (wide[0][n] + wide[1][n])
                        } else {
                            wide[0][n]
                        };
                    }
                }
                continue;
            }
            for (k, &w) in wide.iter().enumerate().take(slot.channels()) {
                let at = program.output[first + k];
                for n in 0..2 * FRAME {
                    out[n * channels + at] = w[n];
                }
            }
        }
        // The same for what SBR made of it: an envelope can ask for any gain.
        for n in 0..2 * FRAME * channels {
            if !(out[n].abs() < SANE_LEVEL) {
                out[..samples * channels].fill(0.0);
                self.reset();
                return Err(FrameError::Damaged);
            }
        }
        Ok(2 * FRAME)
    }

    /// Adds every dependently switched coupling channel element of this access unit whose
    /// `cc_domain` is `after_tns` to its targets' spectra, in the order the elements came. False
    /// when one cannot be added (see [`couple_spectrum`]).
    fn couple_spectra(&mut self, after_tns: bool) -> bool {
        let Some(program) = self.program.as_ref() else {
            return false;
        };
        for i in 0..self.coupling_count {
            let Some(cc) = self.coupling[self.coupling_order[i] as usize].as_deref() else {
                continue;
            };
            if cc.independent || cc.after_tns != after_tns {
                continue;
            }
            for t in &cc.targets[..cc.target_count] {
                let Some(first) = coupled_slot(program, &self.filled, &self.slot_tag, t) else {
                    continue;
                };
                for (offset, list) in [(0, t.left), (1, t.right)] {
                    if let Some(list) = list {
                        if !couple_spectrum(cc, list, &mut self.channel[first + offset]) {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }

    /// The index of `slot` in the programme.
    fn index_of(&self, slot: Slot) -> usize {
        self.program
            .as_ref()
            .and_then(|p| p.slots.iter().position(|s| s.first == slot.first))
            .unwrap_or(0)
    }
}
