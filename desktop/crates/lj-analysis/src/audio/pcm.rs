// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The phone's mono mixdown and resampling, to the bit:
//! `monoFromPcm16` / `monoFromFloat` / `resampleLinear` (AndroidAudioDecoder.kt:735-816) and
//! `monoFromPcmBytes` (AppPcmDecoder.kt).

/// The platform decoders' 16-bit output mixed to mono: per frame a float sum of `sample / 32768`
/// over the channels, then divided by the channel count (`AudioDownmixMode.AVERAGE`).
pub fn mono_from_pcm16(samples: &[i16], channels: usize) -> Vec<f32> {
    let frames = samples.len() / channels;
    let mut mono = Vec::with_capacity(frames);
    for frame in samples.chunks_exact(channels) {
        let mut sum = 0f32;
        for &s in frame {
            sum += f32::from(s) / 32768f32;
        }
        mono.push(sum / channels as f32);
    }
    mono
}

/// A float decoder's output mixed to mono: the float sum over the channels divided by their
/// count, clamped to [-1, 1]; a non-finite sample becomes 0.
pub fn mono_from_float(samples: &[f32], channels: usize) -> Vec<f32> {
    let frames = samples.len() / channels;
    let mut mono = Vec::with_capacity(frames);
    for frame in samples.chunks_exact(channels) {
        let mut sum = 0f32;
        for &s in frame {
            sum += s;
        }
        let sample = sum / channels as f32;
        mono.push(if sample.is_finite() {
            sample.clamp(-1.0, 1.0)
        } else {
            0.0
        });
    }
    mono
}

/// An app-owned decoder's little-endian PCM (16, 24 or 32 bits) mixed to mono: each sample divided
/// by 2^(bits−1) in float, summed over the channels, divided by their count. Only whole frames
/// of the first `length` bytes are read. `None` for a layout no decoder produces.
pub fn mono_from_pcm_bytes(
    pcm: &[u8],
    length: usize,
    channels: usize,
    bytes_per_sample: usize,
) -> Option<Vec<f32>> {
    if channels == 0 || !(2..=4).contains(&bytes_per_sample) {
        return None;
    }
    let frame_bytes = channels * bytes_per_sample;
    let frames = length.min(pcm.len()) / frame_bytes;
    let mut mono = Vec::with_capacity(frames);
    for f in 0..frames {
        let mut sum = 0f32;
        for c in 0..channels {
            let at = f * frame_bytes + c * bytes_per_sample;
            sum += match bytes_per_sample {
                2 => f32::from(i16::from_le_bytes([pcm[at], pcm[at + 1]])) / 32768f32,
                3 => {
                    let v = i32::from_le_bytes([0, pcm[at], pcm[at + 1], pcm[at + 2]]) >> 8;
                    v as f32 / 8_388_608f32
                }
                _ => {
                    let v = i32::from_le_bytes([pcm[at], pcm[at + 1], pcm[at + 2], pcm[at + 3]]);
                    v as f32 / 2_147_483_648f32
                }
            };
        }
        mono.push(sum / channels as f32);
    }
    Some(mono)
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn six_channels_are_a_plain_average_lfe_included() {
        // The phone's mono of a 5.1 decode: every channel weighs the same, in any order.
        let frame = [0.6f32, 0.0, 0.3, 0.3, 0.0, 0.0];
        assert_eq!(mono_from_float(&frame, 6), [0.2]);
        let pcm: Vec<i16> = [6000i16, 0, 3000, 3000, 0, 0].to_vec();
        let mono = mono_from_pcm16(&pcm, 6);
        assert!((mono[0] - 12000.0 / 32768.0 / 6.0).abs() < 1e-7);
    }

    fn le(value: i64, bytes: usize) -> Vec<u8> {
        (0..bytes).map(|i| (value >> (8 * i)) as u8).collect()
    }

    // AppPcmBytesTest
    #[test]
    fn sixteen_bit_stereo_averages_its_channels() {
        let pcm: Vec<u8> = [16384, -16384, 32767, 32767, -32768, -32768]
            .iter()
            .flat_map(|&v| le(v, 2))
            .collect();
        let mono = mono_from_pcm_bytes(&pcm, pcm.len(), 2, 2).unwrap();
        assert_eq!(3, mono.len());
        assert!((mono[0] - 0.0).abs() <= 1e-6);
        assert!((mono[1] - 32767.0 / 32768.0).abs() <= 1e-6);
        assert!((mono[2] + 1.0).abs() <= 1e-6);
    }

    #[test]
    fn twenty_four_and_thirty_two_bit_keep_their_sign_and_scale() {
        let p24: Vec<u8> = [0x400000, -0x400000, -0x800000]
            .iter()
            .flat_map(|&v| le(v, 3))
            .collect();
        assert_eq!(
            mono_from_pcm_bytes(&p24, p24.len(), 1, 3).unwrap(),
            [0.5, -0.5, -1.0]
        );
        let p32: Vec<u8> = [0x40000000, -0x40000000, i64::from(i32::MIN)]
            .iter()
            .flat_map(|&v| le(v, 4))
            .collect();
        assert_eq!(
            mono_from_pcm_bytes(&p32, p32.len(), 1, 4).unwrap(),
            [0.5, -0.5, -1.0]
        );
    }

    #[test]
    fn only_whole_frames_of_the_given_length_are_read() {
        let pcm: Vec<u8> = [100, 100, 200, 200, 300]
            .iter()
            .flat_map(|&v| le(v, 2))
            .collect();
        assert_eq!(1, mono_from_pcm_bytes(&pcm, 6, 2, 2).unwrap().len());
        assert_eq!(0, mono_from_pcm_bytes(&pcm, 0, 2, 2).unwrap().len());
    }

    // `thePowerPreservingDownmixKeepsAHardPannedSignalAudible`: the power-preserving downmix is the
    // loudness meter's, not the analysis's; not ported.

    #[test]
    fn a_layout_no_decoder_produces_is_refused() {
        assert!(mono_from_pcm_bytes(&[0; 4], 4, 0, 2).is_none());
        assert!(mono_from_pcm_bytes(&[0; 4], 4, 1, 1).is_none());
    }

    #[test]
    fn pcm16_and_float_paths_average_like_the_phone() {
        assert_eq!(
            mono_from_pcm16(&[16384, -16384, 32767, 32767], 2),
            [0.0, 32767.0 / 32768.0]
        );
        // A 5-channel frame divides by 5 in float after a float sum in channel order.
        let five = mono_from_pcm16(&[1, 2, 3, 4, 5], 5);
        let mut sum = 0f32;
        for v in 1..=5 {
            sum += v as f32 / 32768.0;
        }
        assert_eq!(five, [sum / 5.0]);
        assert_eq!(
            mono_from_float(&[1.5, 1.0, f32::NAN, 0.0, -3.0, -1.0], 2),
            [1.0, 0.0, -1.0]
        );
        // Leftover samples of a partial frame are dropped.
        assert_eq!(mono_from_float(&[0.5, 0.5, 0.25], 2), [0.5]);
    }

    #[test]
    fn sixteen_bit_floats_quantize_back_exactly() {
        for v in [-32768i16, -1, 0, 1, 12345, 32767] {
            assert_eq!(to_pcm16(f32::from(v) / 32768.0), v);
        }
        assert_eq!(to_pcm16(1.5), 32767);
        assert_eq!(to_pcm16(-1.5), -32768);
        assert_eq!(to_pcm16(f32::NAN), 0);
        for v in [-32768i16, -1, 0, 1, 12345, 32767] {
            assert_eq!(to_pcm16_truncating(f32::from(v) / 32768.0), v);
        }
        // A 24-bit sample: 0x123480 / 2^23 is 0x1234 + 0.5 steps of 16 bits.
        let x = 0x12_3480 as f32 / 8_388_608.0;
        assert_eq!(to_pcm16_truncating(x), 0x1234);
        assert_eq!(to_pcm16(x), 0x1235);
        assert_eq!(to_pcm16_truncating(-x), -0x1235);
        assert_eq!(to_pcm16_truncating(f32::NAN), 0);
    }

    #[test]
    fn resampling_interpolates_in_float_at_double_positions() {
        // Same rate: a copy, zero-padded.
        let (o, v) = resample_linear(&[1.0, 2.0], 32000, 32000, 4);
        assert_eq!((o, v), (vec![1.0, 2.0, 0.0, 0.0], 2));
        // 44.1 kHz to 32 kHz: output i reads source position i * 1.378125.
        let src: Vec<f32> = (0..10).map(|i| i as f32).collect();
        let (o, v) = resample_linear(&src, 44_100, 32_000, 10);
        let ratio = 44_100f64 / 32_000f64;
        let mut expected = vec![0f32; 10];
        let mut valid = 0;
        for (i, e) in expected.iter_mut().enumerate() {
            let p = i as f64 * ratio;
            let idx = p as usize;
            if idx >= 9 {
                break;
            }
            let f = (p - idx as f64) as f32;
            *e = src[idx] * (1.0 - f) + src[idx + 1] * f;
            valid = i + 1;
        }
        assert_eq!((o, v), (expected, valid));
        assert_eq!(valid, 7);
        // Too little source: nothing valid.
        assert_eq!(resample_linear(&[1.0], 48_000, 32_000, 3).1, 0);
        assert_eq!(resample_linear(&[], 48_000, 32_000, 3).1, 0);
    }
}
