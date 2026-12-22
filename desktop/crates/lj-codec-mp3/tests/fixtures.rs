// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tests over the corpus `make-fixtures.sh` generates. They are ignored: run them with
//! `LJ_MP3_FIXTURES` set to its folder and `-- --ignored`. See the script for how every
//! reference was made.

use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::Instant;

use lj_codec_mp3::Mp3Reader;

fn corpus() -> PathBuf {
    PathBuf::from(std::env::var_os("LJ_MP3_FIXTURES").expect("LJ_MP3_FIXTURES is not set"))
}

fn audio_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .expect("fixture dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e, "mp3" | "mp2" | "mp1" | "wav"))
                // m_*.wav are the masters the encoders were given.
                && !name(p).starts_with("m_")
        })
        .collect();
    v.sort();
    v
}

fn with_ext(p: &Path, ext: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".");
    s.push(ext);
    PathBuf::from(s)
}

fn name(p: &Path) -> String {
    p.file_name().unwrap().to_string_lossy().to_string()
}

fn read_f32(p: &Path) -> Option<Vec<f32>> {
    let b = fs::read(p).ok()?;
    Some(
        b.as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect(),
    )
}

/// Every raw sample of a file, interleaved, with the reader for its metadata.
fn decode_raw(path: &Path) -> (Vec<f32>, Mp3Reader<fs::File>) {
    let mut r = Mp3Reader::open(path).unwrap_or_else(|e| panic!("{}: {e}", name(path)));
    let mut all = Vec::new();
    let mut buf = Vec::new();
    let mut expect = 0u64;
    while let Some(f) = r.next_raw_frame(&mut buf).expect("decode") {
        assert_eq!(f.first_sample, expect, "{}: frame positions", name(path));
        expect += f.samples as u64;
        all.extend_from_slice(&buf);
    }
    (all, r)
}

/// Every output sample of a file through the gapless path.
fn decode_out(path: &Path) -> (Vec<f32>, Mp3Reader<fs::File>) {
    let mut r = Mp3Reader::open(path).unwrap_or_else(|e| panic!("{}: {e}", name(path)));
    let mut all = Vec::new();
    let mut buf = Vec::new();
    while r.read_block(&mut buf).expect("decode") > 0 {
        all.extend_from_slice(&buf);
    }
    (all, r)
}

/// RMS and maximum of the difference over the common length.
fn diff(a: &[f32], b: &[f32]) -> (f64, f64) {
    let n = a.len().min(b.len());
    let mut sq = 0f64;
    let mut mx = 0f64;
    for i in 0..n {
        let d = (a[i] as f64 - b[i] as f64).abs();
        sq += d * d;
        mx = mx.max(d);
    }
    ((sq / n.max(1) as f64).sqrt(), mx)
}

/// Report group of a corpus file.
fn category(n: &str) -> &'static str {
    let lsf = n.contains("_lsf");
    let v25 = n.contains("_mpeg25");
    match () {
        _ if n.starts_with("gen_l1") && lsf => "Layer I MPEG-2 (generated)",
        _ if n.starts_with("gen_l1") => "Layer I MPEG-1 (generated)",
        _ if n.starts_with("gen_") && n.ends_with("_ff.mp3") => "Layer III generated, ffmpeg-only",
        _ if n.starts_with("gen_") && v25 => "Layer III MPEG-2.5 (generated)",
        _ if n.starts_with("gen_") && lsf => "Layer III MPEG-2 (generated)",
        _ if n.starts_with("gen_") => "Layer III MPEG-1 (generated)",
        _ if n.starts_with("l2_") && lsf => "Layer II MPEG-2 (twolame)",
        _ if n.starts_with("l2_ffenc") => "Layer II MPEG-1 (ffmpeg mp2)",
        _ if n.starts_with("l2_") => "Layer II MPEG-1 (twolame)",
        _ if n.starts_with("l3_ffenc") => "Layer III (ffmpeg libmp3lame)",
        _ if n.contains("free") => "Layer III free format (lame)",
        _ if v25 => "Layer III MPEG-2.5 (lame)",
        _ if lsf => "Layer III MPEG-2 (lame)",
        _ if n.starts_with("l3_") => "Layer III MPEG-1 (lame)",
        _ => "containers: tags, junk, RIFF",
    }
}

/// The ISO/IEC 11172-4 "full accuracy" limits.
const RMS_LIMIT: f64 = 8.8099e-6; // 2^-15 / sqrt(12)
const MAX_LIMIT: f64 = 6.1035e-5; // 2^-14

/// Files whose reference decoders disagree with the standard or each other in a known way are
/// listed in the script's notes; the test reports every number.
#[test]
#[ignore = "needs LJ_MP3_FIXTURES, the files of tests/make-fixtures.sh"]
fn accuracy_against_reference_decoders() {
    let dir = corpus();
    let mut worst: BTreeMap<String, (f64, f64, String)> = BTreeMap::new();
    let mut failures = Vec::new();
    let mut checked = 0;
    for path in audio_files(&dir) {
        let n = name(&path);
        if n.starts_with("speed_") || n.starts_with("junk_only") {
            continue;
        }
        let (got, r) = decode_raw(&path);
        let ch = r.info().channels as usize;
        for refname in ["mpg123.f32", "ffmpeg.f32"] {
            let Some(want) = read_f32(&with_ext(&path, refname)) else {
                continue;
            };
            checked += 1;
            if got.len() != want.len() {
                failures.push(format!(
                    "{n} vs {refname}: length {} vs {} samples per channel",
                    got.len() / ch,
                    want.len() / ch
                ));
            }
            let (rms, mx) = diff(&got, &want);
            let category = format!("{:34} {refname}", category(&n));
            let e = worst.entry(category).or_insert((0.0, 0.0, String::new()));
            if rms > e.0 {
                e.0 = rms;
                e.2 = n.clone();
            }
            e.1 = e.1.max(mx);
            if rms >= RMS_LIMIT || mx >= MAX_LIMIT {
                failures.push(format!("{n} vs {refname}: rms {rms:.3e} max {mx:.3e}"));
            }
        }
    }
    for (k, (rms, mx, file)) in &worst {
        eprintln!("{k} worst rms {rms:.3e} (in {file}), worst max {mx:.3e}");
    }
    eprintln!("{checked} comparisons");
    assert!(checked > 0, "no references found");
    assert!(failures.is_empty(), "failures:\n{}", failures.join("\n"));
}

/// Clean corpus streams must decode without a single damaged frame (CRC-protected ones
/// included: a false CRC failure would show here).
#[test]
#[ignore = "needs LJ_MP3_FIXTURES, the files of tests/make-fixtures.sh"]
fn clean_streams_have_no_damaged_frames() {
    let dir = corpus();
    let mut bad = Vec::new();
    for path in audio_files(&dir) {
        let (_, r) = decode_raw(&path);
        if r.damaged_frames() != 0 {
            bad.push(format!(
                "{}: {} ({:?})",
                name(&path),
                r.damaged_frames(),
                r.last_damage()
            ));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// 16-bit PCM WAV: (channels, interleaved samples scaled to [-1, 1)).
fn read_wav(p: &Path) -> (usize, Vec<f32>) {
    let b = fs::read(p).expect("master");
    let mut pos = 12;
    let mut ch = 0usize;
    while pos + 8 <= b.len() {
        let id = &b[pos..pos + 4];
        let len = u32::from_le_bytes(b[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let body = &b[pos + 8..(pos + 8 + len).min(b.len())];
        if id == b"fmt " {
            ch = u16::from_le_bytes([body[2], body[3]]) as usize;
            assert_eq!(u16::from_le_bytes([body[14], body[15]]), 16);
        } else if id == b"data" {
            let s = body
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| i16::from_le_bytes(*c) as f32 / 32768.0)
                .collect();
            return (ch, s);
        }
        pos += 8 + len + (len & 1);
    }
    panic!("{}: no data chunk", name(p));
}

/// Normalised correlation of channel 0 of `a` against `b` delayed by `lag` frames.
fn correlation(a: &[f32], b: &[f32], ch: usize, lag: isize) -> f64 {
    let n = (a.len() / ch).min(b.len() / ch) as isize;
    let (mut ab, mut aa, mut bb) = (0f64, 0f64, 0f64);
    for i in 0..n {
        let j = i + lag;
        if j < 0 || j >= n {
            continue;
        }
        let x = a[i as usize * ch] as f64;
        let y = b[j as usize * ch] as f64;
        ab += x * y;
        aa += x * x;
        bb += y * y;
    }
    ab / (aa * bb).sqrt().max(1e-30)
}

/// With a LAME tag the output must be the encoder's input exactly in length and aligned with
/// it (best correlation at lag 0), and must equal mpg123's own gapless output.
#[test]
#[ignore = "needs LJ_MP3_FIXTURES, the files of tests/make-fixtures.sh"]
fn gapless_output_matches_the_original() {
    let dir = corpus();
    let mut checked = 0;
    let mut bad = Vec::new();
    let mut worst_corr = 1f64;
    for path in audio_files(&dir) {
        let n = name(&path);
        let Ok(master) = fs::read_to_string(with_ext(&path, "master")) else {
            continue;
        };
        let (got, r) = decode_out(&path);
        if r.info().gapless.is_none() {
            // Layer II from twolame/ffmpeg and anything without a LAME tag: nothing is trimmed.
            let raw = r.total_samples().unwrap();
            if got.len() as u64 != raw * r.info().channels as u64 {
                bad.push(format!("{n}: untagged stream was trimmed"));
            }
            // Duration before decoding: exact for VBR (scanned when opened), an estimate from
            // the file size for CBR.
            let rate = r.info().sample_rate as u64;
            let dur = lj_core::Decoder::duration_ms(&*lj_codec_mp3::open(&path).unwrap()).unwrap();
            let exact = (raw * 1000 + rate / 2) / rate;
            let ok = if n.contains("notag_v") {
                dur == exact
            } else {
                dur.abs_diff(exact) * 100 <= exact
            };
            if !ok {
                bad.push(format!(
                    "{n}: duration {dur} ms before decoding, {exact} ms decoded"
                ));
            }
            continue;
        }
        checked += 1;
        let (ch, orig) = read_wav(&dir.join(master.trim()));
        assert_eq!(ch, r.info().channels as usize);
        if got.len() != orig.len() {
            bad.push(format!(
                "{n}: {} samples, original {}",
                got.len() / ch,
                orig.len() / ch
            ));
            continue;
        }
        let c0 = correlation(&orig, &got, ch, 0);
        worst_corr = worst_corr.min(c0);
        for lag in [-2isize, -1, 1, 2] {
            if correlation(&orig, &got, ch, lag) >= c0 {
                bad.push(format!("{n}: lag {lag} correlates better than lag 0"));
            }
        }
        if c0 < 0.5 {
            bad.push(format!("{n}: correlation with the original only {c0:.3}"));
        }
        if let Some(want) = read_f32(&with_ext(&path, "mpg123gl.f32")) {
            if want.len() != got.len() {
                bad.push(format!(
                    "{n}: mpg123 gapless gives {} samples, we give {}",
                    want.len() / ch,
                    got.len() / ch
                ));
            } else {
                let (rms, mx) = diff(&got, &want);
                if rms >= RMS_LIMIT || mx >= MAX_LIMIT {
                    bad.push(format!("{n}: vs mpg123 gapless rms {rms:.3e} max {mx:.3e}"));
                }
            }
        }
        let rate = r.info().sample_rate as u64;
        let dur = lj_core::Decoder::duration_ms(&*lj_codec_mp3::open(&path).unwrap()).unwrap();
        let exact = (orig.len() / ch) as u64 * 1000;
        if dur.abs_diff((exact + rate / 2) / rate) > 0 {
            bad.push(format!(
                "{n}: duration {dur} ms, original {} ms",
                exact / rate
            ));
        }
    }
    eprintln!("{checked} gapless streams, worst lag-0 correlation {worst_corr:.4}");
    assert!(checked > 0);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Seeking anywhere and reading on gives exactly the samples straight decoding gives there.
#[test]
#[ignore = "needs LJ_MP3_FIXTURES, the files of tests/make-fixtures.sh"]
fn seek_is_sample_exact() {
    let dir = corpus();
    let mut seeks = 0;
    let mut bad = Vec::new();
    for path in audio_files(&dir) {
        let n = name(&path);
        let (straight, r0) = decode_out(&path);
        let ch = r0.info().channels as usize;
        let total = (straight.len() / ch) as u64;
        let mut r = Mp3Reader::open(&path).unwrap();
        let mut rng = Rng(0x5eed ^ total);
        let mut targets: Vec<u64> =
            vec![0, 1, total / 2, total.saturating_sub(1), total, total + 10];
        targets.extend((0..12).map(|_| rng.below(total.max(1))));
        let mut buf = Vec::new();
        for &t in &targets {
            seeks += 1;
            let landed = r.seek_sample(t).unwrap();
            if landed != t.min(total) {
                bad.push(format!("{n}: seek to {t} landed at {landed}"));
                continue;
            }
            // Compare the next 3000 samples per channel (spanning frame edges).
            let mut got = Vec::new();
            while got.len() < 3000 * ch {
                if r.read_block(&mut buf).unwrap() == 0 {
                    break;
                }
                got.extend_from_slice(&buf);
            }
            let start = landed as usize * ch;
            let end = (start + 3000 * ch).min(straight.len());
            got.truncate(end - start);
            if got[..] != straight[start..end] {
                let first = got
                    .iter()
                    .zip(&straight[start..end])
                    .position(|(a, b)| a != b);
                bad.push(format!(
                    "{n}: after seek to {t}, first mismatch at {first:?}"
                ));
            }
        }
        // ms seeks through the Decoder interface land where they say.
        let mut d = lj_codec_mp3::open(&path).unwrap();
        let rate = r0.info().sample_rate as u64;
        for ms in [0u64, 777, 2500] {
            let landed = d.seek(ms).unwrap();
            if landed.abs_diff(ms.min(total * 1000 / rate)) > 1 {
                bad.push(format!("{n}: seek({ms}) reported {landed}"));
            }
        }
    }
    eprintln!("{seeks} seeks");
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.0.max(1);
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

/// Decodes `bytes` to the end with a bound on the work, catching panics.
fn survive(bytes: Vec<u8>) -> Result<(), String> {
    catch_unwind(AssertUnwindSafe(|| {
        let Ok(mut r) = Mp3Reader::new(Cursor::new(bytes)) else {
            return;
        };
        let mut buf = Vec::new();
        let mut produced = 0usize;
        while let Ok(n) = r.read_block(&mut buf) {
            if n == 0 {
                break;
            }
            assert!(buf.iter().all(|v| v.is_finite()), "non-finite sample");
            produced += n;
            assert!(produced < 50_000_000, "runaway output");
        }
        let total = r.estimated_samples();
        let _ = r.seek_sample(total / 3);
        let _ = r.read_block(&mut buf);
    }))
    .map_err(|e| {
        e.downcast_ref::<String>()
            .cloned()
            .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default()
    })
}

/// Thousands of truncated and bit-flipped variants: no panic, no hang, no absurd output.
#[test]
#[ignore = "needs LJ_MP3_FIXTURES, the files of tests/make-fixtures.sh"]
fn damaged_files_never_panic() {
    let dir = corpus();
    let picks = [
        "gen_l1_48k_joint.mp1",
        "gen_l3_44k_all_is.mp3",
        "gen_l3_lsf22050_all_is.mp3",
        "l3_44k_js_cbr128.mp3",
        "l3_44k_crc_cbr192.mp3",
        "l3_44k_js_v0.mp3",
        "l3_lsf22050_js_cbr64.mp3",
        "l3_mpeg25_8000_js_cbr16.mp3",
        "l3_44k_free400.mp3",
        "l2_44k_js_256.mp2",
        "l2_lsf16000_crc_96.mp2",
        // Files of ffmpeg, there without twolame too.
        "l2_ffenc_44100_1ch_128k.mp2",
        "l2_ffenc_22050_2ch_64k.mp2",
        "tag_ape_lyrics_id3v1.mp3",
        "riff_l3_44k.wav",
    ];
    let mut rng = Rng(0xDEC0DE);
    let mut variants = 0;
    let mut failures = Vec::new();
    let start = Instant::now();
    for p in picks {
        let Ok(orig) = fs::read(dir.join(p)) else {
            continue;
        };
        for k in 0..310 {
            let mut b = orig.clone();
            match k % 4 {
                0 => b.truncate(rng.below(b.len() as u64) as usize),
                1 => {
                    for _ in 0..1 + rng.below(8) {
                        let i = rng.below(b.len() as u64) as usize;
                        b[i] ^= 1 << rng.below(8);
                    }
                }
                2 => {
                    // A burst of random bytes.
                    let i = rng.below(b.len() as u64) as usize;
                    let n = (1 + rng.below(600) as usize).min(b.len() - i);
                    for v in &mut b[i..i + n] {
                        *v = rng.next() as u8;
                    }
                }
                _ => {
                    // Cut a chunk out of the middle.
                    let i = rng.below(b.len() as u64) as usize;
                    let n = (rng.below(5000) as usize).min(b.len() - i);
                    b.drain(i..i + n);
                }
            }
            variants += 1;
            if let Err(e) = survive(b) {
                failures.push(format!("{p} variant {k}: {e}"));
            }
        }
    }
    // Pure noise and all-0xFF files.
    for n in [0usize, 1, 3, 4, 100, 5000, 200_000] {
        let noise: Vec<u8> = (0..n).map(|_| rng.next() as u8).collect();
        variants += 2;
        if let Err(e) = survive(noise) {
            failures.push(format!("noise {n}: {e}"));
        }
        if let Err(e) = survive(vec![0xFF; n]) {
            failures.push(format!("0xFF x {n}: {e}"));
        }
    }
    eprintln!(
        "{variants} variants in {:.1} s",
        start.elapsed().as_secs_f64()
    );
    assert!(variants >= 4000);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Damage inside a stream costs only the frames it touches: the output keeps its length and
/// frames away from the damage decode exactly as before.
#[test]
#[ignore = "needs LJ_MP3_FIXTURES, the files of tests/make-fixtures.sh"]
fn a_damaged_frame_is_silence_of_the_right_length() {
    let dir = corpus();
    for p in [
        "l3_44k_crc_cbr192.mp3",
        "l3_44k_js_cbr128.mp3",
        "l2_44k_crc_224.mp2",
        "l2_ffenc_48000_2ch_384k.mp2",
    ] {
        let path = dir.join(p);
        let Ok(mut b) = fs::read(&path) else {
            continue;
        };
        let (clean, r) = decode_raw(&path);
        let ch = r.info().channels as usize;
        let first = r.info().first_frame as usize;
        // Smash 300 bytes in the middle of the stream.
        let mid = first + (b.len() - first) / 2;
        for v in &mut b[mid..mid + 300] {
            *v = 0x55;
        }
        let mut r = Mp3Reader::new(Cursor::new(b)).unwrap();
        let mut got = Vec::new();
        let mut buf = Vec::new();
        while r.next_raw_frame(&mut buf).unwrap().is_some() {
            got.extend_from_slice(&buf);
        }
        assert_eq!(got.len(), clean.len(), "{p}: length changed");
        assert!(
            r.damaged_frames() >= 1 && r.damaged_frames() <= 4,
            "{p}: {} damaged",
            r.damaged_frames()
        );
        // Away from the damage (and the reservoir/overlap reach after it) all is identical.
        let spf = r.info().samples_per_frame as usize;
        let same_head = got.iter().zip(&clean).take_while(|(a, b)| a == b).count() / ch;
        let same_tail = got
            .iter()
            .rev()
            .zip(clean.iter().rev())
            .take_while(|(a, b)| a == b)
            .count()
            / ch;
        let lost = clean.len() / ch - same_head - same_tail;
        assert!(lost <= 6 * spf, "{p}: {lost} samples differ");
        assert!(got.iter().all(|v| v.abs() < 4.0), "{p}: noise burst");
    }
}

/// Release-mode speed on a 5-minute 320 kbit/s stereo file: `cargo test --release -- --ignored`.
#[test]
#[ignore = "needs LJ_MP3_FIXTURES, the files of tests/make-fixtures.sh"]
fn speed() {
    let dir = corpus();
    let path = dir.join("speed_5min_320.mp3");
    let bytes = fs::read(&path).unwrap();
    let mut best = f64::MAX;
    let mut samples = 0;
    for _ in 0..3 {
        let t = Instant::now();
        let mut r = Mp3Reader::new(Cursor::new(bytes.clone())).unwrap();
        let mut buf = Vec::new();
        samples = 0;
        while r.read_block(&mut buf).unwrap() > 0 {
            samples += buf.len();
        }
        best = best.min(t.elapsed().as_secs_f64());
    }
    let secs = samples as f64 / 2.0 / 44100.0;
    eprintln!(
        "{secs:.1} s of audio in {best:.3} s: {:.0}x realtime",
        secs / best
    );
}
