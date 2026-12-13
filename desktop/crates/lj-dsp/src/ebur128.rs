// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libebur128 1.2.6 (ebur128.c), Copyright (c) 2011 Jan Kokemüller.
// MIT License (see the crate README for the full notice).

//! The parts of libebur128 the app's loudness meter uses, ported with the same arithmetic:
//! BS.1770 K-weighting (the two-stage filter folded into one 4th-order IIR), 400 ms gating
//! blocks with 75 % overlap, the 0.1 LU energy histogram (`EBUR128_MODE_HISTOGRAM`), absolute
//! (-70 LUFS) and relative (-10 LU) gating, integrated loudness, sample peak and the 49-tap
//! polyphase true-peak interpolator (x4 below 96 kHz, x2 below 192 kHz, none at 192 kHz), the
//! `EBUR128_DUAL_MONO` channel weight and float input.
//!
//! The mode is fixed to the app's `EBUR128_MODE_I | EBUR128_MODE_TRUE_PEAK |
//! EBUR128_MODE_HISTOGRAM` (which implies sample peak; the window is 400 ms). Not ported (unused
//! by the app): short-term / momentary / window loudness, loudness range, the block-list (non
//! histogram) mode, `change_parameters`, `set_max_window`, `set_max_history`, int/short/double
//! input and the surround channel weights.
//!
//! Denormals follow upstream's non-SSE build (as on AArch64): the filter state is flushed by hand
//! after each filter call, the rest uses IEEE gradual underflow.

use std::f64::consts::PI;
use std::sync::OnceLock;

/// How a channel is weighted (`EBUR128_UNUSED` / normal / `EBUR128_DUAL_MONO`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelWeight {
    /// Not counted (`EBUR128_UNUSED`).
    Unused,
    /// Weight 1 (left, right, centre).
    Normal,
    /// Weight 1.41 (left / right surround, ITU M+-110).
    Surround,
    /// Weight 2: a mono channel that plays from two speakers (`EBUR128_DUAL_MONO`).
    DualMono,
}

const ALMOST_ZERO: f64 = 0.000001;

struct InterpFilter {
    index: Vec<usize>,
    coeff: Vec<f64>,
}

/// The polyphase FIR interpolator for true peak.
struct Interpolator {
    factor: usize,
    channels: usize,
    delay: usize,
    filter: Vec<InterpFilter>,
    z: Vec<Vec<f32>>,
    zi: usize,
}

impl Interpolator {
    fn new(taps: usize, factor: usize, channels: usize) -> Self {
        let delay = taps.div_ceil(factor);
        let mut filter: Vec<InterpFilter> = (0..factor)
            .map(|_| InterpFilter {
                index: Vec::with_capacity(delay),
                coeff: Vec::with_capacity(delay),
            })
            .collect();
        for j in 0..taps {
            let m = j as f64 - (taps - 1) as f64 / 2.0;
            let mut c = 1.0;
            if m.abs() > ALMOST_ZERO {
                c = (m * PI / factor as f64).sin() / (m * PI / factor as f64);
            }
            c *= 0.5 * (1.0 - (2.0 * PI * j as f64 / (taps - 1) as f64).cos());
            if c.abs() > ALMOST_ZERO {
                let f = j % factor;
                filter[f].coeff.push(c);
                filter[f].index.push(j / factor);
            }
        }
        Interpolator {
            factor,
            channels,
            delay,
            filter,
            z: vec![vec![0.0; delay]; channels],
            zi: 0,
        }
    }

    /// Runs `frames` interleaved frames from `input` and returns the largest `|value|` per
    /// channel into `peaks` (only raising it), as `interp_process` + `ebur128_check_true_peak`
    /// do: the output samples are rounded to `f32` before the comparison.
    fn process_peaks(&mut self, input: &[f32], frames: usize, peaks: &mut [f64]) {
        for frame in 0..frames {
            for chan in 0..self.channels {
                self.z[chan][self.zi] = input[frame * self.channels + chan];
                for f in 0..self.factor {
                    let mut acc = 0.0f64;
                    let sub = &self.filter[f];
                    for (t, &c) in sub.coeff.iter().enumerate() {
                        let mut i = self.zi as isize - sub.index[t] as isize;
                        if i < 0 {
                            i += self.delay as isize;
                        }
                        acc += self.z[chan][i as usize] as f64 * c;
                    }
                    let val = (acc as f32) as f64;
                    let magnitude = if val > -val { val } else { -val };
                    if magnitude > peaks[chan] {
                        peaks[chan] = magnitude;
                    }
                }
            }
            self.zi += 1;
            if self.zi == self.delay {
                self.zi = 0;
            }
        }
    }
}

/// The library's shared tables (computed once; upstream recomputes them in every init).
struct Tables {
    relative_gate_factor: f64,
    histogram_energies: [f64; 1000],
    histogram_energy_boundaries: [f64; 1001],
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let relative_gate = -10.0f64;
        let mut t = Tables {
            relative_gate_factor: 10f64.powf(relative_gate / 10.0),
            histogram_energies: [0.0; 1000],
            histogram_energy_boundaries: [0.0; 1001],
        };
        t.histogram_energy_boundaries[0] = 10f64.powf((-70.0 + 0.691) / 10.0);
        for (i, e) in t.histogram_energies.iter_mut().enumerate() {
            *e = 10f64.powf((i as f64 / 10.0 - 69.95 + 0.691) / 10.0);
        }
        for (i, b) in t.histogram_energy_boundaries.iter_mut().enumerate().skip(1) {
            *b = 10f64.powf((i as f64 / 10.0 - 70.0 + 0.691) / 10.0);
        }
        t
    })
}

fn find_histogram_index(energy: f64, boundaries: &[f64; 1001]) -> usize {
    let mut index_min = 0;
    let mut index_max = 1000;
    loop {
        let index_mid = (index_min + index_max) / 2;
        if energy >= boundaries[index_mid] {
            index_min = index_mid;
        } else {
            index_max = index_mid;
        }
        if index_max - index_min == 1 {
            return index_min;
        }
    }
}

/// `10 * (log(energy) / log(10.0)) - 0.691`.
pub(crate) fn energy_to_loudness(energy: f64) -> f64 {
    10.0 * (energy.ln() / 10f64.ln()) - 0.691
}

/// An EBU R128 meter in the app's mode (see the module docs).
pub struct Ebur128 {
    channels: usize,
    samplerate: u32,
    audio_data: Vec<f64>,
    audio_data_frames: usize,
    audio_data_index: usize,
    needed_frames: usize,
    channel_map: Vec<ChannelWeight>,
    samples_in_100ms: usize,
    b: [f64; 5],
    a: [f64; 5],
    v: Vec<[f64; 5]>,
    block_energy_histogram: Box<[u64; 1000]>,
    sample_peak: Vec<f64>,
    prev_sample_peak: Vec<f64>,
    true_peak: Vec<f64>,
    prev_true_peak: Vec<f64>,
    interp: Option<Interpolator>,
}

impl Ebur128 {
    /// `ebur128_init(channels, samplerate, I | TRUE_PEAK | HISTOGRAM)`: 1..=64 channels,
    /// 16..=2822400 Hz (upstream's limits), else `None`.
    pub fn new(channels: usize, samplerate: u32) -> Option<Self> {
        if channels == 0 || channels > 64 || !(16..=2_822_400).contains(&samplerate) {
            return None;
        }
        let samples_in_100ms = (samplerate as usize + 5) / 10;
        let window = 400usize;
        let mut audio_data_frames = samplerate as usize * window / 1000;
        if !audio_data_frames.is_multiple_of(samples_in_100ms) {
            audio_data_frames =
                (audio_data_frames + samples_in_100ms) - (audio_data_frames % samples_in_100ms);
        }
        let channel_map = (0..channels)
            .map(|i| match (channels, i) {
                (4, 0..=1) | (5, 0..=2) => ChannelWeight::Normal,
                (4, _) | (5, _) => ChannelWeight::Surround,
                (_, 0..=2) => ChannelWeight::Normal,
                (_, 4..=5) => ChannelWeight::Surround,
                _ => ChannelWeight::Unused,
            })
            .collect();
        let (b, a) = k_weighting(samplerate);
        let interp = if samplerate < 96000 {
            Some(Interpolator::new(49, 4, channels))
        } else if samplerate < 192000 {
            Some(Interpolator::new(49, 2, channels))
        } else {
            None
        };
        // Upstream initialises the shared tables here; computing them once is the same values.
        let _ = tables();
        Some(Ebur128 {
            channels,
            samplerate,
            audio_data: vec![0.0; audio_data_frames * channels],
            audio_data_frames,
            audio_data_index: 0,
            needed_frames: samples_in_100ms * 4,
            channel_map,
            samples_in_100ms,
            b,
            a,
            v: vec![[0.0; 5]; channels],
            block_energy_histogram: Box::new([0; 1000]),
            sample_peak: vec![0.0; channels],
            prev_sample_peak: vec![0.0; channels],
            true_peak: vec![0.0; channels],
            prev_true_peak: vec![0.0; channels],
            interp,
        })
    }

    /// Channel count.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Sample rate in Hz.
    pub fn samplerate(&self) -> u32 {
        self.samplerate
    }

    /// `ebur128_set_channel`. `DualMono` is only allowed on channel 0 of a mono meter, as
    /// upstream; returns false when refused.
    pub fn set_channel(&mut self, channel: usize, weight: ChannelWeight) -> bool {
        if channel >= self.channels {
            return false;
        }
        if weight == ChannelWeight::DualMono && (self.channels != 1 || channel != 0) {
            return false;
        }
        self.channel_map[channel] = weight;
        true
    }

    /// The K-weighting filter coefficients `(b, a)` in use.
    pub fn filter_coefficients(&self) -> ([f64; 5], [f64; 5]) {
        (self.b, self.a)
    }

    fn filter(&mut self, src: &[f32], frames: usize) {
        let ch = self.channels;
        // Sample peak (implied by true-peak mode); scaling factor 1.0 for float.
        for c in 0..ch {
            let mut max = 0.0f64;
            for i in 0..frames {
                let cur = src[i * ch + c] as f64;
                let magnitude = if cur > -cur { cur } else { -cur };
                if magnitude > max {
                    max = magnitude;
                }
            }
            max /= 1.0;
            if max > self.prev_sample_peak[c] {
                self.prev_sample_peak[c] = max;
            }
        }
        if let Some(interp) = self.interp.as_mut() {
            // The resampler input is (float)((double)src / 1.0) == src.
            interp.process_peaks(&src[..frames * ch], frames, &mut self.prev_true_peak);
        }
        let base = self.audio_data_index;
        let (a, b) = (self.a, self.b);
        for c in 0..ch {
            if self.channel_map[c] == ChannelWeight::Unused {
                continue;
            }
            let v = &mut self.v[c];
            for i in 0..frames {
                v[0] = (src[i * ch + c] as f64 / 1.0)
                    - a[1] * v[1]
                    - a[2] * v[2]
                    - a[3] * v[3]
                    - a[4] * v[4];
                self.audio_data[base + i * ch + c] =
                    b[0] * v[0] + b[1] * v[1] + b[2] * v[2] + b[3] * v[3] + b[4] * v[4];
                v[4] = v[3];
                v[3] = v[2];
                v[2] = v[1];
                v[1] = v[0];
            }
            // FLUSH_MANUALLY (upstream's non-SSE path).
            for k in [4, 3, 2, 1] {
                if v[k].abs() < f64::MIN_POSITIVE {
                    v[k] = 0.0;
                }
            }
        }
    }

    fn calc_gating_block(&self, frames_per_block: usize) -> f64 {
        let ch = self.channels;
        let mut sum = 0.0f64;
        for c in 0..ch {
            if self.channel_map[c] == ChannelWeight::Unused {
                continue;
            }
            let mut channel_sum = 0.0f64;
            let data = &self.audio_data;
            if self.audio_data_index < frames_per_block * ch {
                for i in 0..self.audio_data_index / ch {
                    channel_sum += data[i * ch + c] * data[i * ch + c];
                }
                let start =
                    self.audio_data_frames - (frames_per_block - self.audio_data_index / ch);
                for i in start..self.audio_data_frames {
                    channel_sum += data[i * ch + c] * data[i * ch + c];
                }
            } else {
                for i in self.audio_data_index / ch - frames_per_block..self.audio_data_index / ch {
                    channel_sum += data[i * ch + c] * data[i * ch + c];
                }
            }
            if self.channel_map[c] == ChannelWeight::Surround {
                channel_sum *= 1.41;
            } else if self.channel_map[c] == ChannelWeight::DualMono {
                channel_sum *= 2.0;
            }
            sum += channel_sum;
        }
        sum / frames_per_block as f64
    }

    fn add_gating_block(&mut self) {
        let sum = self.calc_gating_block(self.samples_in_100ms * 4);
        let t = tables();
        if sum >= t.histogram_energy_boundaries[0] {
            self.block_energy_histogram
                [find_histogram_index(sum, &t.histogram_energy_boundaries)] += 1;
        }
    }

    /// `ebur128_add_frames_float`: interleaved frames; `samples.len()` must be a multiple of the
    /// channel count (a trailing partial frame is ignored).
    pub fn add_frames(&mut self, samples: &[f32]) {
        let ch = self.channels;
        let mut frames = samples.len() / ch;
        let mut src_index = 0;
        self.prev_sample_peak.fill(0.0);
        self.prev_true_peak.fill(0.0);
        while frames > 0 {
            if frames >= self.needed_frames {
                let n = self.needed_frames;
                self.filter(&samples[src_index..], n);
                src_index += n * ch;
                frames -= n;
                self.audio_data_index += n * ch;
                self.add_gating_block();
                self.needed_frames = self.samples_in_100ms;
                if self.audio_data_index == self.audio_data_frames * ch {
                    self.audio_data_index = 0;
                }
            } else {
                self.filter(&samples[src_index..], frames);
                self.audio_data_index += frames * ch;
                self.needed_frames -= frames;
                frames = 0;
            }
        }
        for c in 0..ch {
            if self.prev_sample_peak[c] > self.sample_peak[c] {
                self.sample_peak[c] = self.prev_sample_peak[c];
            }
            if self.prev_true_peak[c] > self.true_peak[c] {
                self.true_peak[c] = self.prev_true_peak[c];
            }
        }
    }

    /// `ebur128_loudness_global`: integrated loudness in LUFS, `-inf` when no block passes the
    /// gates.
    pub fn loudness_global(&self) -> f64 {
        let t = tables();
        let mut relative_threshold = 0.0f64;
        let mut above_thresh_counter: u64 = 0;
        for i in 0..1000 {
            relative_threshold += self.block_energy_histogram[i] as f64 * t.histogram_energies[i];
            above_thresh_counter += self.block_energy_histogram[i];
        }
        if above_thresh_counter == 0 {
            return f64::NEG_INFINITY;
        }
        relative_threshold /= above_thresh_counter as f64;
        relative_threshold *= t.relative_gate_factor;
        let mut start_index;
        if relative_threshold < t.histogram_energy_boundaries[0] {
            start_index = 0;
        } else {
            start_index = find_histogram_index(relative_threshold, &t.histogram_energy_boundaries);
            if relative_threshold > t.histogram_energies[start_index] {
                start_index += 1;
            }
        }
        let mut gated_loudness = 0.0f64;
        above_thresh_counter = 0;
        for j in start_index..1000 {
            gated_loudness += self.block_energy_histogram[j] as f64 * t.histogram_energies[j];
            above_thresh_counter += self.block_energy_histogram[j];
        }
        if above_thresh_counter == 0 {
            return f64::NEG_INFINITY;
        }
        gated_loudness /= above_thresh_counter as f64;
        energy_to_loudness(gated_loudness)
    }

    /// `ebur128_sample_peak`: largest `|sample|` seen on `channel` (linear).
    pub fn sample_peak(&self, channel: usize) -> Option<f64> {
        self.sample_peak.get(channel).copied()
    }

    /// `ebur128_true_peak`: largest of the true peak and the sample peak on `channel` (linear).
    pub fn true_peak(&self, channel: usize) -> Option<f64> {
        let tp = *self.true_peak.get(channel)?;
        let sp = self.sample_peak[channel];
        Some(if tp > sp { tp } else { sp })
    }
}

/// `ebur128_init_filter`: the K-weighting pre-filter (shelf) and RLB high-pass folded into one
/// 4th-order filter, `(b, a)` with `a[0] == 1`.
pub fn k_weighting(samplerate: u32) -> ([f64; 5], [f64; 5]) {
    let mut f0 = 1681.974450955533f64;
    let g = 3.999843853973347f64;
    let mut q = 0.7071752369554196f64;

    let mut k = (PI * f0 / samplerate as f64).tan();
    let vh = 10f64.powf(g / 20.0);
    let vb = vh.powf(0.4996667741545416);

    let mut pb = [0.0f64; 3];
    let mut pa = [1.0f64, 0.0, 0.0];
    let rb = [1.0f64, -2.0, 1.0];
    let mut ra = [1.0f64, 0.0, 0.0];

    let a0 = 1.0 + k / q + k * k;
    pb[0] = (vh + vb * k / q + k * k) / a0;
    pb[1] = 2.0 * (k * k - vh) / a0;
    pb[2] = (vh - vb * k / q + k * k) / a0;
    pa[1] = 2.0 * (k * k - 1.0) / a0;
    pa[2] = (1.0 - k / q + k * k) / a0;

    f0 = 38.13547087602444;
    q = 0.5003270373238773;
    k = (PI * f0 / samplerate as f64).tan();

    ra[1] = 2.0 * (k * k - 1.0) / (1.0 + k / q + k * k);
    ra[2] = (1.0 - k / q + k * k) / (1.0 + k / q + k * k);

    let b = [
        pb[0] * rb[0],
        pb[0] * rb[1] + pb[1] * rb[0],
        pb[0] * rb[2] + pb[1] * rb[1] + pb[2] * rb[0],
        pb[1] * rb[2] + pb[2] * rb[1],
        pb[2] * rb[2],
    ];
    let a = [
        pa[0] * ra[0],
        pa[0] * ra[1] + pa[1] * ra[0],
        pa[0] * ra[2] + pa[1] * ra[1] + pa[2] * ra[0],
        pa[1] * ra[2] + pa[2] * ra[1],
        pa[2] * ra[2],
    ];
    (b, a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn k_weighting_48k_matches_bs1770() {
        // ITU-R BS.1770-4 Table 1 and 2 (48 kHz), the two stages multiplied out.
        let (b, a) = k_weighting(48000);
        let (sb, sa) = (
            [1.53512485958697, -2.69169618940638, 1.19839281085285],
            [1.0, -1.69065929318241, 0.73248077421585],
        );
        let (rb, ra) = ([1.0, -2.0, 1.0], [1.0, -1.99004745483398, 0.99007225036621]);
        let conv = |x: [f64; 3], y: [f64; 3]| {
            [
                x[0] * y[0],
                x[0] * y[1] + x[1] * y[0],
                x[0] * y[2] + x[1] * y[1] + x[2] * y[0],
                x[1] * y[2] + x[2] * y[1],
                x[2] * y[2],
            ]
        };
        let (wb, wa) = (conv(sb, rb), conv(sa, ra));
        for i in 0..5 {
            assert!((b[i] - wb[i]).abs() < 1e-9, "b{i}: {} vs {}", b[i], wb[i]);
            assert!((a[i] - wa[i]).abs() < 1e-9, "a{i}: {} vs {}", a[i], wa[i]);
        }
    }

    #[test]
    fn k_weighting_gain_at_1khz_cancels_offset() {
        // At 997 Hz the K-weighting gain is about +0.691 dB, which the -0.691 offset removes.
        for rate in [44100u32, 48000, 96000] {
            let (b, a) = k_weighting(rate);
            let w = 2.0 * PI * 997.0 / rate as f64;
            let (mut nr, mut ni, mut dr, mut di) = (0.0, 0.0, 0.0, 0.0);
            for k in 0..5 {
                let (c, s) = ((k as f64 * w).cos(), -(k as f64 * w).sin());
                nr += b[k] * c;
                ni += b[k] * s;
                dr += a[k] * c;
                di += a[k] * s;
            }
            let db = 10.0 * ((nr * nr + ni * ni) / (dr * dr + di * di)).log10();
            assert!((db - 0.691).abs() < 0.02, "{rate}: {db}");
        }
    }

    #[test]
    fn interpolator_taps() {
        let x4 = Interpolator::new(49, 4, 1);
        assert_eq!(x4.delay, 13);
        // Phase 0 is the unit impulse (the sinc's zeros fall on the other taps).
        assert_eq!(x4.filter[0].coeff.len(), 1);
        assert_eq!(x4.filter[0].coeff[0], 1.0);
        let total: usize = x4.filter.iter().map(|f| f.coeff.len()).sum();
        assert_eq!(total, 37);
        let x2 = Interpolator::new(49, 2, 1);
        assert_eq!(x2.delay, 25);
        assert_eq!(x2.filter[0].coeff.len(), 1);
    }

    #[test]
    fn histogram_index_bounds() {
        let t = tables();
        assert_eq!(
            find_histogram_index(
                t.histogram_energy_boundaries[0],
                &t.histogram_energy_boundaries
            ),
            0
        );
        assert_eq!(
            find_histogram_index(1e300, &t.histogram_energy_boundaries),
            999
        );
        assert_eq!(
            find_histogram_index(
                t.histogram_energy_boundaries[500],
                &t.histogram_energy_boundaries
            ),
            500
        );
    }

    #[test]
    fn channel_maps() {
        let m = Ebur128::new(6, 48000).unwrap();
        use ChannelWeight::*;
        assert_eq!(
            m.channel_map,
            vec![Normal, Normal, Normal, Unused, Surround, Surround]
        );
        let m = Ebur128::new(4, 48000).unwrap();
        assert_eq!(m.channel_map, vec![Normal, Normal, Surround, Surround]);
        let m = Ebur128::new(5, 48000).unwrap();
        assert_eq!(
            m.channel_map,
            vec![Normal, Normal, Normal, Surround, Surround]
        );
        let mut m = Ebur128::new(2, 48000).unwrap();
        assert!(!m.set_channel(0, DualMono));
        let mut m = Ebur128::new(1, 48000).unwrap();
        assert!(m.set_channel(0, DualMono));
        assert!(Ebur128::new(0, 48000).is_none());
        assert!(Ebur128::new(1, 15).is_none());
    }
}
