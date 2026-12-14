// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `IntegratedLoudnessTest.kt`.

use std::f64::consts::PI;

use super::{IntegratedLoudness, LoudnessScanLimits, NativeLoudnessMeter};
use crate::kt::{float_equals, pow_f32};

struct Tone {
    channels: usize,
    chunk: usize,
    invert_right: bool,
    frequency: f64,
    amplitude: f64,
    phase: f64,
    rate: i32,
}

impl Tone {
    fn new(channels: usize) -> Tone {
        Tone {
            channels,
            chunk: 4096,
            invert_right: false,
            frequency: 1000.0,
            amplitude: 0.1,
            phase: 0.0,
            rate: 48000,
        }
    }

    fn measure(&self) -> IntegratedLoudness {
        let channels = self.channels;
        let mut meter = NativeLoudnessMeter::new(self.rate, channels);
        let total = self.rate as usize * 3;
        let mut position = 0usize;
        let mut samples = vec![0.0f32; self.chunk * channels];
        while position < total {
            let frames = self.chunk.min(total - position);
            for frame in 0..frames {
                let sample = (self.amplitude
                    * (2.0 * PI * self.frequency * (position + frame) as f64 / self.rate as f64
                        + self.phase)
                        .sin()) as f32;
                for c in 0..channels {
                    samples[frame * channels + c] = if c == 1 && self.invert_right {
                        -sample
                    } else {
                        sample
                    };
                }
            }
            assert!(meter.add(&samples, frames));
            position += frames;
        }
        let result = meter.finish().expect("a measurement");
        assert_eq!(None, meter.finish());
        meter.close();
        result
    }
}

fn near(expected: f32, actual: f32, tolerance: f32) -> bool {
    (actual - expected).abs() <= tolerance
}

#[test]
fn calibrated_sine_and_channel_power_agree_on_both_platforms() {
    let mono = Tone::new(1).measure();
    let stereo = Tone::new(2).measure();
    let inverted = Tone {
        invert_right: true,
        ..Tone::new(2)
    }
    .measure();
    // A one-channel file plays from both speakers at the file's level: as loud as the same tone
    // in two channels.
    assert!(near(-20.0, mono.lufs, 0.15));
    assert!(near(-20.0, stereo.lufs, 0.15));
    assert!(near(stereo.lufs, mono.lufs, 0.1));
    assert!(near(stereo.true_peak_dbtp, mono.true_peak_dbtp, 0.01));
    assert!(near(stereo.lufs, inverted.lufs, 0.001));
    assert!(near(-20.0, stereo.true_peak_dbtp, 0.15));
}

#[test]
fn common_input_rates_keep_calibrated_loudness_without_resampling() {
    for rate in [8000, 11025, 22050, 44100, 48000, 96000, 192000] {
        let result = Tone {
            rate,
            ..Tone::new(2)
        }
        .measure();
        assert!(near(-20.0, result.lufs, 0.15), "{rate} Hz");
        assert!(near(-20.0, result.true_peak_dbtp, 0.15), "{rate} Hz");
    }
}

#[test]
fn block_boundaries_do_not_change_the_measurement() {
    let whole = Tone::new(2).measure();
    let odd = Tone {
        chunk: 137,
        ..Tone::new(2)
    }
    .measure();
    assert!(near(whole.lufs, odd.lufs, 0.001));
    assert!(near(whole.true_peak_dbtp, odd.true_peak_dbtp, 0.001));
}

#[test]
fn absolute_gate_does_not_count_digital_silence_as_quiet_music() {
    let mut meter = NativeLoudnessMeter::new(48000, 2);
    for _ in 0..20 {
        assert!(meter.add(&[0.0; 8192], 4096));
    }
    assert_eq!(None, meter.finish());
    meter.close();
}

#[test]
fn true_peak_sees_peaks_between_samples() {
    let measurement = Tone {
        frequency: 12000.0,
        amplitude: 0.9,
        phase: PI / 4.0,
        ..Tone::new(1)
    }
    .measure();
    let sample_peak_db = 20.0 * (0.9 / 2f64.sqrt()).log10();
    assert!(measurement.true_peak_dbtp as f64 > sample_peak_db + 2.5);
    assert!(near(
        (20.0 * 0.9f64.log10()) as f32,
        measurement.true_peak_dbtp,
        0.25
    ));
}

#[test]
fn invalid_pcm_short_files_and_unsupported_layouts_cannot_produce_cache_entries() {
    for (rate, channels) in [(0, 2), (48000, 6), (8000, 1)] {
        let mut meter = NativeLoudnessMeter::new(rate, channels);
        assert_eq!(None, meter.finish());
        meter.close();
        meter.close();
    }
    let mut meter = NativeLoudnessMeter::new(48000, 2);
    assert!(!meter.add(&[f32::NAN, 0.0], 1));
    assert_eq!(None, meter.finish());
    meter.close();
}

#[test]
fn gain_never_boosts_and_respects_source_true_peak_headroom() {
    assert!(float_equals(
        1.0,
        IntegratedLoudness::new(-23.0, -6.0).normalization_volume()
    ));
    assert!(near(
        pow_f32(10.0, -6.0 / 20.0),
        IntegratedLoudness::new(-8.0, -2.0).normalization_volume(),
        0.00001
    ));
    assert!(near(
        pow_f32(10.0, -3.0 / 20.0),
        IntegratedLoudness::new(-23.0, 2.0).normalization_volume(),
        0.00001
    ));
    assert!(float_equals(
        1.0,
        IntegratedLoudness::new(f32::NAN, -2.0).normalization_volume()
    ));
}

#[test]
fn complete_scan_guard_rejects_truncation_and_long_or_empty_inputs() {
    assert!(LoudnessScanLimits::complete(
        48000 * 180,
        48000,
        Some(180000),
        false
    ));
    assert!(LoudnessScanLimits::complete(
        48000 * 180,
        48000,
        None,
        false
    ));
    assert!(!LoudnessScanLimits::complete(
        48000 * 10,
        48000,
        Some(180000),
        false
    ));
    assert!(!LoudnessScanLimits::complete(100, 48000, None, false));
    assert!(!LoudnessScanLimits::complete(i64::MAX, 48000, None, false));
    assert!(!LoudnessScanLimits::complete(
        48000 * 3600 * 7,
        48000,
        None,
        false
    ));
}

#[test]
fn a_file_that_runs_out_before_its_estimated_length_is_measured_as_it_plays() {
    // A CBR MP3 without a seek table: 299.5 s estimated from the size, 276.9 s of real audio.
    assert!(!LoudnessScanLimits::complete(
        44100 * 276_900 / 1000,
        44100,
        Some(299_500),
        false
    ));
    assert!(LoudnessScanLimits::complete(
        44100 * 276_900 / 1000,
        44100,
        Some(299_500),
        true
    ));
    // Not a scan that stopped at a tenth, nor one longer than the estimate.
    assert!(!LoudnessScanLimits::complete(
        48000 * 10,
        48000,
        Some(180_000),
        true
    ));
    assert!(!LoudnessScanLimits::complete(
        48000 * 200,
        48000,
        Some(180_000),
        true
    ));
}
