// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Parametric stereo (ISO/IEC 14496-3 subpart 8, 8.6.4): a line-by-line port of the phone
//! decoder's lj_aac_ps.cpp. The ps_data() syntax, the hybrid filterbank that splits the lowest
//! QMF bands further, the decorrelator and the mixing of the mono signal and its decorrelated
//! copy into two channels.

use std::f64::consts::PI;
use std::sync::OnceLock;

use crate::bits::BitReader;
use crate::core::cmax;
use crate::huffman::HuffTable;
use crate::sbr::{bands_with_sound, Row, SLOTS};
use crate::tables::*;
use crate::v4::V4;
use crate::wide::{every, widest, Lanes, Vector};

#[cfg(test)]
#[path = "ps_plain.rs"]
mod plain;

/// A complex number.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Cplx {
    re: f32,
    im: f32,
}

const ZERO: Cplx = Cplx { re: 0.0, im: 0.0 };
const ONE: Cplx = Cplx { re: 1.0, im: 0.0 };
/// Four in the stream, and one that holds the last values to the frame's end.
const MAX_ENVELOPES: usize = 5;
/// Stereo bands.
pub(crate) const MAX_BANDS: usize = 34;
/// Bands after the hybrid split: 32 + 59, or 10 + 61.
const MAX_SUB: usize = 91;
/// And with room to a multiple of four.
const SUB: usize = 92;
/// Bands the hybrid filters make, at most.
const SPLIT: usize = 32;
/// Bands that may have all-pass chains, with room.
const CHAINS: usize = 52;
/// Stereo bands with room.
const PARAMETERS: usize = 36;
/// QMF bands the hybrid filters may split.
pub(crate) const HYBRID_QMF: usize = 5;
const HYBRID_TAPS: usize = 13;
/// Slots the hybrid filters look ahead.
const HYBRID_DELAY: usize = 6;
/// All-pass links of the decorrelator.
const LINKS: usize = 3;
const LINK_DELAY: [usize; LINKS] = [3, 4, 5];
/// Slots of the chains that are kept: a power of two that divides a frame's, so that slot n of
/// every frame is at n modulo it.
const KEPT: usize = 8;
const LONG_DELAY: usize = 14;

const BAND_COUNT: [i32; 3] = [10, 20, 34];
const PHASE_COUNT: [i32; 3] = [5, 11, 17];

/// The layout of the bands for 20 or 34 stereo bands.
struct Layout {
    bands: usize,
    sub: usize,
    hybrid_qmf: usize,
    hybrid_sub: usize,
    allpass: usize,
    short_delay: usize,
    decay_cutoff: usize,
    phase_bands: usize,
    /// The stereo band of each band, and of the room after them the last one.
    parameter: [usize; SUB],
    mirrored: [bool; MAX_SUB],
    qmf_of: [usize; MAX_SUB],
    centre: [f64; MAX_SUB],
    /// Where the split bands of each QMF band end.
    split_ends: [usize; HYBRID_QMF],
    /// The stereo bands of the bands that are not split, each with where its own end.
    runs: Vec<(usize, usize)>,
}

fn make_layout(wide: bool) -> Layout {
    let mut l = Layout {
        bands: 0,
        sub: 0,
        hybrid_qmf: 0,
        hybrid_sub: 0,
        allpass: 0,
        short_delay: 0,
        decay_cutoff: 0,
        phase_bands: 0,
        parameter: [0; SUB],
        mirrored: [false; MAX_SUB],
        qmf_of: [0; MAX_SUB],
        centre: [0.0; MAX_SUB],
        split_ends: [0; HYBRID_QMF],
        runs: Vec::new(),
    };
    if !wide {
        const PARAMETER: [usize; 10] = [1, 0, 0, 1, 2, 3, 4, 5, 6, 7];
        const CENTRE: [f64; 10] = [
            -3.0 / 8.0,
            -1.0 / 8.0,
            1.0 / 8.0,
            3.0 / 8.0,
            5.0 / 8.0,
            7.0 / 8.0,
            5.0 / 4.0,
            7.0 / 4.0,
            9.0 / 4.0,
            11.0 / 4.0,
        ];
        const QMF: [usize; 10] = [0, 0, 0, 0, 0, 0, 1, 1, 2, 2];
        // QMF bands 3.. each on their own up to 8, then ever wider groups.
        const UPPER: [usize; 12] = [3, 4, 5, 6, 7, 8, 9, 11, 14, 18, 23, 35];
        l.bands = 20;
        l.sub = 71;
        l.hybrid_qmf = 3;
        l.hybrid_sub = 10;
        l.allpass = 30;
        l.short_delay = 42;
        l.decay_cutoff = 10;
        l.phase_bands = 11;
        for k in 0..10 {
            l.parameter[k] = PARAMETER[k];
            l.centre[k] = CENTRE[k];
            l.qmf_of[k] = QMF[k];
        }
        l.mirrored[0] = true;
        l.mirrored[1] = true;
        for k in 10..l.sub {
            let qmf = k - 10 + 3;
            let mut band = 8;
            for (i, &u) in UPPER.iter().enumerate() {
                if qmf >= u {
                    band = 8 + i;
                }
            }
            l.parameter[k] = band;
            l.centre[k] = qmf as f64 + 0.5;
            l.qmf_of[k] = qmf;
        }
    } else {
        const PARAMETER: [usize; 32] = [
            0, 1, 2, 3, 4, 5, 6, 6, 7, 2, 1, 0, 10, 10, 4, 5, 6, 7, 8, 9, 10, 11, 12, 9, 14, 11,
            12, 13, 14, 15, 16, 13,
        ];
        const CENTRE: [f64; 32] = [
            1.0 / 12.0,
            3.0 / 12.0,
            5.0 / 12.0,
            7.0 / 12.0,
            9.0 / 12.0,
            11.0 / 12.0,
            13.0 / 12.0,
            15.0 / 12.0,
            17.0 / 12.0,
            -5.0 / 12.0,
            -3.0 / 12.0,
            -1.0 / 12.0,
            17.0 / 8.0,
            19.0 / 8.0,
            5.0 / 8.0,
            7.0 / 8.0,
            9.0 / 8.0,
            11.0 / 8.0,
            13.0 / 8.0,
            15.0 / 8.0,
            9.0 / 4.0,
            11.0 / 4.0,
            13.0 / 4.0,
            7.0 / 4.0,
            17.0 / 4.0,
            11.0 / 4.0,
            13.0 / 4.0,
            15.0 / 4.0,
            17.0 / 4.0,
            19.0 / 4.0,
            21.0 / 4.0,
            15.0 / 4.0,
        ];
        const UPPER: [usize; 18] = [
            5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 21, 24, 27, 30, 33, 37, 41,
        ];
        l.bands = 34;
        l.sub = 91;
        l.hybrid_qmf = 5;
        l.hybrid_sub = 32;
        l.allpass = 50;
        l.short_delay = 62;
        l.decay_cutoff = 32;
        l.phase_bands = 17;
        for k in 0..32 {
            l.parameter[k] = PARAMETER[k];
            l.centre[k] = CENTRE[k];
            l.qmf_of[k] = if k < 12 {
                0
            } else if k < 20 {
                1
            } else {
                2 + (k - 20) / 4
            };
        }
        for k in 9..=13 {
            l.mirrored[k] = true;
        }
        for k in 32..l.sub {
            let qmf = k - 32 + 5;
            let mut band = 16;
            for (i, &u) in UPPER.iter().enumerate() {
                if qmf >= u {
                    band = 16 + i;
                }
            }
            l.parameter[k] = band;
            l.centre[k] = qmf as f64 + 0.5;
            l.qmf_of[k] = qmf;
        }
    }
    let last = l.parameter[l.sub - 1];
    l.parameter[l.sub..].fill(last);
    for k in 0..l.hybrid_sub {
        l.split_ends[l.qmf_of[k]] = k + 1;
    }
    for k in l.hybrid_sub..l.sub {
        match l.runs.last_mut() {
            Some((b, end)) if *b == l.parameter[k] => *end = k + 1,
            _ => l.runs.push((l.parameter[k], k + 1)),
        }
    }
    l
}

/// The hybrid filters of one QMF band: `count` bands (a multiple of four of them is made), each
/// 13 complex taps, [tap][band].
#[derive(Clone, Copy)]
struct HybridFilter {
    count: usize,
    tap: [Row<12>; HYBRID_TAPS],
    /// The two bands have real taps, and every other of them is zero but the middle one.
    real: bool,
}

/// Band q of `count` is the prototype moved to the centre (q + 1/2) / count of the sampling
/// rate.
fn complex_filter(half: &[f32; 7], count: usize) -> HybridFilter {
    let mut f = HybridFilter {
        count,
        tap: [Row::ZERO; HYBRID_TAPS],
        real: false,
    };
    for q in 0..count {
        for n in 0..HYBRID_TAPS {
            let g = half[if n <= 6 { n } else { 12 - n }] as f64;
            let angle = 2.0 * PI / count as f64 * (q as f64 + 0.5) * (n as i32 - 6) as f64;
            f.tap[n].re[q] = (g * angle.cos()) as f32;
            f.tap[n].im[q] = (g * angle.sin()) as f32;
        }
    }
    f
}

/// The two real bands: the prototype as it is, and moved to half the sampling rate.
fn real_filter(half: &[f32; 7]) -> HybridFilter {
    let mut f = HybridFilter {
        count: 2,
        tap: [Row::ZERO; HYBRID_TAPS],
        real: true,
    };
    for n in 0..HYBRID_TAPS {
        let g = half[if n <= 6 { n } else { 12 - n }];
        f.tap[n].re[0] = g;
        f.tap[n].re[1] = if n & 1 != 0 { -g } else { g };
    }
    f
}

/// The slots of a QMF band that its filters take: a frame's and those before and after it.
type FilterLine = Row<{ SLOTS + HYBRID_TAPS - 1 }>;

widest!(
    /// The bands of `f` in every slot of the frame.
    fn filter(f: &HybridFilter, line: &FilterLine, out: &mut [Row<12>; SLOTS]) = filter_in
);

#[inline(always)]
fn filter_in<V: Lanes>(f: &HybridFilter, line: &FilterLine, out: &mut [Row<12>; SLOTS]) {
    if f.real {
        return filter_real(f, line, out);
    }
    for (n, out) in out.iter_mut().enumerate() {
        let mut done = 0;
        while done < f.count {
            if f.count - done > 4 {
                filter_bands::<V>(f, line, n, done, out);
                done += 4 * V::FOURS;
            } else {
                filter_bands::<V4>(f, line, n, done, out);
                done += 4;
            }
        }
    }
}

/// [`filter_bands`] for a real filter: the products with zeros that it leaves out could change the
/// sign of a zero, no more.
#[inline(always)]
fn filter_real(f: &HybridFilter, line: &FilterLine, out: &mut [Row<12>; SLOTS]) {
    const TAPS: [usize; 7] = [1, 3, 5, 6, 7, 9, 11];
    let taps = TAPS.map(|n| V4::load(&f.tap[n].re.as_chunks().0[0]));
    for (n, out) in out.iter_mut().enumerate() {
        let (mut re, mut im) = (V4::splat(0.0), V4::splat(0.0));
        let (x_re, x_im) = (&line.re[n..n + HYBRID_TAPS], &line.im[n..n + HYBRID_TAPS]);
        for (t, n) in taps.iter().zip(TAPS) {
            re = re.add(t.mul(V4::splat(x_re[HYBRID_TAPS - 1 - n])));
            im = im.add(t.mul(V4::splat(x_im[HYBRID_TAPS - 1 - n])));
        }
        re.store(&mut out.re.as_chunks_mut().0[0]);
        im.store(&mut out.im.as_chunks_mut().0[0]);
    }
}

/// A register of bands from `at` on, over the taps' stretch of the line that starts at slot `n`.
#[inline(always)]
fn filter_bands<V: Lanes>(
    f: &HybridFilter,
    line: &FilterLine,
    n: usize,
    at: usize,
    out: &mut Row<12>,
) {
    let (mut re, mut im) = (V::splat(0.0), V::splat(0.0));
    let (x_re, x_im) = (&line.re[n..n + HYBRID_TAPS], &line.im[n..n + HYBRID_TAPS]);
    for (tap, (x_re, x_im)) in f.tap.iter().zip(x_re.iter().zip(x_im).rev()) {
        let (x_re, x_im) = (V::splat(*x_re), V::splat(*x_im));
        let t_re = V::load(&V::blocks(&tap.re[at..]).0[0]);
        let t_im = V::load(&V::blocks(&tap.im[at..]).0[0]);
        re = re.add(t_re.mul(x_re).sub(t_im.mul(x_im)));
        im = im.add(t_re.mul(x_im).add(t_im.mul(x_re)));
    }
    re.store(&mut V::blocks_mut(&mut out.re[at..]).0[0]);
    im.store(&mut V::blocks_mut(&mut out.im[at..]).0[0]);
}

/// The factors of the all-pass chains by band.
struct ChainFactors {
    /// The phase turn that leads into the chain.
    entry: Row<CHAINS>,
    /// Of each link: its fractional delay as a phase turn, and its decayed gain.
    link: [(Row<CHAINS>, [f32; CHAINS]); LINKS],
}

impl ChainFactors {
    fn new(l: &Layout) -> Self {
        const FRACTION: [f64; LINKS] = [0.43, 0.75, 0.347];
        const GAIN: [f32; LINKS] = [0.65143905753106, 0.56471812200776, 0.48954165955695];
        let turn = |fraction: f64| {
            let angle = |k: usize| -PI * fraction * l.centre[k];
            Row {
                re: std::array::from_fn(|k| angle(k).cos() as f32),
                im: std::array::from_fn(|k| angle(k).sin() as f32),
            }
        };
        let decay = |k: usize| {
            if k > l.decay_cutoff {
                cmax(0.0f32, 1.0f32 - 0.05f32 * (k - l.decay_cutoff) as f32)
            } else {
                1.0
            }
        };
        ChainFactors {
            entry: turn(0.39),
            link: std::array::from_fn(|m| {
                (
                    turn(FRACTION[m]),
                    std::array::from_fn(|k| GAIN[m] * decay(k)),
                )
            }),
        }
    }
}

/// h11, h12, h21 and h22 of 8.6.4.6.2.
type Amplitudes = [f32; 4];

const COHERENCE: [f64; 8] = [1.0, 0.937, 0.84118, 0.60092, 0.36764, 0.0, -0.589, -1.0];

/// For the ratio `c` of the levels left to right and the coherence `rho`.
fn amplitudes(second_kind: bool, c: f32, rho: f64) -> Amplitudes {
    let c = c as f64;
    if !second_kind {
        let c1 = (2.0 / (1.0 + c * c)).sqrt();
        let c2 = c * c1;
        let alpha = 0.5 * rho.acos();
        let beta = alpha * (c1 - c2) / 2.0f64.sqrt();
        [
            (c2 * (beta + alpha).cos()) as f32,
            (c1 * (beta - alpha).cos()) as f32,
            (c2 * (beta + alpha).sin()) as f32,
            (c1 * (beta - alpha).sin()) as f32,
        ]
    } else {
        let rho = if rho < 0.05 { 0.05 } else { rho };
        let alpha = 0.5 * (2.0 * c * rho).atan2(c * c - 1.0);
        let spread = c + 1.0 / c;
        let inner = 1.0 + (4.0 * rho * rho - 4.0) / (spread * spread);
        let mu = (if 0.0 < inner { inner } else { 0.0 }).sqrt();
        let gamma = ((1.0 - mu) / (1.0 + mu)).sqrt().atan();
        [
            (2.0f64.sqrt() * alpha.cos() * gamma.cos()) as f32,
            (2.0f64.sqrt() * alpha.sin() * gamma.cos()) as f32,
            (-2.0f64.sqrt() * alpha.sin() * gamma.sin()) as f32,
            (2.0f64.sqrt() * alpha.cos() * gamma.sin()) as f32,
        ]
    }
}

struct Tables {
    layout: [Layout; 2],
    narrow: [HybridFilter; 3],
    wide: [HybridFilter; 5],
    /// The all-pass chains of the two layouts.
    chains: [ChainFactors; 2],
    /// The mixing without phases, by whether it is the second kind, whether the levels are fine,
    /// and the indices of the level and the coherence.
    amplitudes: [[[[Amplitudes; 8]; 31]; 2]; 2],
    /// The turn by each quantised phase.
    turn: [Cplx; 8],
    iid_freq: HuffTable,
    iid_time: HuffTable,
    iid_fine_freq: HuffTable,
    iid_fine_time: HuffTable,
    icc_freq: HuffTable,
    icc_time: HuffTable,
    ipd_freq: HuffTable,
    ipd_time: HuffTable,
    opd_freq: HuffTable,
    opd_time: HuffTable,
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let layout = [make_layout(false), make_layout(true)];
        let chains = [ChainFactors::new(&layout[0]), ChainFactors::new(&layout[1])];
        const COARSE: [i32; 15] = [-25, -18, -14, -10, -7, -4, -2, 0, 2, 4, 7, 10, 14, 18, 25];
        const FINE: [i32; 31] = [
            -50, -45, -40, -35, -30, -25, -22, -19, -16, -13, -10, -8, -6, -4, -2, 0, 2, 4, 6, 8,
            10, 13, 16, 19, 22, 25, 30, 35, 40, 45, 50,
        ];
        let mut level = [[0.0f32; 31]; 2];
        for i in 0..15 {
            level[0][i] = 10.0f64.powf(COARSE[i] as f64 / 20.0) as f32;
        }
        for i in 0..31 {
            level[1][i] = 10.0f64.powf(FINE[i] as f64 / 20.0) as f32;
        }
        let amplitudes = |second| {
            level.map(|level| level.map(|c| COHERENCE.map(|rho| amplitudes(second, c, rho))))
        };
        Tables {
            layout,
            narrow: [
                complex_filter(&PS_P8_13_20, 8),
                real_filter(&PS_P2_13_20),
                real_filter(&PS_P2_13_20),
            ],
            wide: [
                complex_filter(&PS_P12_13_34, 12),
                complex_filter(&PS_P8_13_34, 8),
                complex_filter(&PS_P4_13_34, 4),
                complex_filter(&PS_P4_13_34, 4),
                complex_filter(&PS_P4_13_34, 4),
            ],
            chains,
            amplitudes: [amplitudes(false), amplitudes(true)],
            turn: std::array::from_fn(|i| {
                let angle = PI / 4.0 * i as f64;
                Cplx {
                    re: angle.cos() as f32,
                    im: angle.sin() as f32,
                }
            }),
            iid_freq: HuffTable::new(&PS_F_HUFF_IID_DEF),
            iid_time: HuffTable::new(&PS_T_HUFF_IID_DEF),
            iid_fine_freq: HuffTable::new(&PS_F_HUFF_IID_FINE),
            iid_fine_time: HuffTable::new(&PS_T_HUFF_IID_FINE),
            icc_freq: HuffTable::new(&PS_F_HUFF_ICC),
            icc_time: HuffTable::new(&PS_T_HUFF_ICC),
            ipd_freq: HuffTable::new(&PS_F_HUFF_IPD),
            ipd_time: HuffTable::new(&PS_T_HUFF_IPD),
            opd_freq: HuffTable::new(&PS_F_HUFF_OPD),
            opd_time: HuffTable::new(&PS_T_HUFF_OPD),
        }
    })
}

// Parameters come for 10, 20 or 34 bands; these bring one count to another, as the standard's
// tables have it.

pub(crate) fn spread10_to20(v: &mut [i8; MAX_BANDS]) {
    for b in (0..10).rev() {
        let x = v[b];
        v[2 * b + 1] = x;
        v[2 * b] = x;
    }
}

fn map20_to34(v: &mut [i8; MAX_BANDS]) {
    const FROM: [i8; 34] = [
        0, -1, 1, 2, -1, 3, 4, 4, 5, 5, 6, 7, 8, 8, 9, 9, 10, 11, 12, 13, 14, 14, 15, 15, 16, 16,
        17, 17, 18, 18, 18, 18, 19, 19,
    ];
    let input = *v;
    let mut out = [0i8; 34];
    for b in 0..34 {
        out[b] = if FROM[b] >= 0 {
            input[FROM[b] as usize]
        } else {
            0
        };
    }
    out[1] = ((input[0] as i32 + input[1] as i32) / 2) as i8;
    out[4] = ((input[2] as i32 + input[3] as i32) / 2) as i8;
    *v = out;
}

fn map34_to20(v: &mut [i8; MAX_BANDS]) {
    let i: [i32; 34] = v.map(|x| x as i32);
    let o: [i32; 20] = [
        (2 * i[0] + i[1]) / 3,
        (i[1] + 2 * i[2]) / 3,
        (2 * i[3] + i[4]) / 3,
        (i[4] + 2 * i[5]) / 3,
        (i[6] + i[7]) / 2,
        (i[8] + i[9]) / 2,
        i[10],
        i[11],
        (i[12] + i[13]) / 2,
        (i[14] + i[15]) / 2,
        i[16],
        i[17],
        i[18],
        i[19],
        (i[20] + i[21]) / 2,
        (i[22] + i[23]) / 2,
        (i[24] + i[25]) / 2,
        (i[26] + i[27]) / 2,
        (i[28] + i[29] + i[30] + i[31]) / 4,
        (i[32] + i[33]) / 2,
    ];
    for b in 0..20 {
        v[b] = o[b] as i8;
    }
}

/// `values` of `from` bands (10, 20 or 34) to `to` bands, in place; the array holds 34.
pub(crate) fn remap(values: &mut [i8; MAX_BANDS], from: i32, to: i32) {
    let mut from = from;
    if from == to {
        return;
    }
    if from == 10 {
        spread10_to20(values);
        from = 20;
    }
    if from == 20 && to == 34 {
        map20_to34(values);
    }
    if from == 34 {
        map34_to20(values);
        from = 20;
    }
    if from == 20 && to == 10 {
        for b in 0..10 {
            values[b] = values[2 * b];
        }
    }
}

/// The parameters of one envelope, as indices into the quantiser tables.
#[derive(Clone, Copy)]
struct Envelope {
    iid: [i8; MAX_BANDS],
    icc: [i8; MAX_BANDS],
    ipd: [i8; MAX_BANDS],
    opd: [i8; MAX_BANDS],
}

impl Default for Envelope {
    fn default() -> Self {
        Envelope {
            iid: [0; MAX_BANDS],
            icc: [0; MAX_BANDS],
            ipd: [0; MAX_BANDS],
            opd: [0; MAX_BANDS],
        }
    }
}

/// What the stream says about one frame, with every parameter on the frame's own count of
/// bands.
#[derive(Clone, Copy)]
struct Frame {
    /// 34 stereo bands, else 20.
    wide: bool,
    fine_levels: bool,
    mixing_b: bool,
    envelopes: usize,
    /// The slot each envelope's values are reached at.
    border: [i32; MAX_ENVELOPES],
    envelope: [Envelope; MAX_ENVELOPES],
}

impl Default for Frame {
    fn default() -> Self {
        Frame {
            wide: false,
            fine_levels: false,
            mixing_b: false,
            envelopes: 1,
            border: [SLOTS as i32 - 1, 0, 0, 0, 0],
            envelope: [Envelope::default(); MAX_ENVELOPES],
        }
    }
}

#[derive(Clone, Copy)]
struct Mix {
    h11: [Cplx; MAX_BANDS],
    h12: [Cplx; MAX_BANDS],
    h21: [Cplx; MAX_BANDS],
    h22: [Cplx; MAX_BANDS],
}

impl Default for Mix {
    fn default() -> Self {
        Mix {
            h11: [ZERO; MAX_BANDS],
            h12: [ZERO; MAX_BANDS],
            h21: [ZERO; MAX_BANDS],
            h22: [ZERO; MAX_BANDS],
        }
    }
}

/// What the stream's headers and its last envelope say.
#[derive(Clone, Copy)]
struct Stream {
    header_seen: bool,
    iid: bool,
    icc: bool,
    extension: bool,
    iid_mode: i32,
    icc_mode: i32,
    last: Envelope,
    last_iid_bands: i32,
    last_icc_bands: i32,
    last_phase_bands: i32,
    last_phases: bool,
}

impl Default for Stream {
    fn default() -> Self {
        Stream {
            header_seen: false,
            iid: false,
            icc: false,
            extension: false,
            iid_mode: 0,
            icc_mode: 0,
            last: Envelope::default(),
            last_iid_bands: 20,
            last_icc_bands: 20,
            last_phase_bands: 11,
            last_phases: false,
        }
    }
}

/// One parameter of one envelope: deltas along the bands or against `before`. `mask` wraps
/// phases around.
fn read_values(
    bits: &mut BitReader,
    code: &HuffTable,
    time: bool,
    before: &[i8; MAX_BANDS],
    now: &mut [i8; MAX_BANDS],
    count: i32,
    mask: i32,
) -> bool {
    for b in 0..count as usize {
        let Some(delta) = code.decode(bits) else {
            return false;
        };
        let base = if time {
            before[b] as i32
        } else if b > 0 {
            now[b - 1] as i32
        } else {
            0
        };
        let mut value = delta[0] as i32 + base;
        if mask != 0 {
            value &= mask;
        }
        if !(-64..=64).contains(&value) {
            return false;
        }
        now[b] = value as i8;
    }
    !bits.overrun()
}

/// One line of values moved between the 20 and the 34 bands, as the parameters themselves move.
fn move_bands(v: &mut [Cplx; MAX_BANDS], to_wide: bool) {
    let o = *v;
    let mean = |a: usize, b: usize, wa: f32, wb: f32| Cplx {
        re: o[a].re * wa + o[b].re * wb,
        im: o[a].im * wa + o[b].im * wb,
    };
    if to_wide {
        const NARROW_OF: [usize; 34] = [
            0, 0, 1, 2, 2, 3, 4, 4, 5, 5, 6, 7, 8, 8, 9, 9, 10, 11, 12, 13, 14, 14, 15, 15, 16, 16,
            17, 17, 18, 18, 18, 18, 19, 19,
        ];
        for b in 0..34 {
            v[b] = o[NARROW_OF[b]];
        }
        v[1] = mean(0, 1, 0.5, 0.5);
        v[4] = mean(2, 3, 0.5, 0.5);
        return;
    }
    const WIDE_OF: [usize; 20] = [
        0, 2, 3, 5, 6, 8, 10, 11, 12, 14, 16, 17, 18, 19, 20, 22, 24, 26, 28, 32,
    ];
    for b in 0..20 {
        let w = WIDE_OF[b];
        v[b] = if b == 6 || b == 7 || (10..=13).contains(&b) {
            o[w]
        } else {
            mean(w, w + 1, 0.5, 0.5)
        };
    }
    v[0] = mean(0, 1, 2.0f32 / 3.0f32, 1.0f32 / 3.0f32);
    v[1] = mean(1, 2, 1.0f32 / 3.0f32, 2.0f32 / 3.0f32);
    v[2] = mean(3, 4, 2.0f32 / 3.0f32, 1.0f32 / 3.0f32);
    v[3] = mean(4, 5, 1.0f32 / 3.0f32, 2.0f32 / 3.0f32);
    v[18] = Cplx {
        re: 0.25f32 * (o[28].re + o[29].re + o[30].re + o[31].re),
        im: 0.25f32 * (o[28].im + o[29].im + o[30].im + o[31].im),
    };
}

/// Parametric stereo as the SBR tool uses it: a mono signal in the QMF domain becomes two
/// channels by a decorrelator and a rotation the stream steers (`ljaac::ParametricStereo`).
#[cfg_attr(test, derive(Clone))]
pub struct ParametricStereo {
    stream: Stream,
    frame: Frame,
    fresh: bool,
    /// Data came that could not be read for want of a header.
    headerless: bool,
    wide: bool,
    hybrid_history: [Row<HYBRID_DELAY>; HYBRID_QMF],
    /// QMF bands up to the last one with sound, in this frame and the one before.
    sounding: [usize; 2],
    /// The mono signal in hybrid bands: the frame's slots after the last ones before it.
    sub: Box<[Row<SUB>; LONG_DELAY + SLOTS]>,
    /// Its decorrelated copy.
    side: Box<[Row<SUB>; SLOTS]>,
    /// The last slots of the all-pass chains: what goes in, then what comes out of each link.
    chain: Box<[[Row<CHAINS>; KEPT]; LINKS + 1]>,
    peak: [f32; PARAMETERS],
    smooth: [f32; PARAMETERS],
    smooth_diff: [f32; PARAMETERS],
    /// The matrices reached at the end of the last envelope.
    mix: Mix,
    /// The phases of the two envelopes before.
    ipd_before: [[Cplx; MAX_BANDS]; 2],
    opd_before: [[Cplx; MAX_BANDS]; 2],
}

impl Default for ParametricStereo {
    fn default() -> Self {
        Self::new()
    }
}

impl ParametricStereo {
    pub fn new() -> Self {
        let mut p = ParametricStereo {
            stream: Stream::default(),
            frame: Frame::default(),
            fresh: false,
            headerless: false,
            wide: false,
            hybrid_history: [Row::ZERO; HYBRID_QMF],
            sounding: [0; 2],
            sub: Box::new([Row::ZERO; LONG_DELAY + SLOTS]),
            side: Box::new([Row::ZERO; SLOTS]),
            chain: Box::new([[Row::ZERO; KEPT]; LINKS + 1]),
            peak: [0.0; PARAMETERS],
            smooth: [0.0; PARAMETERS],
            smooth_diff: [0.0; PARAMETERS],
            mix: Mix::default(),
            ipd_before: [[ONE; MAX_BANDS]; 2],
            opd_before: [[ONE; MAX_BANDS]; 2],
        };
        p.reset();
        p
    }

    /// Reads one ps_data() of at most `bits_left` bits. False when it is damaged: the
    /// parameters before it then stay in force for this frame.
    pub fn parse(&mut self, bits: &mut BitReader, bits_left: usize) -> bool {
        let t = tables();
        let start = bits.position();
        let mut s = self.stream;
        if bits.read(1) != 0 {
            s.iid = bits.read(1) != 0;
            if s.iid {
                s.iid_mode = bits.read_i(3);
            }
            s.icc = bits.read(1) != 0;
            if s.icc {
                s.icc_mode = bits.read_i(3);
            }
            s.extension = bits.read(1) != 0;
            s.header_seen = true;
            if s.iid_mode > 5 || s.icc_mode > 5 {
                return false;
            }
        }
        if !s.header_seen {
            self.headerless = true;
            return false;
        }
        let iid_bands = BAND_COUNT[(s.iid_mode % 3) as usize];
        let icc_bands = BAND_COUNT[(s.icc_mode % 3) as usize];
        let phase_bands = PHASE_COUNT[(s.iid_mode % 3) as usize];
        let fine = s.iid_mode >= 3;

        let variable = bits.read(1) != 0;
        let choice = bits.read_i(2);
        const FIXED_COUNT: [i32; 4] = [0, 1, 2, 4];
        let count = if variable {
            choice + 1
        } else {
            FIXED_COUNT[choice as usize]
        } as usize;
        let mut border = [0i32; MAX_ENVELOPES];
        for e in 0..count {
            border[e] = if variable {
                bits.read_i(5)
            } else {
                SLOTS as i32 * (e as i32 + 1) / count as i32 - 1
            };
            if e > 0 && border[e] <= border[e - 1] {
                return false;
            }
        }

        // The values a delta in time builds on are those of the last envelope before, on its
        // own band count.
        let mut read = [Envelope::default(); MAX_ENVELOPES];
        let mut before = s.last;
        remap(&mut before.iid, s.last_iid_bands, iid_bands);
        remap(&mut before.icc, s.last_icc_bands, icc_bands);
        if s.last_phase_bands != phase_bands {
            before.ipd = [0; MAX_BANDS];
            before.opd = [0; MAX_BANDS];
        }
        if s.iid {
            let limit = if fine { 15 } else { 7 };
            for e in 0..count {
                let time = bits.read(1) != 0;
                let code = if fine {
                    if time {
                        &t.iid_fine_time
                    } else {
                        &t.iid_fine_freq
                    }
                } else if time {
                    &t.iid_time
                } else {
                    &t.iid_freq
                };
                let base = if e > 0 { read[e - 1].iid } else { before.iid };
                if !read_values(bits, code, time, &base, &mut read[e].iid, iid_bands, 0) {
                    return false;
                }
                for b in 0..iid_bands as usize {
                    let v = read[e].iid[b] as i32;
                    if v < -limit || v > limit {
                        return false;
                    }
                }
            }
        }
        if s.icc {
            for e in 0..count {
                let time = bits.read(1) != 0;
                let code = if time { &t.icc_time } else { &t.icc_freq };
                let base = if e > 0 { read[e - 1].icc } else { before.icc };
                if !read_values(bits, code, time, &base, &mut read[e].icc, icc_bands, 0) {
                    return false;
                }
                for b in 0..icc_bands as usize {
                    let v = read[e].icc[b];
                    if !(0..=7).contains(&v) {
                        return false;
                    }
                }
            }
        }
        let mut phases = false;
        if s.extension {
            let mut size = bits.read_i(4);
            if size == 15 {
                size += bits.read_i(8);
            }
            let end = bits.position() + size as usize * 8;
            while bits.position() + 7 < end && !bits.overrun() {
                if bits.read(2) != 0 {
                    break; // an extension this decoder does not know: the rest is skipped
                }
                phases = bits.read(1) != 0;
                if phases {
                    for e in 0..count {
                        let time = bits.read(1) != 0;
                        let base = if e > 0 { read[e - 1].ipd } else { before.ipd };
                        let code = if time { &t.ipd_time } else { &t.ipd_freq };
                        if !read_values(bits, code, time, &base, &mut read[e].ipd, phase_bands, 7) {
                            return false;
                        }
                        let time = bits.read(1) != 0;
                        let base = if e > 0 { read[e - 1].opd } else { before.opd };
                        let code = if time { &t.opd_time } else { &t.opd_freq };
                        if !read_values(bits, code, time, &base, &mut read[e].opd, phase_bands, 7) {
                            return false;
                        }
                    }
                }
                bits.read(1);
            }
            if bits.position() > end {
                return false;
            }
            let p = bits.position();
            bits.skip(end - p);
        }
        if bits.overrun() || bits.position() - start > bits_left {
            return false;
        }

        // The frame is sound: it becomes the stream's state and the next frame to be rendered.
        let mut f = Frame {
            wide: (s.iid && iid_bands == 34) || (s.icc && icc_bands == 34),
            fine_levels: fine,
            mixing_b: s.icc_mode >= 3,
            ..Frame::default()
        };
        if count == 0 {
            // No envelope: the last values go on. Parameters that are switched off are neutral
            // all the same.
            read[0] = before;
            if !s.iid {
                read[0].iid = [0; MAX_BANDS];
            }
            if !s.icc {
                read[0].icc = [0; MAX_BANDS];
            }
            phases = s.last_phases;
            f.envelopes = 1;
            f.border[0] = SLOTS as i32 - 1;
        } else {
            f.envelopes = count;
            f.border[..count].copy_from_slice(&border[..count]);
            if border[count - 1] < SLOTS as i32 - 1 {
                read[count] = read[count - 1];
                f.border[count] = SLOTS as i32 - 1;
                f.envelopes = count + 1;
            }
        }
        let last = if count > 0 { count - 1 } else { 0 };
        s.last = read[last];
        s.last_iid_bands = iid_bands;
        s.last_icc_bands = icc_bands;
        s.last_phase_bands = phase_bands;
        s.last_phases = phases;
        let bands = if f.wide { 34 } else { 20 };
        for e in 0..f.envelopes {
            let v = &mut f.envelope[e];
            *v = read[e];
            remap(&mut v.iid, iid_bands, bands);
            remap(&mut v.icc, icc_bands, bands);
            // Values held over from a frame with the other step size may lie outside this
            // frame's table.
            let limit = if fine { 15 } else { 7 };
            for b in 0..MAX_BANDS {
                v.iid[b] = (v.iid[b] as i32).clamp(-limit, limit) as i8;
                v.icc[b] = (v.icc[b] as i32).clamp(0, 7) as i8;
            }
            if phases {
                // Phases come for the lower half of the bands only.
                for b in phase_bands as usize..MAX_BANDS {
                    v.ipd[b] = 0;
                    v.opd[b] = 0;
                }
                remap(&mut v.ipd, iid_bands, bands);
                remap(&mut v.opd, iid_bands, bands);
            } else {
                v.ipd = [0; MAX_BANDS];
                v.opd = [0; MAX_BANDS];
            }
        }
        self.stream = s;
        self.frame = f;
        self.fresh = true;
        true
    }

    /// One frame of 32 slots of 64 bands, in place: `mono` comes in and leaves as the left
    /// channel. `ahead` holds the lowest bands of the six slots after the frame, which SBR knows
    /// early: with them the filters that split the lowest bands further cost no delay.
    ///
    /// The sign of a zero that comes out is not looked after: the synthesis bank, which takes
    /// what comes out, gives the same sound for either (see `synthesise_slots`).
    pub fn process(
        &mut self,
        mono: &mut [Row<64>; SLOTS],
        ahead: &[Row<32>],
        right: &mut [Row<64>; SLOTS],
    ) {
        let t = tables();
        if !self.fresh {
            // A frame without new parameters holds the last ones.
            self.frame.envelope[0] = self.frame.envelope[self.frame.envelopes - 1];
            self.frame.envelopes = 1;
            self.frame.border[0] = SLOTS as i32 - 1;
        }
        self.fresh = false;
        let f = self.frame;
        let w = if f.wide { 1 } else { 0 };
        let l = &t.layout[w];
        if f.wide != self.wide {
            // The other band layout: the decorrelator starts afresh and the last mixing moves
            // to the new bands.
            self.clear_decorrelator();
            self.move_mix(f.wide);
            self.wide = f.wide;
        }

        self.split(if w == 1 { &t.wide } else { &t.narrow }, l, mono, ahead);
        self.sounding = [
            mono.iter().map(bands_with_sound).max().unwrap_or(0),
            self.sounding[0],
        ];
        // Above, `sub` holds zeros in all its slots, and past the all-pass chains, which ring on,
        // so does what is made of it.
        let top = self.sounding[0].max(self.sounding[1]).max(l.hybrid_qmf);
        let top = (top - l.hybrid_qmf + l.hybrid_sub).max(l.allpass);
        decorrelate(self, l, w, top);
        mix(self, &f, l, top, mono, right);
    }

    /// The frame in hybrid bands. The filters of the lowest QMF bands are centred on the slot
    /// they stand for, which takes six slots from before the frame and the six after it.
    fn split(
        &mut self,
        filters: &[HybridFilter],
        l: &Layout,
        mono: &[Row<64>; SLOTS],
        ahead: &[Row<32>],
    ) {
        self.sub.copy_within(SLOTS.., 0);
        let sub = &mut self.sub[LONG_DELAY..];
        let mut split = [Row::ZERO; SLOTS];
        for (p, f) in filters.iter().enumerate() {
            let mut line = FilterLine::ZERO;
            line.re[..HYBRID_DELAY].copy_from_slice(&self.hybrid_history[p].re);
            line.im[..HYBRID_DELAY].copy_from_slice(&self.hybrid_history[p].im);
            for (n, row) in mono.iter().enumerate() {
                line.re[HYBRID_DELAY + n] = row.re[p];
                line.im[HYBRID_DELAY + n] = row.im[p];
            }
            for (n, row) in ahead.iter().enumerate().take(HYBRID_DELAY) {
                line.re[HYBRID_DELAY + SLOTS + n] = row.re[p];
                line.im[HYBRID_DELAY + SLOTS + n] = row.im[p];
            }
            filter(f, &line, &mut split);
            for (split, row) in split.iter().zip(sub.iter_mut()) {
                for (s, row) in [(&split.re, &mut row.re), (&split.im, &mut row.im)] {
                    if self.wide {
                        let base = match p {
                            0 => 0,
                            1 => 12,
                            _ => 20 + 4 * (p - 2),
                        };
                        row[base..base + f.count].copy_from_slice(&s[..f.count]);
                    } else if p == 0 {
                        // Eight bands become six: the two at negative frequencies first, the
                        // upper ones in pairs.
                        let six = [s[6], s[7], s[0], s[1], s[2] + s[5], s[3] + s[4]];
                        row[..6].copy_from_slice(&six);
                    } else if p == 1 {
                        // An odd QMF band runs downwards in frequency.
                        [row[6], row[7]] = [s[1], s[0]];
                    } else {
                        [row[8], row[9]] = [s[0], s[1]];
                    }
                }
            }
        }
        for (p, history) in self.hybrid_history.iter_mut().enumerate() {
            for (n, row) in mono[SLOTS - HYBRID_DELAY..].iter().enumerate() {
                (history.re[n], history.im[n]) = (row.re[p], row.im[p]);
            }
        }
        for (row, mono) in sub.iter_mut().zip(mono) {
            for (row, mono) in [(&mut row.re, &mono.re), (&mut row.im, &mono.im)] {
                row[l.hybrid_sub..l.sub].copy_from_slice(&mono[l.hybrid_qmf..]);
                row[l.sub..].fill(0.0);
            }
        }
    }

    /// Whether data has come since the last [`forget_header`](Self::forget_header) (or since the
    /// start) and none of it could be read yet, because no header has.
    pub fn waiting_for_header(&self) -> bool {
        self.headerless && !self.stream.header_seen
    }

    /// Forgets the stream's parameters: data is unreadable until the next header, and the two
    /// channels are equal.
    pub fn forget_header(&mut self) {
        self.stream = Stream::default();
        self.frame = Frame::default();
        self.fresh = false;
        self.headerless = false;
    }

    /// Forgets the signal history. The stream's parameters stay.
    pub fn reset(&mut self) {
        self.hybrid_history = [Row::ZERO; HYBRID_QMF];
        self.clear_decorrelator();
        for b in 0..MAX_BANDS {
            self.mix.h11[b] = ONE;
            self.mix.h12[b] = ONE;
            self.mix.h21[b] = ZERO;
            self.mix.h22[b] = ZERO;
            for age in 0..2 {
                self.ipd_before[age][b] = ONE;
                self.opd_before[age][b] = ONE;
            }
        }
    }

    /// For the tests of a seek: takes the signal history and the last mixing of `from`, and none of
    /// what the stream says.
    #[cfg(test)]
    pub(crate) fn carry_history(&mut self, from: &Self) {
        let own = (self.stream, self.frame, self.fresh, self.headerless);
        *self = from.clone();
        (self.stream, self.frame, self.fresh, self.headerless) = own;
    }

    fn clear_decorrelator(&mut self) {
        *self.sub = [Row::ZERO; LONG_DELAY + SLOTS];
        self.sounding = [0; 2];
        *self.chain = [[Row::ZERO; KEPT]; LINKS + 1];
        self.peak = [0.0; PARAMETERS];
        self.smooth = [0.0; PARAMETERS];
        self.smooth_diff = [0.0; PARAMETERS];
    }

    /// The mixing reached at the end of the last frame, moved between the layouts of 20 and 34
    /// bands.
    fn move_mix(&mut self, to_wide: bool) {
        move_bands(&mut self.mix.h11, to_wide);
        move_bands(&mut self.mix.h12, to_wide);
        move_bands(&mut self.mix.h21, to_wide);
        move_bands(&mut self.mix.h22, to_wide);
        for age in 0..2 {
            move_bands(&mut self.ipd_before[age], to_wide);
            move_bands(&mut self.opd_before[age], to_wide);
        }
    }

    /// The mixing matrices of one envelope, 8.6.4.6.2 and 8.6.4.6.3.
    fn matrices(&mut self, f: &Frame, l: &Layout, v: &Envelope, m: &mut Mix) {
        let t = tables();
        let amplitudes = &t.amplitudes[f.mixing_b as usize][f.fine_levels as usize];
        let middle = if f.fine_levels { 15 } else { 7 };
        for b in 0..l.bands {
            let level = (v.iid[b] as i32 + middle) as usize;
            let of = amplitudes[level][v.icc[b] as usize].map(|re| Cplx { re, im: 0.0 });
            [m.h11[b], m.h12[b], m.h21[b], m.h22[b]] = of;
            if b >= l.phase_bands {
                continue;
            }
            // The phases, smoothed over this envelope and the two before it, turn the left and
            // the right channel. A stream without phases has them at zero, and nothing turns.
            let before = [&self.ipd_before, &self.opd_before];
            if (v.ipd[b], v.opd[b]) == (0, 0)
                && before.iter().all(|x| x[0][b] == ONE && x[1][b] == ONE)
            {
                continue;
            }
            let ipd_now = t.turn[v.ipd[b] as usize & 7];
            let opd_now = t.turn[v.opd[b] as usize & 7];
            let ib = &self.ipd_before;
            let ob = &self.opd_before;
            let ipd = (0.25 * ib[0][b].im as f64 + 0.5 * ib[1][b].im as f64 + ipd_now.im as f64)
                .atan2(0.25 * ib[0][b].re as f64 + 0.5 * ib[1][b].re as f64 + ipd_now.re as f64);
            let opd = (0.25 * ob[0][b].im as f64 + 0.5 * ob[1][b].im as f64 + opd_now.im as f64)
                .atan2(0.25 * ob[0][b].re as f64 + 0.5 * ob[1][b].re as f64 + opd_now.re as f64);
            self.ipd_before[0][b] = self.ipd_before[1][b];
            self.ipd_before[1][b] = ipd_now;
            self.opd_before[0][b] = self.opd_before[1][b];
            self.opd_before[1][b] = opd_now;
            let left_re = opd.cos() as f32;
            let left_im = opd.sin() as f32;
            let right_re = (opd - ipd).cos() as f32;
            let right_im = (opd - ipd).sin() as f32;
            m.h11[b] = Cplx {
                re: m.h11[b].re * left_re,
                im: m.h11[b].re * left_im,
            };
            m.h21[b] = Cplx {
                re: m.h21[b].re * left_re,
                im: m.h21[b].re * left_im,
            };
            m.h12[b] = Cplx {
                re: m.h12[b].re * right_re,
                im: m.h12[b].re * right_im,
            };
            m.h22[b] = Cplx {
                re: m.h22[b].re * right_re,
                im: m.h22[b].re * right_im,
            };
        }
    }
}

widest!(
    /// The decorrelated copy of `sub` into `side`, 8.6.4.5: all-pass chains, attenuated where a
    /// transient is. Slot by slot, the bands side by side: they have nothing to do with each
    /// other but for the attenuation. The bands from `top` on are left out.
    fn decorrelate(ps: &mut ParametricStereo, l: &Layout, w: usize, top: usize) = decorrelate_in
);

#[inline(always)]
fn decorrelate_in<V: Lanes>(ps: &mut ParametricStereo, l: &Layout, w: usize, top: usize) {
    let slots = ps.sub.last_chunk::<SLOTS>().expect("a frame");
    let mut power = [[0.0f32; PARAMETERS]; SLOTS];
    powers::<V>(slots, l, top, &mut power);
    let chains = &tables().chains[w];
    for (n, power) in power.iter().enumerate() {
        let mut pass = [1.0f32; PARAMETERS];
        let steady = attenuate::<V>(ps, power, &mut pass);
        link::<V>(ps, chains, n, l.allpass.div_ceil(4));
        let side = &mut ps.side[n];
        for (bands, lag) in [
            (l.allpass..l.short_delay.min(top), LONG_DELAY),
            (l.short_delay.min(top)..top, 1),
        ] {
            let late = &ps.sub[LONG_DELAY + n - lag];
            side.re[bands.clone()].copy_from_slice(&late.re[bands.clone()]);
            side.im[bands.clone()].copy_from_slice(&late.im[bands]);
        }
        // Times 1 changes nothing.
        if !steady {
            for ((re, im), &b) in side
                .re
                .iter_mut()
                .zip(&mut side.im)
                .zip(&l.parameter[..top])
            {
                *re *= pass[b];
                *im *= pass[b];
            }
        }
    }
}

widest!(
    /// `sub` and `side` become left and right, with matrices that move in a line from envelope
    /// to envelope, and the split bands of each QMF band are summed. The bands from `top` on are
    /// silent.
    fn mix(
        ps: &mut ParametricStereo,
        f: &Frame,
        l: &Layout,
        top: usize,
        left: &mut [Row<64>; SLOTS],
        right: &mut [Row<64>; SLOTS],
    ) = mix_in
);

#[inline(always)]
fn mix_in<V: Lanes>(
    ps: &mut ParametricStereo,
    f: &Frame,
    l: &Layout,
    top: usize,
    left: &mut [Row<64>; SLOTS],
    right: &mut [Row<64>; SLOTS],
) {
    let mut from: i32 = -1;
    // The split bands and the others; of the first a whole number of fours.
    let split = 0..l.hybrid_sub.next_multiple_of(4);
    let whole = l.hybrid_sub..top;
    let to_whole = l.hybrid_qmf..l.hybrid_qmf + whole.len();
    let mut both = [Row::<SPLIT>::ZERO; 2];
    for e in 0..f.envelopes {
        let mut target = Mix::default();
        let envelope = f.envelope[e];
        ps.matrices(f, l, &envelope, &mut target);
        let to = f.border[e];
        let span = (to - from) as f32;
        let turned = ps.mix.has_phases() || target.has_phases();
        let lines = Lines::new(&ps.mix, &target, l);
        for n in from + 1..=to {
            let x = (n - from) as f32 / span;
            let n = n as usize;
            let (sub, side) = (&ps.sub[LONG_DELAY + n], &ps.side[n]);
            let out = [&mut left[n], &mut right[n]];
            let h = [(&lines.h11, &lines.h21), (&lines.h12, &lines.h22)];
            for ((h, split_out), out) in h.into_iter().zip(&mut both).zip(out) {
                let to = (
                    &mut split_out.re[split.clone()],
                    &mut split_out.im[split.clone()],
                );
                mix_bands::<V>(turned, h, x, sub, side, split.clone(), to);
                let to = (&mut out.re[to_whole.clone()], &mut out.im[to_whole.clone()]);
                mix_bands::<V>(turned, h, x, sub, side, whole.clone(), to);
                out.re[to_whole.end..].fill(0.0);
                out.im[to_whole.end..].fill(0.0);
                l.join(split_out, out);
            }
        }
        ps.mix = target;
        from = to;
    }
}

/// The energy of four bands in slot `n` of `rows`, and in the one four slots later.
#[inline(always)]
fn energy_of_four<V: Lanes>(rows: &[Row<SUB>], n: usize, block: usize) -> V {
    let re = V::gather(|i| &rows[n + 4 * i].re.as_chunks::<4>().0[block]);
    let im = V::gather(|i| &rows[n + 4 * i].im.as_chunks::<4>().0[block]);
    re.mul(re).add(im.mul(im))
}

/// The power of each stereo band in each slot: the sum over its bands in their order, for as
/// many slots side by side as a register has lanes. From `top` on the bands are silent.
#[inline(always)]
fn powers<V: Lanes>(
    slots: &[Row<SUB>; SLOTS],
    l: &Layout,
    top: usize,
    power: &mut [[f32; PARAMETERS]; SLOTS],
) {
    for first in (0..SLOTS).step_by(4 * V::FOURS) {
        let rows = &slots[first..first + 4 * V::FOURS];
        let mut energy = [[V::splat(0.0); 4]; SUB / 4];
        for (block, energy) in energy[..top.div_ceil(4)].iter_mut().enumerate() {
            *energy = V::transposed([
                energy_of_four::<V>(rows, 0, block),
                energy_of_four::<V>(rows, 1, block),
                energy_of_four::<V>(rows, 2, block),
                energy_of_four::<V>(rows, 3, block),
            ]);
        }
        let energy = energy.as_flattened();
        let mut sum = [V::splat(0.0); PARAMETERS];
        for (&b, energy) in l.parameter[..l.hybrid_sub].iter().zip(energy) {
            sum[b] = sum[b].add(*energy);
        }
        let mut k = l.hybrid_sub;
        for &(b, end) in &l.runs {
            let end = end.min(top);
            let mut of_band = sum[b];
            for energy in &energy[k.min(end)..end] {
                of_band = of_band.add(*energy);
            }
            sum[b] = of_band;
            k = end;
        }
        let (early, late) = power[first..].split_at_mut(4 * (V::FOURS - 1));
        let late = &mut late[..4];
        for (block, sum) in sum.as_chunks::<4>().0.iter().enumerate() {
            for (n, v) in V::transposed(*sum).into_iter().enumerate() {
                let late = &mut late[n].as_chunks_mut::<4>().0[block];
                match early.get_mut(n) {
                    Some(early) => v.scatter(&mut early.as_chunks_mut::<4>().0[block], late),
                    None => v.scatter(late, &mut [0.0; 4]),
                }
            }
        }
    }
}

/// How much of the decorrelated signal each stereo band lets through in a slot of this power;
/// whether that is all of it in every band.
#[inline(always)]
fn attenuate<V: Lanes>(
    ps: &mut ParametricStereo,
    power: &[f32; PARAMETERS],
    pass: &mut [f32; PARAMETERS],
) -> bool {
    let mut transients = 0u32;
    for b in 0..PARAMETERS {
        let now = power[b];
        let peak = cmax(0.76592833836465f32 * ps.peak[b], now);
        let smooth = ps.smooth[b] + 0.25f32 * (now - ps.smooth[b]);
        let smooth_diff = ps.smooth_diff[b] + 0.25f32 * (peak - now - ps.smooth_diff[b]);
        let transient = 1.5f32 * smooth_diff;
        let is_transient = transient > smooth;
        pass[b] = if is_transient {
            smooth / transient
        } else {
            1.0
        };
        transients |= is_transient as u32;
        ps.peak[b] = peak;
        ps.smooth[b] = smooth;
        ps.smooth_diff[b] = smooth_diff;
    }
    transients == 0
}

/// Slot `n` of the all-pass chains, four times `blocks` bands: two slots of delay and a phase
/// turn, then link after link y(n) = -a x(n) + q x(n - d) + a q y(n - d), with a the decayed
/// gain and q the phase turn.
#[inline(always)]
fn link<V: Lanes>(ps: &mut ParametricStereo, factors: &ChainFactors, n: usize, blocks: usize) {
    let blocks = blocks.min(CHAINS / 4);
    for block in 0..blocks / V::FOURS {
        link_block::<V>(ps, factors, n, block);
    }
    for block in blocks / V::FOURS * V::FOURS..blocks {
        link_block::<V4>(ps, factors, n, block);
    }
}

#[inline(always)]
fn block_of<V: Lanes, const N: usize>(row: &Row<N>, block: usize) -> (V, V) {
    (
        V::load(&V::blocks(&row.re).0[block]),
        V::load(&V::blocks(&row.im).0[block]),
    )
}

#[inline(always)]
fn put_block<V: Lanes, const N: usize>(row: &mut Row<N>, block: usize, v: (V, V)) {
    v.0.store(&mut V::blocks_mut(&mut row.re).0[block]);
    v.1.store(&mut V::blocks_mut(&mut row.im).0[block]);
}

#[inline(always)]
fn link_block<V: Lanes>(ps: &mut ParametricStereo, factors: &ChainFactors, n: usize, block: usize) {
    let slot = n % KEPT;
    let x: (V, V) = block_of(&ps.sub[LONG_DELAY + n - 2], block);
    let q: (V, V) = block_of(&factors.entry, block);
    let mut x = (
        x.0.mul(q.0).sub(x.1.mul(q.1)),
        x.0.mul(q.1).add(x.1.mul(q.0)),
    );
    put_block(&mut ps.chain[0][slot], block, x);
    for (m, (q, a)) in factors.link.iter().enumerate() {
        let late = (n + KEPT - LINK_DELAY[m]) % KEPT;
        let input: (V, V) = block_of(&ps.chain[m][late], block);
        let output: (V, V) = block_of(&ps.chain[m + 1][late], block);
        let q: (V, V) = block_of(q, block);
        let a = V::load(&V::blocks(a).0[block]);
        let sum = (input.0.add(a.mul(output.0)), input.1.add(a.mul(output.1)));
        x = (
            q.0.mul(sum.0).sub(q.1.mul(sum.1)).sub(a.mul(x.0)),
            q.0.mul(sum.1).add(q.1.mul(sum.0)).sub(a.mul(x.1)),
        );
        put_block(&mut ps.chain[m + 1][slot], block, x);
    }
    put_block(&mut ps.side[n], block, x);
}

impl Mix {
    /// Whether a matrix has an imaginary part.
    fn has_phases(&self) -> bool {
        [&self.h11, &self.h12, &self.h21, &self.h22]
            .iter()
            .any(|h| h.iter().any(|h| h.im != 0.0))
    }
}

impl Layout {
    /// The split bands back to their QMF bands.
    #[inline(always)]
    fn join(&self, from: &Row<SPLIT>, to: &mut Row<64>) {
        let mut k = 0;
        let ends = &self.split_ends[..self.hybrid_qmf];
        for ((&end, re), im) in ends.iter().zip(&mut to.re).zip(&mut to.im) {
            let (mut sum_re, mut sum_im) = (0.0f32, 0.0f32);
            for (x_re, x_im) in from.re[k..end].iter().zip(&from.im[k..end]) {
                sum_re += x_re;
                sum_im += x_im;
            }
            (*re, *im) = (sum_re, sum_im);
            k = end;
        }
    }
}

/// One value of the matrices in every band: where an envelope starts and what it goes by to its
/// end.
struct Line {
    start: Row<SUB>,
    step: Row<SUB>,
}

impl Line {
    #[inline(always)]
    fn part(&self, bands: std::ops::Range<usize>) -> (Parts<'_>, Parts<'_>) {
        (self.start.part(bands.clone()), self.step.part(bands))
    }
}

/// The four of one envelope.
struct Lines {
    h11: Line,
    h12: Line,
    h21: Line,
    h22: Line,
}

impl Lines {
    fn new(from: &Mix, to: &Mix, l: &Layout) -> Self {
        let line = |a: &[Cplx; MAX_BANDS], b: &[Cplx; MAX_BANDS]| {
            let mut line = Line {
                start: Row::ZERO,
                step: Row::ZERO,
            };
            for (k, &p) in l.parameter.iter().enumerate() {
                // Bands of negative frequency turn the other way.
                let sign = if k < l.sub && l.mirrored[k] {
                    -1.0f32
                } else {
                    1.0f32
                };
                line.start.re[k] = a[p].re;
                line.start.im[k] = sign * a[p].im;
                line.step.re[k] = b[p].re - a[p].re;
                line.step.im[k] = sign * (b[p].im - a[p].im);
            }
            line
        };
        Lines {
            h11: line(&from.h11, &to.h11),
            h12: line(&from.h12, &to.h12),
            h21: line(&from.h21, &to.h21),
            h22: line(&from.h22, &to.h22),
        }
    }
}

/// Parts of a slot: the real and the imaginary ones of some bands.
type Parts<'a> = (&'a [f32], &'a [f32]);

impl<const N: usize> Row<N> {
    #[inline(always)]
    fn part(&self, bands: std::ops::Range<usize>) -> Parts<'_> {
        (&self.re[bands.clone()], &self.im[bands])
    }
}

/// The `bands` of one slot of one channel, `x` of the way through the envelope: `h.0` times those
/// of `sub` plus `h.1` times those of `side`. Matrices that are not `turned` have no imaginary
/// parts, whose products are zeros: leaving them out can change the sign of a zero, no more.
#[inline(always)]
fn mix_bands<V: Lanes>(
    turned: bool,
    h: (&Line, &Line),
    x: f32,
    sub: &Row<SUB>,
    side: &Row<SUB>,
    bands: std::ops::Range<usize>,
    (re, im): (&mut [f32], &mut [f32]),
) {
    let n = bands.len();
    let (re, im) = (&mut re[..n], &mut im[..n]);
    let (h1, h2) = (h.0.part(bands.clone()), h.1.part(bands.clone()));
    let (s, d) = (sub.part(bands.clone()), side.part(bands.clone()));
    if turned {
        every!(V, n, turn_at(x, h1, h2, s, d, re, im));
    } else {
        every!(V, n, pan_at(x, h1, h2, s, d, re, im));
    }
}

/// Values from `k` on of a line, `x` of the way.
#[inline(always)]
fn on_line<V: Vector>(start: &[f32], x: f32, step: &[f32], k: usize) -> V {
    V::at(start, k).add(V::splat(x).mul(V::at(step, k)))
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn turn_at<V: Vector>(
    k: usize,
    x: f32,
    h1: (Parts, Parts),
    h2: (Parts, Parts),
    s: Parts,
    d: Parts,
    out_re: &mut [f32],
    out_im: &mut [f32],
) {
    let h1_re = on_line::<V>(h1.0 .0, x, h1.1 .0, k);
    let h1_im = on_line::<V>(h1.0 .1, x, h1.1 .1, k);
    let h2_re = on_line::<V>(h2.0 .0, x, h2.1 .0, k);
    let h2_im = on_line::<V>(h2.0 .1, x, h2.1 .1, k);
    let (s_re, s_im) = (V::at(s.0, k), V::at(s.1, k));
    let (d_re, d_im) = (V::at(d.0, k), V::at(d.1, k));
    let re = h1_re.mul(s_re).sub(h1_im.mul(s_im));
    re.add(h2_re.mul(d_re)).sub(h2_im.mul(d_im)).put(out_re, k);
    let im = h1_re.mul(s_im).add(h1_im.mul(s_re));
    im.add(h2_re.mul(d_im)).add(h2_im.mul(d_re)).put(out_im, k);
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn pan_at<V: Vector>(
    k: usize,
    x: f32,
    h1: (Parts, Parts),
    h2: (Parts, Parts),
    s: Parts,
    d: Parts,
    out_re: &mut [f32],
    out_im: &mut [f32],
) {
    let h1 = on_line::<V>(h1.0 .0, x, h1.1 .0, k);
    let h2 = on_line::<V>(h2.0 .0, x, h2.1 .0, k);
    let re = h1.mul(V::at(s.0, k));
    re.add(h2.mul(V::at(d.0, k))).put(out_re, k);
    let im = h1.mul(V::at(s.1, k));
    im.add(h2.mul(V::at(d.1, k))).put(out_im, k);
}
