// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The app's track loudness meter (lj_loudness.cpp / .h): integrated loudness (LUFS) and true
//! peak (dBTP) of one whole decode, on top of the libebur128 port.
//!
//! Background analysis only, one owner per meter. Interleaved PCM at the original rate, no
//! downmix; mono or stereo, 8-192 kHz. A mono file is measured as `DUAL_MONO` (it plays from two
//! speakers). Memory is bounded independently of the duration (histogram mode).

use crate::ebur128::{ChannelWeight, Ebur128};

/// Most frames one [`LoudnessMeter::add`] call takes (`max_chunk`).
pub const MAX_CHUNK_FRAMES: usize = 4096;
/// Longest programme accepted: six hours.
pub const MAX_SECONDS: u64 = 6 * 3600;
/// Largest `|sample|` accepted (finite decoder overshoot is kept; beyond it the PCM is corrupt).
pub const MAX_ABS_SAMPLE: f32 = 32.0;

/// The result of a complete measurement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loudness {
    /// Integrated loudness, LUFS (EBU R128 / BS.1770, gated).
    pub lufs: f64,
    /// Largest true peak over the channels, dBTP.
    pub true_peak_dbtp: f64,
}

/// One measurement (`lj_loudness`).
pub struct LoudnessMeter {
    state: Ebur128,
    frames: u64,
    invalid: bool,
    finished: bool,
}

impl LoudnessMeter {
    /// `lj_loudness_create`: 8000..=192000 Hz, 1 or 2 channels; `None` otherwise.
    pub fn new(sample_rate: u32, channels: usize) -> Option<Self> {
        if !(8000..=192_000).contains(&sample_rate) || !(1..=2).contains(&channels) {
            return None;
        }
        let mut state = Ebur128::new(channels, sample_rate)?;
        if channels == 1 && !state.set_channel(0, ChannelWeight::DualMono) {
            return None;
        }
        Some(LoudnessMeter {
            state,
            frames: 0,
            invalid: false,
            finished: false,
        })
    }

    /// `lj_loudness_add`: one chunk of 1..=4096 interleaved frames. Returns false and poisons the
    /// meter (every later call fails) on an empty, oversized or partial-frame chunk, a sample that
    /// is not finite or exceeds +-32, or more than six hours in all; false without poisoning
    /// after [`finish`](Self::finish).
    pub fn add(&mut self, interleaved: &[f32]) -> bool {
        if self.invalid || self.finished {
            return false;
        }
        let ch = self.state.channels();
        let frames = interleaved.len() / ch;
        if frames == 0
            || frames > MAX_CHUNK_FRAMES
            || !interleaved.len().is_multiple_of(ch)
            || self.frames + frames as u64 > self.state.samplerate() as u64 * MAX_SECONDS
        {
            self.invalid = true;
            return false;
        }
        if interleaved
            .iter()
            .any(|s| !s.is_finite() || s.abs() > MAX_ABS_SAMPLE)
        {
            self.invalid = true;
            return false;
        }
        self.state.add_frames(interleaved);
        self.frames += frames as u64;
        true
    }

    /// Feeds any number of frames in [`MAX_CHUNK_FRAMES`] pieces (same result as the app's
    /// 4096-frame chunks). Same failure rules as [`add`](Self::add).
    pub fn add_all(&mut self, interleaved: &[f32]) -> bool {
        let ch = self.state.channels();
        if interleaved.is_empty() || !interleaved.len().is_multiple_of(ch) {
            self.invalid = !self.finished;
            return false;
        }
        interleaved
            .chunks(MAX_CHUNK_FRAMES * ch)
            .all(|chunk| self.add(chunk))
    }

    /// Frames added so far.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// `lj_loudness_finish`: `Some` only for a finite integrated loudness and a positive finite
    /// true peak. Less than 400 ms, silence (nothing above the -70 LUFS gate), an invalid meter
    /// or a second call give `None`. Call only after a complete decode.
    pub fn finish(&mut self) -> Option<Loudness> {
        if self.invalid || self.finished {
            return None;
        }
        self.finished = true;
        let rate = self.state.samplerate() as u64;
        if self.frames < (rate + 5) / 10 * 4 {
            return None;
        }
        let integrated = self.state.loudness_global();
        if !integrated.is_finite() {
            return None;
        }
        // Flush the true-peak FIR tail AFTER taking the integrated loudness.
        let zeros = [0.0f32; 64 * 2];
        self.state.add_frames(&zeros[..64 * self.state.channels()]);
        let mut maximum = 0.0f64;
        for c in 0..self.state.channels() {
            let value = self.state.true_peak(c)?;
            // std::max(maximum, value)
            if maximum < value {
                maximum = value;
            }
        }
        if maximum.is_nan() || maximum <= 0.0 || !maximum.is_finite() {
            return None;
        }
        Some(Loudness {
            lufs: integrated,
            true_peak_dbtp: 20.0 * maximum.log10(),
        })
    }
}
