// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `SoftwareEqualizerTest.kt`.

use std::f64::consts::PI;

use super::{SoftwareEqualizer, SoftwareEqualizerSettings as Settings};
use crate::kt::{float_equals, max_f64};
use crate::random::KotlinRandom;

fn curve(enabled: bool, levels: Vec<i32>, bass: i32) -> Settings {
    Settings {
        enabled,
        levels,
        bass,
        ..Settings::default()
    }
}

fn enabled() -> Settings {
    Settings {
        enabled: true,
        ..Settings::default()
    }
}

fn band_levels(level: impl Fn(usize) -> i32) -> Vec<i32> {
    (0..10).map(level).collect()
}

fn amplitude_at(settings: &Settings, frequency: f64, sample_rate: i32) -> f64 {
    let mut processor = SoftwareEqualizer::new(sample_rate, 2, settings);
    let mut frame = [0.0f32; 2];
    let mut energy = 0.0f64;
    for index in 0..sample_rate / 2 {
        frame[0] = (0.1 * (2.0 * PI * frequency * index as f64 / sample_rate as f64).sin()) as f32;
        frame[1] = 0.0;
        processor.process(&mut frame);
        assert!(
            float_equals(0.0, frame[1]),
            "Channels must not leak into one another"
        );
        if index >= sample_rate / 4 {
            energy += (frame[0] * frame[0]) as f64;
        }
    }
    (energy / (sample_rate / 4) as f64).sqrt()
}

fn amplitude(settings: &Settings, frequency: f64) -> f64 {
    amplitude_at(settings, frequency, 48000)
}

#[test]
fn disabled_and_flat_curves_leave_samples_unchanged() {
    for on in [false, true] {
        let mut dsp = SoftwareEqualizer::new(
            48000,
            2,
            &Settings {
                enabled: on,
                ..Settings::default()
            },
        );
        let mut random = KotlinRandom::new(42);
        let input: Vec<[f32; 2]> = (0..2000)
            .map(|_| {
                let a = random.next_float() * 2.0 - 1.0;
                let b = random.next_float() * 2.0 - 1.0;
                [a, b]
            })
            .collect();
        let latency = dsp.latency_frames() as usize;
        for index in 0..input.len() + latency {
            let mut frame = input.get(index).copied().unwrap_or([0.0; 2]);
            dsp.process(&mut frame);
            if index >= latency {
                let expected = input[index - latency];
                assert!(float_equals(expected[0], frame[0]) && float_equals(expected[1], frame[1]));
            }
        }
    }
}

#[test]
fn a_single_band_changes_relative_tone_by_the_requested_decibels() {
    for gain in [-1500, -1200, -600, 600, 1200, 1500] {
        let curve = curve(true, band_levels(|i| if i == 5 { gain } else { 0 }), 0);
        let ratio = 20.0 * (amplitude(&curve, 1000.0) / amplitude(&curve, 100.0)).log10();
        assert!(
            (ratio - gain as f64 / 100.0).abs() < 0.35,
            "gain={gain}, measured={ratio} dB"
        );
    }
}

#[test]
fn bass_boost_is_an_audible_low_shelf() {
    let settings = Settings {
        bass: 1000,
        ..enabled()
    };
    let difference = 20.0 * (amplitude(&settings, 30.0) / amplitude(&settings, 2000.0)).log10();
    assert!(
        (8.0..=9.3).contains(&difference),
        "Measured shelf={difference} dB"
    );
}

#[test]
fn every_non_flat_preset_changes_its_intended_frequency_range() {
    let bass = Settings::default().with_preset(1);
    assert!(amplitude(&bass, 62.0) > amplitude(&bass, 2000.0) * 1.7);
    let treble = Settings::default().with_preset(2);
    assert!(amplitude(&treble, 8000.0) > amplitude(&treble, 125.0) * 1.7);
    let vocal = Settings::default().with_preset(3);
    assert!(amplitude(&vocal, 1000.0) > amplitude(&vocal, 62.0) * 1.7);
    let electronic = Settings::default().with_preset(4);
    assert!(amplitude(&electronic, 62.0) > amplitude(&electronic, 500.0) * 1.4);
}

#[test]
fn maximum_bass_raises_bass_without_collapsing_the_unboosted_midrange() {
    let flat = enabled();
    let boost = Settings {
        bass: 1000,
        ..flat.clone()
    };
    let stacked = Settings {
        bass: 1000,
        ..flat.with_preset(1)
    };
    for settings in [boost, stacked] {
        let mid_db = 20.0 * (amplitude(&settings, 1000.0) / amplitude(&flat, 1000.0)).log10();
        let bass_db = 20.0 * (amplitude(&settings, 40.0) / amplitude(&flat, 40.0)).log10();
        assert!(
            mid_db > -2.1,
            "The headroom policy must not turn quiet midrange down by 9-17 dB: {mid_db}"
        );
        assert!(
            bass_db > 6.5,
            "Bass must increase in absolute level on an unclipped signal: {bass_db}"
        );
    }
}

#[test]
fn a_band_above_the_input_nyquist_does_not_turn_down_the_audio() {
    let flat = enabled();
    let unavailable_band = Settings {
        levels: band_levels(|i| if i == 9 { 1200 } else { 0 }),
        ..flat.clone()
    };
    assert_eq!(
        amplitude_at(&flat, 1000.0, 8000),
        amplitude_at(&unavailable_band, 1000.0, 8000)
    );
}

#[test]
fn selecting_a_preset_enables_it_and_clears_the_previous_bass_boost() {
    let preset = Settings {
        bass: 1000,
        preamp: -1800,
        ..Settings::default()
    }
    .with_preset(3);
    assert!(preset.enabled);
    assert_eq!(0, preset.bass);
    assert_eq!(Some(3), preset.preset);
    assert_eq!(-1800, preset.preamp);
    assert_eq!(preset, preset.with_preset(-1));
}

#[test]
fn preamp_attenuates_even_when_equalizer_is_off_and_never_boosts() {
    let unity = Settings::default();
    let attenuated = Settings {
        levels: vec![1500; 10],
        preamp: -1800,
        ..Settings::default()
    };
    let delta_db = 20.0 * (amplitude(&attenuated, 1000.0) / amplitude(&unity, 1000.0)).log10();
    assert!(
        (delta_db - (-18.0)).abs() < 0.05,
        "Expected -18 dB with EQ off, measured={delta_db} dB"
    );

    let boost = Settings {
        preamp: 600,
        ..Settings::default()
    };
    assert_eq!(0, boost.sanitized().preamp);
    let mut requested_boost = SoftwareEqualizer::new(48000, 2, &boost);
    let mut bypass = SoftwareEqualizer::new(48000, 2, &Settings::default());
    for _ in 0..4800 {
        let mut a = [0.9f32, -0.225];
        let mut b = [0.9f32, -0.225];
        requested_boost.process(&mut a);
        bypass.process(&mut b);
        assert!(
            float_equals(a[0], b[0]) && float_equals(a[1], b[1]),
            "a boost request is unity"
        );
    }
}

#[test]
fn a_level_change_keeps_the_tone_filters_running() {
    let tone = curve(true, band_levels(|i| if i < 2 { 1500 } else { 0 }), 1000);
    let at = |preamp: i32| Settings {
        preamp,
        ..tone.clone()
    };
    let mut moved = SoftwareEqualizer::new(48000, 1, &at(-600));
    let mut held = SoftwareEqualizer::new(48000, 1, &at(-600));
    let mut a = [0.0f32];
    let mut b = [0.0f32];
    let mut peak = 0.0f64;
    let mut deviation = 0.0f64;
    for index in 0..48000 {
        if index == 24000 {
            moved.update(&at(-650));
        }
        let input = (0.01 * (2.0 * PI * 40.0 * index as f64 / 48000.0).sin()) as f32;
        a[0] = input;
        b[0] = input;
        moved.process(&mut a);
        held.process(&mut b);
        peak = max_f64(peak, b[0].abs() as f64);
        deviation = max_f64(deviation, (a[0] - b[0]).abs() as f64);
    }
    let step = 1.0 - 10.0f64.powf(-0.5 / 20.0);
    assert!(
        deviation <= step * peak * 1.02,
        "deviation={deviation}, step={}",
        step * peak
    );
}

#[test]
fn boosted_equalizer_never_exceeds_the_attenuated_output_ceiling() {
    let maxed = Settings {
        enabled: true,
        levels: vec![1500; 10],
        bass: 1000,
        preamp: -2400,
        ..Settings::default()
    };
    let mut dsp = SoftwareEqualizer::new(48000, 2, &maxed);
    let max_allowed = (0.944062 * 10.0f64.powf(-24.0 / 20.0)) as f32;
    for i in 0..24000 {
        let s = (0.95 * (2.0 * PI * 50.0 * i as f64 / 48000.0).sin()) as f32;
        let mut frame = [s, -s];
        dsp.process(&mut frame);
        assert!(
            frame
                .iter()
                .all(|x| x.is_finite() && x.abs() <= max_allowed),
            "Peak {} exceeded {max_allowed}",
            frame.iter().fold(0.0f32, |m, x| m.max(x.abs()))
        );
    }
}

#[test]
fn live_edits_and_bypass_take_effect_without_recreating_the_processor() {
    let settings = curve(true, band_levels(|i| if i == 5 { -1200 } else { 0 }), 0);
    let mut dsp = SoftwareEqualizer::new(48000, 1, &Settings::default());
    let mut frame = [0.0f32];
    dsp.update(&settings);
    let mut last = 0.0f32;
    for i in 0..4800 {
        frame[0] = (0.1 * (2.0 * PI * 1000.0 * i as f64 / 48000.0).sin()) as f32;
        dsp.process(&mut frame);
        assert!(
            (frame[0] - last).abs() < 0.03,
            "An edit must not produce a discontinuity"
        );
        last = frame[0];
    }
    dsp.update(&Settings::default());
    for _ in 0..1600 {
        frame[0] = 0.1;
        dsp.process(&mut frame);
    }
    assert!(float_equals(0.1, frame[0]));
}

#[test]
fn extreme_curves_stay_finite_and_bounded_across_sample_rates_and_channel_layouts() {
    for rate in [8000, 16000, 44100, 48000, 96000, 192000] {
        for channels in [1usize, 2, 6] {
            let mut dsp =
                SoftwareEqualizer::new(rate, channels, &curve(true, vec![1200; 10], 1000));
            let mut frame = vec![0.0f32; channels];
            let mut random = KotlinRandom::new(3);
            for index in 0..4000 {
                if index == 2000 {
                    dsp.update(&curve(true, vec![-1200; 10], 0));
                }
                for sample in frame.iter_mut() {
                    *sample = if index < 40 {
                        1.0
                    } else {
                        random.next_float() * 2.0 - 1.0
                    };
                }
                dsp.process(&mut frame);
                assert!(frame.iter().all(|x| x.is_finite() && x.abs() <= 1.0));
            }
        }
    }
}
