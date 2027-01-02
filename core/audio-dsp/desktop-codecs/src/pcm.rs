// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Android subset modified by LatentJam. See desktop-codecs/README.md.

/// A float sample as a 16-bit decoder would have written it: scaled by 32768, rounded to the
/// nearest integer (ties away from zero), clamped; NaN is 0. The desktop's decoders give floats
/// where Android's platform codecs give 16-bit PCM: this is the stand-in (exact for 16-bit
/// sources, whose floats are `int / 32768`).
pub fn to_pcm16(x: f32) -> i16 {
    if x.is_nan() {
        return 0;
    }
    (x * 32768f32).round().clamp(-32768.0, 32767.0) as i16
}

/// A float sample cut to 16 bits by truncation toward minus infinity (an integer sample shifted
/// right): what Android's platform codecs do with 24- and 32-bit integer PCM. NaN is 0.
pub fn to_pcm16_truncating(x: f32) -> i16 {
    if x.is_nan() {
        return 0;
    }
    (x * 32768f32).floor().clamp(-32768.0, 32767.0) as i16
}

/// `resampleLinear`: `target_samples` outputs, zero past the source's end, and how many of them
/// the source covered. Positions in double (`i * ratio`), the blend in float.
pub fn resample_linear(
    source: &[f32],
    source_rate: u32,
    target_rate: u32,
    target_samples: usize,
) -> (Vec<f32>, usize) {
    let mut output = vec![0f32; target_samples];
    if source_rate == target_rate {
        let valid = source.len().min(target_samples);
        output[..valid].copy_from_slice(&source[..valid]);
        return (output, valid);
    }
    let ratio = f64::from(source_rate) / f64::from(target_rate);
    let mut valid = 0;
    for (i, out) in output.iter_mut().enumerate() {
        let position = i as f64 * ratio;
        // Kotlin's Double.toInt(): toward zero (positions are never negative here).
        let index = position as i64;
        if index >= source.len() as i64 - 1 {
            break;
        }
        let index = index as usize;
        let fraction = (position - index as f64) as f32;
        *out = source[index] * (1f32 - fraction) + source[index + 1] * fraction;
        valid = i + 1;
    }
    (output, valid)
}
