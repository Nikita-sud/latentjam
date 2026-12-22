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
use crate::sbr::{Cplx, SLOTS};
use crate::tables::*;

#[cfg(test)]
#[path = "ps_plain.rs"]
mod plain;

const ZERO: Cplx = Cplx { re: 0.0, im: 0.0 };
const ONE: Cplx = Cplx { re: 1.0, im: 0.0 };
/// Four in the stream, and one that holds the last values to the frame's end.
const MAX_ENVELOPES: usize = 5;
/// Stereo bands.
pub(crate) const MAX_BANDS: usize = 34;
/// Bands after the hybrid split: 32 + 59, or 10 + 61.
const MAX_SUB: usize = 91;
/// QMF bands the hybrid filters may split.
const HYBRID_QMF: usize = 5;
const HYBRID_TAPS: usize = 13;
/// Slots the hybrid filters look ahead.
const HYBRID_DELAY: usize = 6;
/// All-pass links of the decorrelator.
const LINKS: usize = 3;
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
    parameter: [usize; MAX_SUB],
    mirrored: [bool; MAX_SUB],
    qmf_of: [usize; MAX_SUB],
    centre: [f64; MAX_SUB],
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
        parameter: [0; MAX_SUB],
        mirrored: [false; MAX_SUB],
        qmf_of: [0; MAX_SUB],
        centre: [0.0; MAX_SUB],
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
    l
}

/// The hybrid filters of one QMF band: `count` bands, each 13 complex taps.
#[derive(Clone, Copy)]
struct HybridFilter {
    count: usize,
    tap: [[[f32; 2]; HYBRID_TAPS]; 12],
}

/// Band q of `count` is the prototype moved to the centre (q + 1/2) / count of the sampling
/// rate.
fn complex_filter(half: &[f32; 7], count: usize) -> HybridFilter {
    let mut f = HybridFilter {
        count,
        tap: [[[0.0; 2]; HYBRID_TAPS]; 12],
    };
    for q in 0..count {
        for n in 0..HYBRID_TAPS {
            let g = half[if n <= 6 { n } else { 12 - n }] as f64;
            let angle = 2.0 * PI / count as f64 * (q as f64 + 0.5) * (n as i32 - 6) as f64;
            f.tap[q][n][0] = (g * angle.cos()) as f32;
            f.tap[q][n][1] = (g * angle.sin()) as f32;
        }
    }
    f
}

/// The two real bands: the prototype as it is, and moved to half the sampling rate.
fn real_filter(half: &[f32; 7]) -> HybridFilter {
    let mut f = HybridFilter {
        count: 2,
        tap: [[[0.0; 2]; HYBRID_TAPS]; 12],
    };
    for n in 0..HYBRID_TAPS {
        let g = half[if n <= 6 { n } else { 12 - n }];
        f.tap[0][n][0] = g;
        f.tap[1][n][0] = if n & 1 != 0 { -g } else { g };
    }
    f
}

struct Tables {
    layout: [Layout; 2],
    narrow: [HybridFilter; 3],
    wide: [HybridFilter; 5],
    /// The fractional delay of each all-pass link.
    link_phase: Vec<[[[f32; 2]; LINKS]; MAX_SUB]>,
    /// And of the chain's entry.
    entry_phase: Vec<[[f32; 2]; MAX_SUB]>,
    decay: Vec<[f32; MAX_SUB]>,
    /// Amplitude ratio left to right of each IID index.
    level: [[f32; 31]; 2],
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
        const LINK_DELAY: [f64; LINKS] = [0.43, 0.75, 0.347];
        let mut link_phase = vec![[[[0.0f32; 2]; LINKS]; MAX_SUB]; 2];
        let mut entry_phase = vec![[[0.0f32; 2]; MAX_SUB]; 2];
        let mut decay = vec![[0.0f32; MAX_SUB]; 2];
        for w in 0..2 {
            let l = &layout[w];
            for k in 0..l.sub {
                for m in 0..LINKS {
                    link_phase[w][k][m][0] = (-PI * LINK_DELAY[m] * l.centre[k]).cos() as f32;
                    link_phase[w][k][m][1] = (-PI * LINK_DELAY[m] * l.centre[k]).sin() as f32;
                }
                entry_phase[w][k][0] = (-PI * 0.39 * l.centre[k]).cos() as f32;
                entry_phase[w][k][1] = (-PI * 0.39 * l.centre[k]).sin() as f32;
                decay[w][k] = if k > l.decay_cutoff {
                    cmax(0.0f32, 1.0f32 - 0.05f32 * (k - l.decay_cutoff) as f32)
                } else {
                    1.0
                };
            }
        }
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
            link_phase,
            entry_phase,
            decay,
            level,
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
pub struct ParametricStereo {
    stream: Stream,
    frame: Frame,
    fresh: bool,
    /// Data came that could not be read for want of a header.
    headerless: bool,
    wide: bool,
    hybrid_history: [[Cplx; HYBRID_DELAY]; HYBRID_QMF],
    /// The mono signal in hybrid bands; after mixing, the left channel.
    sub: Box<[[Cplx; SLOTS]; MAX_SUB]>,
    /// Its decorrelated copy; after mixing, the right channel.
    side: Box<[[Cplx; SLOTS]; MAX_SUB]>,
    entry: Box<[[Cplx; 2]; MAX_SUB]>,
    link_in: Box<[[[Cplx; 5]; LINKS]; MAX_SUB]>,
    link_out: Box<[[[Cplx; 5]; LINKS]; MAX_SUB]>,
    delay: Box<[[Cplx; LONG_DELAY]; MAX_SUB]>,
    peak: [f32; MAX_BANDS],
    smooth: [f32; MAX_BANDS],
    smooth_diff: [f32; MAX_BANDS],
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
            hybrid_history: [[ZERO; HYBRID_DELAY]; HYBRID_QMF],
            sub: Box::new([[ZERO; SLOTS]; MAX_SUB]),
            side: Box::new([[ZERO; SLOTS]; MAX_SUB]),
            entry: Box::new([[ZERO; 2]; MAX_SUB]),
            link_in: Box::new([[[ZERO; 5]; LINKS]; MAX_SUB]),
            link_out: Box::new([[[ZERO; 5]; LINKS]; MAX_SUB]),
            delay: Box::new([[ZERO; LONG_DELAY]; MAX_SUB]),
            peak: [0.0; MAX_BANDS],
            smooth: [0.0; MAX_BANDS],
            smooth_diff: [0.0; MAX_BANDS],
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
    pub fn process(
        &mut self,
        mono: &mut [[Cplx; 64]; SLOTS],
        ahead: &[[Cplx; 32]],
        right: &mut [[Cplx; 64]; SLOTS],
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

        // The hybrid split of the lowest QMF bands. Its filters are centred on the slot they
        // stand for, which takes six slots from before the frame and the six after it.
        let filters: &[HybridFilter] = if f.wide { &t.wide } else { &t.narrow };
        for p in 0..l.hybrid_qmf {
            let mut line = [ZERO; SLOTS + HYBRID_TAPS - 1];
            line[..HYBRID_DELAY].copy_from_slice(&self.hybrid_history[p]);
            for n in 0..SLOTS {
                line[HYBRID_DELAY + n] = mono[n][p];
            }
            for n in 0..HYBRID_DELAY {
                line[HYBRID_DELAY + SLOTS + n] = ahead[n][p];
            }
            let filter = &filters[p];
            for n in 0..SLOTS {
                let mut split = [ZERO; 12];
                for (q, sp) in split.iter_mut().enumerate().take(filter.count) {
                    let mut re = 0.0f32;
                    let mut im = 0.0f32;
                    for j in 0..HYBRID_TAPS {
                        let x = line[n + HYBRID_TAPS - 1 - j];
                        re += filter.tap[q][j][0] * x.re - filter.tap[q][j][1] * x.im;
                        im += filter.tap[q][j][0] * x.im + filter.tap[q][j][1] * x.re;
                    }
                    *sp = Cplx { re, im };
                }
                if f.wide {
                    let base = if p == 0 {
                        0
                    } else if p == 1 {
                        12
                    } else {
                        20 + 4 * (p - 2)
                    };
                    for q in 0..filter.count {
                        self.sub[base + q][n] = split[q];
                    }
                } else if p == 0 {
                    // Eight bands become six: the two at negative frequencies first, the upper
                    // ones in pairs.
                    self.sub[0][n] = split[6];
                    self.sub[1][n] = split[7];
                    self.sub[2][n] = split[0];
                    self.sub[3][n] = split[1];
                    self.sub[4][n] = Cplx {
                        re: split[2].re + split[5].re,
                        im: split[2].im + split[5].im,
                    };
                    self.sub[5][n] = Cplx {
                        re: split[3].re + split[4].re,
                        im: split[3].im + split[4].im,
                    };
                } else if p == 1 {
                    // An odd QMF band runs downwards in frequency.
                    self.sub[6][n] = split[1];
                    self.sub[7][n] = split[0];
                } else {
                    self.sub[8][n] = split[0];
                    self.sub[9][n] = split[1];
                }
            }
        }
        // `mono` is also the output: everything that is needed of the input is copied before
        // the output is written.
        for p in 0..HYBRID_QMF {
            for n in 0..HYBRID_DELAY {
                self.hybrid_history[p][n] = mono[SLOTS - HYBRID_DELAY + n][p];
            }
        }
        for k in l.hybrid_sub..l.sub {
            let qmf = l.qmf_of[k];
            for n in 0..SLOTS {
                self.sub[k][n] = mono[n][qmf];
            }
        }

        self.decorrelate(l, w);
        self.mix(&f, l);

        // Back to QMF bands: the split bands of each are summed.
        let left = mono;
        for n in 0..SLOTS {
            for p in 0..l.hybrid_qmf {
                left[n][p] = ZERO;
                right[n][p] = ZERO;
            }
            for k in 0..l.sub {
                let qmf = l.qmf_of[k];
                if k < l.hybrid_sub {
                    left[n][qmf].re += self.sub[k][n].re;
                    left[n][qmf].im += self.sub[k][n].im;
                    right[n][qmf].re += self.side[k][n].re;
                    right[n][qmf].im += self.side[k][n].im;
                } else {
                    left[n][qmf] = self.sub[k][n];
                    right[n][qmf] = self.side[k][n];
                }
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
        self.hybrid_history = [[ZERO; HYBRID_DELAY]; HYBRID_QMF];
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

    fn clear_decorrelator(&mut self) {
        *self.entry = [[ZERO; 2]; MAX_SUB];
        *self.link_in = [[[ZERO; 5]; LINKS]; MAX_SUB];
        *self.link_out = [[[ZERO; 5]; LINKS]; MAX_SUB];
        *self.delay = [[ZERO; LONG_DELAY]; MAX_SUB];
        self.peak = [0.0; MAX_BANDS];
        self.smooth = [0.0; MAX_BANDS];
        self.smooth_diff = [0.0; MAX_BANDS];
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

    /// The decorrelated copy of `sub` into `side`, 8.6.4.5: all-pass chains, attenuated where a
    /// transient is.
    fn decorrelate(&mut self, l: &Layout, w: usize) {
        const LINK_GAIN: [f32; LINKS] = [0.65143905753106, 0.56471812200776, 0.48954165955695];
        const LINK_DELAY: [usize; LINKS] = [3, 4, 5];
        let t = tables();
        // How much of the decorrelated signal each stereo band lets through in each slot.
        let mut pass = [[0.0f32; SLOTS]; MAX_BANDS];
        let mut power = [[0.0f32; SLOTS]; MAX_BANDS];
        for k in 0..l.sub {
            let p = &mut power[l.parameter[k]];
            for n in 0..SLOTS {
                let x = self.sub[k][n];
                p[n] += x.re * x.re + x.im * x.im;
            }
        }
        for b in 0..l.bands {
            for n in 0..SLOTS {
                let now = power[b][n];
                self.peak[b] = cmax(0.76592833836465f32 * self.peak[b], now);
                self.smooth[b] += 0.25f32 * (now - self.smooth[b]);
                self.smooth_diff[b] += 0.25f32 * (self.peak[b] - now - self.smooth_diff[b]);
                let transient = 1.5f32 * self.smooth_diff[b];
                pass[b][n] = if transient > self.smooth[b] {
                    self.smooth[b] / transient
                } else {
                    1.0
                };
            }
        }
        for k in 0..l.sub {
            let gain = &pass[l.parameter[k]];
            if k >= l.allpass {
                let lag = if k >= l.short_delay { 1 } else { LONG_DELAY };
                let mut line = [ZERO; LONG_DELAY + SLOTS];
                line[..LONG_DELAY].copy_from_slice(&self.delay[k]);
                line[LONG_DELAY..].copy_from_slice(&self.sub[k]);
                self.delay[k].copy_from_slice(&line[SLOTS..]);
                for ((side, out), &gain) in self.side[k]
                    .iter_mut()
                    .zip(&line[LONG_DELAY - lag..])
                    .zip(gain)
                {
                    *side = Cplx {
                        re: out.re * gain,
                        im: out.im * gain,
                    };
                }
                continue;
            }
            let decay = t.decay[w][k];
            let entry_phase = t.entry_phase[w][k];
            // Two slots of delay and a phase turn lead into the chain.
            let mut line = [ZERO; 2 + SLOTS];
            line[..2].copy_from_slice(&self.entry[k]);
            line[2..].copy_from_slice(&self.sub[k]);
            self.entry[k].copy_from_slice(&line[SLOTS..]);
            let mut chain = [ZERO; SLOTS];
            for (x, delayed) in chain.iter_mut().zip(&line) {
                *x = Cplx {
                    re: delayed.re * entry_phase[0] - delayed.im * entry_phase[1],
                    im: delayed.re * entry_phase[1] + delayed.im * entry_phase[0],
                };
            }
            // Link after link, each over the whole frame: a link's output is the next one's
            // input in the same slot, and nothing goes back.
            for m in 0..LINKS {
                // y(n) = -a x(n) + q x(n - d) + a q y(n - d), with a the decayed gain and q
                // the phase turn.
                let a = LINK_GAIN[m] * decay;
                let q = t.link_phase[w][k][m];
                let d = LINK_DELAY[m];
                let mut input = [ZERO; 5 + SLOTS];
                let mut output = [ZERO; 5 + SLOTS];
                input[..d].copy_from_slice(&self.link_in[k][m][..d]);
                output[..d].copy_from_slice(&self.link_out[k][m][..d]);
                input[d..d + SLOTS].copy_from_slice(&chain);
                for n in 0..SLOTS {
                    let x = chain[n];
                    let sum = Cplx {
                        re: input[n].re + a * output[n].re,
                        im: input[n].im + a * output[n].im,
                    };
                    let y = Cplx {
                        re: q[0] * sum.re - q[1] * sum.im - a * x.re,
                        im: q[0] * sum.im + q[1] * sum.re - a * x.im,
                    };
                    output[n + d] = y;
                    chain[n] = y;
                }
                self.link_in[k][m][..d].copy_from_slice(&input[SLOTS..SLOTS + d]);
                self.link_out[k][m][..d].copy_from_slice(&output[SLOTS..SLOTS + d]);
            }
            for ((side, x), &gain) in self.side[k].iter_mut().zip(&chain).zip(gain) {
                *side = Cplx {
                    re: x.re * gain,
                    im: x.im * gain,
                };
            }
        }
    }

    /// The mixing matrices of one envelope, 8.6.4.6.2 and 8.6.4.6.3.
    fn matrices(&mut self, f: &Frame, l: &Layout, v: &Envelope, m: &mut Mix) {
        const COHERENCE: [f64; 8] = [1.0, 0.937, 0.84118, 0.60092, 0.36764, 0.0, -0.589, -1.0];
        let t = tables();
        for b in 0..l.bands {
            let c = t.level[if f.fine_levels { 1 } else { 0 }]
                [(v.iid[b] as i32 + if f.fine_levels { 15 } else { 7 }) as usize]
                as f64;
            let mut rho = COHERENCE[v.icc[b] as usize];
            let (h11, h12, h21, h22);
            if !f.mixing_b {
                let c1 = (2.0 / (1.0 + c * c)).sqrt();
                let c2 = c * c1;
                let alpha = 0.5 * rho.acos();
                let beta = alpha * (c1 - c2) / 2.0f64.sqrt();
                h11 = c2 * (beta + alpha).cos();
                h12 = c1 * (beta - alpha).cos();
                h21 = c2 * (beta + alpha).sin();
                h22 = c1 * (beta - alpha).sin();
            } else {
                rho = if rho < 0.05 { 0.05 } else { rho };
                let alpha = 0.5 * (2.0 * c * rho).atan2(c * c - 1.0);
                let spread = c + 1.0 / c;
                let inner = 1.0 + (4.0 * rho * rho - 4.0) / (spread * spread);
                let mu = (if 0.0 < inner { inner } else { 0.0 }).sqrt();
                let gamma = ((1.0 - mu) / (1.0 + mu)).sqrt().atan();
                h11 = 2.0f64.sqrt() * alpha.cos() * gamma.cos();
                h12 = 2.0f64.sqrt() * alpha.sin() * gamma.cos();
                h21 = -2.0f64.sqrt() * alpha.sin() * gamma.sin();
                h22 = 2.0f64.sqrt() * alpha.cos() * gamma.sin();
            }
            m.h11[b] = Cplx {
                re: h11 as f32,
                im: 0.0,
            };
            m.h12[b] = Cplx {
                re: h12 as f32,
                im: 0.0,
            };
            m.h21[b] = Cplx {
                re: h21 as f32,
                im: 0.0,
            };
            m.h22[b] = Cplx {
                re: h22 as f32,
                im: 0.0,
            };
            if b >= l.phase_bands {
                continue;
            }
            // The phases, smoothed over this envelope and the two before it, turn the left and
            // the right channel. A stream without phases has them at zero.
            let ipd_angle = PI / 4.0 * v.ipd[b] as f64;
            let opd_angle = PI / 4.0 * v.opd[b] as f64;
            let ipd_now = Cplx {
                re: ipd_angle.cos() as f32,
                im: ipd_angle.sin() as f32,
            };
            let opd_now = Cplx {
                re: opd_angle.cos() as f32,
                im: opd_angle.sin() as f32,
            };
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

    /// `sub` and `side` become left and right, with matrices that move in a line from envelope
    /// to envelope.
    fn mix(&mut self, f: &Frame, l: &Layout) {
        let mut from: i32 = -1;
        for e in 0..f.envelopes {
            let mut target = Mix::default();
            let envelope = f.envelope[e];
            self.matrices(f, l, &envelope, &mut target);
            let to = f.border[e];
            let span = (to - from) as f32;
            for k in 0..l.sub {
                let b = l.parameter[k];
                // Bands of negative frequency turn the other way.
                let sign = if l.mirrored[k] { -1.0f32 } else { 1.0f32 };
                let (a11, a12, a21, a22) = (
                    self.mix.h11[b],
                    self.mix.h12[b],
                    self.mix.h21[b],
                    self.mix.h22[b],
                );
                let (b11, b12, b21, b22) =
                    (target.h11[b], target.h12[b], target.h21[b], target.h22[b]);
                let mut n = from + 1;
                while n <= to {
                    let x = (n - from) as f32 / span;
                    let h11 = Cplx {
                        re: a11.re + x * (b11.re - a11.re),
                        im: sign * (a11.im + x * (b11.im - a11.im)),
                    };
                    let h12 = Cplx {
                        re: a12.re + x * (b12.re - a12.re),
                        im: sign * (a12.im + x * (b12.im - a12.im)),
                    };
                    let h21 = Cplx {
                        re: a21.re + x * (b21.re - a21.re),
                        im: sign * (a21.im + x * (b21.im - a21.im)),
                    };
                    let h22 = Cplx {
                        re: a22.re + x * (b22.re - a22.re),
                        im: sign * (a22.im + x * (b22.im - a22.im)),
                    };
                    let nu = n as usize;
                    let s = self.sub[k][nu];
                    let d = self.side[k][nu];
                    self.sub[k][nu] = Cplx {
                        re: h11.re * s.re - h11.im * s.im + h21.re * d.re - h21.im * d.im,
                        im: h11.re * s.im + h11.im * s.re + h21.re * d.im + h21.im * d.re,
                    };
                    self.side[k][nu] = Cplx {
                        re: h12.re * s.re - h12.im * s.im + h22.re * d.re - h22.im * d.im,
                        im: h12.re * s.im + h12.im * s.re + h22.re * d.im + h22.im * d.re,
                    };
                    n += 1;
                }
            }
            self.mix = target;
            from = to;
        }
    }
}
