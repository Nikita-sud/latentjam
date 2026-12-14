// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `NativeEqualizerTest.kt`: the `lj_dsp` core against the Kotlin reference.

use super::NativeEqualizer;
use crate::random::KotlinRandom;
use crate::software_equalizer::{SoftwareEqualizer, SoftwareEqualizerSettings as Settings};

#[test]
fn signalsmith_matches_the_previous_processor_across_rates_and_layouts() {
    let alternating = Settings {
        enabled: true,
        levels: (0..10)
            .map(|i| if i % 2 == 0 { 1500 } else { -1500 })
            .collect(),
        bass: 1000,
        ..Settings::default()
    };
    for rate in [8000, 44100, 48000, 96000, 192000] {
        for channels in [1usize, 2, 6] {
            for settings in [
                Settings::default(),
                Settings::default().with_preset(3),
                alternating.clone(),
            ] {
                let mut native = NativeEqualizer::new(rate, channels, &settings);
                let mut reference = SoftwareEqualizer::new(rate, channels, &settings);
                assert_eq!(reference.latency_frames(), native.latency_frames());
                let mut random = KotlinRandom::new(14);
                let mut frame = vec![0.0f32; channels];
                for _ in 0..8 {
                    let mut input: Vec<f32> = (0..512 * channels)
                        .map(|_| (random.next_float() - 0.5) * 0.6)
                        .collect();
                    let mut expected = input.clone();
                    for i in 0..512 {
                        frame.copy_from_slice(&expected[i * channels..(i + 1) * channels]);
                        reference.process(&mut frame);
                        expected[i * channels..(i + 1) * channels].copy_from_slice(&frame);
                    }
                    native.process(&mut input, 512);
                    let error = input
                        .iter()
                        .zip(&expected)
                        .map(|(a, b)| (a - b).abs())
                        .fold(0.0f32, f32::max);
                    assert!(
                        error < 0.00002,
                        "{rate} Hz, {channels} channels: max error={error}"
                    );
                }
                native.close();
            }
        }
    }
}

#[test]
fn live_settings_and_bypass_remain_smooth_and_match_the_reference() {
    let mut native = NativeEqualizer::new(48000, 2, &Settings::default());
    let mut reference = SoftwareEqualizer::new(48000, 2, &Settings::default());
    let mut frame = [0.0f32; 2];
    let mut random = KotlinRandom::new(91);
    let mut settings = Settings::default();
    for block in 0..40 {
        if block == 3 {
            settings = Settings {
                bass: 1000,
                ..settings.with_preset(1)
            };
        }
        if block == 6 {
            settings = settings.with_preset(3);
        }
        if block == 10 {
            settings.preamp = -600;
        }
        if block == 12 {
            settings.preamp = -650;
        }
        if block == 24 {
            settings.enabled = false;
        }
        if block == 30 {
            settings.preamp = 0;
        }
        native.update(&settings);
        reference.update(&settings);
        let mut input: Vec<f32> = (0..128 * 2)
            .map(|_| (random.next_float() - 0.5) * 0.3)
            .collect();
        let mut expected = input.clone();
        for i in 0..128 {
            frame[0] = expected[i * 2];
            frame[1] = expected[i * 2 + 1];
            reference.process(&mut frame);
            expected[i * 2] = frame[0];
            expected[i * 2 + 1] = frame[1];
        }
        native.process(&mut input, 128);
        assert!(
            input
                .iter()
                .zip(&expected)
                .all(|(a, b)| (a - b).abs() < 0.00002),
            "Block {block}"
        );
    }
    native.close();
}

#[test]
fn a_native_stream_can_be_closed_repeatedly_without_leaking_or_reusing_its_handle() {
    for _ in 0..20 {
        let mut native = NativeEqualizer::new(48000, 2, &Settings::default());
        native.close();
        native.close();
        assert!(native.is_closed());
    }
}

#[test]
#[should_panic(expected = "EQ stream is closed")]
fn a_closed_stream_refuses_to_render() {
    let mut native = NativeEqualizer::new(48000, 2, &Settings::default());
    native.close();
    native.process(&mut [0.0; 2], 1);
}
