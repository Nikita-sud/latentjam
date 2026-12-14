// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `IntegratedLoudness.kt`: a track's full EBU R128 measurement, the normalization gain it
//! gives, the native meter (here [`lj_dsp::LoudnessMeter`]) and the rule that decides whether a
//! scan was complete.

use crate::fade_entry::FadeEnd;
use crate::kt::{coerce_in_f32, min_f32};
use crate::sound_edges::SoundSpan;

/// Full-track EBU R128 measurement. Never built from a sampled RMS estimate. `sound` is where the
/// track's sound begins and ends, found in the same pass (`None` when it has none or was measured
/// before sound edges were); `fade` is how the track ends, for a fade entry, from the same pass.
#[derive(Clone, Debug, PartialEq)]
pub struct IntegratedLoudness {
    pub lufs: f32,
    pub true_peak_dbtp: f32,
    pub sound: Option<SoundSpan>,
    pub fade: Option<FadeEnd>,
}

impl IntegratedLoudness {
    /// A measurement without sound edges or fade end.
    pub fn new(lufs: f32, true_peak_dbtp: f32) -> Self {
        IntegratedLoudness {
            lufs,
            true_peak_dbtp,
            sound: None,
            fade: None,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.lufs.is_finite()
            && (-100.0..=10.0).contains(&self.lufs)
            && self.true_peak_dbtp.is_finite()
            && (-160.0..=40.0).contains(&self.true_peak_dbtp)
    }

    /// Attenuation only, and the measured source true peak kept below -1 dBTP. The headroom
    /// describes the source; the equalizer after it has its own sample-peak limiter.
    pub fn normalization_volume(&self) -> f32 {
        if !self.is_valid() {
            return 1.0;
        }
        // Kotlin's three-argument minOf: min(a, min(b, c)).
        let gain_db = min_f32(0.0, min_f32(-14.0 - self.lufs, -1.0 - self.true_peak_dbtp));
        coerce_in_f32(10.0f64.powf(gain_db as f64 / 20.0) as f32, 0.0, 1.0)
    }
}

/// Background-only meter over [`lj_dsp::LoudnessMeter`]. A rate or layout the core refuses gives
/// a meter whose `add` fails and whose `finish` is `None`.
pub struct NativeLoudnessMeter {
    meter: Option<lj_dsp::LoudnessMeter>,
    channels: usize,
}

impl NativeLoudnessMeter {
    pub fn new(sample_rate: i32, channels: usize) -> Self {
        let meter = u32::try_from(sample_rate)
            .ok()
            .and_then(|rate| lj_dsp::LoudnessMeter::new(rate, channels));
        NativeLoudnessMeter { meter, channels }
    }

    /// One chunk of `frames` (1..=[`LoudnessScanLimits::CHUNK_FRAMES`]) interleaved frames from
    /// the start of `samples`. Panics ("Failed requirement.") on a frame count out of range or a
    /// buffer too short; false when the core refuses the chunk (it then stays refused).
    pub fn add(&mut self, samples: &[f32], frames: usize) -> bool {
        assert!(
            (1..=LoudnessScanLimits::CHUNK_FRAMES as usize).contains(&frames)
                && samples.len() >= frames * self.channels,
            "Failed requirement."
        );
        match self.meter.as_mut() {
            Some(meter) => meter.add(&samples[..frames * self.channels]),
            None => false,
        }
    }

    /// The measurement, when valid. A second call gives `None`.
    pub fn finish(&mut self) -> Option<IntegratedLoudness> {
        let result = self.meter.as_mut()?.finish()?;
        let loudness = IntegratedLoudness::new(result.lufs as f32, result.true_peak_dbtp as f32);
        Some(loudness).filter(IntegratedLoudness::is_valid)
    }

    /// Releases the meter; calling it again does nothing.
    pub fn close(&mut self) {
        self.meter = None;
    }
}

/// Resource caps are refusals, never a licence to label a partial scan as integrated LUFS.
pub struct LoudnessScanLimits;

impl LoudnessScanLimits {
    pub const CHUNK_FRAMES: i32 = 4096;
    pub const MAX_DURATION_MS: i64 = 6 * 60 * 60 * 1000;
    pub const WALL_BUDGET_MS: i64 = 120_000;
    pub const IDLE_BUDGET_MS: i64 = 5_000;
    /// The least of a container's estimated duration a file that ran out may hold, in percent.
    pub const MIN_ENDED_SHARE: i64 = 50;

    /// Whether `frames` at `rate` are a complete scan of a track the container says lasts
    /// `expected_duration_ms`.
    ///
    /// `source_ended`: the file itself ran out rather than the scan stopping short. A container
    /// duration is then only an estimate (a CBR MP3 without a seek table guesses from the file
    /// size), and what decoded is what the player plays: a shorter result stands, down to
    /// [`MIN_ENDED_SHARE`](Self::MIN_ENDED_SHARE) of the estimate.
    pub fn complete(
        frames: i64,
        rate: i32,
        expected_duration_ms: Option<i64>,
        source_ended: bool,
    ) -> bool {
        if !(8000..=192000).contains(&rate) || frames < (rate as i64 + 5) / 10 * 4 {
            return false;
        }
        if frames > Self::MAX_DURATION_MS * rate as i64 / 1000 {
            return false;
        }
        let duration = frames.wrapping_mul(1000) / rate as i64;
        // Container durations can include encoder delay/padding and rounding. Gross truncation,
        // including an early apparent end of stream, must not be cached as complete.
        let expected = match expected_duration_ms.filter(|e| *e > 0) {
            Some(expected) => expected,
            None => return true,
        };
        if duration.wrapping_sub(expected).wrapping_abs() <= 2_000i64.max(expected / 50) {
            return true;
        }
        source_ended
            && duration < expected
            && duration >= expected.wrapping_mul(Self::MIN_ENDED_SHARE) / 100
    }
}

#[cfg(test)]
mod tests;
