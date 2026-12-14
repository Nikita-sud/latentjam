// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `EqualizerFrequencyResponseTest.kt`.

use std::f64::consts::PI;

use super::EqualizerFilterDesign;
use crate::equalizer::EqualizerState;
use crate::kt::float_equals;
use crate::software_equalizer::{SoftwareEqualizer, SoftwareEqualizerSettings as Settings};

fn curve(enabled: bool, levels: Vec<i32>, bass: i32) -> Settings {
    Settings {
        enabled,
        levels,
        bass,
        ..Settings::default()
    }
}

fn state(settings: &Settings) -> EqualizerState {
    settings.as_state(None, None, None)
}

#[test]
fn unknown_native_response_is_not_presented_as_an_exact_curve() {
    let state = EqualizerState {
        available: true,
        ..EqualizerState::default()
    };
    assert_eq!(None, state.frequency_response(48000));
}

#[test]
fn bypass_is_flat_even_when_the_saved_curve_and_bass_are_boosted() {
    let settings = curve(false, vec![1200; 10], 1000);
    let response = state(&settings).frequency_response(48000).unwrap();
    assert!(float_equals(0.0, response.headroom_db));
    assert!(response.points.iter().all(|p| p.gain_db == 0.0));
}

#[test]
fn response_includes_the_bass_shelf_and_static_headroom() {
    let settings = curve(true, vec![0; 10], 1000);
    let response = state(&settings).frequency_response(48000).unwrap();
    assert!(float_equals(2.0, response.headroom_db));
    assert!((6.9..=7.1).contains(&response.points.first().unwrap().gain_db));
    assert!((-2.01..=-1.99).contains(&response.points.last().unwrap().gain_db));
    let cut = state(&curve(true, vec![-600; 10], 0))
        .frequency_response(48000)
        .unwrap();
    assert!(float_equals(0.0, cut.headroom_db));
}

#[test]
fn sampling_is_logarithmic_and_stops_below_nyquist() {
    for rate in [8000, 16000, 44100, 48000, 192000] {
        let response = state(&curve(true, vec![1200; 10], 1000))
            .frequency_response(rate)
            .unwrap();
        assert_eq!(rate, response.sample_rate_hz);
        assert_eq!(121, response.points.len());
        assert!(response
            .points
            .iter()
            .all(|p| p.gain_db.is_finite() && p.frequency_hz < rate as f32 / 2.0));
        let ratios: Vec<f32> = response
            .points
            .windows(2)
            .map(|pair| pair[1].frequency_hz / pair[0].frequency_hz)
            .collect();
        assert!(ratios.iter().all(|r| (r - ratios[0]).abs() < 0.00001));
    }
}

#[test]
fn unsupported_bands_do_not_affect_the_curve_or_headroom() {
    let flat = curve(true, vec![0; 10], 0);
    let high = Settings {
        levels: (0..10).map(|i| if i >= 7 { 1200 } else { 0 }).collect(),
        ..flat.clone()
    };
    assert_eq!(
        state(&flat).frequency_response(8000),
        state(&high).frequency_response(8000)
    );
}

#[test]
fn analytic_response_matches_actual_processed_quiet_pcm_across_sample_rates() {
    let settings = curve(
        true,
        vec![700, 600, 450, 250, -150, 500, -350, 450, 600, 700],
        730,
    );
    for rate in [44100, 48000] {
        let design = EqualizerFilterDesign::new(rate, &settings);
        for frequency in [31.0, 62.0, 500.0, 1000.0, 8000.0, 16000.0] {
            let mut dsp = SoftwareEqualizer::new(rate, 1, &settings);
            let mut frame = [0.0f32];
            let mut real = 0.0f64;
            let mut imaginary = 0.0f64;
            let count = rate / 2;
            for index in 0..rate {
                frame[0] =
                    (0.001 * (2.0 * PI * frequency * index as f64 / rate as f64).sin()) as f32;
                dsp.process(&mut frame);
                if index >= rate - count {
                    let phase =
                        2.0 * PI * frequency * (index - dsp.latency_frames()) as f64 / rate as f64;
                    real += frame[0] as f64 * phase.cos();
                    imaginary += frame[0] as f64 * phase.sin();
                }
            }
            let amplitude = 2.0 * (real * real + imaginary * imaginary).sqrt() / count as f64;
            let measured = 20.0 * (amplitude / 0.001).log10();
            assert!(
                (measured - design.response_db(frequency)).abs() < 0.015,
                "{rate} Hz, {frequency} Hz: response={}, PCM={measured}",
                design.response_db(frequency)
            );
            assert!(float_equals(1.0, dsp.limiter_gain()));
        }
    }
}
