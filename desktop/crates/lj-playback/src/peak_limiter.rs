// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `LookaheadPeakLimiter.kt`: the Kotlin reference limiter that [`SoftwareEqualizer`]
//! uses. (The limiter inside `lj_dsp::Equalizer` is the C++ core's own; this is not it.)
//!
//! [`SoftwareEqualizer`]: crate::software_equalizer::SoftwareEqualizer

use crate::kt::{coerce_in_f64, max_f64, min_f64};

/// Stereo-linked sample-peak limiter with 5 ms lookahead, 20 ms peak hold and 100 ms release.
///
/// A sliding maximum gives an instantaneous-attack detector; a moving average smooths its gain.
/// The audio delay matches the smoothing window: every sample's required attenuation is present
/// throughout that window before the sample is emitted, so smoothing cannot miss a sharp peak.
/// Memory is allocated at construction; the monotonic peak deque takes amortized O(1) per frame.
/// This bounds digital sample peaks, not inter-sample or analogue peaks.
#[derive(Clone, Debug)]
pub struct LookaheadPeakLimiter {
    channels: usize,
    latency_frames: i32,
    current_gain: f32,
    window: i32,
    hold_frames: i32,
    delayed: Vec<f32>,
    gains: Vec<f64>,
    peak_values: Vec<f64>,
    peak_frames: Vec<i64>,
    head: usize,
    count: usize,
    frame_number: i64,
    position: usize,
    gain_sum: f64,
    envelope: f64,
    release: f64,
}

impl LookaheadPeakLimiter {
    /// Panics ("Failed requirement.") unless `sample_rate > 0 && channels > 0`.
    pub fn new(sample_rate: i32, channels: usize) -> Self {
        assert!(sample_rate > 0 && channels > 0, "Failed requirement.");
        let latency_frames = 1.max(sample_rate / 200);
        let window = latency_frames + 1;
        let hold_frames = latency_frames.max(sample_rate / 50);
        let peaks = (hold_frames + 2) as usize;
        LookaheadPeakLimiter {
            channels,
            latency_frames,
            current_gain: 1.0,
            window,
            hold_frames,
            delayed: vec![0.0; window as usize * channels],
            gains: vec![1.0; window as usize],
            peak_values: vec![0.0; peaks],
            peak_frames: vec![0; peaks],
            head: 0,
            count: 0,
            frame_number: 0,
            position: 0,
            gain_sum: window as f64,
            envelope: 1.0,
            release: (-1.0 / (sample_rate as f64 * 0.1)).exp(),
        }
    }

    /// The fixed delay in frames (`sample_rate / 200`, at least 1).
    pub fn latency_frames(&self) -> i32 {
        self.latency_frames
    }

    /// The gain applied to the last frame out.
    pub fn current_gain(&self) -> f32 {
        self.current_gain
    }

    /// One interleaved frame, in place. The first `latency_frames` outputs are zero; feed zeros
    /// to drain delayed audio. `ceiling` in (0, 1] (Kotlin's default is 1). No allocation.
    pub fn process(&mut self, frame: &mut [f32], ceiling: f32) {
        assert!(
            frame.len() == self.channels && ceiling > 0.0 && ceiling <= 1.0,
            "Failed requirement."
        );
        let channels = self.channels;
        let size = self.peak_values.len();
        let mut peak = 0.0f64;
        let base = self.position * channels;
        for (slot, &value) in self.delayed[base..base + channels]
            .iter_mut()
            .zip(frame.iter())
        {
            let sample = if value.is_finite() { value } else { 0.0 };
            *slot = sample;
            peak = max_f64(peak, (sample as f64).abs());
        }
        peak /= ceiling as f64;
        while self.count > 0
            && self.peak_frames[self.head] < self.frame_number - self.hold_frames as i64
        {
            self.head = (self.head + 1) % size;
            self.count -= 1;
        }
        while self.count > 0 && self.peak_values[(self.head + self.count - 1) % size] <= peak {
            self.count -= 1;
        }
        let tail = (self.head + self.count) % size;
        self.peak_values[tail] = peak;
        self.peak_frames[tail] = self.frame_number;
        self.frame_number += 1;
        self.count += 1;

        let required = 1.0 / max_f64(1.0, self.peak_values[self.head]);
        self.envelope = min_f64(required, 1.0 - (1.0 - self.envelope) * self.release);
        if self.envelope > 0.999999 && required == 1.0 {
            self.envelope = 1.0;
        }
        self.gain_sum += self.envelope - self.gains[self.position];
        self.gains[self.position] = self.envelope;
        let gain = coerce_in_f64(self.gain_sum / self.window as f64, 0.0, 1.0);
        self.current_gain = gain as f32;
        let oldest = (self.position + 1) % self.window as usize;
        let delayed = &self.delayed[oldest * channels..(oldest + 1) * channels];
        for (out, &sample) in frame.iter_mut().zip(delayed) {
            // The clamp only guards floating-point rounding at the ceiling.
            *out = coerce_in_f64(sample as f64 * gain, -1.0, 1.0) as f32;
        }
        self.position = oldest;
    }
}

#[cfg(test)]
mod tests;
