// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `NativeEqualizer.kt` and its Android actual (`NativeEqualizer.android.kt`): one
//! stream of the app's equalizer core, here [`lj_dsp::Equalizer`] instead of the C++ through JNI.
//!
//! The Kotlin "handle" becomes an `Option<Equalizer>`: an invalid stream (rate or channels the
//! core refuses) and a closed one are `None`, and every call that needs the core then panics with
//! the Kotlin message "EQ stream is closed". The `ByteBuffer` PCM16 calls take slices.

use lj_dsp::equalizer::BANDS;
use lj_dsp::{EqSettings, Equalizer};

use crate::kt::round_f64_to_i64;
use crate::software_equalizer::SoftwareEqualizerSettings;

/// One native stream, owned by the audio adapter. Float buffers include its fixed delay.
pub struct NativeEqualizer {
    core: Option<Equalizer>,
    channels: usize,
    settings: SoftwareEqualizerSettings,
    rendered_any: bool,
}

fn eq_settings(value: &SoftwareEqualizerSettings) -> EqSettings {
    let mut levels = [0i32; BANDS];
    for (slot, level) in levels.iter_mut().zip(value.levels.iter()) {
        *slot = *level;
    }
    EqSettings {
        enabled: value.enabled,
        levels,
        bass: value.bass,
        preamp: value.preamp,
    }
}

impl NativeEqualizer {
    /// A stream at `sample_rate` with `channels` channels, starting at `initial`.
    pub fn new(sample_rate: i32, channels: usize, initial: &SoftwareEqualizerSettings) -> Self {
        let rate = u32::try_from(sample_rate).unwrap_or(0);
        let mut core = Equalizer::new(rate, channels);
        let settings = initial.sanitized();
        if let Some(eq) = core.as_mut() {
            eq.set_settings(&eq_settings(&settings));
            eq.reset();
        }
        NativeEqualizer {
            core,
            channels,
            settings,
            rendered_any: false,
        }
    }

    /// A core for a new stream that starts at `start_level` (the linear level the core it
    /// replaces had reached), so a rise under way carries on over its second instead of jumping
    /// to `initial`'s level. Lower levels hold at once.
    pub fn with_start_level(
        sample_rate: i32,
        channels: usize,
        initial: &SoftwareEqualizerSettings,
        start_level: f64,
    ) -> Self {
        let mut native = NativeEqualizer::new(sample_rate, channels, initial);
        let core = native.core_mut();
        core.start_level(start_level);
        core.reset();
        native
    }

    fn core(&self) -> &Equalizer {
        self.core.as_ref().expect("EQ stream is closed")
    }

    fn core_mut(&mut self) -> &mut Equalizer {
        self.core.as_mut().expect("EQ stream is closed")
    }

    /// The linear output level in force now, mid-ramp included.
    pub fn level(&self) -> f64 {
        self.core().current_level()
    }

    /// The linear output level while a rise is under way; `None` when steady or falling.
    pub fn rising_level(&self) -> Option<f64> {
        Some(self.core().rising_level()).filter(|level| *level > 0.0)
    }

    /// The loudest linear output level any frame rendered since the last call was given, the
    /// frames of a drain included; 0 when none was rendered. A plain number, asked every block.
    pub fn take_peak_level(&mut self) -> f64 {
        self.core_mut().take_peak_level()
    }

    /// The loudest linear output level any of the next `frames` frames can carry with the
    /// settings given so far.
    pub fn level_ahead(&self, frames: i32) -> f64 {
        self.core().level_ahead(frames)
    }

    /// The fixed delay in frames.
    pub fn latency_frames(&self) -> i32 {
        self.core().latency_frames() as i32
    }

    /// Publishes settings; equal ones (as given, before sanitizing) are ignored. A lower level
    /// before anything was rendered settles at once.
    pub fn update(&mut self, settings: &SoftwareEqualizerSettings) {
        if *settings == self.settings {
            return;
        }
        let value = settings.sanitized();
        let lowered = value.preamp < self.settings.preamp;
        self.core().set_settings(&eq_settings(&value));
        self.settings = value;
        if lowered {
            self.settle_downward_if_silent();
        }
    }

    /// Settles a downward pre-amp immediately at the next rendered block (delayed frames
    /// included).
    pub fn settle_preamp(&self) {
        self.core().settle_preamp();
    }

    /// Seeds `start_level` as the floor for a raise made while stopped, before this core has
    /// rendered anything. A core that has rendered holds a level the listener heard: a raise
    /// rises from there and a quieter target falls in its 20 ms, so it takes a plain update.
    pub fn seed_pending_raise(&mut self, start_level: f64, target: &SoftwareEqualizerSettings) {
        let value = target.sanitized();
        let target_gain = if value.preamp == 0 {
            1.0
        } else {
            10.0f64.powf(value.preamp as f64 / 2000.0)
        };
        if !self.rendered_any
            && start_level > 0.0
            && start_level < self.level()
            && target_gain > start_level * 1.0000001
        {
            let start_millibels =
                (round_f64_to_i64(2000.0 * start_level.log10()) as i32).clamp(-3000, 0);
            let core = self.core();
            core.set_settings(&EqSettings {
                preamp: start_millibels,
                ..eq_settings(&value)
            });
            core.settle_preamp();
            core.set_settings(&eq_settings(&value));
            self.settings = value;
        } else {
            self.update(&value);
        }
    }

    fn settle_downward_if_silent(&self) {
        if !self.rendered_any {
            self.core().settle_preamp();
        }
    }

    /// `frames` interleaved float frames of `interleaved`, in place, with the fixed delay.
    /// Panics when the buffer holds fewer than `frames` frames.
    pub fn process(&mut self, interleaved: &mut [f32], frames: usize) {
        self.rendered_any = true;
        let samples = frames * self.channels;
        assert!(interleaved.len() >= samples, "Failed requirement.");
        self.core_mut().process_f32(&mut interleaved[..samples]);
    }

    /// PCM16 in, PCM16 out (`processPcm16`): `input` holds whole frames, `output` at least as
    /// many samples. Trims the priming delay; returns the frames written.
    pub fn process_pcm16(&mut self, input: &[i16], output: &mut [i16]) -> usize {
        assert!(
            input.len().is_multiple_of(self.channels),
            "Failed requirement."
        );
        assert!(
            output.len() >= input.len(),
            "Output buffer has {} samples, needs {}",
            output.len(),
            input.len()
        );
        self.rendered_any = true;
        self.core_mut().render_s16(input, output)
    }

    /// PCM16 in, float out (`processPcm16ToFloat`). Same contract as
    /// [`process_pcm16`](Self::process_pcm16).
    pub fn process_pcm16_to_float(&mut self, input: &[i16], output: &mut [f32]) -> usize {
        assert!(
            input.len().is_multiple_of(self.channels),
            "Failed requirement."
        );
        assert!(
            output.len() >= input.len(),
            "Output buffer has {} samples, needs {}",
            output.len(),
            input.len()
        );
        self.rendered_any = true;
        self.core_mut().render_s16_to_f32(input, output)
    }

    /// Input frames still inside the delay line.
    pub fn pending_frames(&self) -> usize {
        self.core().pending_frames()
    }

    /// Pushes the pending frames out as PCM16; returns the frames written.
    pub fn drain_pcm16(&mut self, output: &mut [i16]) -> usize {
        self.core_mut().drain_s16(output)
    }

    /// Pushes the pending frames out as float; returns the frames written.
    pub fn drain_float(&mut self, output: &mut [f32]) -> usize {
        self.core_mut().drain_f32(output)
    }

    /// The next 5 ms of input rise from silence: a stream resumed mid-waveform must not click.
    pub fn fade_in(&mut self) {
        self.core_mut().fade_in();
    }

    /// The lowest limiter gain since the last call.
    pub fn take_meter_gain(&self) -> f32 {
        self.core().take_meter_gain()
    }

    /// Releases the core; calling it again does nothing.
    pub fn close(&mut self) {
        self.core = None;
    }

    /// Whether [`close`](Self::close) has run (or the core refused the stream).
    pub fn is_closed(&self) -> bool {
        self.core.is_none()
    }
}

/// The tone curve of `settings` at `frequencies`, from the core's own filters.
#[derive(Clone, Debug, PartialEq)]
pub struct NativeEqualizerResponse {
    pub headroom_db: f32,
    pub gains_db: Vec<f32>,
}

/// The core's frequency response (`nativeEqualizerResponse`): gains in dB per frequency and the
/// static headroom in dB.
pub fn native_equalizer_response(
    sample_rate: i32,
    settings: &SoftwareEqualizerSettings,
    frequencies: &[f32],
) -> NativeEqualizerResponse {
    let value = eq_settings(settings);
    let mut gains = vec![0.0f32; frequencies.len()];
    let headroom = lj_dsp::frequency_response(
        sample_rate,
        value.enabled,
        &value.levels,
        value.bass,
        frequencies,
        &mut gains,
    );
    NativeEqualizerResponse {
        headroom_db: headroom,
        gains_db: gains,
    }
}

#[cfg(test)]
mod tests;
