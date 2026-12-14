// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Compares this crate with the phone on a test corpus, and with ffmpeg as a stand-in decoder.
//!
//! ```text
//! cargo run --release -p lj-analysis --example phone_golden -- <golden.tsv> <corpus dir> [ffmpeg]
//! ```
//!
//! The golden file is what the phone's `AnalysisGoldenDeviceTest` writes: per window
//! `W file startMs crc32 valid` (the CRC-32 of the resampled window's float bits, little-endian)
//! and per track `V file crc32` or `F file error`. The window starts give the duration the phone
//! used; this tool uses the same, so the comparison is of decoding and arithmetic only.
//!
//! With `ffmpeg`, each file is also decoded by ffmpeg (to float PCM at its own rate) and run
//! through the same path; the report gives the cosine between the two vectors per format, and the
//! cosine when the windows start 1152 source frames early (the phone's seek to the previous sync
//! frame of an MP3).

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use lj_analysis::audio::{
    decode_window, window_from_pcm, window_starts_ms, AudioModel, CodecKind, DecodedWindow,
    WindowError, SAMPLE_RATE, WINDOW_MS, WINDOW_SAMPLES,
};

fn crc32(bytes: impl Iterator<Item = u8>) -> u32 {
    let mut table = [0u32; 256];
    for (i, t) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *t = c;
    }
    let mut crc = !0u32;
    for b in bytes {
        crc = table[((crc ^ u32::from(b)) & 0xff) as usize] ^ (crc >> 8);
    }
    !crc
}

fn crc_of(values: &[f32]) -> u32 {
    crc32(values.iter().flat_map(|v| v.to_le_bytes()))
}

/// The duration the phone's window starts imply (`None` for a single window at 0).
fn duration_from(starts: &[i64]) -> Option<i64> {
    if starts.len() < 3 {
        return None;
    }
    let s1 = starts[1];
    for span in [2 * s1, 2 * s1 + 1] {
        let d = span + WINDOW_MS;
        if window_starts_ms(Some(d)) == starts {
            return Some(d);
        }
    }
    None
}

fn format_of(name: &str) -> String {
    let ext = name.rsplit('.').next().unwrap_or("");
    match name.split_once('_') {
        Some(("tx", rest)) => rest.split_once('.').map_or(ext, |(_, f)| f).to_string(),
        Some((prefix, _)) => format!("{prefix}.{ext}"),
        None => ext.to_string(),
    }
}

struct Pcm {
    rate: u32,
    channels: usize,
    samples: Vec<f32>,
}

fn ffmpeg_decode(path: &Path) -> Option<Pcm> {
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=sample_rate,channels",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&probe.stdout);
    let mut it = text.trim().split(',');
    let rate: u32 = it.next()?.trim().parse().ok()?;
    let channels: usize = it.next()?.trim().parse().ok()?;
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-f", "f32le", "-acodec", "pcm_f32le", "-"])
        .output()
        .ok()?;
    if !out.status.success() || out.stdout.is_empty() {
        return None;
    }
    let samples = out
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&b| f32::from_le_bytes(b))
        .collect();
    Some(Pcm {
        rate,
        channels,
        samples,
    })
}

fn cosine(a: &[f32], b: &[f32]) -> f64 {
    let (mut ab, mut aa, mut bb) = (0f64, 0f64, 0f64);
    for (x, y) in a.iter().zip(b) {
        ab += f64::from(*x) * f64::from(*y);
        aa += f64::from(*x) * f64::from(*x);
        bb += f64::from(*y) * f64::from(*y);
    }
    ab / (aa.sqrt() * bb.sqrt())
}

#[derive(Default)]
struct Tally {
    windows: usize,
    window_equal: usize,
    window_valid_equal: usize,
    status_equal: usize,
    vectors: usize,
    vector_equal: usize,
    ffmpeg: Vec<f64>,
    shifted: Vec<f64>,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: phone_golden <golden.tsv> <corpus dir> [ffmpeg]");
        std::process::exit(2);
    }
    let golden = std::fs::read_to_string(&args[1]).expect("golden file");
    let corpus = Path::new(&args[2]);
    let with_ffmpeg = args.get(3).is_some_and(|a| a == "ffmpeg");
    let models = lj_analysis::assets::models_dir();
    let model =
        AudioModel::load(&models.join(lj_analysis::assets::AUDIO_MODEL)).expect("audio model");
    let mut session = model.session();

    let mut windows: BTreeMap<String, Vec<(i64, String)>> = BTreeMap::new();
    let mut vectors: BTreeMap<String, String> = BTreeMap::new();
    for line in golden.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f.as_slice() {
            ["W", file, start, value] => windows
                .entry((*file).to_string())
                .or_default()
                .push((start.parse().unwrap(), (*value).to_string())),
            ["V", file, crc] => {
                vectors.insert((*file).to_string(), format!("V {crc}"));
            }
            ["F", file, error] => {
                vectors.insert((*file).to_string(), format!("F {error}"));
            }
            _ => {}
        }
    }

    let mut by_format: BTreeMap<String, Tally> = BTreeMap::new();
    let mut lines = Vec::new();
    for (file, list) in &windows {
        let path = corpus.join(file);
        let format = format_of(file);
        let tally = by_format.entry(format.clone()).or_default();
        let starts: Vec<i64> = list.iter().map(|(s, _)| *s).collect();
        let duration = duration_from(&starts);
        for (start, phone) in list {
            tally.windows += 1;
            let ours = match decode_window(&path, *start, SAMPLE_RATE, WINDOW_SAMPLES) {
                Ok(w) => format!("{:x} {}", crc_of(&w.waveform), w.valid_samples),
                Err(WindowError::Invalid(_)) => "invalid".into(),
                Err(WindowError::Unavailable { .. }) => "unavailable".into(),
            };
            let phone_ok = !(phone == "invalid" || phone == "unavailable");
            let ours_ok = !(ours == "invalid" || ours == "unavailable");
            if phone_ok == ours_ok {
                tally.status_equal += 1;
            }
            if &ours == phone {
                tally.window_equal += 1;
            }
            if phone_ok && ours_ok && phone.split(' ').nth(1) == ours.split(' ').nth(1) {
                tally.window_valid_equal += 1;
            }
            lines.push(format!("W\t{file}\t{start}\tphone={phone}\tours={ours}"));
        }
        let mut go = || true;
        let ours = session.embed(&path, duration, &mut go).unwrap();
        let ours_text = match &ours {
            Ok(v) => format!("V {:x}", crc_of(v)),
            Err(e) => format!("F {e}"),
        };
        if let Some(phone) = vectors.get(file) {
            tally.vectors += 1;
            if *phone == ours_text {
                tally.vector_equal += 1;
            }
            lines.push(format!("V\t{file}\tphone={phone}\tours={ours_text}"));
        }
        if with_ffmpeg {
            if let (Ok(v), Some(pcm)) = (&ours, ffmpeg_decode(&path)) {
                let kind = match lj_analysis::audio::decode::open(&path) {
                    Ok(Some((_, kind))) => kind,
                    _ => CodecKind::PlatformLossy,
                };
                let run = |session: &mut lj_analysis::audio::AudioSession<'_>, shift: i64| {
                    let mut source = |start_ms: i64| -> Result<DecodedWindow, WindowError> {
                        let frame = (start_ms * i64::from(pcm.rate) / 1000 - shift).max(0) as usize;
                        Ok(window_from_pcm(
                            &pcm.samples,
                            pcm.rate,
                            pcm.channels,
                            frame,
                            kind,
                            SAMPLE_RATE,
                            WINDOW_SAMPLES,
                        ))
                    };
                    session
                        .embed_with(&mut source, duration, &mut || true)
                        .unwrap()
                };
                if let Ok(f) = run(&mut session, 0) {
                    let c = cosine(v, &f);
                    tally.ffmpeg.push(c);
                    lines.push(format!("C\t{file}\tffmpeg_cos={c:.6}"));
                }
                if duration.is_some() {
                    if let Ok(f) = run(&mut session, 1152) {
                        tally.shifted.push(cosine(v, &f));
                    }
                }
            }
        }
    }
    for l in &lines {
        println!("{l}");
    }
    println!("\nformat\twindows\tsame_status\tsame_valid\tbit_equal\tvectors\tbit_equal\tffmpeg_cos_min\tmedian\tshift1152_cos_min\tmedian");
    let stats = |v: &mut Vec<f64>| -> (f64, f64) {
        if v.is_empty() {
            return (f64::NAN, f64::NAN);
        }
        v.sort_by(f64::total_cmp);
        (v[0], v[v.len() / 2])
    };
    for (format, t) in &mut by_format {
        let (fmin, fmed) = stats(&mut t.ffmpeg);
        let (smin, smed) = stats(&mut t.shifted);
        println!(
            "{format}\t{}\t{}\t{}\t{}\t{}\t{}\t{fmin:.5}\t{fmed:.5}\t{smin:.5}\t{smed:.5}",
            t.windows,
            t.status_equal,
            t.window_valid_equal,
            t.window_equal,
            t.vectors,
            t.vector_equal
        );
    }
}
