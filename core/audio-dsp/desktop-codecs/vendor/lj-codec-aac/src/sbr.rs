// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Spectral band replication (ISO/IEC 14496-3 subpart 4, 4.6.18): a line-by-line port of the
//! phone decoder's lj_aac_sbr.cpp. The bitstream of the SBR extension, the frequency band
//! tables, the QMF bank, the generation of the high band from the low band and its adjustment
//! to the transmitted envelope.

use std::f64::consts::PI;
use std::sync::OnceLock;

use crate::bits::BitReader;
use crate::core::{cmin, FRAME};
use crate::huffman::HuffTable;
use crate::ps::{ParametricStereo, HYBRID_QMF};
use crate::tables::*;
use crate::v4::V4;
use crate::wide::{every, widest, Lanes, Quad, Vector};

#[cfg(test)]
#[path = "sbr_plain.rs"]
mod plain;

/// One slot of `N` QMF bands: the real parts side by side, then the imaginary ones.
#[derive(Clone, Copy, Debug)]
pub struct Row<const N: usize> {
    pub re: [f32; N],
    pub im: [f32; N],
}

impl<const N: usize> Row<N> {
    pub(crate) const ZERO: Self = Row {
        re: [0.0; N],
        im: [0.0; N],
    };
}

pub(crate) const SLOTS: usize = 32; // QMF slots of a frame: 16 time slots of 2 QMF samples
const HF_GEN: usize = 8; // slots of low band the generator keeps from the frame before
pub(crate) const HF_ADJ: usize = 2; // slots the adjusted high band lags the newest low band slot
pub(crate) const STORED: usize = SLOTS + HF_GEN;
const MAX_ENVELOPES: usize = 5;
const MAX_NOISE_ENVELOPES: usize = 2;
const MAX_BANDS: usize = 48; // envelope bands at high resolution
const MAX_NOISE_BANDS: usize = 5;
const MAX_PATCHES: usize = 5;
const MAX_LIMITER_BANDS: usize = MAX_BANDS / 2 + MAX_PATCHES + 2;
const SMOOTHING: usize = 4; // earlier slots the gain smoothing filter looks at
const LEVEL_SCALE: f32 = 32768.0; // the envelope's energies are those of 16-bit samples

fn nearest(v: f64) -> i32 {
    (v + 0.5).floor() as i32
}

// ---------------------------------------------------------------------- header and bands

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Header {
    amp_res: i32,
    start_freq: i32,
    stop_freq: i32,
    xover_band: i32,
    freq_scale: i32,
    alter_scale: i32,
    noise_bands: i32,
    limiter_bands: i32,
    limiter_gains: i32,
    interpol_freq: i32,
    smoothing_mode: i32,
}

impl Default for Header {
    fn default() -> Self {
        Header {
            amp_res: 0,
            start_freq: 0,
            stop_freq: 0,
            xover_band: 0,
            freq_scale: 2,
            alter_scale: 1,
            noise_bands: 2,
            limiter_bands: 2,
            limiter_gains: 2,
            interpol_freq: 1,
            smoothing_mode: 1,
        }
    }
}

impl Header {
    /// Whether going from `o` to this header changes the band tables, which restarts the tool.
    fn resets(&self, o: &Header) -> bool {
        self.start_freq != o.start_freq
            || self.stop_freq != o.stop_freq
            || self.xover_band != o.xover_band
            || self.freq_scale != o.freq_scale
            || self.alter_scale != o.alter_scale
            || self.noise_bands != o.noise_bands
    }
}

/// The band tables a header stands for. All borders are QMF band numbers.
#[derive(Clone, Copy, Debug)]
struct Bands {
    k0: i32,
    kx: i32,
    m: i32,
    master_count: i32,
    master: [i32; 65],
    high_count: i32,
    high: [i32; MAX_BANDS + 1],
    low_count: i32,
    low: [i32; MAX_BANDS / 2 + 2],
    noise_count: i32,
    noise: [i32; MAX_NOISE_BANDS + 1],
    limiter_count: i32,
    limiter: [i32; MAX_LIMITER_BANDS + 1],
    patch_count: i32,
    patch_bands: [i32; MAX_PATCHES + 1],
    patch_start: [i32; MAX_PATCHES + 1],
}

impl Default for Bands {
    fn default() -> Self {
        Bands {
            k0: 0,
            kx: 0,
            m: 0,
            master_count: 0,
            master: [0; 65],
            high_count: 0,
            high: [0; MAX_BANDS + 1],
            low_count: 0,
            low: [0; MAX_BANDS / 2 + 2],
            noise_count: 0,
            noise: [0; MAX_NOISE_BANDS + 1],
            limiter_count: 0,
            limiter: [0; MAX_LIMITER_BANDS + 1],
            patch_count: 0,
            patch_bands: [0; MAX_PATCHES + 1],
            patch_start: [0; MAX_PATCHES + 1],
        }
    }
}

/// The master table, 4.6.18.3.2. False when the header asks for a table the standard does not
/// allow.
fn master_table(h: &Header, rate: i32, b: &mut Bands) -> bool {
    const OFFSETS: [[i8; 16]; 6] = [
        [-8, -7, -6, -5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7],
        [-5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13],
        [-5, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16],
        [-6, -4, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16],
        [-4, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16, 20],
        [-2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16, 20, 24],
    ];
    let start_hz = if rate < 32000 {
        3000.0
    } else if rate < 64000 {
        4000.0
    } else {
        5000.0
    };
    let start_min = nearest(start_hz * 128.0 / rate as f64);
    let stop_min = nearest(2.0 * start_hz * 128.0 / rate as f64);
    let row = if rate <= 16000 {
        0
    } else if rate <= 22050 {
        1
    } else if rate <= 24000 {
        2
    } else if rate <= 32000 {
        3
    } else if rate <= 64000 {
        4
    } else {
        5
    };
    let k0 = start_min + OFFSETS[row][h.start_freq as usize] as i32;
    let mut k2;
    if h.stop_freq < 14 {
        if !(1..=64).contains(&stop_min) {
            return false;
        }
        let mut steps = [0i32; 13];
        let sm = stop_min as f64;
        for (p, s) in steps.iter_mut().enumerate() {
            *s = nearest(sm * (64.0 / sm).powf((p + 1) as f64 / 13.0))
                - nearest(sm * (64.0 / sm).powf(p as f64 / 13.0));
        }
        steps.sort_unstable();
        k2 = stop_min;
        for &s in steps.iter().take(h.stop_freq as usize) {
            k2 += s;
        }
    } else {
        k2 = if h.stop_freq == 14 { 2 * k0 } else { 3 * k0 };
    }
    k2 = k2.min(64);
    let widest = if rate >= 48000 {
        32
    } else if rate >= 44100 {
        35
    } else {
        48
    };
    if k0 < 1 || k2 <= k0 || k2 - k0 > widest {
        return false;
    }

    let mut widths = [0i32; 64];
    let count;
    if h.freq_scale == 0 {
        let dk = if h.alter_scale != 0 { 2 } else { 1 };
        count = if h.alter_scale != 0 {
            2 * nearest((k2 - k0) as f64 / 4.0)
        } else {
            2 * ((k2 - k0) / 2)
        };
        if !(1..=63).contains(&count) {
            return false;
        }
        for w in widths.iter_mut().take(count as usize) {
            *w = dk;
        }
        let mut diff = k2 - (k0 + count * dk);
        // What the even band count leaves over is spread one band at a time, from the top down
        // or the bottom up.
        let mut k = if diff < 0 { 0 } else { count - 1 };
        let step = if diff < 0 { 1 } else { -1 };
        while diff != 0 && k >= 0 && k < count {
            widths[k as usize] -= step;
            k += step;
            diff += step;
        }
        if diff != 0 {
            return false;
        }
    } else {
        let bands = if h.freq_scale == 1 {
            12
        } else if h.freq_scale == 2 {
            10
        } else {
            8
        };
        let warp = if h.alter_scale != 0 { 1.3 } else { 1.0 };
        let two_regions = k2 as f64 / k0 as f64 > 2.2449;
        let k1 = if two_regions { 2 * k0 } else { k2 };
        let count0 = 2 * nearest(bands as f64 * (k1 as f64 / k0 as f64).log2() / 2.0);
        if !(1..=63).contains(&count0) {
            return false;
        }
        let ratio0 = k1 as f64 / k0 as f64;
        for k in 0..count0 {
            widths[k as usize] = nearest(k0 as f64 * ratio0.powf((k + 1) as f64 / count0 as f64))
                - nearest(k0 as f64 * ratio0.powf(k as f64 / count0 as f64));
        }
        widths[..count0 as usize].sort_unstable();
        let mut c = count0;
        if two_regions {
            let count1 = 2 * nearest(bands as f64 * (k2 as f64 / k1 as f64).log2() / (2.0 * warp));
            if count1 < 1 || count0 + count1 > 63 {
                return false;
            }
            let ratio1 = k2 as f64 / k1 as f64;
            let (lower, upper) = widths.split_at_mut(count0 as usize);
            for k in 0..count1 {
                upper[k as usize] =
                    nearest(k1 as f64 * ratio1.powf((k + 1) as f64 / count1 as f64))
                        - nearest(k1 as f64 * ratio1.powf(k as f64 / count1 as f64));
            }
            let upper = &mut upper[..count1 as usize];
            upper.sort_unstable();
            // The first band of the upper region must not be narrower than the last of the
            // lower one.
            let last_lower = lower[count0 as usize - 1];
            if upper[0] < last_lower {
                let mut change = last_lower - upper[0];
                change = change.min((upper[count1 as usize - 1] - upper[0]) / 2);
                upper[0] += change;
                upper[count1 as usize - 1] -= change;
                upper.sort_unstable();
            }
            c += count1;
        }
        count = c;
    }
    b.k0 = k0;
    b.master_count = count;
    b.master[0] = k0;
    for k in 0..count as usize {
        if widths[k] < 1 {
            return false;
        }
        b.master[k + 1] = b.master[k] + widths[k];
    }
    b.master[count as usize] <= 64
}

/// The tables derived from the master table: 4.6.18.3.2, the patches of 4.6.18.6.3, the
/// limiter of 4.6.18.7.
fn derived_tables(h: &Header, rate: i32, b: &mut Bands) -> bool {
    b.high_count = b.master_count - h.xover_band;
    if b.high_count < 1 || b.high_count > MAX_BANDS as i32 {
        return false;
    }
    for k in 0..=b.high_count as usize {
        b.high[k] = b.master[k + h.xover_band as usize];
    }
    b.kx = b.high[0];
    b.m = b.high[b.high_count as usize] - b.kx;
    if b.kx > 32 || b.kx + b.m > 64 || b.m < 1 {
        return false;
    }
    let odd = b.high_count & 1;
    b.low_count = b.high_count / 2 + odd;
    b.low[0] = b.high[0];
    for k in 1..=b.low_count {
        b.low[k as usize] = b.high[(2 * k - odd) as usize];
    }

    let k2 = b.master[b.master_count as usize];
    b.noise_count = 1.max(nearest(
        h.noise_bands as f64 * (k2 as f64 / b.kx as f64).log2(),
    ));
    if b.noise_count > MAX_NOISE_BANDS as i32 {
        return false;
    }
    b.noise[0] = b.low[0];
    let mut i = 0;
    for k in 1..=b.noise_count {
        i += (b.low_count - i) / (b.noise_count + 1 - k);
        b.noise[k as usize] = b.low[i as usize];
    }

    // The patches: which stretch of the low band is copied to which stretch of the high band.
    let mut msb = b.k0;
    let mut usb = b.kx;
    let mut target = b.master_count;
    let goal = nearest(2.048e6 / rate as f64);
    if goal < b.kx + b.m {
        target = 0;
        let mut i = 0;
        while i <= b.master_count && b.master[i as usize] < goal {
            target = i + 1;
            i += 1;
        }
        target = target.min(b.master_count);
    }
    b.patch_count = 0;
    let mut sb;
    let mut round = 0;
    loop {
        if round > 64 {
            return false;
        }
        let mut odd_start;
        let mut j = target;
        loop {
            if j < 0 {
                return false;
            }
            sb = b.master[j as usize];
            odd_start = (sb - 2 + b.k0) & 1;
            if sb <= b.k0 - 1 + msb - odd_start {
                break;
            }
            j -= 1;
        }
        if b.patch_count >= MAX_PATCHES as i32 {
            return false;
        }
        let pc = b.patch_count as usize;
        b.patch_bands[pc] = (sb - usb).max(0);
        b.patch_start[pc] = b.k0 - odd_start - b.patch_bands[pc];
        if b.patch_bands[pc] > 0 {
            if b.patch_start[pc] < 0 {
                return false;
            }
            usb = sb;
            msb = sb;
            b.patch_count += 1;
        } else {
            msb = b.kx;
        }
        if b.master[target as usize] - sb < 3 {
            target = b.master_count;
        }
        if sb == b.kx + b.m {
            break;
        }
        round += 1;
    }
    if b.patch_count > 1 && b.patch_bands[b.patch_count as usize - 1] < 3 {
        b.patch_count -= 1;
    }
    if b.patch_count < 1 {
        return false;
    }

    // The limiter bands: the low resolution table, cut at the patch borders, with too narrow
    // bands merged.
    if h.limiter_bands == 0 {
        b.limiter[0] = b.low[0];
        b.limiter[1] = b.low[b.low_count as usize];
        b.limiter_count = 1;
        return true;
    }
    const PER_OCTAVE: [f64; 3] = [1.2, 2.0, 3.0];
    let mut borders = [0i32; MAX_PATCHES + 1];
    borders[0] = b.kx;
    for k in 1..=b.patch_count as usize {
        borders[k] = borders[k - 1] + b.patch_bands[k - 1];
    }
    let pc = b.patch_count as usize;
    let is_border = |value: i32| borders[..=pc].contains(&value);
    let mut table = [0i32; MAX_LIMITER_BANDS + 1];
    let mut last = b.low_count + b.patch_count - 1;
    for k in 0..=b.low_count as usize {
        table[k] = b.low[k];
    }
    for k in 1..pc {
        table[b.low_count as usize + k] = borders[k];
    }
    table[..=last as usize].sort_unstable();
    let mut k = 1;
    while k <= last {
        let ku = k as usize;
        let octaves = (table[ku] as f64 / table[ku - 1] as f64).log2();
        if octaves * PER_OCTAVE[h.limiter_bands as usize - 1] >= 0.49 {
            k += 1;
            continue;
        }
        let remove_at = if table[ku] == table[ku - 1] || !is_border(table[ku]) {
            Some(ku)
        } else if !is_border(table[ku - 1]) {
            Some(ku - 1)
        } else {
            None
        };
        match remove_at {
            Some(at) => {
                for i in at..last as usize {
                    table[i] = table[i + 1];
                }
                last -= 1;
            }
            None => k += 1,
        }
    }
    if last < 1 {
        return false;
    }
    b.limiter_count = last;
    b.limiter[..=last as usize].copy_from_slice(&table[..=last as usize]);
    true
}

// ------------------------------------------------------------------------ one frame's data

/// The time grid of a frame's envelopes, in time slots (two QMF slots each).
#[derive(Clone, Copy, Debug)]
struct Grid {
    envelopes: i32,
    noise_envelopes: i32,
    border: [i32; MAX_ENVELOPES + 1],
    noise_border: [i32; MAX_NOISE_ENVELOPES + 1],
    high_resolution: [i32; MAX_ENVELOPES],
    /// l_A: the envelope a transient starts, or -1.
    transient: i32,
    amp_res: i32,
}

impl Default for Grid {
    fn default() -> Self {
        Grid {
            envelopes: 1,
            noise_envelopes: 1,
            border: [0, 16, 0, 0, 0, 0],
            noise_border: [0, 16, 0],
            high_resolution: [0; MAX_ENVELOPES],
            transient: -1,
            amp_res: 0,
        }
    }
}

/// What the bitstream says about one channel in one frame, dequantised.
#[derive(Clone, Copy, Debug)]
struct FrameData {
    grid: Grid,
    inverse_filtering: [i32; MAX_NOISE_BANDS],
    harmonic: [bool; MAX_BANDS],
    energy: [[f32; MAX_BANDS]; MAX_ENVELOPES],
    noise: [[f32; MAX_NOISE_BANDS]; MAX_NOISE_ENVELOPES],
}

impl Default for FrameData {
    fn default() -> Self {
        FrameData {
            grid: Grid::default(),
            inverse_filtering: [0; MAX_NOISE_BANDS],
            harmonic: [false; MAX_BANDS],
            energy: [[0.0; MAX_BANDS]; MAX_ENVELOPES],
            noise: [[0.0; MAX_NOISE_BANDS]; MAX_NOISE_ENVELOPES],
        }
    }
}

/// The quantised values of a channel's last envelope and noise floor, which the next frame's
/// deltas build on.
#[derive(Clone, Copy, Debug)]
struct DeltaState {
    envelope: [i32; MAX_BANDS],
    noise: [i32; MAX_NOISE_BANDS],
    high_resolution: i32,
}

impl Default for DeltaState {
    fn default() -> Self {
        DeltaState {
            envelope: [0; MAX_BANDS],
            noise: [0; MAX_NOISE_BANDS],
            high_resolution: 0,
        }
    }
}

/// One channel's values while a frame is read: as integers, before the two channels are
/// uncoupled.
#[derive(Clone, Copy)]
struct Raw {
    delta_envelope: [i32; MAX_ENVELOPES],
    delta_noise: [i32; MAX_NOISE_ENVELOPES],
    envelope: [[i32; MAX_BANDS]; MAX_ENVELOPES],
    noise: [[i32; MAX_NOISE_BANDS]; MAX_NOISE_ENVELOPES],
}

impl Default for Raw {
    fn default() -> Self {
        Raw {
            delta_envelope: [0; MAX_ENVELOPES],
            delta_noise: [0; MAX_NOISE_ENVELOPES],
            envelope: [[0; MAX_BANDS]; MAX_ENVELOPES],
            noise: [[0; MAX_NOISE_BANDS]; MAX_NOISE_ENVELOPES],
        }
    }
}

struct Codes {
    time_env15: HuffTable,
    freq_env15: HuffTable,
    time_bal15: HuffTable,
    freq_bal15: HuffTable,
    time_env30: HuffTable,
    freq_env30: HuffTable,
    time_bal30: HuffTable,
    freq_bal30: HuffTable,
    time_noise30: HuffTable,
    time_noise_bal30: HuffTable,
}

fn codes() -> &'static Codes {
    static C: OnceLock<Codes> = OnceLock::new();
    C.get_or_init(|| Codes {
        time_env15: HuffTable::new(&SBR_T_HUFFMAN_ENV_1_5DB),
        freq_env15: HuffTable::new(&SBR_F_HUFFMAN_ENV_1_5DB),
        time_bal15: HuffTable::new(&SBR_T_HUFFMAN_ENV_BAL_1_5DB),
        freq_bal15: HuffTable::new(&SBR_F_HUFFMAN_ENV_BAL_1_5DB),
        time_env30: HuffTable::new(&SBR_T_HUFFMAN_ENV_3_0DB),
        freq_env30: HuffTable::new(&SBR_F_HUFFMAN_ENV_3_0DB),
        time_bal30: HuffTable::new(&SBR_T_HUFFMAN_ENV_BAL_3_0DB),
        freq_bal30: HuffTable::new(&SBR_F_HUFFMAN_ENV_BAL_3_0DB),
        time_noise30: HuffTable::new(&SBR_T_HUFFMAN_NOISE_3_0DB),
        time_noise_bal30: HuffTable::new(&SBR_T_HUFFMAN_NOISE_BAL_3_0DB),
    })
}

/// sbr_grid() and the borders it stands for, 4.6.18.3.3.
fn read_grid(bits: &mut BitReader, header_amp_res: i32, g: &mut Grid) -> bool {
    let frame_class = bits.read_i(2);
    let mut lead = 0;
    let mut trail = 16;
    let mut lead_count = 0;
    let mut trail_count = 0;
    let mut pointer = 0;
    let mut lead_step = [0i32; 4];
    let mut trail_step = [0i32; 4];
    g.amp_res = header_amp_res;
    if frame_class == 0 {
        // FIXFIX
        g.envelopes = 1 << bits.read(2);
        if g.envelopes > 4 {
            return false;
        }
        if g.envelopes == 1 {
            g.amp_res = 0;
        }
        let resolution = bits.read_i(1);
        for e in 0..g.envelopes as usize {
            g.high_resolution[e] = resolution;
        }
        lead_count = g.envelopes - 1;
        for e in 0..lead_count as usize {
            lead_step[e] = 16 / g.envelopes;
        }
    } else {
        if frame_class != 1 {
            lead = bits.read_i(2); // VARFIX, VARVAR
        }
        if frame_class != 2 {
            trail = 16 + bits.read_i(2); // FIXVAR, VARVAR
        }
        if frame_class != 1 {
            lead_count = bits.read_i(2);
        }
        if frame_class != 2 {
            trail_count = bits.read_i(2);
        }
        g.envelopes = lead_count + trail_count + 1;
        if g.envelopes > if frame_class == 3 { 5 } else { 4 } {
            return false;
        }
        for s in lead_step.iter_mut().take(lead_count as usize) {
            *s = 2 * bits.read_i(2) + 2;
        }
        for s in trail_step.iter_mut().take(trail_count as usize) {
            *s = 2 * bits.read_i(2) + 2;
        }
        let mut pointer_bits = 0;
        while (1 << pointer_bits) < g.envelopes + 1 {
            pointer_bits += 1;
        }
        pointer = bits.read_i(pointer_bits);
        if pointer > g.envelopes + 1 {
            return false;
        }
        for e in 0..g.envelopes {
            let at = if frame_class == 1 {
                g.envelopes - 1 - e
            } else {
                e
            };
            g.high_resolution[at as usize] = bits.read_i(1);
        }
    }
    let ne = g.envelopes as usize;
    g.border[0] = lead;
    g.border[ne] = trail;
    for e in 1..=lead_count as usize {
        g.border[e] = g.border[e - 1] + lead_step[e - 1];
    }
    let mut e = ne as i32 - 1;
    while e > lead_count {
        let eu = e as usize;
        g.border[eu] = g.border[eu + 1] - trail_step[ne - 1 - eu];
        e -= 1;
    }
    for e in 0..ne {
        if g.border[e + 1] <= g.border[e] {
            return false;
        }
    }

    g.noise_envelopes = if g.envelopes > 1 { 2 } else { 1 };
    g.noise_border[0] = g.border[0];
    g.noise_border[g.noise_envelopes as usize] = g.border[ne];
    if g.noise_envelopes == 2 {
        let middle = if frame_class == 0 {
            g.envelopes / 2
        } else if frame_class == 2 {
            if pointer == 0 {
                1
            } else if pointer == 1 {
                g.envelopes - 1
            } else {
                pointer - 1
            }
        } else if pointer > 1 {
            g.envelopes + 1 - pointer
        } else {
            g.envelopes - 1
        };
        if middle < 1 || middle >= g.envelopes {
            return false;
        }
        g.noise_border[1] = g.border[middle as usize];
    }
    g.transient = if frame_class == 0 {
        -1
    } else if frame_class == 2 {
        if pointer > 1 {
            pointer - 1
        } else {
            -1
        }
    } else if pointer == 0 {
        -1
    } else {
        g.envelopes + 1 - pointer
    };
    !bits.overrun()
}

/// Reads the envelopes of one channel as quantiser steps; `balance` for the second channel of
/// a coupled pair.
fn read_envelopes(
    bits: &mut BitReader,
    b: &Bands,
    g: &Grid,
    balance: bool,
    before: &DeltaState,
    raw: &mut Raw,
) -> bool {
    let c = codes();
    let time_code = if balance {
        if g.amp_res != 0 {
            &c.time_bal30
        } else {
            &c.time_bal15
        }
    } else if g.amp_res != 0 {
        &c.time_env30
    } else {
        &c.time_env15
    };
    let freq_code = if balance {
        if g.amp_res != 0 {
            &c.freq_bal30
        } else {
            &c.freq_bal15
        }
    } else if g.amp_res != 0 {
        &c.freq_env30
    } else {
        &c.freq_env15
    };
    let start_bits = (if balance { 5 } else { 6 }) + (if g.amp_res != 0 { 0 } else { 1 });
    let scale = if balance { 2 } else { 1 };
    let limit = if balance {
        if g.amp_res != 0 {
            24
        } else {
            48
        }
    } else if g.amp_res != 0 {
        63
    } else {
        127
    };
    for e in 0..g.envelopes as usize {
        let high = g.high_resolution[e];
        let count = if high != 0 { b.high_count } else { b.low_count } as usize;
        if raw.delta_envelope[e] == 0 {
            raw.envelope[e][0] = scale * bits.read_i(start_bits);
            for k in 1..count {
                let Some(delta) = freq_code.decode(bits) else {
                    return false;
                };
                raw.envelope[e][k] = raw.envelope[e][k - 1] + scale * delta[0] as i32;
            }
        } else {
            let old: [i32; MAX_BANDS] = if e > 0 {
                raw.envelope[e - 1]
            } else {
                before.envelope
            };
            let old_high = if e > 0 {
                g.high_resolution[e - 1]
            } else {
                before.high_resolution
            };
            for k in 0..count {
                let Some(delta) = time_code.decode(bits) else {
                    return false;
                };
                // The envelope before may be on the other band table: take its band that lies
                // over this one.
                let mut from = k;
                if high != 0 && old_high == 0 {
                    from = 0;
                    while from + 1 < b.low_count as usize && b.low[from + 1] <= b.high[k] {
                        from += 1;
                    }
                } else if high == 0 && old_high != 0 {
                    from = 0;
                    while from + 1 < b.high_count as usize && b.high[from] < b.low[k] {
                        from += 1;
                    }
                }
                raw.envelope[e][k] = old[from] + scale * delta[0] as i32;
            }
        }
        for k in 0..count {
            let v = raw.envelope[e][k];
            if v < 0 || v > limit {
                return false;
            }
        }
    }
    !bits.overrun()
}

fn read_noise(
    bits: &mut BitReader,
    b: &Bands,
    g: &Grid,
    balance: bool,
    before: &DeltaState,
    raw: &mut Raw,
) -> bool {
    let c = codes();
    let time_code = if balance {
        &c.time_noise_bal30
    } else {
        &c.time_noise30
    };
    let freq_code = if balance {
        &c.freq_bal30
    } else {
        &c.freq_env30
    };
    let scale = if balance { 2 } else { 1 };
    let limit = if balance { 24 } else { 30 };
    for e in 0..g.noise_envelopes as usize {
        let old: [i32; MAX_NOISE_BANDS] = if e > 0 {
            raw.noise[e - 1]
        } else {
            before.noise
        };
        for k in 0..b.noise_count as usize {
            if raw.delta_noise[e] == 0 && k == 0 {
                raw.noise[e][0] = scale * bits.read_i(5);
                continue;
            }
            let code = if raw.delta_noise[e] != 0 {
                time_code
            } else {
                freq_code
            };
            let Some(delta) = code.decode(bits) else {
                return false;
            };
            let base = if raw.delta_noise[e] != 0 {
                old[k]
            } else {
                raw.noise[e][k - 1]
            };
            raw.noise[e][k] = base + scale * delta[0] as i32;
        }
        for k in 0..b.noise_count as usize {
            let v = raw.noise[e][k];
            if v < 0 || v > limit {
                return false;
            }
        }
    }
    !bits.overrun()
}

fn read_directions(bits: &mut BitReader, g: &Grid, raw: &mut Raw) {
    for e in 0..g.envelopes as usize {
        raw.delta_envelope[e] = bits.read_i(1);
    }
    for e in 0..g.noise_envelopes as usize {
        raw.delta_noise[e] = bits.read_i(1);
    }
}

fn read_harmonics(bits: &mut BitReader, b: &Bands, f: &mut FrameData) {
    f.harmonic = [false; MAX_BANDS];
    if bits.read(1) == 0 {
        return;
    }
    for k in 0..b.high_count as usize {
        f.harmonic[k] = bits.read(1) != 0;
    }
}

fn remember(b: &Bands, g: &Grid, raw: &Raw, state: &mut DeltaState) {
    let last = g.envelopes as usize - 1;
    state.high_resolution = g.high_resolution[last];
    let count = if state.high_resolution != 0 {
        b.high_count
    } else {
        b.low_count
    } as usize;
    state.envelope[..count].copy_from_slice(&raw.envelope[last][..count]);
    let nc = b.noise_count as usize;
    state.noise[..nc].copy_from_slice(&raw.noise[g.noise_envelopes as usize - 1][..nc]);
}

/// Quantiser steps to energies, 4.6.18.3.5, for a channel that is coded by itself.
fn dequantise(b: &Bands, raw: &Raw, f: &mut FrameData) {
    let g = f.grid;
    let per_step: f32 = if g.amp_res != 0 { 1.0 } else { 0.5 };
    for e in 0..g.envelopes as usize {
        let count = if g.high_resolution[e] != 0 {
            b.high_count
        } else {
            b.low_count
        } as usize;
        for k in 0..count {
            f.energy[e][k] = 64.0f32 * (raw.envelope[e][k] as f32 * per_step).exp2();
        }
    }
    for e in 0..g.noise_envelopes as usize {
        for k in 0..b.noise_count as usize {
            f.noise[e][k] = (6.0f32 - raw.noise[e][k] as f32).exp2();
        }
    }
}

/// The same for a coupled pair: the first channel carries the level of both, the second their
/// balance.
fn dequantise_coupled(
    b: &Bands,
    level: &Raw,
    balance: &Raw,
    left: &mut FrameData,
    right: &mut FrameData,
) {
    let g = left.grid;
    let per_step: f32 = if g.amp_res != 0 { 1.0 } else { 0.5 };
    for e in 0..g.envelopes as usize {
        let count = if g.high_resolution[e] != 0 {
            b.high_count
        } else {
            b.low_count
        } as usize;
        for k in 0..count {
            let sum = 64.0f32 * (level.envelope[e][k] as f32 * per_step + 1.0f32).exp2();
            let ratio = (12.0f32 - balance.envelope[e][k] as f32 * per_step).exp2();
            left.energy[e][k] = sum / (1.0f32 + ratio);
            right.energy[e][k] = left.energy[e][k] * ratio;
        }
    }
    for e in 0..g.noise_envelopes as usize {
        for k in 0..b.noise_count as usize {
            let sum = (6.0f32 - level.noise[e][k] as f32 + 1.0f32).exp2();
            let ratio = (12.0f32 - balance.noise[e][k] as f32).exp2();
            left.noise[e][k] = sum / (1.0f32 + ratio);
            right.noise[e][k] = left.noise[e][k] * ratio;
        }
    }
}

// ------------------------------------------------------------------------------- QMF bank

/// Synthesis outputs whose factors lie side by side.
const LANES: usize = 16;

/// The factors of the two filterbanks. Every output is a sum over the inputs in their order; the
/// factors lie so that the sums of many outputs run side by side.
struct QmfTables {
    /// Every other of the prototype's values, as the analysis takes them.
    window: [f32; 320],
    /// 2 exp(i pi/64 (k + 1/2)(2n - 1/2)), [n][k].
    analysis: Box<[Row<32>; 64]>,
    /// 1/64 exp(i pi/128 (k + 1/2)(2n - 255)), [block of n][k][n in the block].
    synthesis: Vec<[Row<LANES>; 64]>,
    /// The synthesis factors of output 127 - n are those of n with the real part negated, bit
    /// for bit, as they are in exact arithmetic: whether they also are here is up to the C
    /// library's sine and cosine.
    mirrored: bool,
}

fn qmf_tables() -> &'static QmfTables {
    static T: OnceLock<QmfTables> = OnceLock::new();
    T.get_or_init(|| {
        let mut analysis = Box::new([Row::ZERO; 64]);
        for (n, row) in analysis.iter_mut().enumerate() {
            for k in 0..32 {
                let angle = PI / 64.0 * (k as f64 + 0.5) * ((2 * n) as f64 - 0.5);
                row.re[k] = (2.0 * angle.cos()) as f32;
                row.im[k] = (2.0 * angle.sin()) as f32;
            }
        }
        let mut synthesis = vec![[Row::ZERO; 64]; 128 / LANES];
        for n in 0..128 {
            for k in 0..64 {
                let angle = PI / 128.0 * (k as f64 + 0.5) * (2 * n as i32 - 255) as f64;
                let f = &mut synthesis[n / LANES][k];
                f.re[n % LANES] = (angle.cos() / 64.0) as f32;
                f.im[n % LANES] = (angle.sin() / 64.0) as f32;
            }
        }
        let half = synthesis.len() / 2;
        let mirrored = (0..half * LANES).all(|n| {
            let m = 127 - n;
            let (a, b) = (&synthesis[n / LANES], &synthesis[m / LANES]);
            a.iter().zip(b).all(|(a, b)| {
                let (i, j) = (n % LANES, m % LANES);
                a.re[i].to_bits() == (-b.re[j]).to_bits() && a.im[i].to_bits() == b.im[j].to_bits()
            })
        });
        QmfTables {
            window: std::array::from_fn(|n| SBR_QMF_C[2 * n]),
            analysis,
            synthesis,
            mirrored,
        }
    })
}

/// Samples the analysis of a slot looks at.
pub(crate) const ANALYSIS_TAPS: usize = 320;

widest!(
    /// The bands `from` to `to` (both multiples of four, `to` at most 32) of slots of 32, at most a
    /// frame's, 4.6.18.4.1. `samples`: the slots' samples and the 288 before them at the level of
    /// 16-bit samples, the newest first.
    pub(crate) fn analyse_slots(samples: &[f32], from: usize, to: usize, out: &mut [Row<32>]) =
        analyse_slots_in
);

#[inline(always)]
fn analyse_slots_in<V: Lanes>(samples: &[f32], from: usize, to: usize, out: &mut [Row<32>]) {
    let t = qmf_tables();
    let slots = out.len();
    let samples = &samples[..32 * slots + ANALYSIS_TAPS - 32];
    let mut folded = [[0.0f32; 64]; SLOTS];
    let folded = &mut folded[..slots];
    // A register's factors stay in place while it goes through all slots.
    for i in 0..64 / V::WIDTH {
        let at = i * V::WIDTH;
        let factors: [V; 5] = std::array::from_fn(|j| V::at(&t.window, 64 * j + at));
        for (s, folded) in folded.iter_mut().enumerate() {
            let history = &samples[32 * (slots - 1 - s)..];
            let history = history.first_chunk::<ANALYSIS_TAPS>().expect("a slot");
            let mut sum = V::splat(0.0);
            for (h, c) in history.as_chunks::<64>().0.iter().zip(&factors) {
                sum = sum.add(V::at(h, at).mul(*c));
            }
            sum.put(folded, at);
        }
    }
    // Whether registers hold just the bands that are asked for.
    let exact = (to.max(from) - from).is_multiple_of(V::WIDTH);
    let mut more = Row::ZERO;
    for (folded, out) in folded.iter().zip(out) {
        let made = if exact { &mut *out } else { &mut more };
        let mut k = from;
        while k < to {
            // As many sums at a time as registers hold; not few, where each would wait for its own
            // last addition.
            k += match (to - k).div_ceil(V::WIDTH) {
                6 => analyse_bands::<V, 6>(folded, &t.analysis, k, made),
                5 => analyse_bands::<V, 5>(folded, &t.analysis, k, made),
                4.. => analyse_bands::<V, 4>(folded, &t.analysis, k, made),
                3 => analyse_bands::<V, 3>(folded, &t.analysis, k, made),
                2 => analyse_bands::<V, 2>(folded, &t.analysis, k, made),
                _ => analyse_bands::<V, 1>(folded, &t.analysis, k, made),
            };
        }
        if !exact {
            out.re[from..to].copy_from_slice(&more.re[from..to]);
            out.im[from..to].copy_from_slice(&more.im[from..to]);
        }
    }
}

/// The sums of `N` registers of analysis bands from `at` on, or from before it where they would
/// go past the last one; how many bands that is.
#[inline(always)]
fn analyse_bands<V: Lanes, const N: usize>(
    folded: &[f32; 64],
    factors: &[Row<32>; 64],
    at: usize,
    out: &mut Row<32>,
) -> usize {
    let bands = N * 4 * V::FOURS;
    let at = at.min(32 - bands);
    let (mut re, mut im) = ([V::splat(0.0); N], [V::splat(0.0); N]);
    for (&x, f) in folded.iter().zip(factors) {
        let x = V::splat(x);
        let (f_re, f_im) = (&f.re[at..at + bands], &f.im[at..at + bands]);
        let (f_re, f_im) = (V::blocks(f_re).0, V::blocks(f_im).0);
        for i in 0..N {
            re[i] = re[i].add(x.mul(V::load(&f_re[i])));
        }
        for i in 0..N {
            im[i] = im[i].add(x.mul(V::load(&f_im[i])));
        }
    }
    let to_re = V::blocks_mut(&mut out.re[at..at + bands]).0;
    let to_im = V::blocks_mut(&mut out.im[at..at + bands]).0;
    for i in 0..N {
        re[i].store(&mut to_re[i]);
        im[i].store(&mut to_im[i]);
    }
    bands
}

/// The synthesis bank's memory: slots of 128 values, the newest first. New slots go in front of
/// the nine that are still wanted, which move only when the room there is used up.
pub(crate) struct SynthesisHistory {
    values: [f32; PAST + 128 * SLOTS],
    /// Where the newest slot begins.
    at: usize,
}

/// Values of the slots before that a slot's sound takes.
const PAST: usize = 9 * 128;

impl SynthesisHistory {
    pub(crate) fn new() -> Self {
        SynthesisHistory {
            values: [0.0; PAST + 128 * SLOTS],
            at: 0,
        }
    }

    /// Room for `slots` new slots, at most a frame's, in front of the last nine; and these.
    fn next(&mut self, slots: usize) -> &mut [f32] {
        let new = 128 * slots;
        if self.at < new {
            let to = 128 * SLOTS;
            self.values.copy_within(self.at..self.at + PAST, to);
            self.at = to;
        }
        self.at -= new;
        &mut self.values[self.at..self.at + new + PAST]
    }
}

widest!(
    /// Slots of 64 complex bands, at most a frame's, to 64 samples each, 4.6.18.4.2. The sign of a
    /// band's zero does not matter: the sums start at +0, and what starts so never becomes -0, so
    /// that a zero of either sign adds nothing.
    pub(crate) fn synthesise_slots(
        history: &mut SynthesisHistory,
        input: &[Row<64>],
        out: &mut [f32],
    ) = synthesise_slots_in
);

#[inline(always)]
fn synthesise_slots_in<V: Lanes>(
    history: &mut SynthesisHistory,
    input: &[Row<64>],
    out: &mut [f32],
) {
    let t = qmf_tables();
    let history = history.next(input.len());
    let (slots, _) = history.as_chunks_mut::<128>();
    let slots = &mut slots[..input.len()];
    if t.mirrored {
        modulate_mirrored_in::<V>(t, input, slots);
    } else {
        modulate_in::<V>(t, input, slots);
    }
    let level = V::splat(1.0f32 / LEVEL_SCALE);
    // 256 of the memory go with 128 of the window: the first 64 and the last of each. A register's
    // factors stay in place while it goes through all slots.
    for i in 0..64 / V::WIDTH {
        let at = i * V::WIDTH;
        let factors: [(V, V); 5] = std::array::from_fn(|j| {
            let c = &SBR_QMF_C.as_chunks::<128>().0[j];
            (V::at(&c[..64], at), V::at(&c[64..], at))
        });
        for (s, out) in out[..64 * input.len()]
            .as_chunks_mut::<64>()
            .0
            .iter_mut()
            .enumerate()
        {
            let history = &history[128 * (input.len() - 1 - s)..];
            let history = history.first_chunk::<1280>().expect("ten slots");
            let mut sum = V::splat(0.0);
            for (h, c) in history.as_chunks::<256>().0.iter().zip(&factors) {
                sum = sum.add(V::at(&h[..64], at).mul(c.0));
                sum = sum.add(V::at(&h[192..], at).mul(c.1));
            }
            sum.mul(level).put(out, at);
        }
    }
}

/// Bands up to the last one with sound: those above it add nothing to a synthesis.
pub(crate) fn bands_with_sound(input: &Row<64>) -> usize {
    (0..64)
        .rposition(|k| input.re[k] != 0.0 || input.im[k] != 0.0)
        .map_or(0, |last| last + 1)
}

fn all_bands_with_sound(input: &[Row<64>]) -> [usize; SLOTS] {
    let mut used = [0; SLOTS];
    for (used, input) in used.iter_mut().zip(input) {
        *used = bands_with_sound(input);
    }
    used
}

/// Registers of synthesis sums made at a time: enough that none waits for its last addition.
const SUMS: usize = 4;

/// Register `i` of the factors of [`SUMS`] times a register of outputs, which lie in one block of
/// the table or in two.
#[inline(always)]
fn factor<V: Lanes>(first: &Row<LANES>, last: &Row<LANES>, i: usize) -> (V, V) {
    let each = LANES / (4 * V::FOURS);
    let f = if i < each { first } else { last };
    (
        V::load(&V::blocks(&f.re).0[i % each]),
        V::load(&V::blocks(&f.im).0[i % each]),
    )
}

/// The 128 sums of each synthesis slot over its bands; the slots lie the newest first. All slots
/// with one part of the factors, then with the next: the whole table does not fit the fastest
/// memory of many processors.
#[inline(always)]
fn modulate_in<V: Lanes>(t: &QmfTables, input: &[Row<64>], slots: &mut [[f32; 128]]) {
    let used = all_bands_with_sound(input);
    for b in 0..128 / (SUMS * V::WIDTH) {
        let (first, last) = blocks_of_factors::<V>(t, b);
        for ((input, &used), slot) in input.iter().zip(&used).zip(slots.iter_mut().rev()) {
            let mut sum = [V::splat(0.0); SUMS];
            for k in 0..used.min(64) {
                let (re, im) = (V::splat(input.re[k]), V::splat(input.im[k]));
                for i in 0..SUMS {
                    let f = factor::<V>(&first[k], &last[k], i);
                    sum[i] = sum[i].add(re.mul(f.0).sub(im.mul(f.1)));
                }
            }
            let out = &mut V::blocks_mut(slot).0.as_chunks_mut::<SUMS>().0[b];
            for i in 0..SUMS {
                sum[i].store(&mut out[i]);
            }
        }
    }
}

#[inline(always)]
fn blocks_of_factors<V: Lanes>(t: &QmfTables, b: usize) -> (&[Row<LANES>; 64], &[Row<LANES>; 64]) {
    let first = b * V::FOURS;
    (&t.synthesis[first], &t.synthesis[first + V::FOURS - 1])
}

/// A band into the sums of [`modulate_mirrored_in`]; `times`: the band's parts times those of a
/// factor.
#[inline(always)]
fn add_band<V: Lanes>(
    sum: &mut [V; SUMS],
    other: &mut [V; SUMS],
    one: V,
    first: &Row<LANES>,
    last: &Row<LANES>,
    times: impl Fn((V, V)) -> (V, V),
) {
    for i in 0..SUMS {
        let (p, q) = times(factor(first, last, i));
        sum[i] = sum[i].add(p.sub(q));
        other[i] = other[i].add_product_of_one(p.add(q), one);
    }
}

/// [`modulate_in`] for mirrored factors: where the sum for n adds p - q, the one for 127 - n adds
/// -p - q. Rounding does not depend on the sign, so that sum is minus the one of p + q, but for
/// the sign of a zero, which is + in every sum that starts at +0: hence `0.0 -`.
#[inline(always)]
fn modulate_mirrored_in<V: Lanes>(t: &QmfTables, input: &[Row<64>], slots: &mut [[f32; 128]]) {
    let zero = V::splat(0.0);
    // Four additions go with two multiplications.
    let one = V::splat(std::hint::black_box(1.0));
    let blocks = 64 / (SUMS * V::WIDTH);
    let used = all_bands_with_sound(input);
    for b in 0..blocks {
        let (first, last) = blocks_of_factors::<V>(t, b);
        for ((input, &used), slot) in input.iter().zip(&used).zip(slots.iter_mut().rev()) {
            let mut sum = [zero; SUMS];
            let mut other = [zero; SUMS];
            let used = used.min(64);
            let (re, re_rest) = input.re[..used].as_chunks::<4>();
            let (im, im_rest) = input.im[..used].as_chunks::<4>();
            let (first4, first_rest) = first[..used].as_chunks::<4>();
            let (last4, last_rest) = last[..used].as_chunks::<4>();
            for (((re, im), first), last) in re.iter().zip(im).zip(first4).zip(last4) {
                let (re, im) = (V::four(re), V::four(im));
                let (sum, other) = (&mut sum, &mut other);
                let [f0, f1, f2, f3] = first.each_ref();
                let [l0, l1, l2, l3] = last.each_ref();
                add_band(sum, other, one, f0, l0, |f| {
                    (f.0.mul_by::<0>(re), f.1.mul_by::<0>(im))
                });
                add_band(sum, other, one, f1, l1, |f| {
                    (f.0.mul_by::<1>(re), f.1.mul_by::<1>(im))
                });
                add_band(sum, other, one, f2, l2, |f| {
                    (f.0.mul_by::<2>(re), f.1.mul_by::<2>(im))
                });
                add_band(sum, other, one, f3, l3, |f| {
                    (f.0.mul_by::<3>(re), f.1.mul_by::<3>(im))
                });
            }
            let rest = re_rest.iter().zip(im_rest).zip(first_rest).zip(last_rest);
            for (((re, im), first), last) in rest {
                let (re, im) = (V::splat(*re), V::splat(*im));
                let times = |f: (V, V)| (re.mul(f.0), im.mul(f.1));
                add_band(&mut sum, &mut other, one, first, last, times);
            }
            let (front, back) = slot.split_at_mut(64);
            let out = &mut V::blocks_mut(front).0.as_chunks_mut::<SUMS>().0[b];
            let mirror = &mut V::blocks_mut(back).0.as_chunks_mut::<SUMS>().0[blocks - 1 - b];
            for i in 0..SUMS {
                sum[i].store(&mut out[i]);
                zero.sub(other[i])
                    .reversed()
                    .store(&mut mirror[SUMS - 1 - i]);
            }
        }
    }
}

// --------------------------------------------------------------------------- signal state

/// Samples of the frames before that the analysis looks at.
const ANALYSIS_PAST: usize = ANALYSIS_TAPS - 32;

/// One channel's signal history.
struct ChannelState {
    /// The last frame of the core at the level of 16-bit samples and what came before it, the
    /// newest sample first.
    samples: [f32; FRAME + ANALYSIS_PAST],
    synthesis: SynthesisHistory,
    /// The low band; slot s of the frame is at s + HF_GEN.
    low: [Row<32>; STORED],
    /// How many bands of `low` were made for the last frame: a frame with a high band takes none
    /// above it.
    analysed: usize,
    /// The adjusted high band by frame slot, and then low and high band together, as the synthesis
    /// bank takes them; what runs past the frame waits at 32..
    high: [Row<64>; STORED],
    /// The slots at the start of the next frame the envelope of this frame still covers.
    tail_end: i32,
    tail_kx: i32,
    tail_m: i32,
    /// How many bands of the last frame's low band count.
    low_bands: i32,
    gain: [[f32; 64]; SMOOTHING],
    noise_level: [[f32; 64]; SMOOTHING],
    smoothing_primed: bool,
    chirp: [f32; MAX_NOISE_BANDS],
    inverse_filtering: [i32; MAX_NOISE_BANDS],
    /// Bands with a sinusoid in the last envelope.
    sine: [bool; 64],
    /// The last frame's transient pointed at its end border.
    transient_at_end: bool,
    noise_index: usize,
    sine_index: usize,
}

impl ChannelState {
    fn new() -> Box<Self> {
        let mut c = Box::new(ChannelState {
            samples: [0.0; FRAME + ANALYSIS_PAST],
            synthesis: SynthesisHistory::new(),
            low: [Row::ZERO; STORED],
            analysed: 32,
            high: [Row::ZERO; STORED],
            tail_end: 0,
            tail_kx: 0,
            tail_m: 0,
            low_bands: 32,
            gain: [[0.0; 64]; SMOOTHING],
            noise_level: [[0.0; 64]; SMOOTHING],
            smoothing_primed: false,
            chirp: [0.0; MAX_NOISE_BANDS],
            inverse_filtering: [0; MAX_NOISE_BANDS],
            sine: [false; 64],
            transient_at_end: false,
            noise_index: 0,
            sine_index: 0,
        });
        c.clear();
        c
    }

    fn clear(&mut self) {
        self.samples = [0.0; FRAME + ANALYSIS_PAST];
        self.synthesis = SynthesisHistory::new();
        self.low = [Row::ZERO; STORED];
        self.analysed = 32;
        self.high = [Row::ZERO; STORED];
        self.tail_end = 0;
        self.tail_kx = 0;
        self.tail_m = 0;
        self.low_bands = 32;
        self.chirp = [0.0; MAX_NOISE_BANDS];
        self.inverse_filtering = [0; MAX_NOISE_BANDS];
        self.restart();
    }

    /// What a change of band tables invalidates.
    fn restart(&mut self) {
        self.gain = [[0.0; 64]; SMOOTHING];
        self.noise_level = [[0.0; 64]; SMOOTHING];
        self.smoothing_primed = false;
        self.sine = [false; 64];
        self.transient_at_end = false;
        self.noise_index = 0;
        self.sine_index = 0;
    }

    /// The bands `from` to `to` of the slots from `first` on of the frame in `samples`.
    fn analyse_bands(&mut self, first: usize, from: usize, to: usize) {
        analyse_slots(&self.samples, from, to, &mut self.low[HF_GEN + first..]);
    }

    /// Takes a frame of the core into `low`, after the last slots of the one before. `bands`:
    /// those of the frame's high band, if it has one.
    fn analyse(&mut self, core: &[f32; FRAME], bands: Option<&Bands>) {
        let wanted = match bands {
            // Below the high band, what is copied up from, and what parametric stereo looks at of
            // the slots after its frame.
            Some(b) => (b.kx as usize)
                .max(b.sources().end)
                .max(HYBRID_QMF)
                .next_multiple_of(4)
                .max(16),
            None => 32,
        };
        // A frame without a high band is heard up to the top, and it starts with slots of the
        // last one.
        if bands.is_none() && self.analysed < 32 {
            self.analyse_bands(SLOTS - HF_GEN, self.analysed, 32);
        }
        self.low.copy_within(SLOTS..STORED, 0);
        self.samples.copy_within(..ANALYSIS_PAST, FRAME);
        for (to, &x) in self.samples[..FRAME].iter_mut().rev().zip(core) {
            *to = x * LEVEL_SCALE;
        }
        self.analyse_bands(0, 0, wanted);
        self.analysed = wanted;
        // The low band of a frame ends where its high band began: what the core has above that
        // is not to be heard, also not when this frame, which still reads the last one's final
        // slots, has its border higher.
        if bands.is_some() {
            for row in &mut self.low[..HF_GEN] {
                row.re[self.low_bands as usize..].fill(0.0);
                row.im[self.low_bands as usize..].fill(0.0);
            }
        }
        self.low_bands = bands.map_or(32, |b| b.kx);
    }
}

impl Bands {
    /// The low bands the patches copy from, between the lowest and the highest.
    fn sources(&self) -> std::ops::Range<usize> {
        let patches = self.patch_start.iter().zip(&self.patch_bands);
        let patches = patches.take(self.patch_count as usize);
        let (from, to) = patches.fold((32, 0), |(from, to), (&start, &bands)| {
            (start.min(from), (start + bands).max(to))
        });
        from.clamp(0, 32) as usize..to.clamp(0, 32) as usize
    }
}

widest!(
    /// High band generation, 4.6.18.6: each high band is a low band, flattened by a second order
    /// predictor. Of `made`, the frame's slots and the bands of its high band are written.
    fn generate(b: &Bands, f: &FrameData, c: &mut ChannelState, made: &mut [Row<64>; STORED]) =
        generate_in
);

#[inline(always)]
fn generate_in<V: Lanes>(
    b: &Bands,
    f: &FrameData,
    c: &mut ChannelState,
    made: &mut [Row<64>; STORED],
) {
    // The chirp factors: how much of the prediction is taken back, per noise band.
    const NEW_CHIRP: [[f32; 4]; 4] = [
        [0.0, 0.6, 0.0, 0.0],
        [0.6, 0.75, 0.75, 0.75],
        [0.9, 0.9, 0.9, 0.9],
        [0.98, 0.98, 0.98, 0.98],
    ];
    for q in 0..b.noise_count as usize {
        let fresh = NEW_CHIRP[f.inverse_filtering[q] as usize][c.inverse_filtering[q] as usize];
        let mut value = if fresh < c.chirp[q] {
            0.75f32 * fresh + 0.25f32 * c.chirp[q]
        } else {
            0.90625f32 * fresh + 0.09375f32 * c.chirp[q]
        };
        if value < 0.015625f32 {
            value = 0.0;
        }
        if value > 0.99609375f32 {
            value = 0.99609375f32;
        }
        c.chirp[q] = value;
        c.inverse_filtering[q] = f.inverse_filtering[q];
    }

    let first = 2 * f.grid.border[0] as usize;
    let end = 2 * f.grid.border[f.grid.envelopes as usize] as usize;
    let cov = Covariances::of::<V>(&c.low, b.sources());
    let mut silent = [true; 64];
    let mut target = b.kx;
    for p in 0..b.patch_count as usize {
        // This patch's bands that exist at both ends, and their predictors.
        let mut from = 0usize;
        let mut count = 0usize;
        let mut to = 0usize;
        let mut predictor = Predictor {
            c0: Row::ZERO,
            c1: Row::ZERO,
        };
        for x in 0..b.patch_bands[p] {
            let source = b.patch_start[p] + x;
            let tgt = target;
            target += 1;
            if !(0..32).contains(&source) || tgt >= 64 {
                continue;
            }
            let src = source as usize;
            if count == 0 {
                from = src;
                to = tgt as usize;
            }
            let (r01re, r01im) = (cov.r01re[src], cov.r01im[src]);
            let (r02re, r02im) = (cov.r02re[src], cov.r02im[src]);
            let (r12re, r12im) = (cov.r12re[src], cov.r12im[src]);
            let (r11, r22) = (cov.r11[src], cov.r22[src]);
            let d = r22 * r11 - (r12re * r12re + r12im * r12im) / (1.0 + 1e-6);
            let (mut a0re, mut a0im, mut a1re, mut a1im) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            if d != 0.0 {
                a1re = (r01re * r12re - r01im * r12im - r02re * r11) / d;
                a1im = (r01re * r12im + r01im * r12re - r02im * r11) / d;
            }
            if r11 != 0.0 {
                a0re = -(r01re + a1re * r12re + a1im * r12im) / r11;
                a0im = -(r01im + a1im * r12re - a1re * r12im) / r11;
            }
            if a0re * a0re + a0im * a0im >= 16.0 || a1re * a1re + a1im * a1im >= 16.0 {
                a0re = 0.0;
                a0im = 0.0;
                a1re = 0.0;
                a1im = 0.0;
            }

            let mut q = 0usize;
            while q + 1 < b.noise_count as usize && b.noise[q + 1] <= tgt {
                q += 1;
            }
            let bw = c.chirp[q];
            let bw2 = bw * bw;
            predictor.c0.re[count] = a0re as f32 * bw;
            predictor.c0.im[count] = a0im as f32 * bw;
            predictor.c1.re[count] = a1re as f32 * bw2;
            predictor.c1.im[count] = a1im as f32 * bw2;
            count += 1;
        }
        silent[to..to + count].fill(false);
        // Slot by slot: the bands of a slot lie side by side.
        for s in first..end {
            let out = &mut made[s];
            let past = c.low[s..].first_chunk().expect("three slots");
            predict::<V>(
                &predictor,
                past,
                from,
                &mut out.re[to..to + count],
                &mut out.im[to..to + count],
            );
        }
    }
    for k in (b.kx..b.kx + b.m).map(|k| k as usize) {
        if silent[k] {
            for row in &mut made[first..end] {
                (row.re[k], row.im[k]) = (0.0, 0.0);
            }
        }
    }
}

/// What a patch's bands take of their low bands one and two slots back.
struct Predictor {
    c0: Row<32>,
    c1: Row<32>,
}

/// One slot of the patch whose first source is `from`; `past`: the low band two slots back,
/// one slot back and now.
#[inline(always)]
fn predict<V: Lanes>(
    p: &Predictor,
    past: &[Row<32>; 3],
    from: usize,
    re: &mut [f32],
    im: &mut [f32],
) {
    let n = re.len();
    let im = &mut im[..n];
    let [x2, x1, x0] = past
        .each_ref()
        .map(|x| (&x.re[from..from + n], &x.im[from..from + n]));
    let c = [&p.c0, &p.c1].map(|c| (&c.re[..n], &c.im[..n]));
    every!(V, n, predict_at(x0, x1, x2, c, re, im));
}

#[inline(always)]
fn predict_at<V: Vector>(
    k: usize,
    x0: (&[f32], &[f32]),
    x1: (&[f32], &[f32]),
    x2: (&[f32], &[f32]),
    [c0, c1]: [(&[f32], &[f32]); 2],
    re: &mut [f32],
    im: &mut [f32],
) {
    let (x0re, x0im) = (V::at(x0.0, k), V::at(x0.1, k));
    let (x1re, x1im) = (V::at(x1.0, k), V::at(x1.1, k));
    let (x2re, x2im) = (V::at(x2.0, k), V::at(x2.1, k));
    let (c0re, c0im) = (V::at(c0.0, k), V::at(c0.1, k));
    let (c1re, c1im) = (V::at(c1.0, k), V::at(c1.1, k));
    let first = x0re.add(c0re.mul(x1re)).sub(c0im.mul(x1im));
    first.add(c1re.mul(x2re)).sub(c1im.mul(x2im)).put(re, k);
    let first = x0im.add(c0re.mul(x1im)).add(c0im.mul(x1re));
    first.add(c1re.mul(x2im)).add(c1im.mul(x2re)).put(im, k);
}

/// The covariances of low bands with themselves one and two slots back, over the frame and six
/// slots: each a sum over the slots in turn.
struct Covariances {
    r01re: [f64; 32],
    r01im: [f64; 32],
    r02re: [f64; 32],
    r02im: [f64; 32],
    r11: [f64; 32],
    r12re: [f64; 32],
    r12im: [f64; 32],
    r22: [f64; 32],
}

impl Covariances {
    /// Those of `bands` (and of a few beside them).
    #[inline(always)]
    fn of<V: Lanes>(low: &[Row<32>; STORED], bands: std::ops::Range<usize>) -> Self {
        const NONE: [f64; 32] = [0.0; 32];
        let mut c = Covariances {
            r01re: NONE,
            r01im: NONE,
            r02re: NONE,
            r02im: NONE,
            r11: NONE,
            r12re: NONE,
            r12im: NONE,
            r22: NONE,
        };
        covariances::<V>(&mut c, low, bands.start / 4, bands.end.div_ceil(4));
        c
    }
}

/// Those of the fours of bands `from` to `to`.
#[inline(always)]
fn covariances<V: Lanes>(c: &mut Covariances, low: &[Row<32>; STORED], from: usize, to: usize) {
    for block in from..to {
        covariances_of_four::<V>(c, low, block);
    }
}

/// a times b conjugated.
#[inline(always)]
fn product<V: Lanes>(a: (V4, V4), b: (V4, V4)) -> (V::Quad, V::Quad) {
    (
        V::widened(a.0.mul(b.0).add(a.1.mul(b.1))),
        V::widened(a.1.mul(b.0).sub(a.0.mul(b.1))),
    )
}

#[inline(always)]
fn energy<V: Lanes>(a: (V4, V4)) -> V::Quad {
    V::widened(a.0.mul(a.0).add(a.1.mul(a.1)))
}

#[inline(always)]
fn add_both<Q: Quad>(sum: (Q, Q), x: (Q, Q)) -> (Q, Q) {
    (sum.0.add(x.0), sum.1.add(x.1))
}

/// Four bands of a slot.
#[inline(always)]
fn four(row: &Row<32>, block: usize) -> (V4, V4) {
    (
        V4::load(&row.re.as_chunks::<4>().0[block]),
        V4::load(&row.im.as_chunks::<4>().0[block]),
    )
}

/// Four bands side by side. A slot's product with the one before it counts in the sums of both
/// the first lag and, a slot later, of the lag between the two older slots; so does its energy.
#[inline(always)]
fn covariances_of_four<V: Lanes>(c: &mut Covariances, low: &[Row<32>; STORED], block: usize) {
    const LAST: usize = SLOTS + 6;
    let zero = V::widened(V4::splat(0.0));
    let (mut r01, mut r02, mut r12) = ((zero, zero), (zero, zero), (zero, zero));
    let (mut r11, mut r22) = (zero, zero);
    let (mut x2, mut x1) = (four(&low[0], block), four(&low[1], block));
    // Of slots n + 1 and n, where r12 and r22 take them.
    let (mut lag, mut power) = (product::<V>(x1, x2), energy::<V>(x2));
    for row in &low[2..LAST + 2] {
        let x0 = four(row, block);
        r12 = add_both(r12, lag);
        r22 = r22.add(power);
        (lag, power) = (product::<V>(x0, x1), energy::<V>(x1));
        r01 = add_both(r01, lag);
        r11 = r11.add(power);
        r02 = add_both(r02, product::<V>(x0, x2));
        (x2, x1) = (x1, x0);
    }
    for (to, sum) in [
        (&mut c.r01re, r01.0),
        (&mut c.r01im, r01.1),
        (&mut c.r02re, r02.0),
        (&mut c.r02im, r02.1),
        (&mut c.r12re, r12.0),
        (&mut c.r12im, r12.1),
        (&mut c.r11, r11),
        (&mut c.r22, r22),
    ] {
        sum.store(&mut to.as_chunks_mut::<4>().0[block]);
    }
}

widest!(
    /// High band adjustment, 4.6.18.7: gains towards the transmitted envelope, plus the noise floor
    /// and sinusoids.
    fn adjust(
        h: &Header,
        b: &Bands,
        f: &FrameData,
        c: &mut ChannelState,
        made: &[Row<64>; STORED],
    ) = adjust_in
);

#[inline(always)]
fn adjust_in<V: Lanes>(
    h: &Header,
    b: &Bands,
    f: &FrameData,
    c: &mut ChannelState,
    made: &[Row<64>; STORED],
) {
    const LIMITER_GAIN: [f32; 4] = [0.70795, 1.0, 1.41254, 1.0e10];
    const SINE_RE: [f32; 4] = [1.0, 0.0, -1.0, 0.0];
    const SINE_IM: [f32; 4] = [0.0, 1.0, 0.0, -1.0];
    let g = &f.grid;
    let kx = b.kx as usize;
    let m = b.m as usize;
    let transient_before = if c.transient_at_end { 0 } else { -1 };
    let mut sine_now = [false; 64];
    let noise = noise_table();

    for e in 0..g.envelopes as usize {
        let table: &[i32] = if g.high_resolution[e] != 0 {
            &b.high
        } else {
            &b.low
        };
        let table_count = if g.high_resolution[e] != 0 {
            b.high_count
        } else {
            b.low_count
        } as usize;
        let first = 2 * g.border[e] as usize;
        let end = 2 * g.border[e + 1] as usize;
        let at_transient = e as i32 == g.transient || e as i32 == transient_before;
        let mut wanted = [0.0f32; 64];
        let mut floor_ratio = [0.0f32; 64];
        let mut present = [0.0f32; 64];
        let mut sine_level = [0.0f32; 64];
        let mut noise_level = [0.0f32; 64];
        let mut gain = [0.0f32; 64];
        let mut sine_here = [false; 64];

        for i in 0..table_count {
            wanted[table[i] as usize - kx..table[i + 1] as usize - kx].fill(f.energy[e][i]);
        }
        let noise_envelope = if g.noise_envelopes > 1 && g.border[e] >= g.noise_border[1] {
            1
        } else {
            0
        };
        for i in 0..b.noise_count as usize {
            floor_ratio[b.noise[i] as usize - kx..b.noise[i + 1] as usize - kx]
                .fill(f.noise[noise_envelope][i]);
        }
        // A sinusoid sits in the middle of its high resolution band; one that is new this frame
        // starts at the transient, an older one goes on from the frame's start.
        for i in 0..b.high_count as usize {
            if !f.harmonic[i] {
                continue;
            }
            let centre = ((b.high[i] + b.high[i + 1]) >> 1) as usize;
            sine_here[centre - kx] = e as i32 >= g.transient || c.sine[centre];
        }
        if e == g.envelopes as usize - 1 {
            sine_now[kx..kx + m].copy_from_slice(&sine_here[..m]);
        }

        // The energy the generated high band has now.
        if h.interpol_freq != 0 {
            for row in &made[first..end] {
                add_energy::<V>(&mut present[..m], &row.re[kx..kx + m], &row.im[kx..kx + m]);
            }
            for sum in present[..m].iter_mut() {
                *sum /= (end - first) as f32;
            }
        } else {
            for i in 0..table_count {
                let mut sum = 0.0f32;
                for k in table[i]..table[i + 1] {
                    for row in made.iter().take(end).skip(first) {
                        let (re, im) = (row.re[k as usize], row.im[k as usize]);
                        sum += re * re + im * im;
                    }
                }
                sum /= ((end - first) as i32 * (table[i + 1] - table[i])) as f32;
                present[table[i] as usize - kx..table[i + 1] as usize - kx].fill(sum);
            }
        }

        for k in 0..m {
            let q = floor_ratio[k];
            noise_level[k] = (wanted[k] * q / (1.0f32 + q)).sqrt();
        }
        if at_transient {
            for k in 0..m {
                gain[k] = (wanted[k] / ((1.0f32 + present[k]) * (1.0f32 + 0.0f32))).sqrt();
            }
        } else {
            for k in 0..m {
                gain[k] = (wanted[k] / ((1.0f32 + present[k]) * (1.0f32 + floor_ratio[k]))).sqrt();
            }
        }
        if sine_here[..m].contains(&true) {
            for i in 0..table_count {
                let band = table[i] as usize - kx..table[i + 1] as usize - kx;
                if !sine_here[band.clone()].contains(&true) {
                    continue;
                }
                for k in band {
                    let q = floor_ratio[k];
                    if sine_here[k] {
                        sine_level[k] = (wanted[k] / (1.0f32 + q)).sqrt();
                    }
                    gain[k] = (wanted[k] / (1.0f32 + present[k]) * q / (1.0f32 + q)).sqrt();
                }
            }
        }
        // The limiter keeps a gain from running far above the average of its band; what that
        // takes away from the band's energy is then given back to all of the band alike, up to
        // a bound.
        for i in 0..b.limiter_count as usize {
            let from = (b.limiter[i] - b.kx) as usize;
            let to = (b.limiter[i + 1] - b.kx) as usize;
            let mut sum_wanted = 1.0e-12f32;
            let mut sum_present = 1.0e-12f32;
            for k in from..to {
                sum_wanted += wanted[k];
                sum_present += present[k];
            }
            let ceiling = cmin(
                (sum_wanted / sum_present).sqrt() * LIMITER_GAIN[h.limiter_gains as usize],
                1.0e5f32,
            );
            let mut sum_made = 1.0e-12f32;
            for k in from..to {
                if gain[k] > ceiling {
                    noise_level[k] = noise_level[k] * ceiling / gain[k];
                    gain[k] = ceiling;
                }
                sum_made += present[k] * gain[k] * gain[k] + sine_level[k] * sine_level[k];
                if sine_level[k] == 0.0 && !at_transient {
                    sum_made += noise_level[k] * noise_level[k];
                }
            }
            let boost = cmin((sum_wanted / sum_made).sqrt(), 1.584893192f32);
            for k in from..to {
                gain[k] *= boost;
                noise_level[k] *= boost;
                sine_level[k] *= boost;
            }
        }
        let mut sines = [(0usize, 0.0f32); 64];
        let mut sine_count = 0;
        for (k, &level) in sine_level[..m].iter().enumerate() {
            if level != 0.0 {
                sines[sine_count] = (k, level);
                sine_count += 1;
            }
        }

        if !c.smoothing_primed {
            for n in 0..SMOOTHING {
                c.gain[n][..m].copy_from_slice(&gain[..m]);
                c.noise_level[n][..m].copy_from_slice(&noise_level[..m]);
            }
            c.smoothing_primed = true;
        }
        let smooth = h.smoothing_mode == 0 && !at_transient;
        let (mut gain_now, mut noise_now) = (gain, noise_level);
        for s in first..end {
            // From the fifth slot of an envelope on, the slots before are of the same one, and
            // the smoothed gains are those of the slot before.
            let age = s - first;
            if smooth && age <= SMOOTHING {
                smoothen::<V>(&gain[..m], &c.gain, &mut gain_now[..m]);
                smoothen::<V>(&noise_level[..m], &c.noise_level, &mut noise_now[..m]);
            }
            if age < SMOOTHING {
                for (rows, now) in [(&mut c.gain, &gain), (&mut c.noise_level, &noise_level)] {
                    for n in 0..SMOOTHING - 1 {
                        let (older, newer) = rows.split_at_mut(n + 1);
                        older[n][..m].copy_from_slice(&newer[0][..m]);
                    }
                    rows[SMOOTHING - 1][..m].copy_from_slice(&now[..m]);
                }
            }
            // The noise of this slot's bands: the next `m` of the table's 512 values, which go
            // round.
            let from = (c.noise_index + 1) & 511;
            c.noise_index = (c.noise_index + m) & 511;
            // The first slots may still belong to the last frame's final envelope.
            if s as i32 >= c.tail_end {
                let (src, out) = (&made[s], &mut c.high[s]);
                for (src, noise, out) in [
                    (&src.re, &noise.re, &mut out.re),
                    (&src.im, &noise.im, &mut out.im),
                ] {
                    let (src, out) = (&src[kx..kx + m], &mut out[kx..kx + m]);
                    if at_transient {
                        for ((o, x), g) in out.iter_mut().zip(src).zip(&gain_now) {
                            *o = g * x;
                        }
                    } else {
                        shape::<V>(
                            out,
                            src,
                            &gain_now[..m],
                            &noise_now[..m],
                            &noise[from..from + m],
                        );
                    }
                }
                for &(k, level) in &sines[..sine_count] {
                    let odd = if (k + kx) & 1 != 0 { -1.0f32 } else { 1.0f32 };
                    let (re, im) = (src.re[kx + k], src.im[kx + k]);
                    out.re[kx + k] = gain_now[k] * re + level * SINE_RE[c.sine_index];
                    out.im[kx + k] = gain_now[k] * im + level * SINE_IM[c.sine_index] * odd;
                }
            }
            c.sine_index = (c.sine_index + 1) & 3;
        }
    }
    c.sine = sine_now;
    c.transient_at_end = g.transient == g.envelopes;
}

/// The noise table's real and imaginary parts, with its start once more after its end.
fn noise_table() -> &'static Row<{ 512 + 64 }> {
    static T: OnceLock<Row<{ 512 + 64 }>> = OnceLock::new();
    T.get_or_init(|| Row {
        re: std::array::from_fn(|i| SBR_NOISE[2 * (i & 511)]),
        im: std::array::from_fn(|i| SBR_NOISE[2 * (i & 511) + 1]),
    })
}

#[inline(always)]
fn add_energy<V: Lanes>(sum: &mut [f32], re: &[f32], im: &[f32]) {
    let n = sum.len();
    every!(V, n, add_energy_at(sum, &re[..n], &im[..n]));
}

#[inline(always)]
fn add_energy_at<V: Vector>(k: usize, sum: &mut [f32], re: &[f32], im: &[f32]) {
    let (re, im) = (V::at(re, k), V::at(im, k));
    let energy = re.mul(re).add(im.mul(im));
    V::at(sum, k).add(energy).put(sum, k);
}

/// An envelope's gains after those of the last slots, the newest last.
#[inline(always)]
fn smoothen<V: Lanes>(now: &[f32], before: &[[f32; 64]; SMOOTHING], out: &mut [f32]) {
    let m = now.len();
    let before = before.each_ref().map(|b| &b[..m]);
    every!(V, m, smoothen_at(now, before, &mut out[..m]));
}

#[inline(always)]
fn smoothen_at<V: Vector>(
    k: usize,
    now: &[f32],
    [b0, b1, b2, b3]: [&[f32]; SMOOTHING],
    out: &mut [f32],
) {
    const SMOOTH: [f32; SMOOTHING + 1] = [
        0.33333333333333,
        0.30150283239582,
        0.21816949906249,
        0.11516383427084,
        0.03183050093751,
    ];
    let mut g = V::at(now, k).mul(V::splat(SMOOTH[0]));
    for (b, factor) in [b3, b2, b1, b0].into_iter().zip(&SMOOTH[1..]) {
        g = g.add(V::at(b, k).mul(V::splat(*factor)));
    }
    g.put(out, k);
}

#[inline(always)]
fn shape<V: Lanes>(out: &mut [f32], src: &[f32], gain: &[f32], level: &[f32], noise: &[f32]) {
    let m = out.len();
    let (src, gain, level, noise) = (&src[..m], &gain[..m], &level[..m], &noise[..m]);
    every!(V, m, shape_at(out, src, gain, level, noise));
}

#[inline(always)]
fn shape_at<V: Vector>(
    k: usize,
    out: &mut [f32],
    src: &[f32],
    gain: &[f32],
    level: &[f32],
    noise: &[f32],
) {
    let sound = V::at(gain, k).mul(V::at(src, k));
    sound.add(V::at(level, k).mul(V::at(noise, k))).put(out, k);
}

/// For the tests of a seek, by channel: what a straight decode has in a packet and a decoder that
/// starts later does not. The noise and the sinusoids stand elsewhere in their tables, and the
/// predictor's strength still remembers its start; so do sinusoids, for a frame.
#[cfg(test)]
#[derive(Clone)]
pub(crate) struct Carried {
    noise: Places,
    memory: [Memory; 2],
    stereo: Option<Box<ParametricStereo>>,
}

/// Of each channel, the place in the noise table and that in a sinusoid's turn.
#[cfg(test)]
type Places = [(usize, usize); 2];

/// The predictor's strength and the modes it follows, and the bands with a sinusoid.
#[cfg(test)]
type Memory = ([f32; MAX_NOISE_BANDS], [i32; MAX_NOISE_BANDS], [bool; 64]);

#[cfg(test)]
impl Sbr {
    pub(crate) fn to_carry(&self) -> Carried {
        let c = [&self.state[0], &self.state[1]];
        Carried {
            noise: c.map(|c| (c.noise_index, c.sine_index)),
            memory: c.map(|c| (c.chirp, c.inverse_filtering, c.sine)),
            stereo: self.stereo.clone(),
        }
    }

    /// Has the next frame start from the places in the noise and in the sinusoids of `from`, and
    /// with `all` from its memory too: the predictor's, the sinusoids' and the decorrelator's.
    /// Nothing the stream says is carried over.
    pub(crate) fn carry(&mut self, from: &Carried, all: bool) {
        self.carried = Some((from.noise, all.then_some(from.memory)));
        if let (true, Some(to), Some(from)) = (all, &mut self.stereo, &from.stereo) {
            to.carry_history(from);
        }
    }

    /// After the restart a header may bring.
    fn take_carried(&mut self) {
        let Some((noise, memory)) = self.carried.take() else {
            return;
        };
        for (ch, c) in self.state.iter_mut().enumerate() {
            (c.noise_index, c.sine_index) = noise[ch];
            if let Some(memory) = memory {
                (c.chirp, c.inverse_filtering, c.sine) = memory[ch];
            }
        }
    }
}

// -------------------------------------------------------------------------------- the tool

/// Spectral band replication with parametric stereo, for one channel element (`ljaac::Sbr`).
/// The core's time signal goes in at the core's sample rate, twice as many samples come out at
/// twice the rate.
pub struct Sbr {
    rate: i32,
    channels: usize,
    header: Header,
    bands: Bands,
    header_seen: bool,
    /// Since the last [`forget_headers`](Self::forget_headers), whatever was damaged since: a
    /// header came; data came that could not be read for want of one.
    header_came: bool,
    headerless: bool,
    bands_valid: bool,
    restart: bool,
    frame_read: bool,
    frame: [FrameData; 2],
    delta: [DeltaState; 2],
    state: [Box<ChannelState>; 2],
    /// The generated high band before adjustment.
    made: Box<[Row<64>; STORED]>,
    /// The second channel parametric stereo makes of a mono element.
    right: Box<[Row<64>; SLOTS]>,
    stereo: Option<Box<ParametricStereo>>,
    stereo_seen: bool,
    #[cfg(test)]
    carried: Option<(Places, Option<[Memory; 2]>)>,
}

impl Sbr {
    /// `core_sample_rate` of the AAC-LC core; `channels` of the element, 1 or 2.
    /// `parametric_stereo`: a mono element reads parametric stereo; false for a single channel
    /// element of a multichannel programme (parametric stereo is defined for a mono stream only,
    /// so its data is skipped there).
    pub fn create(core_sample_rate: i32, channels: usize, parametric_stereo: bool) -> Option<Self> {
        if !(8000..=48000).contains(&core_sample_rate) || !(1..=2).contains(&channels) {
            return None;
        }
        Some(Sbr {
            rate: 2 * core_sample_rate,
            channels,
            header: Header::default(),
            bands: Bands::default(),
            header_seen: false,
            header_came: false,
            headerless: false,
            bands_valid: false,
            restart: false,
            frame_read: false,
            frame: [FrameData::default(); 2],
            delta: [DeltaState::default(); 2],
            state: [ChannelState::new(), ChannelState::new()],
            made: Box::new([Row::ZERO; STORED]),
            right: Box::new([Row::ZERO; SLOTS]),
            stereo: if channels == 1 && parametric_stereo {
                Some(Box::new(ParametricStereo::new()))
            } else {
                None
            },
            stereo_seen: false,
            #[cfg(test)]
            carried: None,
        })
    }

    /// Reads one sbr_extension_data() from a fill element, after its 4-bit extension type;
    /// `payload_bits` is what is left of the fill element. `crc` when the type was
    /// EXT_SBR_DATA_CRC. False when the data is damaged: the frame is then rendered without
    /// high band, as with no data at all.
    pub fn parse(&mut self, bits: &mut BitReader, payload_bits: usize, crc: bool) -> bool {
        self.frame_read = false;
        let start = bits.position();
        if crc {
            bits.skip(10);
        }
        if bits.read(1) != 0 {
            let mut h = Header {
                amp_res: bits.read_i(1),
                start_freq: bits.read_i(4),
                stop_freq: bits.read_i(4),
                xover_band: bits.read_i(3),
                ..Header::default()
            };
            bits.read(2);
            let extra1 = bits.read(1) != 0;
            let extra2 = bits.read(1) != 0;
            if extra1 {
                h.freq_scale = bits.read_i(2);
                h.alter_scale = bits.read_i(1);
                h.noise_bands = bits.read_i(2);
            }
            if extra2 {
                h.limiter_bands = bits.read_i(2);
                h.limiter_gains = bits.read_i(2);
                h.interpol_freq = bits.read_i(1);
                h.smoothing_mode = bits.read_i(1);
            }
            if bits.overrun() {
                return false;
            }
            let tables_change = !self.header_seen
                || h.resets(&self.header)
                || h.limiter_bands != self.header.limiter_bands;
            if !self.header_seen || h.resets(&self.header) {
                self.restart = true;
            }
            self.header = h;
            self.header_seen = true;
            self.header_came = true;
            if tables_change {
                let mut fresh = Bands::default();
                self.bands_valid = master_table(&h, self.rate, &mut fresh)
                    && derived_tables(&h, self.rate, &mut fresh);
                if self.bands_valid {
                    self.bands = fresh;
                }
            }
        }
        if !self.header_seen || !self.bands_valid {
            self.headerless = true;
            return false;
        }

        // Read into copies, so that a frame that turns out damaged leaves no half-read state
        // behind.
        let mut frame = [FrameData::default(); 2];
        let mut delta = self.delta;
        let ok = if self.channels == 1 {
            self.read_single(bits, &mut frame, &mut delta)
        } else {
            self.read_pair(bits, &mut frame, &mut delta)
        };
        if !ok {
            return false;
        }
        if !self.read_extension(bits) {
            return false;
        }
        if bits.overrun() || bits.position() - start > payload_bits {
            return false;
        }
        for ch in 0..self.channels {
            self.frame[ch] = frame[ch];
            self.delta[ch] = delta[ch];
        }
        self.frame_read = true;
        true
    }

    /// `core`: 1024 samples per channel of the element. `out`: two arrays of 2048 samples.
    /// Returns the channels written: 2 for a stereo element, and for a mono element 2 when
    /// parametric stereo is in use, else 1.
    pub fn process(&mut self, core: [&[f32; FRAME]; 2], out: &mut [[f32; 2 * FRAME]; 2]) -> usize {
        let active = self.frame_read;
        self.frame_read = false;
        if active && self.restart {
            for c in self.state.iter_mut() {
                c.restart();
            }
            self.restart = false;
        }
        #[cfg(test)]
        self.take_carried();
        // After a frame without usable data the deltas of the following frames have nothing to
        // build on: the high band stays off until the stream's next header.
        if !active {
            self.header_seen = false;
            self.delta = [DeltaState::default(); 2];
        }
        let bands = self.bands;
        let header = self.header;
        for ch in 0..self.channels {
            let [s0, s1] = &mut self.state;
            let (c, other) = if ch == 0 {
                (&mut **s0, &mut **s1)
            } else {
                (&mut **s1, &mut **s0)
            };
            c.analyse(core[ch], active.then_some(&bands));
            // What the last frame's final envelope made beyond the frame's end opens this
            // frame.
            c.high.copy_within(SLOTS..SLOTS + c.tail_end as usize, 0);
            let mut first = c.tail_end;
            let mut end = SLOTS as i32;
            if active {
                let f = &self.frame[ch];
                generate(&bands, f, c, &mut self.made);
                adjust(&header, &bands, f, c, &self.made);
                first = first.max(2 * f.grid.border[0]);
                end = 2 * f.grid.border[f.grid.envelopes as usize];
            } else {
                // The gains of the next frame with data have nothing to be smoothed with.
                c.smoothing_primed = false;
            }
            for (s, (x, low)) in c.high.iter_mut().zip(&c.low[HF_ADJ..]).enumerate() {
                if s == SLOTS {
                    break;
                }
                let si = s as i32;
                // The bands the low and the high one take of this slot.
                let (low_end, end) = if si < c.tail_end {
                    (c.tail_kx, c.tail_kx + c.tail_m)
                } else if active && si >= first && si < end {
                    (bands.kx, bands.kx + bands.m)
                } else {
                    (32, 32)
                };
                let (low_end, end) = (low_end as usize, end as usize);
                for (x, low) in [(&mut x.re, &low.re), (&mut x.im, &low.im)] {
                    x[..low_end].copy_from_slice(&low[..low_end]);
                    x[end..].fill(0.0);
                }
            }
            let mixed = c.high.first_chunk_mut::<SLOTS>().expect("a frame");
            if active {
                c.tail_end = (end - SLOTS as i32).max(0);
                c.tail_kx = bands.kx;
                c.tail_m = bands.m;
            } else {
                c.tail_end = 0;
            }
            if self.stereo_seen {
                // The mono element becomes two channels before the synthesis bank; the second
                // channel's state is free for the right one.
                let stereo = self
                    .stereo
                    .as_mut()
                    .expect("parametric stereo of a mono element");
                let ahead: &[Row<32>] = &c.low[SLOTS + HF_ADJ..];
                stereo.process(mixed, ahead, &mut self.right);
                let [o0, o1] = &mut *out;
                synthesise_slots(&mut other.synthesis, &self.right[..], o1);
                synthesise_slots(&mut c.synthesis, mixed, o0);
            } else {
                synthesise_slots(&mut c.synthesis, mixed, &mut out[ch]);
            }
        }
        if self.stereo_seen {
            2
        } else {
            self.channels
        }
    }

    /// Whether this stream carried parametric stereo data so far.
    pub fn parametric_stereo(&self) -> bool {
        self.stereo_seen
    }

    /// Whether no header has been read since the last reset (the high band is then off).
    pub fn waiting_for_header(&self) -> bool {
        !self.header_seen
    }

    /// Whether data came since the last [`forget_headers`](Self::forget_headers) and no header at
    /// all: an earlier one may help. It does not when a header came and data was lost after it, nor
    /// when there is no data.
    pub fn wants_earlier_header(&self) -> bool {
        !self.header_came && self.headerless
    }

    /// Whether parametric stereo data came that no header explains (see
    /// [`ParametricStereo::waiting_for_header`]): the two channels are then equal.
    pub fn stereo_waiting_for_header(&self) -> bool {
        self.stereo.as_ref().is_some_and(|s| s.waiting_for_header())
    }

    /// Forgets which headers came and the parametric stereo parameters, which
    /// [`reset`](Self::reset) keeps (a damaged packet resets too).
    pub fn forget_headers(&mut self) {
        self.header_came = false;
        self.headerless = false;
        if let Some(s) = self.stereo.as_mut() {
            s.forget_header();
        }
    }

    /// Forgets the signal history, after a seek. The last header's values stay, but the high
    /// band waits for the next header.
    pub fn reset(&mut self) {
        for c in self.state.iter_mut() {
            c.clear();
        }
        if let Some(s) = self.stereo.as_mut() {
            s.reset();
        }
        self.frame_read = false;
        // What comes next is another place in the stream. Its envelopes may be coded as
        // differences to ones never read: as after a frame without data, the high band waits
        // for the stream's next header, which starts it afresh.
        self.header_seen = false;
        self.delta = [DeltaState::default(); 2];
    }

    fn read_single(
        &self,
        bits: &mut BitReader,
        frame: &mut [FrameData; 2],
        delta: &mut [DeltaState; 2],
    ) -> bool {
        let b = &self.bands;
        let mut raw = Raw::default();
        if bits.read(1) != 0 {
            bits.read(4);
        }
        if !read_grid(bits, self.header.amp_res, &mut frame[0].grid) {
            return false;
        }
        read_directions(bits, &frame[0].grid, &mut raw);
        for q in 0..b.noise_count as usize {
            frame[0].inverse_filtering[q] = bits.read_i(2);
        }
        let grid = frame[0].grid;
        if !read_envelopes(bits, b, &grid, false, &delta[0], &mut raw) {
            return false;
        }
        if !read_noise(bits, b, &grid, false, &delta[0], &mut raw) {
            return false;
        }
        read_harmonics(bits, b, &mut frame[0]);
        dequantise(b, &raw, &mut frame[0]);
        remember(b, &grid, &raw, &mut delta[0]);
        !bits.overrun()
    }

    fn read_pair(
        &self,
        bits: &mut BitReader,
        frame: &mut [FrameData; 2],
        delta: &mut [DeltaState; 2],
    ) -> bool {
        let b = &self.bands;
        let mut raw = [Raw::default(); 2];
        if bits.read(1) != 0 {
            bits.read(8);
        }
        let coupled = bits.read(1) != 0;
        if !read_grid(bits, self.header.amp_res, &mut frame[0].grid) {
            return false;
        }
        if coupled {
            frame[1].grid = frame[0].grid;
        } else if !read_grid(bits, self.header.amp_res, &mut frame[1].grid) {
            return false;
        }
        let g0 = frame[0].grid;
        let g1 = frame[1].grid;
        read_directions(bits, &g0, &mut raw[0]);
        read_directions(bits, &g1, &mut raw[1]);
        for ch in 0..2 {
            for q in 0..b.noise_count as usize {
                frame[ch].inverse_filtering[q] = if coupled && ch == 1 {
                    frame[0].inverse_filtering[q]
                } else {
                    bits.read_i(2)
                };
            }
        }
        let [r0, r1] = &mut raw;
        if coupled {
            if !read_envelopes(bits, b, &g0, false, &delta[0], r0)
                || !read_noise(bits, b, &g0, false, &delta[0], r0)
                || !read_envelopes(bits, b, &g1, true, &delta[1], r1)
                || !read_noise(bits, b, &g1, true, &delta[1], r1)
            {
                return false;
            }
        } else if !read_envelopes(bits, b, &g0, false, &delta[0], r0)
            || !read_envelopes(bits, b, &g1, false, &delta[1], r1)
            || !read_noise(bits, b, &g0, false, &delta[0], r0)
            || !read_noise(bits, b, &g1, false, &delta[1], r1)
        {
            return false;
        }
        let [f0, f1] = frame;
        read_harmonics(bits, b, f0);
        read_harmonics(bits, b, f1);
        if coupled {
            dequantise_coupled(b, r0, r1, f0, f1);
        } else {
            dequantise(b, r0, f0);
            dequantise(b, r1, f1);
        }
        remember(b, &g0, r0, &mut delta[0]);
        remember(b, &g1, r1, &mut delta[1]);
        !bits.overrun()
    }

    /// The extended data after the envelopes: parametric stereo travels here.
    fn read_extension(&mut self, bits: &mut BitReader) -> bool {
        if bits.read(1) == 0 {
            return true;
        }
        let mut count = bits.read_i(4);
        if count == 15 {
            count += bits.read_i(8);
        }
        let end = bits.position() + count as usize * 8;
        while bits.position() + 7 < end && !bits.overrun() {
            // Parametric stereo is extension 2. After anything else, or damaged data, the rest
            // is skipped.
            if bits.read(2) != 2 {
                break;
            }
            let Some(stereo) = self.stereo.as_mut() else {
                break;
            };
            let left = end - bits.position();
            if !stereo.parse(bits, left) {
                break;
            }
            self.stereo_seen = true;
        }
        if bits.position() > end {
            return false;
        }
        let p = bits.position();
        bits.skip(end - p);
        !bits.overrun()
    }
}

#[cfg(test)]
widest!(
    fn modulate(t: &QmfTables, input: &[Row<64>], slots: &mut [[f32; 128]]) = modulate_in
);

#[cfg(test)]
widest!(
    fn modulate_mirrored(t: &QmfTables, input: &[Row<64>], slots: &mut [[f32; 128]]) =
        modulate_mirrored_in
);

/// For the tests: `slots[1]` and `slots[2]` by the plain and by the mirrored modulation.
#[cfg(test)]
pub(crate) fn both_modulations(input: &Row<64>, slots: &mut [[f32; 128]; 3]) {
    let input = std::slice::from_ref(input);
    modulate(qmf_tables(), input, &mut slots[1..2]);
    modulate_mirrored(qmf_tables(), input, &mut slots[2..]);
}

#[cfg(test)]
pub(crate) fn factors_are_mirrored() -> bool {
    qmf_tables().mirrored
}
