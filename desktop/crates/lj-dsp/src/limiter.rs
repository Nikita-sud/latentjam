// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The equalizer's look-ahead peak limiter (`Limiter` in lj_equalizer.cpp), same arithmetic.

use crate::biquad::{cpp_max, cpp_min};
use crate::ftz::{narrow, widen};

pub(crate) struct Limiter {
    channels: usize,
    pub(crate) latency: usize,
    window: usize,
    hold: usize,
    delayed: Vec<f32>,
    gains: Vec<f64>,
    peaks: Vec<f64>,
    frames: Vec<u64>,
    head: usize,
    count: usize,
    position: usize,
    pub(crate) frame_number: u64,
    sum: f64,
    envelope: f64,
    release: f64,
    pub(crate) current_gain: f64,
    /// Port-only bookkeeping for the idle fast path: consecutive frames that ended with the
    /// envelope at exactly 1 (so every gain in the window is 1).
    ones_run: usize,
}

impl Limiter {
    pub(crate) fn new(rate: u32, channels: usize) -> Self {
        let rate_i = rate as i64;
        let latency = (rate_i / 200).max(1) as usize;
        let window = latency + 1;
        let hold = (latency as i64).max(rate_i / 50) as usize;
        Limiter {
            channels,
            latency,
            window,
            hold,
            delayed: vec![0.0; window * channels],
            gains: vec![1.0; window],
            peaks: vec![0.0; hold + 2],
            frames: vec![0; hold + 2],
            head: 0,
            count: 0,
            position: 0,
            frame_number: 0,
            sum: window as f64,
            envelope: 1.0,
            release: (-1.0 / (rate as f64 * 0.1)).exp(),
            current_gain: 1.0,
            ones_run: window,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.delayed.fill(0.0);
        self.gains.fill(1.0);
        self.head = 0;
        self.count = 0;
        self.position = 0;
        self.frame_number = 0;
        self.sum = self.window as f64;
        self.envelope = 1.0;
        self.current_gain = 1.0;
        // After a reset every gain in the window is exactly 1.
        self.ones_run = self.window;
    }

    /// Everything but the delay line (`copyStateTo`). Same-sized limiters.
    pub(crate) fn copy_state_to(&self, other: &mut Limiter) {
        other.gains.copy_from_slice(&self.gains);
        other.peaks.copy_from_slice(&self.peaks);
        other.frames.copy_from_slice(&self.frames);
        other.head = self.head;
        other.count = self.count;
        other.position = self.position;
        other.frame_number = self.frame_number;
        other.sum = self.sum;
        other.envelope = self.envelope;
        other.current_gain = self.current_gain;
        // The receiving delay line is not the one this state was computed with (a drain's
        // resume): the idle shortcut must first see a full window go through the full path.
        other.ones_run = 0;
    }

    /// True when the limiter is at rest: the envelope is 1 and every gain in its window is 1.
    /// Then a frame whose samples all lie in [-1, 1] with a ceiling of 1 changes no limiter state
    /// but the frame counter, the delay line and the deque (whose entries are then all <= 1 and so
    /// can never decide a gain): [`pass_idle`](Self::pass_idle) does exactly that.
    #[inline(always)]
    pub(crate) fn idle(&self) -> bool {
        self.envelope == 1.0 && self.ones_run >= self.window
    }

    /// The idle fast path: what [`process`](Self::process) does to such a frame, without the
    /// peak bookkeeping. Only valid when [`idle`](Self::idle) holds, the ceiling is 1, and every
    /// sample is finite, normal or zero, and within [-1, 1].
    #[inline(always)]
    pub(crate) fn pass_idle(&mut self, frame: &mut [f32]) {
        let stride = self.channels;
        let at = self.position * stride;
        self.delayed[at..at + stride].copy_from_slice(&frame[..stride]);
        // The deque holds only peaks <= 1, which never decide a gain: dropping them is exact.
        self.count = 0;
        self.frame_number += 1;
        // sum += 1 - 1 leaves the sum as it is; the gain is recomputed exactly as `process` does
        // (the running sum need not be exactly `window` after an earlier limiting episode).
        self.current_gain = cpp_clamp(self.sum / self.window as f64, 0.0, 1.0);
        let oldest = (self.position + 1) % self.window;
        let from = oldest * stride;
        for (c, out) in frame.iter_mut().take(stride).enumerate() {
            let v = self.delayed[from + c] as f64 * self.current_gain;
            *out = narrow(cpp_clamp(v, -1.0, 1.0));
        }
        self.position = oldest;
        self.ones_run = self.ones_run.saturating_add(1);
    }

    #[cfg(test)]
    pub(crate) fn sum_offset(&self) -> f64 {
        self.sum - self.window as f64
    }

    pub(crate) fn process(&mut self, frame: &mut [f32], ceiling: f64) {
        let mut peak = 0.0f64;
        let stride = self.channels;
        for (c, sample) in frame.iter().take(stride).enumerate() {
            let sample = if sample.is_finite() { *sample } else { 0.0 };
            self.delayed[self.position * stride + c] = sample;
            peak = cpp_max(peak, widen(sample).abs());
        }
        peak /= ceiling;
        let size = self.peaks.len();
        while self.count > 0
            && self.frame_number > self.hold as u64
            && self.frames[self.head] < self.frame_number - self.hold as u64
        {
            self.head = (self.head + 1) % size;
            self.count -= 1;
        }
        while self.count > 0 && self.peaks[(self.head + self.count - 1) % size] <= peak {
            self.count -= 1;
        }
        let tail = (self.head + self.count) % size;
        self.peaks[tail] = peak;
        self.frames[tail] = self.frame_number;
        self.frame_number += 1;
        self.count += 1;
        let required = 1.0 / cpp_max(1.0, self.peaks[self.head]);
        self.envelope = cpp_min(required, 1.0 - (1.0 - self.envelope) * self.release);
        if self.envelope > 0.999999 && required == 1.0 {
            self.envelope = 1.0;
        }
        self.sum += self.envelope - self.gains[self.position];
        self.gains[self.position] = self.envelope;
        self.current_gain = cpp_clamp(self.sum / self.window as f64, 0.0, 1.0);
        if self.envelope == 1.0 {
            self.ones_run = self.ones_run.saturating_add(1);
        } else {
            self.ones_run = 0;
        }
        let oldest = (self.position + 1) % self.window;
        for (c, out) in frame.iter_mut().take(stride).enumerate() {
            let v = self.delayed[oldest * stride + c] as f64 * self.current_gain;
            *out = narrow(cpp_clamp(v, -1.0, 1.0));
        }
        self.position = oldest;
    }
}

/// `std::clamp(v, lo, hi)`: `v < lo ? lo : hi < v ? hi : v`.
#[inline(always)]
pub(crate) fn cpp_clamp(v: f64, lo: f64, hi: f64) -> f64 {
    if v < lo {
        lo
    } else if hi < v {
        hi
    } else {
        v
    }
}
