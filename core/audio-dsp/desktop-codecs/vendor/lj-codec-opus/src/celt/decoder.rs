// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, celt/celt_decoder.c and celt/celt.c (comb_filter,
// resampling_factor, init_caps), Copyright (c) 2007-2008 CSIRO, Copyright (c) 2007-2010
// Xiph.Org Foundation, Copyright (c) 2008 Gregory Maxwell, BSD 3-Clause (see COPYING.libopus).

//! The CELT decoder state, frame decoding, synthesis, post-filter and packet loss concealment.

use super::bands::{anti_collapse, denormalise_bands, quant_all_bands, BandsLayout};
use super::lpc::{celt_autocorr, celt_fir, celt_iir, celt_lpc};
use super::mathops::{celt_lcg_rand, celt_sqrt, max32, min32, VERY_SMALL};
use super::mdct::clt_mdct_backward;
use super::pitch::{pitch_downsample, pitch_search};
use super::quant_bands::{unquant_coarse_energy, unquant_energy_finalise, unquant_fine_energy};
use super::rate::clt_compute_allocation;
use super::tables::{CACHE_CAPS50, EBAND5MS, TF_SELECT_TABLE, WINDOW120};
use super::vq::renormalise_vector;
use super::{
    COMBFILTER_MINPERIOD, DECODE_BUFFER_SIZE, LPC_ORDER, MAX_PERIOD, NB_EBANDS, OVERLAP, PREEMPH,
    SHORT_MDCT_SIZE,
};
use crate::range::{RangeDecoder, BITRES};

pub const OPUS_OK: i32 = 0;
pub const OPUS_BAD_ARG: i32 = -1;
pub const OPUS_INTERNAL_ERROR: i32 = -3;

const MAX_LM: usize = 3;
const EFF_EBANDS: usize = 21;
const PLC_PITCH_LAG_MAX: usize = 720;
const PLC_PITCH_LAG_MIN: usize = 100;
const SPREAD_NORMAL: i32 = 2;
const TRIM_ICDF: [u8; 11] = [126, 124, 119, 109, 87, 41, 19, 9, 4, 2, 0];
const SPREAD_ICDF: [u8; 4] = [25, 23, 2, 0];
const TAPSET_ICDF: [u8; 3] = [2, 1, 0];
const MEM_STRIDE: usize = DECODE_BUFFER_SIZE + OVERLAP;
/// Largest frame (20 ms at 48 kHz).
const MAX_N: usize = 960;
/// Folding history (`norm`) needs `C*(M*eBands[nbEBands-1] - M*eBands[start])` values.
const NORM_SIZE: usize = 2 * 8 * 78;

/// `resampling_factor`
pub fn resampling_factor(rate: i32) -> usize {
    match rate {
        48000 => 1,
        24000 => 2,
        16000 => 3,
        12000 => 4,
        8000 => 6,
        _ => 0,
    }
}

/// `comb_filter` working inside one buffer: `y` and `x` are offsets into `buf` (equal for the
/// in-place use). `x` must have `max(T0, T1) + 2` samples of history before it.
#[allow(clippy::too_many_arguments)]
pub fn comb_filter(
    buf: &mut [f32],
    y: usize,
    x: usize,
    t0: i32,
    t1: i32,
    n: usize,
    g0: f32,
    g1: f32,
    tapset0: i32,
    tapset1: i32,
    window: &[f32],
    mut overlap: usize,
) {
    const GAINS: [[f32; 3]; 3] = [
        [0.3066406250, 0.2170410156, 0.1296386719],
        [0.4638671875, 0.2680664062, 0.0],
        [0.7998046875, 0.1000976562, 0.0],
    ];
    if g0 == 0.0 && g1 == 0.0 {
        if x != y {
            buf.copy_within(x..x + n, y);
        }
        return;
    }
    let t0 = t0.max(COMBFILTER_MINPERIOD) as usize;
    let t1 = t1.max(COMBFILTER_MINPERIOD) as usize;
    let ts0 = tapset0.clamp(0, 2) as usize;
    let ts1 = tapset1.clamp(0, 2) as usize;
    let g00 = g0 * GAINS[ts0][0];
    let g01 = g0 * GAINS[ts0][1];
    let g02 = g0 * GAINS[ts0][2];
    let g10 = g1 * GAINS[ts1][0];
    let g11 = g1 * GAINS[ts1][1];
    let g12 = g1 * GAINS[ts1][2];
    if g0 == g1 && t0 == t1 && tapset0 == tapset1 {
        overlap = 0;
    }
    // The reference goes sample by sample, and in place (as always but in concealment) each may
    // read the filter's output from two samples less than a period before it. A run shorter than
    // that reads nothing it writes: it is made aside, then put in place.
    let mut run = [0.0f32; COMB_RUN];
    let mut i = 0usize;
    while i < overlap {
        let count = (overlap - i).min(t0.min(t1) - 2).min(COMB_RUN);
        let (now, run) = (&buf[x + i..x + i + count], &mut run[..count]);
        let window = &window[i..i + count];
        let before = |t: usize| &buf[x + i - t - 2..x + i - t + 2 + count];
        let (old, new) = (Taps::of(before(t0), count), Taps::of(before(t1), count));
        comb_change(
            run,
            now,
            &old,
            &new,
            window,
            [g00, g01, g02],
            [g10, g11, g12],
        );
        buf[y + i..y + i + count].copy_from_slice(run);
        i += count;
    }
    if g1 == 0.0 {
        if x != y {
            buf.copy_within(x + overlap..x + n, y + overlap);
        }
        return;
    }
    // comb_filter_const_c(y+i, x+i, T1, N-i, g10, g11, g12)
    while i < n {
        let count = (n - i).min(t1 - 2).min(COMB_RUN);
        let (now, run) = (&buf[x + i..x + i + count], &mut run[..count]);
        let taps = Taps::of(&buf[x + i - t1 - 2..x + i - t1 + 2 + count], count);
        comb_constant(run, now, &taps, [g10, g11, g12]);
        buf[y + i..y + i + count].copy_from_slice(run);
        i += count;
    }
}

/// Most samples the comb filter makes at a time.
const COMB_RUN: usize = 64;

/// The comb filter's five taps for a run of samples: `x2` a period before each, `x0` and `x1`
/// two samples and one after it, `x3` and `x4` one and two before.
struct Taps<'a> {
    x0: &'a [f32],
    x1: &'a [f32],
    x2: &'a [f32],
    x3: &'a [f32],
    x4: &'a [f32],
}

impl<'a> Taps<'a> {
    /// `line`: `count` + 4 samples.
    #[inline(always)]
    fn of(line: &'a [f32], count: usize) -> Self {
        Taps {
            x0: &line[4..4 + count],
            x1: &line[3..3 + count],
            x2: &line[2..2 + count],
            x3: &line[1..1 + count],
            x4: &line[..count],
        }
    }

    /// The same slices, whose length the compiler then sees to be `count`.
    #[inline(always)]
    fn cut(&self, count: usize) -> Self {
        Taps {
            x0: &self.x0[..count],
            x1: &self.x1[..count],
            x2: &self.x2[..count],
            x3: &self.x3[..count],
            x4: &self.x4[..count],
        }
    }
}

lj_codecs::widest! {
    /// The comb filter while one period and gain give way to another, for one run.
    #[inline(never)]
    fn comb_change(
        run: &mut [f32],
        now: &[f32],
        old: &Taps,
        new: &Taps,
        window: &[f32],
        g0: [f32; 3],
        g1: [f32; 3],
    ) = comb_change_any
}

#[inline(always)]
fn comb_change_any(
    run: &mut [f32],
    now: &[f32],
    old: &Taps,
    new: &Taps,
    window: &[f32],
    [g00, g01, g02]: [f32; 3],
    [g10, g11, g12]: [f32; 3],
) {
    let count = run.len();
    let (now, window) = (&now[..count], &window[..count]);
    let (old, new) = (old.cut(count), new.cut(count));
    for k in 0..count {
        let f = window[k] * window[k];
        let one_f = 1.0f32 - f;
        run[k] = now[k]
            + (one_f * g00) * old.x2[k]
            + (one_f * g01) * (old.x1[k] + old.x3[k])
            + (one_f * g02) * (old.x0[k] + old.x4[k])
            + (f * g10) * new.x2[k]
            + (f * g11) * (new.x1[k] + new.x3[k])
            + (f * g12) * (new.x0[k] + new.x4[k]);
    }
}

lj_codecs::widest! {
    /// The comb filter with one period and gain, for one run.
    #[inline(never)]
    fn comb_constant(run: &mut [f32], now: &[f32], taps: &Taps, g: [f32; 3]) = comb_constant_any
}

#[inline(always)]
fn comb_constant_any(run: &mut [f32], now: &[f32], taps: &Taps, [g10, g11, g12]: [f32; 3]) {
    let count = run.len();
    let (now, taps) = (&now[..count], taps.cut(count));
    for k in 0..count {
        run[k] = now[k]
            + g10 * taps.x2[k]
            + g11 * (taps.x1[k] + taps.x3[k])
            + g12 * (taps.x0[k] + taps.x4[k]);
    }
}

/// The CELT decoder (`OpusCustomDecoder` with the static 48 kHz mode).
pub struct CeltDecoder {
    channels: usize,
    stream_channels: usize,
    downsample: usize,
    start: usize,
    end: usize,
    disable_inv: bool,
    // Cleared on reset.
    rng: u32,
    error: i32,
    last_pitch_index: usize,
    loss_count: i32,
    skip_plc: bool,
    postfilter_period: i32,
    postfilter_period_old: i32,
    postfilter_gain: f32,
    postfilter_gain_old: f32,
    postfilter_tapset: i32,
    postfilter_tapset_old: i32,
    preemph_mem_d: [f32; 2],
    decode_mem: Vec<f32>,
    lpc: [f32; 2 * LPC_ORDER],
    old_band_e: [f32; 2 * NB_EBANDS],
    old_log_e: [f32; 2 * NB_EBANDS],
    old_log_e2: [f32; 2 * NB_EBANDS],
    background_log_e: [f32; 2 * NB_EBANDS],
    // Scratch, not state.
    norm_buf: Vec<f32>,
    freq: Vec<f32>,
    freq2: Vec<f32>,
}

impl CeltDecoder {
    /// `celt_decoder_init` for a decoder rate of 48/24/16/12/8 kHz and 1 or 2 channels.
    pub fn new(sampling_rate: i32, channels: usize) -> Result<Self, i32> {
        if channels == 0 || channels > 2 {
            return Err(OPUS_BAD_ARG);
        }
        let downsample = resampling_factor(sampling_rate);
        if downsample == 0 {
            return Err(OPUS_BAD_ARG);
        }
        let mut d = CeltDecoder {
            channels,
            stream_channels: channels,
            downsample,
            start: 0,
            end: EFF_EBANDS,
            disable_inv: channels == 1,
            rng: 0,
            error: 0,
            last_pitch_index: 0,
            loss_count: 0,
            skip_plc: true,
            postfilter_period: 0,
            postfilter_period_old: 0,
            postfilter_gain: 0.0,
            postfilter_gain_old: 0.0,
            postfilter_tapset: 0,
            postfilter_tapset_old: 0,
            preemph_mem_d: [0.0; 2],
            decode_mem: vec![0.0; channels * MEM_STRIDE],
            lpc: [0.0; 2 * LPC_ORDER],
            old_band_e: [0.0; 2 * NB_EBANDS],
            old_log_e: [0.0; 2 * NB_EBANDS],
            old_log_e2: [0.0; 2 * NB_EBANDS],
            background_log_e: [0.0; 2 * NB_EBANDS],
            norm_buf: vec![0.0; 2 * MAX_N + NORM_SIZE],
            freq: vec![0.0; MAX_N],
            freq2: vec![0.0; MAX_N],
        };
        d.reset();
        Ok(d)
    }

    /// `OPUS_RESET_STATE`
    pub fn reset(&mut self) {
        self.rng = 0;
        self.error = 0;
        self.last_pitch_index = 0;
        self.loss_count = 0;
        self.postfilter_period = 0;
        self.postfilter_period_old = 0;
        self.postfilter_gain = 0.0;
        self.postfilter_gain_old = 0.0;
        self.postfilter_tapset = 0;
        self.postfilter_tapset_old = 0;
        self.preemph_mem_d = [0.0; 2];
        self.decode_mem.iter_mut().for_each(|v| *v = 0.0);
        self.lpc = [0.0; 2 * LPC_ORDER];
        self.old_band_e = [0.0; 2 * NB_EBANDS];
        self.old_log_e = [-28.0; 2 * NB_EBANDS];
        self.old_log_e2 = [-28.0; 2 * NB_EBANDS];
        self.background_log_e = [0.0; 2 * NB_EBANDS];
        self.skip_plc = true;
    }

    /// `CELT_SET_START_BAND` (ignored when out of range, as the reference returns BAD_ARG).
    pub fn set_start_band(&mut self, b: i32) {
        if (0..NB_EBANDS as i32).contains(&b) {
            self.start = b as usize;
        }
    }

    /// `CELT_SET_END_BAND`
    pub fn set_end_band(&mut self, b: i32) {
        if (1..=NB_EBANDS as i32).contains(&b) {
            self.end = b as usize;
        }
    }

    /// `CELT_SET_CHANNELS`
    pub fn set_stream_channels(&mut self, c: usize) {
        if (1..=2).contains(&c) {
            self.stream_channels = c;
        }
    }

    /// `OPUS_SET_PHASE_INVERSION_DISABLED`
    pub fn set_phase_inversion_disabled(&mut self, v: bool) {
        self.disable_inv = v;
    }

    /// `OPUS_GET_FINAL_RANGE`
    pub fn final_range(&self) -> u32 {
        self.rng
    }

    /// `OPUS_GET_PITCH`
    pub fn pitch(&self) -> i32 {
        self.postfilter_period
    }

    /// `CELT_GET_AND_CLEAR_ERROR`
    pub fn get_and_clear_error(&mut self) -> i32 {
        std::mem::take(&mut self.error)
    }

    /// The mode's overlap (120).
    pub fn overlap(&self) -> usize {
        OVERLAP
    }

    /// The mode's window (`mode->window`).
    pub fn window(&self) -> &'static [f32] {
        &WINDOW120
    }

    /// The decoder's output channel count.
    pub fn channels(&self) -> usize {
        self.channels
    }

    fn deemphasis(&mut self, n: usize, pcm: &mut [f32]) {
        let cc = self.channels;
        let coef0 = PREEMPH;
        let scale = 1.0f32 / 32768.0;
        if self.downsample == 1 && cc == 2 {
            let x0 = DECODE_BUFFER_SIZE - n;
            let x1 = MEM_STRIDE + DECODE_BUFFER_SIZE - n;
            let mut m0 = self.preemph_mem_d[0];
            let mut m1 = self.preemph_mem_d[1];
            let (left, right) = (&self.decode_mem[x0..x0 + n], &self.decode_mem[x1..x1 + n]);
            let frames = pcm[..2 * n].as_chunks_mut::<2>().0;
            for ((frame, &l), &r) in frames.iter_mut().zip(left).zip(right) {
                let tmp0 = l + VERY_SMALL + m0;
                let tmp1 = r + VERY_SMALL + m1;
                m0 = coef0 * tmp0;
                m1 = coef0 * tmp1;
                *frame = [tmp0 * scale, tmp1 * scale];
            }
            self.preemph_mem_d = [m0, m1];
            return;
        }
        let ds = self.downsample;
        let nd = n / ds;
        for c in 0..cc {
            let xb = c * MEM_STRIDE + DECODE_BUFFER_SIZE - n;
            let mut m = self.preemph_mem_d[c];
            if ds > 1 {
                let scratch = &mut self.freq;
                for j in 0..n {
                    let tmp = self.decode_mem[xb + j] + VERY_SMALL + m;
                    m = coef0 * tmp;
                    scratch[j] = tmp;
                }
                for j in 0..nd {
                    pcm[j * cc + c] = scratch[j * ds] * scale;
                }
            } else {
                for j in 0..n {
                    let tmp = self.decode_mem[xb + j] + VERY_SMALL + m;
                    m = coef0 * tmp;
                    pcm[j * cc + c] = tmp * scale;
                }
            }
            self.preemph_mem_d[c] = m;
        }
    }

    /// `celt_synthesis`: `x` is the normalised spectrum (channel `c` at `c*N`), the energies come
    /// from `old_band_e`.
    #[allow(clippy::too_many_arguments)]
    fn synthesis(
        &mut self,
        x: &[f32],
        start: usize,
        eff_end: usize,
        c: usize,
        is_transient: bool,
        lm: usize,
        silence: bool,
    ) {
        let cc = self.channels;
        let overlap = OVERLAP;
        let n = SHORT_MDCT_SIZE << lm;
        let m = 1usize << lm;
        let (b_count, nb, shift) = if is_transient {
            (m, SHORT_MDCT_SIZE, MAX_LM)
        } else {
            (1, SHORT_MDCT_SIZE << lm, MAX_LM - lm)
        };
        let ds = self.downsample;
        let out_base = DECODE_BUFFER_SIZE - n;
        let window = &WINDOW120;
        if cc == 2 && c == 1 {
            denormalise_bands(
                x,
                &mut self.freq,
                &self.old_band_e,
                start,
                eff_end,
                m,
                ds,
                silence,
            );
            self.freq2[..n].copy_from_slice(&self.freq[..n]);
            for b in 0..b_count {
                let o = out_base + nb * b;
                clt_mdct_backward(
                    &self.freq2[b..],
                    &mut self.decode_mem[o..],
                    window,
                    overlap,
                    shift,
                    b_count,
                );
            }
            for b in 0..b_count {
                let o = MEM_STRIDE + out_base + nb * b;
                clt_mdct_backward(
                    &self.freq[b..],
                    &mut self.decode_mem[o..],
                    window,
                    overlap,
                    shift,
                    b_count,
                );
            }
        } else if cc == 1 && c == 2 {
            denormalise_bands(
                x,
                &mut self.freq,
                &self.old_band_e,
                start,
                eff_end,
                m,
                ds,
                silence,
            );
            denormalise_bands(
                &x[n..],
                &mut self.freq2,
                &self.old_band_e[NB_EBANDS..],
                start,
                eff_end,
                m,
                ds,
                silence,
            );
            for i in 0..n {
                self.freq[i] = 0.5f32 * self.freq[i] + 0.5f32 * self.freq2[i];
            }
            for b in 0..b_count {
                let o = out_base + nb * b;
                clt_mdct_backward(
                    &self.freq[b..],
                    &mut self.decode_mem[o..],
                    window,
                    overlap,
                    shift,
                    b_count,
                );
            }
        } else {
            for ch in 0..cc {
                denormalise_bands(
                    &x[ch * n..],
                    &mut self.freq,
                    &self.old_band_e[ch * NB_EBANDS..],
                    start,
                    eff_end,
                    m,
                    ds,
                    silence,
                );
                for b in 0..b_count {
                    let o = ch * MEM_STRIDE + out_base + nb * b;
                    clt_mdct_backward(
                        &self.freq[b..],
                        &mut self.decode_mem[o..],
                        window,
                        overlap,
                        shift,
                        b_count,
                    );
                }
            }
        }
        // SATURATE is a no-op in the float build.
    }

    fn plc_pitch_search(&self) -> usize {
        let c = self.channels;
        let mut lp = vec![0.0f32; DECODE_BUFFER_SIZE >> 1];
        let chans: Vec<&[f32]> = (0..c)
            .map(|ch| &self.decode_mem[ch * MEM_STRIDE..ch * MEM_STRIDE + DECODE_BUFFER_SIZE])
            .collect();
        pitch_downsample(&chans, &mut lp, DECODE_BUFFER_SIZE);
        let pitch = pitch_search(
            &lp[PLC_PITCH_LAG_MAX >> 1..],
            &lp,
            DECODE_BUFFER_SIZE - PLC_PITCH_LAG_MAX,
            PLC_PITCH_LAG_MAX - PLC_PITCH_LAG_MIN,
        );
        (PLC_PITCH_LAG_MAX as i32 - pitch) as usize
    }

    /// `celt_decode_lost`
    fn decode_lost(&mut self, n: usize, lm: usize) {
        let c = self.channels;
        let overlap = OVERLAP;
        let start = self.start;
        let loss_count = self.loss_count;
        let noise_based = loss_count >= 5 || start != 0 || self.skip_plc;
        if noise_based {
            let end = self.end;
            let eff_end = start.max(end.min(EFF_EBANDS));
            let mut x = vec![0.0f32; c * n];
            let decay = if loss_count == 0 { 1.5f32 } else { 0.5f32 };
            for ch in 0..c {
                for i in start..end {
                    let k = ch * NB_EBANDS + i;
                    self.old_band_e[k] =
                        max32(self.background_log_e[k], self.old_band_e[k] - decay);
                }
            }
            let mut seed = self.rng;
            for ch in 0..c {
                for i in start..eff_end {
                    let boffs = n * ch + ((EBAND5MS[i] as usize) << lm);
                    let blen = ((EBAND5MS[i + 1] - EBAND5MS[i]) as usize) << lm;
                    for j in 0..blen {
                        seed = celt_lcg_rand(seed);
                        x[boffs + j] = ((seed as i32) >> 20) as f32;
                    }
                    renormalise_vector(&mut x[boffs..], blen, 1.0);
                }
            }
            self.rng = seed;
            for ch in 0..c {
                let b = ch * MEM_STRIDE;
                self.decode_mem
                    .copy_within(b + n..b + DECODE_BUFFER_SIZE + (overlap >> 1), b);
            }
            self.synthesis(&x, start, eff_end, c, false, lm, false);
        } else {
            let mut fade = 1.0f32;
            let pitch_index;
            if loss_count == 0 {
                pitch_index = self.plc_pitch_search();
                self.last_pitch_index = pitch_index;
            } else {
                pitch_index = self.last_pitch_index;
                fade = 0.8f32;
            }
            let exc_length = (2 * pitch_index).min(MAX_PERIOD);
            let mut etmp = [0.0f32; OVERLAP];
            // _exc: exc[i] is _exc[LPC_ORDER + i].
            let mut exc = vec![0.0f32; MAX_PERIOD + LPC_ORDER];
            let mut fir_tmp = vec![0.0f32; exc_length];
            let window = &WINDOW120;
            for ch in 0..c {
                let b = ch * MEM_STRIDE;
                for i in 0..MAX_PERIOD + LPC_ORDER {
                    exc[i] = self.decode_mem[b + DECODE_BUFFER_SIZE - MAX_PERIOD - LPC_ORDER + i];
                }
                if loss_count == 0 {
                    let mut ac = [0.0f32; LPC_ORDER + 1];
                    celt_autocorr(
                        &exc[LPC_ORDER..],
                        &mut ac,
                        Some(window),
                        overlap,
                        LPC_ORDER,
                        MAX_PERIOD,
                    );
                    ac[0] *= 1.0001f32;
                    let k = 0.008f32 * 0.008f32;
                    for (i, a) in ac.iter_mut().enumerate().skip(1) {
                        let fi = i as f32;
                        *a -= *a * k * fi * fi;
                    }
                    celt_lpc(
                        &mut self.lpc[ch * LPC_ORDER..(ch + 1) * LPC_ORDER],
                        &ac,
                        LPC_ORDER,
                    );
                }
                {
                    let lpc = &self.lpc[ch * LPC_ORDER..(ch + 1) * LPC_ORDER];
                    celt_fir(
                        &exc,
                        LPC_ORDER + MAX_PERIOD - exc_length,
                        lpc,
                        &mut fir_tmp,
                        exc_length,
                        LPC_ORDER,
                    );
                    let o = LPC_ORDER + MAX_PERIOD - exc_length;
                    exc[o..o + exc_length].copy_from_slice(&fir_tmp);
                }
                let decay;
                {
                    let mut e1 = 1.0f32;
                    let mut e2 = 1.0f32;
                    let decay_length = exc_length >> 1;
                    for i in 0..decay_length {
                        let e = exc[LPC_ORDER + MAX_PERIOD - decay_length + i];
                        e1 += e * e;
                        let e = exc[LPC_ORDER + MAX_PERIOD - 2 * decay_length + i];
                        e2 += e * e;
                    }
                    e1 = min32(e1, e2);
                    decay = celt_sqrt(e1 / e2);
                }
                self.decode_mem
                    .copy_within(b + n..b + DECODE_BUFFER_SIZE, b);
                let extrapolation_offset = MAX_PERIOD - pitch_index;
                let extrapolation_len = n + overlap;
                let mut attenuation = fade * decay;
                let mut s1 = 0.0f32;
                let mut j = 0usize;
                for i in 0..extrapolation_len {
                    if j >= pitch_index {
                        j -= pitch_index;
                        attenuation *= decay;
                    }
                    self.decode_mem[b + DECODE_BUFFER_SIZE - n + i] =
                        attenuation * exc[LPC_ORDER + extrapolation_offset + j];
                    let tmp = self.decode_mem
                        [b + DECODE_BUFFER_SIZE - MAX_PERIOD - n + extrapolation_offset + j];
                    s1 += tmp * tmp;
                    j += 1;
                }
                {
                    let mut lpc_mem = [0.0f32; LPC_ORDER];
                    for (i, v) in lpc_mem.iter_mut().enumerate() {
                        *v = self.decode_mem[b + DECODE_BUFFER_SIZE - n - 1 - i];
                    }
                    let lpc = &self.lpc[ch * LPC_ORDER..(ch + 1) * LPC_ORDER];
                    let o = b + DECODE_BUFFER_SIZE - n;
                    celt_iir(
                        &mut self.decode_mem[o..o + extrapolation_len],
                        lpc,
                        extrapolation_len,
                        LPC_ORDER,
                        &mut lpc_mem,
                    );
                }
                {
                    let o = b + DECODE_BUFFER_SIZE - n;
                    let mut s2 = 0.0f32;
                    for i in 0..extrapolation_len {
                        let tmp = self.decode_mem[o + i];
                        s2 += tmp * tmp;
                    }
                    #[allow(clippy::neg_cmp_op_on_partial_ord)]
                    if !(s1 > 0.2f32 * s2) {
                        for v in &mut self.decode_mem[o..o + extrapolation_len] {
                            *v = 0.0;
                        }
                    } else if s1 < s2 {
                        let ratio = celt_sqrt((s1 + 1.0) / (s2 + 1.0));
                        for i in 0..overlap {
                            let tmp_g = 1.0f32 - window[i] * (1.0f32 - ratio);
                            self.decode_mem[o + i] *= tmp_g;
                        }
                        for i in overlap..extrapolation_len {
                            self.decode_mem[o + i] *= ratio;
                        }
                    }
                }
                {
                    // comb_filter(etmp, buf+DECODE_BUFFER_SIZE, ...) out of place: copy the input
                    // with its history into a work buffer that also holds the output.
                    let t = self.postfilter_period.max(COMBFILTER_MINPERIOD) as usize;
                    let hist = t + 2;
                    let mut work = vec![0.0f32; hist + overlap + 2 + overlap];
                    let src0 = b + DECODE_BUFFER_SIZE - hist;
                    let len = (hist + overlap + 2).min(MEM_STRIDE - (DECODE_BUFFER_SIZE - hist));
                    work[..len].copy_from_slice(&self.decode_mem[src0..src0 + len]);
                    let yoff = hist + overlap + 2;
                    comb_filter(
                        &mut work,
                        yoff,
                        hist,
                        self.postfilter_period,
                        self.postfilter_period,
                        overlap,
                        -self.postfilter_gain,
                        -self.postfilter_gain,
                        self.postfilter_tapset,
                        self.postfilter_tapset,
                        &[],
                        0,
                    );
                    etmp.copy_from_slice(&work[yoff..yoff + overlap]);
                }
                for i in 0..overlap / 2 {
                    self.decode_mem[b + DECODE_BUFFER_SIZE + i] =
                        window[i] * etmp[overlap - 1 - i] + window[overlap - i - 1] * etmp[i];
                }
            }
        }
        self.loss_count = loss_count + 1;
    }

    /// `celt_decode_with_ec`. `data` = `None` (or one byte or less) conceals a lost frame. With
    /// `dec` the caller's range decoder continues (hybrid); without it CELT decodes `data` on its
    /// own. `pcm` gets `frame_size` interleaved frames of `channels()` channels. `accum` is
    /// accepted for the reference's signature; its float build never accumulates (the Opus
    /// layer passes 0 there), and neither does this port. Returns the number of frames decoded
    /// or a negative `OPUS_*` error.
    pub fn decode_with_ec<'a>(
        &mut self,
        data: Option<&'a [u8]>,
        pcm: &mut [f32],
        frame_size: usize,
        dec: Option<&mut RangeDecoder<'a>>,
        accum: bool,
    ) -> i32 {
        let _ = accum;
        let cc = self.channels;
        let c = self.stream_channels;
        let start = self.start;
        let end = self.end;
        let frame_size = frame_size * self.downsample;
        let mut lm = 0usize;
        while lm <= MAX_LM {
            if SHORT_MDCT_SIZE << lm == frame_size {
                break;
            }
            lm += 1;
        }
        if lm > MAX_LM {
            return OPUS_BAD_ARG;
        }
        let m = 1usize << lm;
        let len = data.map_or(0, |d| d.len());
        if len > 1275 || pcm.len() < (frame_size / self.downsample) * cc {
            return OPUS_BAD_ARG;
        }
        let n = m * SHORT_MDCT_SIZE;
        let eff_end = end.min(EFF_EBANDS);
        let data = match data {
            Some(d) if d.len() > 1 => d,
            _ => {
                self.decode_lost(n, lm);
                self.deemphasis(n, pcm);
                return (frame_size / self.downsample) as i32;
            }
        };
        self.skip_plc = self.loss_count != 0;
        let mut own_dec;
        let dec: &mut RangeDecoder<'a> = match dec {
            Some(d) => d,
            None => {
                own_dec = RangeDecoder::new(data);
                &mut own_dec
            }
        };
        if c == 1 {
            for i in 0..NB_EBANDS {
                self.old_band_e[i] = max32(self.old_band_e[i], self.old_band_e[NB_EBANDS + i]);
            }
        }
        let mut total_bits = (len * 8) as i32;
        let mut tell = dec.tell();
        let silence = if tell >= total_bits {
            true
        } else if tell == 1 {
            dec.bit_logp(15)
        } else {
            false
        };
        if silence {
            tell = (len * 8) as i32;
            dec.nbits_total += tell - dec.tell();
        }
        let mut postfilter_gain = 0.0f32;
        let mut postfilter_pitch = 0i32;
        let mut postfilter_tapset = 0i32;
        if start == 0 && tell + 16 <= total_bits {
            if dec.bit_logp(1) {
                let octave = dec.uint(6) as i32;
                postfilter_pitch = (16 << octave) + dec.bits((4 + octave) as u32) as i32 - 1;
                let qg = dec.bits(3) as i32;
                if dec.tell() + 2 <= total_bits {
                    postfilter_tapset = dec.icdf(&TAPSET_ICDF, 2);
                }
                postfilter_gain = 0.09375f32 * (qg + 1) as f32;
            }
            tell = dec.tell();
        }
        let is_transient = if lm > 0 && tell + 3 <= total_bits {
            let t = dec.bit_logp(3);
            tell = dec.tell();
            t
        } else {
            false
        };
        let short_blocks = is_transient;
        let intra_ener = if tell + 3 <= total_bits {
            dec.bit_logp(3)
        } else {
            false
        };
        unquant_coarse_energy(start, end, &mut self.old_band_e, intra_ener, dec, c, lm);
        let mut tf_res = [0i32; NB_EBANDS];
        tf_decode(start, end, is_transient, &mut tf_res, lm, dec);
        tell = dec.tell();
        let mut spread_decision = SPREAD_NORMAL;
        if tell + 4 <= total_bits {
            spread_decision = dec.icdf(&SPREAD_ICDF, 5);
        }
        let mut cap = [0i32; NB_EBANDS];
        init_caps(&mut cap, lm, c);
        let mut offsets = [0i32; NB_EBANDS];
        let mut dynalloc_logp = 6;
        total_bits <<= BITRES;
        let mut tellf = dec.tell_frac() as i32;
        for i in start..end {
            let width = (c as i32 * (EBAND5MS[i + 1] - EBAND5MS[i]) as i32) << lm;
            let quanta = (width << BITRES).min((6 << BITRES).max(width));
            let mut dynalloc_loop_logp = dynalloc_logp;
            let mut boost = 0;
            while tellf + (dynalloc_loop_logp << BITRES) < total_bits && boost < cap[i] {
                let flag = dec.bit_logp(dynalloc_loop_logp as u32);
                tellf = dec.tell_frac() as i32;
                if !flag {
                    break;
                }
                boost += quanta;
                total_bits -= quanta;
                dynalloc_loop_logp = 1;
            }
            offsets[i] = boost;
            if boost > 0 {
                dynalloc_logp = 2.max(dynalloc_logp - 1);
            }
        }
        let mut fine_quant = [0i32; NB_EBANDS];
        let alloc_trim = if tellf + (6 << BITRES) <= total_bits {
            dec.icdf(&TRIM_ICDF, 7)
        } else {
            5
        };
        let mut bits = (((len * 8) as i32) << BITRES) - dec.tell_frac() as i32 - 1;
        let anti_collapse_rsv = if is_transient && lm >= 2 && bits >= ((lm as i32 + 2) << BITRES) {
            1 << BITRES
        } else {
            0
        };
        bits -= anti_collapse_rsv;
        let mut pulses = [0i32; NB_EBANDS];
        let mut fine_priority = [0i32; NB_EBANDS];
        let mut intensity = 0i32;
        let mut dual_stereo = 0i32;
        let mut balance = 0i32;
        let coded_bands = clt_compute_allocation(
            start,
            end,
            &offsets,
            &cap,
            alloc_trim,
            &mut intensity,
            &mut dual_stereo,
            bits,
            &mut balance,
            &mut pulses,
            &mut fine_quant,
            &mut fine_priority,
            c as i32,
            lm as i32,
            dec,
        );
        unquant_fine_energy(start, end, &mut self.old_band_e, &fine_quant, dec, c);
        for ch in 0..cc {
            let b = ch * MEM_STRIDE;
            self.decode_mem
                .copy_within(b + n..b + DECODE_BUFFER_SIZE + OVERLAP / 2, b);
        }
        let mut collapse_masks = [0u8; 2 * NB_EBANDS];
        let layout = BandsLayout {
            x: 0,
            y: if c == 2 { Some(n) } else { None },
            norm: 2 * MAX_N,
        };
        let mut xbuf = std::mem::take(&mut self.norm_buf);
        let mut rng = self.rng;
        quant_all_bands(
            start,
            end,
            &mut xbuf,
            &layout,
            &mut collapse_masks,
            &pulses,
            short_blocks,
            spread_decision,
            dual_stereo != 0,
            intensity,
            &tf_res,
            (((len * 8) as i32) << BITRES) - anti_collapse_rsv,
            balance,
            dec,
            lm as i32,
            coded_bands,
            &mut rng,
            self.disable_inv,
        );
        self.rng = rng;
        let mut anti_collapse_on = false;
        if anti_collapse_rsv > 0 {
            anti_collapse_on = dec.bits(1) != 0;
        }
        unquant_energy_finalise(
            start,
            end,
            &mut self.old_band_e,
            &fine_quant,
            &fine_priority,
            (len * 8) as i32 - dec.tell(),
            dec,
            c,
        );
        if anti_collapse_on {
            anti_collapse(
                &mut xbuf,
                &collapse_masks,
                lm,
                c,
                n,
                start,
                end,
                &self.old_band_e,
                &self.old_log_e,
                &self.old_log_e2,
                &pulses,
                self.rng,
            );
        }
        if silence {
            for v in self.old_band_e.iter_mut().take(c * NB_EBANDS) {
                *v = -28.0;
            }
        }
        self.synthesis(&xbuf, start, eff_end, c, is_transient, lm, silence);
        self.norm_buf = xbuf;
        for ch in 0..cc {
            self.postfilter_period = self.postfilter_period.max(COMBFILTER_MINPERIOD);
            self.postfilter_period_old = self.postfilter_period_old.max(COMBFILTER_MINPERIOD);
            let o = ch * MEM_STRIDE + DECODE_BUFFER_SIZE - n;
            comb_filter(
                &mut self.decode_mem,
                o,
                o,
                self.postfilter_period_old,
                self.postfilter_period,
                SHORT_MDCT_SIZE,
                self.postfilter_gain_old,
                self.postfilter_gain,
                self.postfilter_tapset_old,
                self.postfilter_tapset,
                &WINDOW120,
                OVERLAP,
            );
            if lm != 0 {
                let o2 = o + SHORT_MDCT_SIZE;
                comb_filter(
                    &mut self.decode_mem,
                    o2,
                    o2,
                    self.postfilter_period,
                    postfilter_pitch,
                    n - SHORT_MDCT_SIZE,
                    self.postfilter_gain,
                    postfilter_gain,
                    self.postfilter_tapset,
                    postfilter_tapset,
                    &WINDOW120,
                    OVERLAP,
                );
            }
        }
        self.postfilter_period_old = self.postfilter_period;
        self.postfilter_gain_old = self.postfilter_gain;
        self.postfilter_tapset_old = self.postfilter_tapset;
        self.postfilter_period = postfilter_pitch;
        self.postfilter_gain = postfilter_gain;
        self.postfilter_tapset = postfilter_tapset;
        if lm != 0 {
            self.postfilter_period_old = self.postfilter_period;
            self.postfilter_gain_old = self.postfilter_gain;
            self.postfilter_tapset_old = self.postfilter_tapset;
        }
        if c == 1 {
            let (a, b) = self.old_band_e.split_at_mut(NB_EBANDS);
            b.copy_from_slice(a);
        }
        if !is_transient {
            self.old_log_e2 = self.old_log_e;
            self.old_log_e = self.old_band_e;
            let max_background_increase = if self.loss_count < 10 {
                m as f32 * 0.001f32
            } else {
                1.0f32
            };
            for i in 0..2 * NB_EBANDS {
                self.background_log_e[i] = min32(
                    self.background_log_e[i] + max_background_increase,
                    self.old_band_e[i],
                );
            }
        } else {
            for i in 0..2 * NB_EBANDS {
                self.old_log_e[i] = min32(self.old_log_e[i], self.old_band_e[i]);
            }
        }
        for ch in 0..2 {
            for i in (0..start).chain(end..NB_EBANDS) {
                let k = ch * NB_EBANDS + i;
                self.old_band_e[k] = 0.0;
                self.old_log_e[k] = -28.0;
                self.old_log_e2[k] = -28.0;
            }
        }
        self.rng = dec.rng;
        self.deemphasis(n, pcm);
        self.loss_count = 0;
        if dec.tell() > 8 * len as i32 {
            return OPUS_INTERNAL_ERROR;
        }
        if dec.get_error() {
            self.error = 1;
        }
        (frame_size / self.downsample) as i32
    }
}

/// `tf_decode`
fn tf_decode(
    start: usize,
    end: usize,
    is_transient: bool,
    tf_res: &mut [i32],
    lm: usize,
    dec: &mut RangeDecoder,
) {
    let mut budget: u32 = dec.storage.wrapping_mul(8);
    let mut tell: u32 = dec.tell() as u32;
    let mut logp: u32 = if is_transient { 2 } else { 4 };
    let tf_select_rsv = lm > 0 && tell.wrapping_add(logp + 1) <= budget;
    budget = budget.wrapping_sub(tf_select_rsv as u32);
    let mut tf_changed = 0i32;
    let mut curr = 0i32;
    for r in tf_res.iter_mut().take(end).skip(start) {
        if tell.wrapping_add(logp) <= budget {
            curr ^= dec.bit_logp(logp) as i32;
            tell = dec.tell() as u32;
            tf_changed |= curr;
        }
        *r = curr;
        logp = if is_transient { 4 } else { 5 };
    }
    let mut tf_select = 0i32;
    let ti = 4 * is_transient as usize;
    if tf_select_rsv
        && TF_SELECT_TABLE[lm][ti + tf_changed as usize]
            != TF_SELECT_TABLE[lm][ti + 2 + tf_changed as usize]
    {
        tf_select = dec.bit_logp(1) as i32;
    }
    for r in tf_res.iter_mut().take(end).skip(start) {
        *r = TF_SELECT_TABLE[lm][ti + 2 * tf_select as usize + *r as usize] as i32;
    }
}

/// `init_caps`
fn init_caps(cap: &mut [i32], lm: usize, c: usize) {
    for i in 0..NB_EBANDS {
        let n = ((EBAND5MS[i + 1] - EBAND5MS[i]) as i32) << lm;
        cap[i] = ((CACHE_CAPS50[NB_EBANDS * (2 * lm + c - 1) + i] as i32 + 64) * c as i32 * n) >> 2;
    }
}
