// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `SoftwareEqualizer.kt`: the equalizer settings the app stores and publishes, and the
//! Kotlin reference equalizer kept for numerical comparison (production renders through
//! [`NativeEqualizer`], the `lj_dsp` core).
//!
//! [`NativeEqualizer`]: crate::native_equalizer::NativeEqualizer

use crate::equalizer::{
    EqualizerBand, EqualizerOutputKind, EqualizerPreset, EqualizerPresetKind, EqualizerState,
};
use crate::frequency_response::EqualizerFilterDesign;
use crate::peak_limiter::LookaheadPeakLimiter;

/// Immutable settings shared with the audio thread.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SoftwareEqualizerSettings {
    pub enabled: bool,
    /// Band levels in millibels at [`FREQUENCIES`](Self::FREQUENCIES); any length until
    /// [`sanitized`](Self::sanitized).
    pub levels: Vec<i32>,
    pub bass: i32,
    pub preset: Option<i32>,
    pub preamp: i32,
}

impl Default for SoftwareEqualizerSettings {
    fn default() -> Self {
        SoftwareEqualizerSettings {
            enabled: false,
            levels: vec![0; 10],
            bass: 0,
            preset: None,
            preamp: 0,
        }
    }
}

impl SoftwareEqualizerSettings {
    pub const MIN_LEVEL_MILLIBELS: i32 = -1500;
    pub const MAX_LEVEL_MILLIBELS: i32 = 1500;
    pub const MIN_PREAMP_MILLIBELS: i32 = -3000;
    /// Attenuation only: a boost would only feed the limiter (and contradict normalization).
    pub const MAX_PREAMP_MILLIBELS: i32 = 0;
    pub const FREQUENCIES: [i32; 10] = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
    pub const PRESETS: [[i32; 10]; 5] = [
        [0; 10],
        [700, 600, 450, 250, 0, 0, 0, 0, 0, 0],
        [0, 0, 0, 0, 0, 100, 250, 450, 600, 700],
        [-200, -150, 0, 200, 400, 500, 400, 200, 0, -100],
        [500, 350, 100, 0, -150, 100, 300, 450, 500, 350],
    ];

    /// Ten bands (missing ones flat), every value clamped to its range, an unknown preset dropped.
    pub fn sanitized(&self) -> SoftwareEqualizerSettings {
        SoftwareEqualizerSettings {
            enabled: self.enabled,
            levels: (0..Self::FREQUENCIES.len())
                .map(|i| {
                    self.levels
                        .get(i)
                        .copied()
                        .unwrap_or(0)
                        .clamp(Self::MIN_LEVEL_MILLIBELS, Self::MAX_LEVEL_MILLIBELS)
                })
                .collect(),
            bass: self.bass.clamp(0, 1000),
            preset: self
                .preset
                .filter(|p| (0..Self::PRESETS.len() as i32).contains(p)),
            preamp: self
                .preamp
                .clamp(Self::MIN_PREAMP_MILLIBELS, Self::MAX_PREAMP_MILLIBELS),
        }
    }

    /// A selected preset is audible at once and replaces the tone curve; the route pre-amp stays.
    /// An index outside the presets leaves the settings as they are.
    pub fn with_preset(&self, index: i32) -> SoftwareEqualizerSettings {
        match usize::try_from(index)
            .ok()
            .and_then(|i| Self::PRESETS.get(i))
        {
            Some(levels) => SoftwareEqualizerSettings {
                enabled: true,
                levels: levels.to_vec(),
                bass: 0,
                preset: Some(index),
                preamp: self.preamp,
            },
            None => self.clone(),
        }
    }

    /// A saved curve, heard at once: on, with these bands and bass, as no built-in preset; the
    /// route level stays.
    pub fn with_curve(&self, levels: &[i32], bass: i32) -> SoftwareEqualizerSettings {
        SoftwareEqualizerSettings {
            enabled: true,
            levels: levels.to_vec(),
            bass,
            preset: None,
            preamp: self.preamp,
        }
        .sanitized()
    }

    /// What decides whether an edit needs new filters: the curve while it is on, nothing while
    /// it is off (as the native core).
    pub fn tone(&self) -> SoftwareEqualizerSettings {
        if self.enabled {
            SoftwareEqualizerSettings {
                preset: None,
                preamp: 0,
                ..self.clone()
            }
        } else {
            SoftwareEqualizerSettings {
                enabled: false,
                ..SoftwareEqualizerSettings::default()
            }
        }
    }

    /// The state the tone screen shows for these settings. `levels` must hold ten bands (as
    /// [`sanitized`](Self::sanitized) gives); panics otherwise, as the Kotlin does.
    pub fn as_state(
        &self,
        output_route_kind: Option<EqualizerOutputKind>,
        output_route_name: Option<&str>,
        output_route_key: Option<&str>,
    ) -> EqualizerState {
        EqualizerState {
            available: true,
            enabled: self.enabled,
            bands: Self::FREQUENCIES
                .iter()
                .enumerate()
                .map(|(index, &frequency)| EqualizerBand {
                    index: index as i32,
                    centre_frequency_hz: frequency,
                    level_millibels: self.levels[index],
                })
                .collect(),
            presets: EqualizerPresetKind::ENTRIES
                .iter()
                .enumerate()
                .map(|(index, &kind)| EqualizerPreset {
                    index: index as i32,
                    name: kind.name().to_string(),
                    kind: Some(kind),
                })
                .collect(),
            active_preset: self.preset,
            min_level_millibels: Self::MIN_LEVEL_MILLIBELS,
            max_level_millibels: Self::MAX_LEVEL_MILLIBELS,
            bass_boost_strength: self.bass,
            bass_boost_supported: true,
            supports_frequency_response: true,
            preamp_millibels: self.preamp,
            min_preamp_millibels: Self::MIN_PREAMP_MILLIBELS,
            max_preamp_millibels: Self::MAX_PREAMP_MILLIBELS,
            preamp_supported: true,
            output_route_kind,
            output_route_name: output_route_name.map(str::to_string),
            output_route_key: output_route_key.map(str::to_string),
            preamp_bypassed_for_some_tracks: false,
        }
    }
}

/// Ten octave-spaced RBJ peaking filters, a low shelf, and an independent pre-amp stage.
///
/// Coefficients: the W3C Audio EQ Cookbook (peaking EQ and low shelf, S=1). Filter histories
/// belong to each channel. Edits crossfade whole stable filter banks for 20 ms; coefficients are
/// never interpolated through an unstable intermediate filter. A linked-channel lookahead limiter
/// protects actual peaks instead of attenuating the whole track.
#[derive(Clone, Debug)]
pub struct SoftwareEqualizer {
    sample_rate: i32,
    channels: usize,
    settings: SoftwareEqualizerSettings,
    bank: Bank,
    next: Option<Bank>,
    transition_frames: i32,
    rise_frames: i32,
    transition_position: i32,
    preamp: f64,
    preamp_target: f64,
    preamp_step: f64,
    preamp_remaining: i32,
    preamp_rising: bool,
    limiter: LookaheadPeakLimiter,
}

impl SoftwareEqualizer {
    /// Panics ("Failed requirement.") unless `sample_rate > 0 && channels > 0`.
    pub fn new(sample_rate: i32, channels: usize, initial: &SoftwareEqualizerSettings) -> Self {
        assert!(sample_rate > 0 && channels > 0, "Failed requirement.");
        let settings = initial.sanitized();
        let bank = Bank::new(sample_rate, channels, &settings);
        let preamp = preamp_gain(settings.preamp);
        SoftwareEqualizer {
            sample_rate,
            channels,
            settings,
            bank,
            next: None,
            transition_frames: 1.max(sample_rate / 50),
            rise_frames: 1.max(sample_rate),
            transition_position: 0,
            preamp,
            preamp_target: preamp,
            preamp_step: 0.0,
            preamp_remaining: 0,
            preamp_rising: false,
            limiter: LookaheadPeakLimiter::new(sample_rate, channels),
        }
    }

    /// Fixed for the stream, bypass included, so live toggles cannot drop or repeat samples.
    pub fn latency_frames(&self) -> i32 {
        self.limiter.latency_frames()
    }

    /// The limiter's gain on the last frame out.
    pub fn limiter_gain(&self) -> f32 {
        self.limiter.current_gain()
    }

    /// Publishes new settings. The level ramps on its own and never rebuilds the filters; a
    /// tone edit crossfades to a new filter bank over 20 ms. Allocates (filter design): call
    /// it outside the per-sample path.
    pub fn update(&mut self, value: &SoftwareEqualizerSettings) {
        let clean = value.sanitized();
        let target = preamp_gain(clean.preamp);
        if target != self.preamp_target {
            // Quieter in 20 ms; louder evenly in dB over a second, as the native core.
            self.preamp_target = target;
            self.preamp_rising = target > self.preamp;
            self.preamp_remaining = if self.preamp_rising {
                self.rise_frames
            } else {
                self.transition_frames
            };
            self.preamp_step = if self.preamp_rising {
                (target / self.preamp).powf(1.0 / self.preamp_remaining as f64)
            } else {
                (target - self.preamp) / self.preamp_remaining as f64
            };
        }
        // Coalesce rapid tone edits; finish the current 20 ms crossfade before starting another.
        if clean.tone() == self.settings.tone() || self.next.is_some() {
            return;
        }
        self.next = Some(Bank::new(self.sample_rate, self.channels, &clean));
        self.settings = clean;
        self.transition_position = 0;
    }

    /// One interleaved frame, in place. No allocations or locks.
    pub fn process(&mut self, frame: &mut [f32]) {
        assert!(frame.len() == self.channels, "Failed requirement.");
        let mix = if self.next.is_none() {
            0.0
        } else {
            (self.transition_position + 1) as f64 / self.transition_frames as f64
        };
        for (channel, sample) in frame.iter_mut().enumerate() {
            let input = if sample.is_finite() {
                *sample as f64
            } else {
                0.0
            };
            let old = self.bank.sample(input, channel);
            let output = match self.next.as_mut() {
                None => old,
                Some(pending) => old + mix * (pending.sample(input, channel) - old),
            };
            *sample = output as f32;
        }
        if self.next.is_some() {
            self.transition_position += 1;
            if self.transition_position >= self.transition_frames {
                if let Some(pending) = self.next.take() {
                    self.bank = pending;
                }
            }
        }
        // Leave 0.5 dB at the sample ceiling while processing tone (filter overshoots), BEFORE
        // the output level, so boosted EQ never exceeds the output level and flat bypass stays
        // bit-exact.
        let tone_bypass =
            self.bank.filters.is_empty() && self.bank.gain == 1.0 && self.next.is_none();
        let ceiling = if tone_bypass { 1.0 } else { 0.944_060_9 };
        self.limiter.process(frame, ceiling);
        if self.preamp_remaining > 0 {
            self.preamp_remaining -= 1;
            self.preamp = if self.preamp_remaining == 0 {
                self.preamp_target
            } else if self.preamp_rising {
                self.preamp * self.preamp_step
            } else {
                self.preamp + self.preamp_step
            };
        }
        let level = self.preamp;
        if level != 1.0 {
            for sample in frame.iter_mut() {
                *sample = (*sample as f64 * level) as f32;
            }
        }
    }
}

/// Millibels to the linear output level; exactly 1 at 0.
fn preamp_gain(millibels: i32) -> f64 {
    if millibels == 0 {
        1.0
    } else {
        10.0f64.powf(
            millibels.clamp(
                SoftwareEqualizerSettings::MIN_PREAMP_MILLIBELS,
                SoftwareEqualizerSettings::MAX_PREAMP_MILLIBELS,
            ) as f64
                / 2000.0,
        )
    }
}

#[derive(Clone, Debug)]
struct Bank {
    filters: Vec<Biquad>,
    gain: f64,
}

impl Bank {
    fn new(sample_rate: i32, channels: usize, value: &SoftwareEqualizerSettings) -> Bank {
        let design = EqualizerFilterDesign::new(sample_rate, value);
        Bank {
            filters: design
                .coefficients
                .iter()
                .map(|c| Biquad::new(*c, channels))
                .collect(),
            gain: design.gain,
        }
    }

    fn sample(&mut self, input: f64, channel: usize) -> f64 {
        let mut sample = input * self.gain;
        for filter in self.filters.iter_mut() {
            sample = filter.sample(sample, channel);
        }
        sample
    }
}

#[derive(Clone, Debug)]
struct Biquad {
    c: [f64; 5],
    z1: Vec<f64>,
    z2: Vec<f64>,
}

impl Biquad {
    fn new(c: [f64; 5], channels: usize) -> Biquad {
        Biquad {
            c,
            z1: vec![0.0; channels],
            z2: vec![0.0; channels],
        }
    }

    fn sample(&mut self, input: f64, channel: usize) -> f64 {
        let c = &self.c;
        let output = c[0] * input + self.z1[channel];
        self.z1[channel] = c[1] * input - c[3] * output + self.z2[channel];
        self.z2[channel] = c[2] * input - c[4] * output;
        output
    }
}

#[cfg(test)]
mod tests;
