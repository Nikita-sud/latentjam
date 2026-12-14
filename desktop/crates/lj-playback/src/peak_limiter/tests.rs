// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `LookaheadPeakLimiterTest.kt`.

use std::f64::consts::PI;

use super::LookaheadPeakLimiter;
use crate::kt::float_equals;
use crate::random::KotlinRandom;

fn same(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| float_equals(*x, *y))
}

#[test]
fn quiet_signal_has_only_the_declared_delay_and_no_level_loss() {
    let mut limiter = LookaheadPeakLimiter::new(48000, 2);
    let mut random = KotlinRandom::new(7);
    let input: Vec<[f32; 2]> = (0..1000)
        .map(|_| {
            let a = random.next_float() - 0.5;
            let b = random.next_float() - 0.5;
            [a, b]
        })
        .collect();
    let latency = limiter.latency_frames() as i64;
    for index in 0..input.len() as i64 + latency {
        let mut frame = input.get(index as usize).copied().unwrap_or([0.0; 2]);
        limiter.process(&mut frame, 1.0);
        let source = index - latency;
        let expected = if source >= 0 {
            input[source as usize]
        } else {
            [0.0; 2]
        };
        assert!(same(&frame, &expected), "Frame {index}");
    }
}

#[test]
fn isolated_peak_is_anticipated_smoothly_and_stereo_ratio_is_preserved() {
    let mut limiter = LookaheadPeakLimiter::new(48000, 2);
    let spike = 1000i32;
    let mut last = 0.1f32;
    let latency = limiter.latency_frames();
    for index in 0..3000 {
        let input = if index == spike { 5.0f32 } else { 0.1 };
        let mut frame = [input, -input / 4.0];
        limiter.process(&mut frame, 1.0);
        assert!(frame.iter().all(|s| s.abs() <= 1.0));
        assert!((frame[1] - -frame[0] / 4.0).abs() <= 0.000001);
        let source = index - latency;
        if (spike - latency..spike).contains(&source) {
            assert!(
                (frame[0] - last).abs() < 0.001,
                "Gain must ramp before the transient"
            );
        }
        if source == spike {
            assert!(frame[0] > 0.99, "Peak must be limited without being erased");
        }
        last = frame[0];
    }
}

#[test]
fn strong_bass_does_not_acquire_cycle_by_cycle_gain_ripple() {
    let mut limiter = LookaheadPeakLimiter::new(48000, 1);
    let mut squared_error = 0.0f64;
    let mut count = 0;
    let latency = limiter.latency_frames();
    for index in 0..48000 {
        let mut frame = [(3.0 * (2.0 * PI * 40.0 * index as f64 / 48000.0).sin()) as f32];
        limiter.process(&mut frame, 1.0);
        if index > 12000 {
            let expected = (2.0 * PI * 40.0 * (index - latency) as f64 / 48000.0).sin();
            squared_error += (frame[0] as f64 - expected) * (frame[0] as f64 - expected);
            count += 1;
        }
    }
    assert!(
        squared_error / (count as f64) < 0.000001,
        "Holding peaks must avoid bass waveform distortion"
    );
}

#[test]
fn changing_ceilings_stay_attached_to_their_delayed_samples() {
    let mut limiter = LookaheadPeakLimiter::new(48000, 2);
    let latency = limiter.latency_frames();
    for index in 0..3000 {
        let ceiling = if (700..=1300).contains(&index) {
            0.8f32
        } else {
            1.0
        };
        let mut frame = [1.0f32, -1.0];
        limiter.process(&mut frame, ceiling);
        let source = index - latency;
        let expected_ceiling = if (700..=1300).contains(&source) {
            0.8f32
        } else {
            1.0
        };
        assert!(frame[0].abs() <= expected_ceiling + 0.000001);
        assert!((frame[1] - -frame[0]).abs() <= 0.000001);
    }
}

#[test]
fn full_gain_returns_after_an_overload_and_silence_stays_silent() {
    let mut limiter = LookaheadPeakLimiter::new(48000, 1);
    let mut frame = [8.0f32];
    limiter.process(&mut frame, 1.0);
    for _ in 0..96000 {
        frame[0] = 0.1;
        limiter.process(&mut frame, 1.0);
    }
    assert!(float_equals(0.1, frame[0]));
    for _ in 0..limiter.latency_frames() + 100 {
        frame[0] = 0.0;
        limiter.process(&mut frame, 1.0);
    }
    assert!(float_equals(0.0, frame[0]));
}
