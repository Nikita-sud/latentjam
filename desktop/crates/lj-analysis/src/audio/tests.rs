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

/// The windows of a track in the analysis' order and then some more (the head, an earlier
/// start, a start twice, one past the end): those of `TrackWindows` equal those of the file
/// opened anew for each.
fn assert_track_windows_are_fresh_windows(path: &Path, starts: &[i64]) {
    let mut windows = TrackWindows::new(path, SAMPLE_RATE, WINDOW_SAMPLES);
    for &s in starts {
        let fresh = decode_window(path, s, SAMPLE_RATE, WINDOW_SAMPLES);
        assert_eq!(windows.window(s), fresh, "{} at {s} ms", path.display());
    }
}

fn analysis_order(duration_ms: Option<i64>) -> Vec<i64> {
    let mut starts = window_starts_ms(duration_ms);
    let d = duration_ms.unwrap_or(0);
    let late = *starts.last().unwrap();
    starts.extend([
        0,
        late,
        late,
        starts[0],
        d.saturating_sub(3_000),
        d + 5_000,
        late,
    ]);
    starts
}

#[test]
fn a_tracks_windows_from_one_decoder_are_those_of_fresh_opens() {
    use lj_mkv::mux::{mux, MuxPacket, MuxTrack, Options};
    let dir = TempDir::new("track");
    let rate = 44_100u32;
    for (name, seconds) in [("long.wav", 47usize), ("short.wav", 12), ("tiny.wav", 3)] {
        let path = dir.path().join(name);
        write_wav(&path, rate, 2, seconds * rate as usize, tone(rate));
        assert_track_windows_are_fresh_windows(&path, &analysis_order(Some(seconds as i64 * 1000)));
    }
    let frames = 33 * rate as usize;
    let sample = tone(rate);
    let mut raw = Vec::with_capacity(frames * 4);
    for f in 0..frames {
        for c in 0..2 {
            raw.extend_from_slice(&sample(f, c).to_le_bytes());
        }
    }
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
    assert_track_windows_are_fresh_windows(&mka, &analysis_order(Some(33_000)));
    // Files no decoder takes, or that are missing: the same failures.
    let junk = dir.path().join("junk.mp3");
    std::fs::write(&junk, vec![0x5Au8; 4096]).unwrap();
    assert_track_windows_are_fresh_windows(&junk, &analysis_order(Some(200_000)));
    assert_track_windows_are_fresh_windows(&dir.path().join("gone.flac"), &[0, 5_000]);
}

/// The same over every file in the folders `LJ_TRACK_WINDOW_FOLDERS` names (separated by
/// `:`): a synthetic library, the decoders' fixture corpora.
#[test]
#[ignore = "needs LJ_TRACK_WINDOW_FOLDERS, folders of songs"]
fn track_windows_over_the_folders_named_by_the_environment() {
    let folders = std::env::var_os("LJ_TRACK_WINDOW_FOLDERS").expect("its variable is not set");
    let mut files = 0;
    for folder in std::env::split_paths(&folders) {
        let mut paths: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file())
            .collect();
        paths.sort();
        for p in paths {
            let duration = decode::probe_duration_ms(&p)
                .ok()
                .flatten()
                .map(|d| d as i64);
            assert_track_windows_are_fresh_windows(&p, &analysis_order(duration));
            files += 1;
        }
    }
    eprintln!("{files} files: every window equal");
}

/// Which decoder of the chain takes a file: each tried in the chain's order, as `decode::open`
/// does; `-name` for one that said "not ours".
fn chain_winner(path: &Path) -> String {
    type Open = fn(&Path) -> lj_core::Result<Box<dyn lj_core::Decoder>>;
    type NotOurs = fn(&lj_core::Error) -> bool;
    let chain: [(&str, Open, NotOurs); 7] = [
        ("codecs", lj_codecs::open, lj_codecs::is_not_our_format),
        (
            "alac",
            lj_codec_alac::open,
            lj_codec_alac::is_not_our_format,
        ),
        (
            "vorbis",
            lj_codec_vorbis::open,
            lj_codec_vorbis::is_not_our_format,
        ),
        (
            "opus",
            lj_codec_opus::open,
            lj_codec_opus::is_not_our_format,
        ),
        ("mkv", lj_codec_mkv::open, lj_codec_mkv::is_not_our_format),
        ("aac", lj_codec_aac::open, lj_codec_aac::is_not_our_format),
        ("mp3", lj_codec_mp3::open, lj_codec_mp3::is_not_our_format),
    ];
    let mut said = String::new();
    for (name, open, not_ours) in chain {
        match open(path) {
            Ok(_) => return said + name,
            Err(e) if not_ours(&e) => said += &format!("-{name} "),
            Err(_) => return said + name + ":error",
        }
    }
    said + "none"
}

/// An Ogg page (CRC set) with one packet.
fn ogg_page(flags: u8, serial: u32, packet: &[u8]) -> Vec<u8> {
    let mut p = b"OggS\0".to_vec();
    p.push(flags);
    p.extend_from_slice(&0u64.to_le_bytes());
    p.extend_from_slice(&serial.to_le_bytes());
    p.extend_from_slice(&0u32.to_le_bytes());
    p.extend_from_slice(&[0; 4]);
    assert!(packet.len() < 255);
    p.push(1);
    p.push(packet.len() as u8);
    p.extend_from_slice(packet);
    let mut c = 0u32;
    for &b in &p {
        c ^= u32::from(b) << 24;
        for _ in 0..8 {
            c = if c & 0x8000_0000 != 0 {
                (c << 1) ^ 0x04C1_1DB7
            } else {
                c << 1
            };
        }
    }
    p[22..26].copy_from_slice(&c.to_le_bytes());
    p
}

/// Files that start with something else: the same decoder takes each as before the Ogg probes
/// learned to look for the capture pattern a word at a time (the outcomes are those of that
/// code). Junk before a WAV hides it from the WAV reader; an Ogg page far into a file is still
/// found.
#[test]
fn prefixed_files_go_to_the_same_decoder_of_the_chain() {
    let dir = TempDir::new("chain");
    let wav = dir.path().join("plain.wav");
    write_wav(&wav, 44_100, 2, 44_100, tone(44_100));
    let wav_bytes = std::fs::read(&wav).unwrap();
    let mut z = 0x2545_F491_4F6C_DD1Du64;
    let mut junk = |n: usize| -> Vec<u8> {
        (0..n)
            .map(|_| {
                z ^= z << 13;
                z ^= z >> 7;
                z ^= z << 17;
                match z % 11 {
                    0 => b'O',
                    1 => b'g',
                    _ => (z >> 32) as u8,
                }
            })
            .collect()
    };
    let mut id3 = b"ID3\x04\0\0\0\0\x02\0".to_vec();
    id3.resize(10 + 256, 0);
    let mut head = b"OpusHead\x01\x02\x38\x01\x80\xbb\0\0\0\0\0".to_vec();
    head.truncate(19);
    let opus_page = ogg_page(2, 9, &head);
    let other_page = ogg_page(2, 9, b"\x7fFLAC-not-really");
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("plain", wav_bytes.clone()),
        ("id3", [id3.clone(), wav_bytes.clone()].concat()),
        ("junk", [junk(5_000), wav_bytes.clone()].concat()),
        ("ogg-at-0", [opus_page.clone(), junk(2_000)].concat()),
        (
            "ogg-after-id3",
            [id3, opus_page.clone(), junk(2_000)].concat(),
        ),
        ("ogg-deep", [junk(400_000), opus_page, junk(2_000)].concat()),
        (
            "other-ogg",
            [junk(70_000), other_page, junk(2_000)].concat(),
        ),
        ("cut-capture", [junk(262_141), b"OggS".to_vec()].concat()),
    ];
    let mut got = Vec::new();
    for (name, bytes) in cases {
        let p = dir.path().join(name);
        std::fs::write(&p, bytes).unwrap();
        got.push(format!("{name}: {}", chain_winner(&p)));
    }
    assert_eq!(
        got,
        [
            "plain: codecs",
            "id3: -codecs -alac -vorbis -opus -mkv -aac -mp3 none",
            "junk: -codecs -alac -vorbis -opus -mkv -aac -mp3 none",
            // An OpusHead page without the rest: Opus takes it and fails to open it.
            "ogg-at-0: -codecs -alac -vorbis opus:error",
            "ogg-after-id3: -codecs -alac -vorbis opus:error",
            "ogg-deep: -codecs -alac -vorbis opus:error",
            "other-ogg: -codecs -alac -vorbis -opus -mkv -aac -mp3 none",
            "cut-capture: -codecs -alac -vorbis -opus -mkv -aac -mp3 none",
        ]
    );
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

/// The windows of an HE-AAC v2 file start as they did when the stored vectors were made: mono
/// until the stream's next stereo header, and not as playback starts there. Changing this is the
/// decision [`decode::SEEK_WARMUP`] describes.
#[test]
fn windows_of_he_aac_v2_keep_the_frozen_warm_up() {
    use lj_codec_aac::testenc;
    use lj_core::SeekWarmup;
    let dir = TempDir::new("he-v2");
    let path = dir.path().join("t.aac");
    // Fifteen seconds with a stereo header every 100 packets (4.6 s).
    std::fs::write(&path, testenc::adts(&testenc::stream(330, 5, Some(100)))).unwrap();
    let first = |warmup: Option<SeekWarmup>| {
        let mut d = match warmup {
            None => decode::open(&path).unwrap().unwrap().0,
            Some(w) => {
                let mut d = lj_codec_aac::open(&path).unwrap();
                d.set_seek_warmup(w);
                d
            }
        };
        d.seek(3_000).unwrap();
        let mut block = Vec::new();
        d.read(&mut block).unwrap();
        block
    };
    let analysis = first(None);
    assert!(analysis.chunks(2).all(|c| c[0] == c[1]));
    assert!(analysis == first(Some(SeekWarmup::Frozen)));
    assert!(analysis != first(Some(SeekWarmup::Full)));
    // The same through the windows, from either way of opening the file.
    let mut windows = TrackWindows::new(&path, SAMPLE_RATE, WINDOW_SAMPLES);
    let fresh = decode_window(&path, 3_000, SAMPLE_RATE, WINDOW_SAMPLES).unwrap();
    for _ in 0..2 {
        assert_eq!(windows.window(3_000).unwrap(), fresh);
    }
}
