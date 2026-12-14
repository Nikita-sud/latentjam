// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `EqualizerFrequencyResponse.kt`: the tone curve the tone screen draws, and the Kotlin
//! RBJ filter design kept as the numerical reference for [`SoftwareEqualizer`].
//!
//! [`SoftwareEqualizer`]: crate::software_equalizer::SoftwareEqualizer

use std::f64::consts::PI;

use crate::equalizer::EqualizerState;
use crate::kt::{coerce_in_f64, max_f64, min_f64};
use crate::native_equalizer::native_equalizer_response;
use crate::software_equalizer::SoftwareEqualizerSettings;

/// The sample rate Kotlin's `frequencyResponse()` uses when none is given.
pub const DEFAULT_RESPONSE_SAMPLE_RATE_HZ: i32 = 48000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqualizerResponsePoint {
    pub frequency_hz: f32,
    pub gain_db: f32,
}

/// Linear response, including static headroom; the signal-dependent limiter is metered
/// separately.
#[derive(Clone, Debug, PartialEq)]
pub struct EqualizerFrequencyResponse {
    pub sample_rate_hz: i32,
    pub headroom_db: f32,
    pub points: Vec<EqualizerResponsePoint>,
}

impl EqualizerState {
    /// The curve at 121 log-spaced points from 20 Hz (or lower) to 20 kHz (or 0.49 x the rate).
    /// Evaluate outside the audio callback. `None` where the response is unknown
    /// (`supports_frequency_response` false). Panics ("Failed requirement.") on a rate <= 0.
    pub fn frequency_response(&self, sample_rate_hz: i32) -> Option<EqualizerFrequencyResponse> {
        if !self.supports_frequency_response {
            return None;
        }
        assert!(sample_rate_hz > 0, "Failed requirement.");
        let settings = SoftwareEqualizerSettings {
            enabled: self.enabled,
            levels: SoftwareEqualizerSettings::FREQUENCIES
                .iter()
                .map(|&frequency| {
                    self.bands
                        .iter()
                        .find(|band| band.centre_frequency_hz == frequency)
                        .map(|band| band.level_millibels)
                        .unwrap_or(0)
                })
                .collect(),
            bass: self.bass_boost_strength,
            ..SoftwareEqualizerSettings::default()
        }
        .sanitized();
        let upper = min_f64(20000.0, sample_rate_hz as f64 * 0.49);
        let lower = min_f64(20.0, upper / 10.0);
        let frequencies: Vec<f32> = (0..121)
            .map(|index| (lower * (upper / lower).powf(index as f64 / 120.0)) as f32)
            .collect();
        let native = native_equalizer_response(sample_rate_hz, &settings, &frequencies);
        Some(EqualizerFrequencyResponse {
            sample_rate_hz,
            headroom_db: native.headroom_db,
            points: frequencies
                .iter()
                .zip(native.gains_db.iter())
                .map(|(&frequency_hz, &gain_db)| EqualizerResponsePoint {
                    frequency_hz,
                    gain_db,
                })
                .collect(),
        })
    }
}

/// The Kotlin reference filter design (production uses the `lj_dsp` core): RBJ peaking filters
/// per band and a low shelf for bass, with the tone's own static headroom.
#[derive(Clone, Debug, PartialEq)]
pub struct EqualizerFilterDesign {
    sample_rate: i32,
    /// Normalized `[b0, b1, b2, a1, a2]` per active filter.
    pub coefficients: Vec<[f64; 5]>,
    pub headroom_db: f64,
    /// The tone's own headroom as a linear gain; the pre-amp is a separate stage.
    pub gain: f64,
}

impl EqualizerFilterDesign {
    /// `value.levels` must hold ten bands (as `sanitized()` gives).
    pub fn new(sample_rate: i32, value: &SoftwareEqualizerSettings) -> Self {
        let rate = sample_rate as f64;
        let mut coefficients = Vec::new();
        if value.enabled {
            for (index, &frequency) in SoftwareEqualizerSettings::FREQUENCIES.iter().enumerate() {
                let gain = value.levels[index] as f64 / 100.0;
                if gain != 0.0 && (frequency as f64) < rate * 0.45 {
                    coefficients.push(peak(rate, frequency as f64, gain));
                }
            }
            if value.bass > 0 {
                coefficients.push(low_shelf(
                    rate,
                    min_f64(100.0, rate * 0.1),
                    value.bass as f64 * 0.009,
                ));
            }
        }
        let headroom_db = if coefficients.is_empty() {
            0.0
        } else {
            let mut boost_db = value.bass as f64 * 0.009;
            for (index, &frequency) in SoftwareEqualizerSettings::FREQUENCIES.iter().enumerate() {
                if (frequency as f64) < rate * 0.45 {
                    boost_db = max_f64(boost_db, value.levels[index] as f64 / 100.0);
                }
            }
            coerce_in_f64(boost_db, 0.0, 2.0)
        };
        let gain = if headroom_db == 0.0 {
            1.0
        } else {
            10.0f64.powf(-headroom_db / 20.0)
        };
        EqualizerFilterDesign {
            sample_rate,
            coefficients,
            headroom_db,
            gain,
        }
    }

    /// The analytic response at `frequency` Hz in dB, headroom included.
    pub fn response_db(&self, frequency: f64) -> f64 {
        let w = 2.0 * PI * frequency / self.sample_rate as f64;
        let c1 = w.cos();
        let s1 = w.sin();
        let c2 = (2.0 * w).cos();
        let s2 = (2.0 * w).sin();
        let mut result = -self.headroom_db;
        for c in &self.coefficients {
            let nr = c[0] + c[1] * c1 + c[2] * c2;
            let ni = c[1] * s1 + c[2] * s2;
            let dr = 1.0 + c[3] * c1 + c[4] * c2;
            let di = c[3] * s1 + c[4] * s2;
            result += 10.0 * ((nr * nr + ni * ni) / (dr * dr + di * di)).log10();
        }
        result
    }
}

fn peak(rate: f64, frequency: f64, gain_db: f64) -> [f64; 5] {
    let a = 10.0f64.powf(gain_db / 40.0);
    let w = 2.0 * PI * frequency / rate;
    let alpha = w.sin() / (2.0 * 1.4);
    normalized(
        1.0 + alpha * a,
        -2.0 * w.cos(),
        1.0 - alpha * a,
        1.0 + alpha / a,
        -2.0 * w.cos(),
        1.0 - alpha / a,
    )
}

fn low_shelf(rate: f64, frequency: f64, gain_db: f64) -> [f64; 5] {
    let a = 10.0f64.powf(gain_db / 40.0);
    let w = 2.0 * PI * frequency / rate;
    let c = w.cos();
    let t = (2.0 * a).sqrt() * w.sin();
    normalized(
        a * ((a + 1.0) - (a - 1.0) * c + t),
        2.0 * a * ((a - 1.0) - (a + 1.0) * c),
        a * ((a + 1.0) - (a - 1.0) * c - t),
        (a + 1.0) + (a - 1.0) * c + t,
        -2.0 * ((a - 1.0) + (a + 1.0) * c),
        (a + 1.0) + (a - 1.0) * c - t,
    )
}

fn normalized(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> [f64; 5] {
    [b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0]
}

#[cfg(test)]
mod tests;
