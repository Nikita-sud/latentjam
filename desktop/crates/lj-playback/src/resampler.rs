// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `PcmResampler.kt`: interleaved PCM16 from one rate to another with a Kaiser-windowed
//! sinc filter.

use std::f64::consts::PI;

use crate::kt::round_f32_to_i32;

const PCM16_SCALE: f32 = 32768.0;
/// The kernel's zero crossings each side at full bandwidth.
const ZERO_CROSSINGS: i32 = 16;
/// The passband's share of the narrower Nyquist; the rest is the transition band.
const PASSBAND: f64 = 0.95;
/// Kaiser beta: stopband about -80 dB.
const KAISER_BETA: f64 = 8.0;
const TABLE_STEPS: i32 = 512;
const INITIAL_CAPACITY: usize = 8192;
const COMPACT_FRAMES: i32 = 4096;

/// Converts interleaved PCM16 from `input_rate` to `output_rate`.
///
/// Output frame n sits exactly at input position n x input_rate / output_rate (integer
/// arithmetic), so the result does not depend on how the input is cut into buffers: two players
/// feeding the same track in different chunks produce the same frames, which an overlap's join
/// relies on. The first output frame is at input frame 0 (no delay), and after [`end`] the output
/// has ceil(input_frames x output_rate / input_rate) frames.
///
/// [`end`]: PcmResampler::end
#[derive(Clone, Debug)]
pub struct PcmResampler {
    output_rate: i32,
    channels: usize,
    step: i64,
    phases: i64,
    /// Half the filter's length, in input frames.
    half_width: i32,
    /// The kernel from distance 0 to `half_width` input frames, `TABLE_STEPS` points per frame.
    kernel: Vec<f32>,
    weights: Vec<f32>,
    /// Input history, channel-planar; frame 0 of it is absolute input frame `base`.
    history: Vec<Vec<f32>>,
    base: i64,
    stored: i32,
    received: i64,
    ended: bool,
    next_output: i64,
}

impl PcmResampler {
    /// Panics ("Failed requirement.") unless both rates and `channels` are positive.
    pub fn new(input_rate: i32, output_rate: i32, channels: usize) -> Self {
        assert!(
            input_rate > 0 && output_rate > 0 && channels > 0,
            "Failed requirement."
        );
        let divisor = gcd(input_rate as i64, output_rate as i64);
        let step = input_rate as i64 / divisor;
        let phases = output_rate as i64 / divisor;
        // Downsampling narrows the passband to the output's Nyquist and widens the kernel to match.
        let scale = 1.0f64.min(output_rate as f64 / input_rate as f64);
        let half_width = (ZERO_CROSSINGS as f64 / scale).ceil() as i32;
        let cutoff = scale * PASSBAND;
        let kernel = (0..half_width * TABLE_STEPS + 2)
            .map(|index| {
                let distance = index as f64 / TABLE_STEPS as f64;
                if distance >= half_width as f64 {
                    0.0
                } else {
                    (cutoff * sinc(cutoff * distance) * kaiser(distance / half_width as f64)) as f32
                }
            })
            .collect();
        let mut resampler = PcmResampler {
            output_rate,
            channels,
            step,
            phases,
            half_width,
            kernel,
            weights: vec![0.0; 2 * half_width as usize],
            history: vec![vec![0.0; INITIAL_CAPACITY]; channels],
            // The frames before the track are silence.
            base: -(half_width as i64),
            stored: half_width,
            received: 0,
            ended: false,
            next_output: 0,
        };
        resampler.ensure_capacity(resampler.stored as usize);
        resampler
    }

    pub fn output_rate(&self) -> i32 {
        self.output_rate
    }

    /// Appends `frames` interleaved frames from `input`, starting at sample `offset`. Panics
    /// ("Check failed.") after [`end`](Self::end). Grows the history when it must (amortized).
    pub fn push(&mut self, input: &[i16], offset: usize, frames: usize) {
        assert!(!self.ended, "Check failed.");
        self.compact();
        self.ensure_capacity(self.stored as usize + frames);
        let stored = self.stored as usize;
        for frame in 0..frames {
            let at = offset + frame * self.channels;
            for (channel, history) in self.history.iter_mut().enumerate() {
                history[stored + frame] = input[at + channel] as f32 / PCM16_SCALE;
            }
        }
        self.stored += frames as i32;
        self.received += frames as i64;
    }

    /// No more input: the last frames' outputs become available, the silence after them assumed.
    pub fn end(&mut self) {
        self.ended = true;
    }

    /// Output frames [`pull`](Self::pull) can give now.
    pub fn available(&self) -> usize {
        let last = if self.ended {
            // Outputs whose position lies inside the input.
            ceil_div(self.received * self.phases, self.step) - 1
        } else {
            // Outputs whose whole kernel has arrived.
            floor_div(
                (self.received - self.half_width as i64 - 1) * self.phases,
                self.step,
            )
        };
        (last - self.next_output + 1).clamp(0, i32::MAX as i64) as usize
    }

    /// Writes up to `max_frames` interleaved output frames into `output`; returns how many.
    /// No allocation.
    pub fn pull(&mut self, output: &mut [i16], max_frames: usize) -> usize {
        let frames = max_frames.min(self.available());
        let half = self.half_width as i64;
        let taps = 2 * self.half_width as usize;
        for frame in 0..frames {
            let position = self.next_output * self.step;
            let index = floor_div(position, self.phases);
            let fraction = (position - index * self.phases) as f64 / self.phases as f64;
            // Taps index - half_width + 1 ..= index + half_width.
            let first = index - half + 1;
            let mut sum = 0.0f64;
            for tap in 0..taps {
                let distance = (((index - (first + tap as i64)) as f64) + fraction).abs();
                let weight = kernel_at(&self.kernel, distance);
                self.weights[tap] = weight;
                sum += weight as f64;
            }
            // Unity gain at every phase: a constant stays exactly constant.
            let norm = if sum > 0.0 { (1.0 / sum) as f32 } else { 0.0 };
            let offset = first - self.base;
            for (channel, samples) in self.history.iter().enumerate() {
                let mut value = 0.0f32;
                for (tap, weight) in self.weights.iter().enumerate() {
                    let at = offset + tap as i64;
                    if at < self.stored as i64 {
                        value += samples[at as usize] * weight;
                    }
                }
                let scaled = round_f32_to_i32(value * norm * PCM16_SCALE);
                output[frame * self.channels + channel] =
                    scaled.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            }
            self.next_output += 1;
        }
        frames
    }

    /// Drops history no output still needs.
    fn compact(&mut self) {
        let needed =
            floor_div(self.next_output * self.step, self.phases) - self.half_width as i64 + 1;
        let drop = (needed - self.base).clamp(0, self.stored as i64) as i32;
        if drop < COMPACT_FRAMES {
            return;
        }
        for history in self.history.iter_mut() {
            history.copy_within(drop as usize..self.stored as usize, 0);
        }
        self.base += drop as i64;
        self.stored -= drop;
    }

    fn ensure_capacity(&mut self, frames: usize) {
        let capacity = self.history[0].len();
        if frames <= capacity {
            return;
        }
        let size = frames.max(capacity * 2);
        for history in self.history.iter_mut() {
            history.resize(size, 0.0);
        }
    }
}

fn kernel_at(kernel: &[f32], distance: f64) -> f32 {
    let position = distance * TABLE_STEPS as f64;
    let index = position as i32;
    if index >= kernel.len() as i32 - 1 {
        return 0.0;
    }
    let index = index as usize;
    let fraction = (position - index as f64) as f32;
    kernel[index] + (kernel[index + 1] - kernel[index]) * fraction
}

fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        1.0
    } else {
        (PI * x).sin() / (PI * x)
    }
}

fn kaiser(x: f64) -> f64 {
    let inside = 1.0 - x * x;
    if inside <= 0.0 {
        return 0.0;
    }
    bessel_i0(KAISER_BETA * inside.sqrt()) / bessel_i0(KAISER_BETA)
}

fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let mut k = 1;
    while term > 1e-12 * sum {
        let half = x / (2.0 * k as f64);
        term *= half * half;
        sum += term;
        k += 1;
    }
    sum
}

fn gcd(a: i64, b: i64) -> i64 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

/// Kotlin's `Long.floorDiv`.
fn floor_div(a: i64, b: i64) -> i64 {
    let q = a / b;
    if (a % b != 0) && ((a < 0) != (b < 0)) {
        q - 1
    } else {
        q
    }
}

fn ceil_div(a: i64, b: i64) -> i64 {
    -floor_div(-a, b)
}

#[cfg(test)]
mod tests;
