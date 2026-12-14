// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `PcmResamplerTest.kt`.

use std::f64::consts::PI;

use super::PcmResampler;

fn tone(rate: i32, hz: f64, frames: usize, amplitude: f64, channels: usize) -> Vec<i16> {
    (0..frames * channels)
        .map(|i| {
            let frame = (i / channels) as f64;
            let sign = if i % channels == 1 { -1.0 } else { 1.0 };
            (amplitude * 32767.0 * (2.0 * PI * hz * frame / rate as f64).sin() * sign) as i32 as i16
        })
        .collect()
}

fn tone2(rate: i32, hz: f64, frames: usize) -> Vec<i16> {
    tone(rate, hz, frames, 0.5, 2)
}

/// Feeds `input` in chunks of `chunk` frames, pulling as it goes, then ends; all output.
fn resample(input: &[i16], from: i32, to: i32, chunk: usize) -> Vec<i16> {
    let channels = 2;
    let mut resampler = PcmResampler::new(from, to, channels);
    let mut out = Vec::new();
    let mut buffer = vec![0i16; 8192 * channels];
    let drain = |resampler: &mut PcmResampler, out: &mut Vec<i16>, buffer: &mut [i16]| loop {
        let got = resampler.pull(buffer, 8192);
        if got == 0 {
            return;
        }
        out.extend_from_slice(&buffer[..got * channels]);
    };
    let mut frame = 0;
    let frames = input.len() / channels;
    while frame < frames {
        let count = chunk.min(frames - frame);
        resampler.push(input, frame * channels, count);
        drain(&mut resampler, &mut out, &mut buffer);
        frame += count;
    }
    resampler.end();
    drain(&mut resampler, &mut out, &mut buffer);
    out
}

fn error_db(actual: &[i16], expected: &[i16], skip: usize) -> f64 {
    let mut error = 0.0;
    let mut signal = 0.0;
    for i in skip..actual.len().min(expected.len()) - skip {
        let e = expected[i] as f64;
        error += (actual[i] as f64 - e) * (actual[i] as f64 - e);
        signal += e * e;
    }
    10.0 * (error / signal).log10()
}

#[test]
fn the_output_does_not_depend_on_how_the_input_is_cut() {
    let input = tone2(44_100, 997.0, 20_000);
    let whole = resample(&input, 44_100, 48_000, 20_000);
    assert_eq!(whole, resample(&input, 44_100, 48_000, 1_152));
    assert_eq!(whole, resample(&input, 44_100, 48_000, 37));
}

#[test]
fn the_output_lasts_as_long_as_the_input() {
    assert_eq!(
        2 * 21_769,
        resample(&tone2(44_100, 440.0, 20_000), 44_100, 48_000, 4096).len()
    );
    assert_eq!(
        2 * 10_000,
        resample(&tone2(96_000, 440.0, 20_000), 96_000, 48_000, 4096).len()
    );
}

#[test]
fn a_tone_arrives_clean_at_the_new_rate() {
    let up = resample(&tone2(44_100, 1_000.0, 44_100), 44_100, 48_000, 1_024);
    assert!(
        error_db(&up, &tone2(48_000, 1_000.0, 48_000), 400) < -70.0,
        "44.1 -> 48 kHz"
    );
    let down = resample(&tone2(48_000, 15_000.0, 48_000), 48_000, 44_100, 960);
    assert!(
        error_db(&down, &tone2(44_100, 15_000.0, 44_100), 400) < -60.0,
        "48 -> 44.1 kHz"
    );
}

#[test]
fn a_tone_above_the_new_nyquist_is_removed_not_folded_back() {
    let down = resample(&tone2(96_000, 30_000.0, 48_000), 96_000, 48_000, 2_048);
    let middle = &down[800..down.len() - 800];
    let rms = (middle.iter().map(|s| *s as f64 * *s as f64).sum::<f64>()
        / (down.len() - 1_600) as f64)
        .sqrt();
    assert!(
        20.0 * (rms / (0.5 * 32767.0 / 2f64.sqrt())).log10() < -70.0,
        "aliased rms {rms}"
    );
}

#[test]
fn a_constant_stays_exactly_constant() {
    let input = vec![12_345i16; 2 * 10_000];
    let out = resample(&input, 44_100, 48_000, 512);
    assert!(out[200..out.len() - 200]
        .iter()
        .all(|s| (*s as i32 - 12_345).abs() <= 1));
}
