// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::testutil::TempDir;

/// A 16-bit PCM WAV file of `frames` frames.
pub(crate) fn write_wav(
    path: &Path,
    rate: u32,
    channels: u16,
    frames: usize,
    sample: impl Fn(usize, usize) -> i16,
) {
    let data_len = frames * usize::from(channels) * 2;
    let mut b = Vec::with_capacity(44 + data_len);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data_len as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&channels.to_le_bytes());
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
    b.extend_from_slice(&(channels * 2).to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(data_len as u32).to_le_bytes());
    for f in 0..frames {
        for c in 0..usize::from(channels) {
            b.extend_from_slice(&sample(f, c).to_le_bytes());
        }
    }
    std::fs::write(path, b).unwrap();
}

/// A deterministic test signal: two tones and a little noise, never silent.
pub(crate) fn tone(rate: u32) -> impl Fn(usize, usize) -> i16 {
    move |f, c| {
        let t = f as f64 / f64::from(rate);
        let mut x = 0.3 * (2.0 * std::f64::consts::PI * 220.0 * t).sin()
            + 0.2 * (2.0 * std::f64::consts::PI * (330.0 + 110.0 * c as f64) * t).sin();
        // xorshift noise from the frame index
        let mut z = (f as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03;
        z ^= z >> 29;
        x += ((z & 0xFFFF) as f64 / 65535.0 - 0.5) * 0.02;
        (x * 32767.0) as i16
    }
}

#[test]
fn windows_sit_at_a_fifth_a_half_and_four_fifths_of_the_span() {
    assert_eq!(window_starts_ms(None), [0]);
    assert_eq!(window_starts_ms(Some(10_000)), [0]);
    assert_eq!(window_starts_ms(Some(-5)), [0]);
    assert_eq!(window_starts_ms(Some(10_001)), [0, 0, 0]);
    // span 200,005: 40,001.0 / 100,002.5 / 160,004.0, truncated.
    assert_eq!(window_starts_ms(Some(210_005)), [40_001, 100_002, 160_004]);
    // The phone's golden run (analysis-094, Pixel 7): dup_114088.mp3's windows were 1009 / 2523 /
    // 4037, which only a duration of 15,047 ms gives.
    assert_eq!(window_starts_ms(Some(15_047)), [1009, 2523, 4037]);
    assert_eq!(WINDOW_MS, 10_000);
}

#[test]
fn normalization_is_float32_throughout() {
    let mut v = vec![3f32, 4.0];
    assert!(l2_normalize_in_place(&mut v));
    assert_eq!(v, [0.6, 0.8]);
    let mut z = vec![0f32; 4];
    assert!(!l2_normalize_in_place(&mut z));
    let mut n = vec![f32::NAN, 1.0];
    assert!(!l2_normalize_in_place(&mut n));
    // A float32 sum of squares overflows where a double one would not: the phone refuses it.
    let mut big = vec![3e19f32, 3e19];
    assert!(!l2_normalize_in_place(&mut big));
    assert!(is_usable_embedding(&[0.0, 1e-20]));
    assert!(!is_usable_embedding(&[0.0, 1e-30])); // its square underflows to zero in float32
    assert!(!is_usable_embedding(&[f32::INFINITY]));
    assert!(!is_usable_embedding(&[0.0, 0.0]));
}

// DecodeLoopGuardTest's zeroSuccessfulAudioWindowsError cases.
fn failures(
    backend: Option<&str>,
    unavailable: Option<&str>,
    invalid: Option<&str>,
    local: bool,
) -> AudioError {
    Failures {
        backend: backend.map(String::from),
        unavailable: unavailable.map(String::from),
        unavailable_track_local: local,
        invalid: invalid.map(String::from),
    }
    .zero_windows_error()
}

#[test]
fn deterministic_decode_or_embedding_failure_is_cacheable_invalid_audio() {
    assert_eq!(
        failures(
            None,
            None,
            Some("decoder reached end of stream without PCM"),
            false
        ),
        AudioError::Invalid("decoder reached end of stream without PCM".into())
    );
}

#[test]
fn one_transient_window_prevents_other_crop_failure_from_being_cached() {
    assert!(matches!(
        failures(None, Some("codec resource temporarily unavailable"), Some("another crop produced no PCM"), false),
        AudioError::Unavailable { detail, .. } if detail == "codec resource temporarily unavailable"
    ));
}

#[test]
fn model_contract_violation_remains_retryable_backend_failure() {
    assert_eq!(
        failures(
            Some("model returned the wrong dimension"),
            Some("codec resource temporarily unavailable"),
            Some("no PCM"),
            false
        ),
        AudioError::Backend("model returned the wrong dimension".into())
    );
}

#[test]
fn a_track_is_the_files_own_failure_only_when_every_unavailable_window_was() {
    assert!(matches!(
        failures(None, Some("codec error at 0ms"), Some("no PCM"), true),
        AudioError::Unavailable {
            track_local: true,
            ..
        }
    ));
    assert!(matches!(
        failures(None, Some("codec busy at 0ms"), None, false),
        AudioError::Unavailable {
            track_local: false,
            ..
        }
    ));
    assert!(matches!(
        Failures::default().zero_windows_error(),
        AudioError::Unavailable { track_local: false, detail } if detail == "No audio decode attempt completed"
    ));
}

#[test]
fn a_window_is_decoded_from_its_start_only() {
    let dir = TempDir::new("window");
    let path = dir.path().join("t.wav");
    // 44.1 kHz stereo, 25 s; the right channel carries the frame index's low bits.
    let rate = 44_100;
    write_wav(&path, rate, 2, 25 * rate as usize, |f, c| {
        if c == 0 {
            1000
        } else {
            (f % 3000) as i16
        }
    });
    let w = decode_window(&path, 7_000, SAMPLE_RATE, WINDOW_SAMPLES).unwrap();
    assert_eq!(w.waveform.len(), WINDOW_SAMPLES);
    assert_eq!(w.valid_samples, WINDOW_SAMPLES);
    // The first output sample is source frame 7.0 s * 44,100 = 308,700 exactly.
    let first = (1000f32 / 32768.0 + (308_700 % 3000) as f32 / 32768.0) / 2.0;
    assert_eq!(w.waveform[0], first);
    // Near the end of the file: 3 s of audio, the rest zero.
    let tail = decode_window(&path, 22_000, SAMPLE_RATE, WINDOW_SAMPLES).unwrap();
    assert!(
        tail.valid_samples > 95_000 && tail.valid_samples <= 96_000,
        "{}",
        tail.valid_samples
    );
    assert!(tail.waveform[tail.valid_samples..]
        .iter()
        .all(|&s| s == 0.0));
    // Same rate: the samples as they are.
    let same = dir.path().join("s.wav");
    write_wav(&same, SAMPLE_RATE, 1, 12 * SAMPLE_RATE as usize, |f, _| {
        (f % 20_000) as i16
    });
    let w = decode_window(&same, 1_000, SAMPLE_RATE, WINDOW_SAMPLES).unwrap();
    assert_eq!(w.valid_samples, WINDOW_SAMPLES);
    assert_eq!(w.waveform[5], ((32_000 + 5) % 20_000) as f32 / 32768.0);
}

/// Matroska PCM takes the WAV path: the same window, bit for bit, and FLAC/PCM tracks are
/// mixed as platform integer PCM.
#[test]
fn matroska_pcm_gives_the_wav_window() {
    use lj_mkv::mux::{mux, MuxPacket, MuxTrack, Options};
    let dir = TempDir::new("mka");
    let rate = 44_100u32;
    let frames = 14 * rate as usize;
    let wav = dir.path().join("t.wav");
    let sample = tone(rate);
    write_wav(&wav, rate, 2, frames, &sample);
    let mut raw = Vec::with_capacity(frames * 4);
    for f in 0..frames {
        for c in 0..2 {
            raw.extend_from_slice(&sample(f, c).to_le_bytes());
        }
    }
    // Blocks of 1,000 frames.
    let packets: Vec<MuxPacket> = raw
        .chunks(4000)
        .enumerate()
        .map(|(i, c)| MuxPacket {
            ts_ns: (i as u64 * 1000 * 1_000_000_000 / rate as u64) as i64,
            data: c.to_vec(),
            discard_padding_ns: 0,
        })
        .collect();
    let mut track = MuxTrack::audio("A_PCM/INT/LIT", Vec::new(), rate as f64, 2);
    track.bit_depth = Some(16);
    let mka = dir.path().join("t.mka");
    std::fs::write(&mka, mux(&track, &packets, &Options::default())).unwrap();
    let (_, kind) = decode::open(&mka).unwrap().unwrap();
    assert_eq!(kind, CodecKind::PlatformInteger);
    for start in [0, 2_500, 3_000] {
        let a = decode_window(&wav, start, SAMPLE_RATE, WINDOW_SAMPLES).unwrap();
        let b = decode_window(&mka, start, SAMPLE_RATE, WINDOW_SAMPLES).unwrap();
        assert_eq!(a, b, "window at {start} ms");
    }
}

#[test]
fn the_source_needed_is_the_window_plus_a_tenth_of_a_second() {
    assert_eq!(
        decode::source_needed(320_000, 44_100, 32_000),
        441_000 + 4_410
    );
    assert_eq!(
        decode::source_needed(320_000, 22_050, 32_000),
        220_500 + 2_205
    );
    assert_eq!(
        decode::source_needed(320_000, 32_000, 32_000),
        320_000 + 3_200
    );
}

#[test]
fn a_file_no_decoder_reads_or_that_is_missing_is_classified() {
    let dir = TempDir::new("bad");
    let junk = dir.path().join("junk.mp3");
    std::fs::write(&junk, vec![0x5Au8; 4096]).unwrap();
    assert!(matches!(
        decode_window(&junk, 0, SAMPLE_RATE, WINDOW_SAMPLES),
        Err(WindowError::Invalid(_))
    ));
    let truncated = dir.path().join("t.wav");
    write_wav(&truncated, 44_100, 2, 44_100, |_, _| 5);
    let bytes = std::fs::read(&truncated).unwrap();
    std::fs::write(&truncated, &bytes[..30]).unwrap();
    assert!(matches!(
        decode_window(&truncated, 0, SAMPLE_RATE, WINDOW_SAMPLES),
        Err(WindowError::Invalid(_))
    ));
    assert!(matches!(
        decode_window(
            &dir.path().join("missing.flac"),
            0,
            SAMPLE_RATE,
            WINDOW_SAMPLES
        ),
        Err(WindowError::Unavailable {
            track_local: false,
            ..
        })
    ));
}

#[test]
fn pcm_in_memory_takes_the_same_path_as_a_file() {
    let dir = TempDir::new("mem");
    let path = dir.path().join("m.wav");
    let rate = 48_000;
    let frames = 15 * rate as usize;
    let f = tone(rate);
    write_wav(&path, rate, 2, frames, &f);
    let interleaved: Vec<f32> = (0..frames)
        .flat_map(|i| [f32::from(f(i, 0)) / 32768.0, f32::from(f(i, 1)) / 32768.0])
        .collect();
    let from_file = decode_window(&path, 2_500, SAMPLE_RATE, WINDOW_SAMPLES).unwrap();
    let in_memory = window_from_pcm(
        &interleaved,
        rate,
        2,
        120_000,
        CodecKind::PlatformInteger,
        SAMPLE_RATE,
        WINDOW_SAMPLES,
    );
    assert_eq!(from_file, in_memory);
}

fn audio_model() -> Option<AudioModel> {
    let path = crate::assets::models_dir().join(crate::assets::AUDIO_MODEL);
    match std::fs::read(&path) {
        Ok(bytes) => Some(AudioModel::new(&bytes).unwrap()),
        Err(_) => {
            eprintln!("note: skipped: no {}", path.display());
            None
        }
    }
}

#[test]
fn a_track_gets_one_unit_vector_from_its_windows() {
    let Some(model) = audio_model() else { return };
    let mut session = model.session();
    let dir = TempDir::new("embed");
    let path = dir.path().join("t.wav");
    let rate = 44_100;
    write_wav(&path, rate, 2, 30 * rate as usize, tone(rate));
    let mut go = || true;
    let v = session
        .embed(&path, Some(30_000), &mut go)
        .unwrap()
        .unwrap();
    assert_eq!(v.len(), EMBEDDING_DIM);
    let norm: f64 = v.iter().map(|&c| f64::from(c) * f64::from(c)).sum();
    assert!((norm - 1.0).abs() < 1e-5, "{norm}");
    // By hand: three windows, each run, summed in float, normalized.
    let mut pooled = vec![0f32; EMBEDDING_DIM];
    for start in window_starts_ms(Some(30_000)) {
        let w = decode_window(&path, start, SAMPLE_RATE, WINDOW_SAMPLES).unwrap();
        assert_eq!(w.valid_samples, WINDOW_SAMPLES);
        let e = session.run_window(&w.waveform).unwrap();
        assert!(is_usable_embedding(&e));
        for (p, x) in pooled.iter_mut().zip(&e) {
            *p += *x;
        }
    }
    assert!(l2_normalize_in_place(&mut pooled));
    assert_eq!(v, pooled);
    // The same file again gives the same bits.
    assert_eq!(
        session
            .embed(&path, Some(30_000), &mut go)
            .unwrap()
            .unwrap(),
        v
    );
}

#[test]
fn silence_is_invalid_short_files_are_repeated_and_a_stop_is_no_result() {
    let Some(model) = audio_model() else { return };
    let mut session = model.session();
    let dir = TempDir::new("edge");
    let silent = dir.path().join("silent.wav");
    write_wav(&silent, 32_000, 1, 12 * 32_000, |_, _| 0);
    let mut go = || true;
    let r = session.embed(&silent, Some(12_000), &mut go).unwrap();
    // A silent window is not necessarily unusable to the model (it has biases); either way it is
    // not an I/O failure.
    assert!(!matches!(r, Err(AudioError::Unavailable { .. })), "{r:?}");
    let short = dir.path().join("short.wav");
    write_wav(&short, 32_000, 1, 3 * 32_000, tone(32_000));
    let v = session
        .embed(&short, Some(3_000), &mut go)
        .unwrap()
        .unwrap();
    // One window, its 3 s repeated: exactly the repeated waveform's vector.
    let mut w = decode_window(&short, 0, SAMPLE_RATE, WINDOW_SAMPLES).unwrap();
    assert_eq!(w.valid_samples, 96_000);
    repeat(&mut w.waveform, 96_000);
    let mut e = session.run_window(&w.waveform).unwrap();
    assert!(l2_normalize_in_place(&mut e));
    assert_eq!(v, e);
    let mut stop = || false;
    assert_eq!(session.embed(&short, Some(3_000), &mut stop), Err(Stopped));
    // A long file read only from its head (the windows fail): the head retry.
    let mut calls = Vec::new();
    let mut source = |start: i64| {
        calls.push(start);
        if start == 0 && calls.len() == 4 {
            decode_window(&short, 0, SAMPLE_RATE, WINDOW_SAMPLES)
        } else {
            Err(WindowError::Invalid(format!("no seek to {start}")))
        }
    };
    let r = session
        .embed_with(&mut source, Some(60_000), &mut go)
        .unwrap();
    assert_eq!(r.unwrap(), v);
    assert_eq!(calls, [10_000, 25_000, 40_000, 0]);
}
