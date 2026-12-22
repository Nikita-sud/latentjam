// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tests over the corpus `make-fixtures.sh` generates, and over the phone repo's golden files.
//! They are ignored: run them with `-- --ignored` and their inputs named by
//!   LJ_AAC_FIXTURES  the corpus directory
//!   LJ_AAC_REF       the C++ reference program(s) built by tests/ref/build.sh (`:`-separated)
//!   LJ_AAC_TOOL      the phone repo's lj_aac_tool build(s), for its own ADTS path (`:`-separated)
//!   LJ_AAC_GOLDEN    core/playback/src/androidHostTest/resources/aac of the phone repo
//! Run with `--nocapture` to see the tables.

use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use lj_codec_aac::{open_reader, reader_from, AacDecoder, AacReader, FrameDecoder, MAX_OUTPUT};
use lj_core::Decoder;

fn env_path(var: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(var).unwrap_or_else(|| panic!("{var} is not set")))
}

fn corpus() -> PathBuf {
    env_path("LJ_AAC_FIXTURES")
}

fn name(p: &Path) -> String {
    p.file_name().unwrap().to_string_lossy().to_string()
}

fn with_ext(p: &Path, ext: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".");
    s.push(ext);
    PathBuf::from(s)
}

/// The streams of the corpus that are decoded and compared (not the open-only ones).
fn streams(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .expect("fixture dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            let n = name(p);
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e, "m4a" | "mp4" | "mov" | "aac"))
                && !n.starts_with("other_")
                && !n.starts_with("refused_")
                && !n.contains("long")
        })
        .collect();
    v.sort();
    v
}

fn category(p: &Path) -> String {
    let n = name(p);
    let first = n.split(['_', '.']).next().unwrap_or("").to_string();
    match first.as_str() {
        "sig" => "lc".into(),
        "short" if n.contains("fdk") => "fdklc".into(),
        "short" => "lc".into(),
        "applehe" if n.contains("short") => "applehe".into(),
        _ => first,
    }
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

/// A 16-bit PCM WAV as interleaved floats, with its rate and channel count.
fn read_wav(p: &Path) -> (Vec<f32>, u32, usize) {
    let b = fs::read(p).expect("master");
    let mut at = 12;
    let (mut rate, mut channels) = (0, 0);
    while at + 8 <= b.len() {
        let id = &b[at..at + 4];
        let len = u32::from_le_bytes([b[at + 4], b[at + 5], b[at + 6], b[at + 7]]) as usize;
        let body = &b[at + 8..(at + 8 + len).min(b.len())];
        if id == b"fmt " {
            channels = u16::from_le_bytes([body[2], body[3]]) as usize;
            rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
        } else if id == b"data" {
            let s = body
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| i16::from_le_bytes(*c) as f32 / 32768.0)
                .collect();
            return (s, rate, channels);
        }
        at += 8 + len + (len & 1);
    }
    panic!("{}: no data chunk", name(p));
}

/// Every access unit of a file through the frame decoder, nothing trimmed or dropped: what the
/// C++ reference program and ffmpeg's `skip_manual` decode give.
fn decode_raw(path: &Path) -> (Vec<f32>, u32, usize, usize) {
    let (a, b, c, d, _) = decode_raw_pns(path);
    (a, b, c, d)
}

/// [`decode_raw`], and whether noise substitution was used.
fn decode_raw_pns(path: &Path) -> (Vec<f32>, u32, usize, usize, bool) {
    let mut r = open_reader(path).unwrap_or_else(|e| panic!("{}: {e}", name(path)));
    let mut d = FrameDecoder::new();
    assert!(d.configure(r.audio_specific_config()));
    let mut pcm = vec![0.0f32; MAX_OUTPUT];
    let mut all = Vec::new();
    let mut p = Vec::new();
    let mut errors = 0;
    for i in 0..r.packet_count() {
        r.packet_payload(i, &mut p).expect("packet");
        if d.decode(&p, &mut pcm).is_err() {
            errors += 1;
        }
        all.extend_from_slice(&pcm[..d.frame_samples() * d.channels()]);
    }
    (
        all,
        d.sample_rate(),
        d.channels(),
        errors,
        d.noise_substituted(),
    )
}

/// The packet file of tests/ref/lj_aac_ref.cpp.
fn packet_file(path: &Path) -> Vec<u8> {
    let mut r = open_reader(path).unwrap();
    let asc = r.audio_specific_config().to_vec();
    let mut out = b"LJAP".to_vec();
    out.extend_from_slice(&(asc.len() as u32).to_le_bytes());
    out.extend_from_slice(&asc);
    let mut p = Vec::new();
    for i in 0..r.packet_count() {
        r.packet_payload(i, &mut p).unwrap();
        out.extend_from_slice(&(p.len() as u32).to_le_bytes());
        out.extend_from_slice(&p);
    }
    out
}

/// Everything a player gets, through the gapless path.
fn decode_play(path: &Path) -> (Vec<f32>, AacReader<fs::File>) {
    let mut r = open_reader(path).unwrap_or_else(|e| panic!("{}: {e}", name(path)));
    let mut all = Vec::new();
    let mut buf = Vec::new();
    let mut at = 0u64;
    while let Some(b) = r.read_block(&mut buf).expect("decode") {
        assert_eq!(b.start, at, "{}: block positions", name(path));
        at += b.frames as u64;
        all.extend_from_slice(&buf);
    }
    (all, r)
}

fn scratch() -> PathBuf {
    let d = std::env::temp_dir().join(format!("lj-codec-aac-test-{}", std::process::id()));
    fs::create_dir_all(&d).unwrap();
    d
}

fn as_bytes(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

// ------------------------------------------------------------------ against the C++ decoder

#[test]
#[ignore = "needs LJ_AAC_FIXTURES and LJ_AAC_REF, see tests/ref/build.sh"]
fn every_file_decodes_bit_for_bit_as_the_cpp_decoder() {
    let dir = corpus();
    let refs = std::env::var_os("LJ_AAC_REF").expect("LJ_AAC_REF is not set");
    let refs: Vec<PathBuf> = std::env::split_paths(&refs).collect();
    let tools: Vec<PathBuf> = std::env::var_os("LJ_AAC_TOOL")
        .map(|t| std::env::split_paths(&t).collect())
        .unwrap_or_default();
    let tmp = scratch();
    let (mut files, mut tool_files) = (0, 0);
    for path in streams(&dir) {
        let (rust, rate, channels, errors) = decode_raw(&path);
        let rust_bytes = as_bytes(&rust);
        let packets = tmp.join("p.ljap");
        fs::write(&packets, packet_file(&path)).unwrap();
        for reference in &refs {
            let out = tmp.join("c.f32");
            let o = Command::new(reference)
                .arg(&packets)
                .arg(&out)
                .output()
                .expect("run reference");
            assert!(o.status.success(), "{}: reference failed", name(&path));
            let line = String::from_utf8_lossy(&o.stdout).trim().to_string();
            let f: Vec<i64> = line.split(' ').map(|x| x.parse().unwrap()).collect();
            assert_eq!(f[0], rate as i64, "{}: rate", name(&path));
            assert_eq!(f[1], channels as i64, "{}: channels", name(&path));
            assert_eq!(f[3], errors as i64, "{}: damaged frames", name(&path));
            let cpp = fs::read(&out).unwrap();
            assert!(
                cpp == rust_bytes,
                "{}: differs from {}",
                name(&path),
                reference.display()
            );
        }
        // The phone repo's own ADTS tool, over the .aac file itself.
        if name(&path).ends_with(".aac") {
            for tool in &tools {
                let out = tmp.join("t.f32");
                let o = Command::new(tool)
                    .arg(&path)
                    .arg(&out)
                    .output()
                    .expect("run tool");
                assert!(o.status.success(), "{}: tool failed", name(&path));
                let cpp = fs::read(&out).unwrap();
                assert!(
                    cpp == rust_bytes,
                    "{}: differs from {}",
                    name(&path),
                    tool.display()
                );
                tool_files += 1;
            }
        }
        files += 1;
    }
    let _ = fs::remove_dir_all(&tmp);
    eprintln!(
        "C++ decoder: {files} files bit-identical with each of {} reference build(s); {tool_files} ADTS runs of lj_aac_tool identical",
        refs.len()
    );
    assert!(files > 0);
}

// ------------------------------------------------------------------------ against ffmpeg

#[derive(Default)]
struct Stats {
    files: usize,
    worst_rms: f64,
    worst_max: f64,
    worst_snr: f64,
    names: Vec<String>,
}

#[test]
#[ignore = "needs LJ_AAC_FIXTURES, see make-fixtures.sh"]
fn every_file_is_close_to_ffmpegs_decoder() {
    let dir = corpus();
    let mut by_cat: BTreeMap<String, Stats> = BTreeMap::new();
    for path in streams(&dir) {
        // The reference must be of this very stream: Apple's encoder does not always give the same
        // packets for the same sound, and against another encode's reference this decoder came out
        // at 29 dB where it is at 78 dB against its own.
        assert!(
            fs::read(with_ext(&path, "ffmpeg.src")).ok() == fs::read(&path).ok(),
            "{}: no reference, or one of another encode: run make-fixtures.sh again",
            name(&path)
        );
        let ff = read_f32(&with_ext(&path, "ffmpeg.f32")).expect("reference");
        let (rust, _rate, channels, _, pns) = decode_raw_pns(&path);
        let frames = rust.len() / channels;
        // ffmpeg gives a mono HE-AAC stream without parametric stereo as one channel; this
        // decoder always gives two (the same signal in both).
        let ff_channels = if ff.len().is_multiple_of(2)
            && (ff.len() / 2).abs_diff(frames) <= ff.len().abs_diff(frames)
        {
            channels.min(2)
        } else {
            1
        };
        let ff_frames = ff.len() / ff_channels;
        assert_eq!(
            ff_frames,
            frames,
            "{}: ffmpeg decoded another length",
            name(&path)
        );
        let (mut sd, mut sr, mut max) = (0.0f64, 0.0f64, 0.0f64);
        for i in 0..frames {
            for c in 0..ff_channels {
                let a = rust[i * channels + c] as f64;
                let b = ff[i * ff_channels + c] as f64;
                sd += (a - b) * (a - b);
                sr += b * b;
                max = max.max((a - b).abs());
            }
        }
        let n = (frames * ff_channels) as f64;
        let rms = (sd / n).sqrt();
        let snr = if sd == 0.0 {
            300.0
        } else {
            10.0 * (sr / sd).log10()
        };
        let cat = format!("{}{}", category(&path), if pns { "+pns" } else { "" });
        eprintln!(
            "ffmpeg: {:<28} {cat:<14} RMS {rms:.3e} max {max:.3e} SNR {snr:.1}",
            name(&path)
        );
        let s = by_cat.entry(cat).or_default();
        s.files += 1;
        if rms > s.worst_rms {
            s.worst_rms = rms;
            s.names.insert(0, name(&path));
        }
        s.worst_max = s.worst_max.max(max);
        s.worst_snr = if s.files == 1 {
            snr
        } else {
            s.worst_snr.min(snr)
        };
        // The criteria. AAC-LC: the RMS conformance bound of ISO/IEC 14496-26 for 16-bit output,
        // 2^-15 / sqrt(12) = 8.8e-6 of full scale (the difference must look like one rounding
        // to 16 bits). With SBR, ffmpeg is not a conformance reference: two decoders differ by
        // float rounding in the QMF and envelope paths; held at a 60 dB signal-to-difference
        // ratio (silence: an RMS below 1e-5).
        let lc = !matches!(category(&path).as_str(), "applehe" | "applehev2");
        if lc {
            // One known divergence, not a defect of this decoder: ffmpeg's encoder, forced to
            // mid/side (`-aac_ms 1`), writes ms_mask_present = 2 with intensity-coded bands;
            // ffmpeg's decoder inverts their phase by the (all-set) mid/side flags, while
            // ISO/IEC 14496-3 4.6.8.2.3 inverts only when ms_mask_present is 1, as this decoder
            // and the phone's do. The noise of correlated PNS bands also follows another
            // sequence there (the standard does not define the noise).
            if rms >= 8.8e-6 && name(&path) == "lc_ms.m4a" {
                eprintln!("known divergence: lc_ms.m4a (intensity phase under ms_mask_present 2)");
                continue;
            }
            assert!(rms < 8.8e-6, "{}: RMS {rms:e} against ffmpeg", name(&path));
        } else if sr / n > 1e-10 {
            assert!(snr >= 60.0, "{}: {snr:.1} dB against ffmpeg", name(&path));
        } else {
            assert!(
                rms < 1e-5,
                "{}: RMS {rms:e} against ffmpeg (silence)",
                name(&path)
            );
        }
    }
    eprintln!("ffmpeg comparison (raw timelines, every sample):");
    eprintln!(
        "{:<10} {:>5} {:>12} {:>12} {:>10}  worst file",
        "category", "files", "worst RMS", "worst max", "worst SNR"
    );
    for (c, s) in &by_cat {
        eprintln!(
            "{:<10} {:>5} {:>12.3e} {:>12.3e} {:>8.1} dB  {}",
            c,
            s.files,
            s.worst_rms,
            s.worst_max,
            s.worst_snr,
            s.names.first().map(String::as_str).unwrap_or("")
        );
    }
    assert!(!by_cat.is_empty());
}

// ------------------------------------------------------------------------------- gapless

/// The lag (output = master shifted by lag) that best lines the channel sum of `out` up with
/// the master's, searched over +-`range` on a window in the busy middle of the signal, and the
/// normalised correlation there.
fn best_lag(out: &[f32], oc: usize, master: &[f32], mc: usize, range: i64) -> (i64, f64) {
    let mono = |v: &[f32], c: usize| -> Vec<f64> {
        v.chunks_exact(c)
            .map(|f| f.iter().map(|&x| x as f64).sum())
            .collect()
    };
    let (o, m) = (mono(out, oc), mono(master, mc));
    let frames = o.len().min(m.len()) as i64;
    let start = (frames / 3).max(range);
    let len = 8192.min(frames - start - range).max(0);
    let energy: f64 = (0..len).map(|i| m[(start + i) as usize].powi(2)).sum();
    let (mut best, mut best_score) = (0i64, f64::MIN);
    for lag in -range..=range {
        let (mut dot, mut e2) = (0.0f64, 0.0f64);
        for i in 0..len {
            let x = o[(start + i + lag) as usize];
            dot += x * m[(start + i) as usize];
            e2 += x * x;
        }
        let score = dot / (e2 * energy).sqrt().max(1e-30);
        if score > best_score {
            best_score = score;
            best = lag;
        }
    }
    (best, best_score)
}

#[test]
#[ignore = "needs LJ_AAC_FIXTURES, see make-fixtures.sh"]
fn gapless_lengths_and_alignment_match_the_masters() {
    let dir = corpus();
    let range = if cfg!(debug_assertions) { 300 } else { 2200 };
    let mut rows = Vec::new();
    for path in streams(&dir) {
        let Ok(master_name) = fs::read_to_string(with_ext(&path, "master")) else {
            continue;
        };
        let (master, mrate, mch) = read_wav(&dir.join(master_name.trim()));
        let (out, r) = decode_play(&path);
        let ch = r.channels();
        let frames = (out.len() / ch) as u64;
        assert_eq!(frames, r.total_frames(), "{}", name(&path));
        let ((s, e), ts) = r.gapless_trims();
        let master_frames = (master.len() / mch) as u64;
        let has_trims = (s, e) != (0, 0);
        if mrate != r.sample_rate() {
            // The encoder resampled (Apple's at low bitrates): lengths in time only.
            let secs = frames as f64 / r.sample_rate() as f64;
            assert!(
                (secs - master_frames as f64 / mrate as f64).abs() < 0.001,
                "{}",
                name(&path)
            );
            rows.push(format!(
                "{:<26} resampled to {} Hz, {frames} frames",
                name(&path),
                r.sample_rate()
            ));
            continue;
        }
        if has_trims {
            assert_eq!(frames, master_frames, "{}: gapless length", name(&path));
        } else {
            // No gapless information: every decoded sample plays, so the master fits inside.
            assert!(
                frames >= master_frames,
                "{}: shorter than its master",
                name(&path)
            );
        }
        let (lag, score) = if master_frames > 4 * range as u64 + 9000 {
            best_lag(&out, ch, &master, mch, range)
        } else {
            (0, f64::NAN)
        };
        // A periodic master (a sine, a square) lines up at every period: no alignment test.
        let m = master_name.trim();
        let periodic = ["s_sine", "s_lowsine", "s_loud", "s_silence", "m_short"]
            .iter()
            .any(|p| m.starts_with(p));
        let busy = !periodic && master.iter().any(|&v| v.abs() > 0.01);
        if has_trims && busy && score >= 0.9 {
            // The trims must leave the decoded signal exactly where the master is (where the
            // correlation can tell: SBR regenerates noise-like content, which does not
            // correlate sample by sample).
            assert_eq!(
                lag,
                0,
                "{}: decoded signal is {lag} samples off its master",
                name(&path)
            );
        }
        rows.push(format!(
            "{:<26} trims ({s}, {e}) @ {ts} -> drop {} / play {frames} (master {master_frames}); lag {lag} (corr {score:.3})",
            name(&path),
            r.start_trim()
        ));
    }
    for r in &rows {
        eprintln!("{r}");
    }
    assert!(!rows.is_empty());
}

// ---------------------------------------------------------------------------------- seek

#[test]
#[ignore = "needs LJ_AAC_FIXTURES, see make-fixtures.sh"]
fn seek_lands_exactly_and_matches_a_straight_decode() {
    let dir = corpus();
    let (mut exact, mut noisy) = (0, 0);
    let mut bounded: BTreeMap<String, (usize, f64)> = BTreeMap::new();
    for path in streams(&dir) {
        let (straight, mut r) = decode_play(&path);
        let ch = r.channels();
        let total = r.total_frames();
        let rate = r.sample_rate() as u64;
        let exact_expected = !r.sbr() && !r.noise_substituted();
        // AAC-LC with noise substitution: other noise after a seek, and nothing else may differ.
        // The energy of what follows does not test that: near a track's end it can be one frame's
        // noise (sig_sweep_lc.m4a, 116290: 0.50 to 1.19 of a straight decode's over 1000 seeks).
        // src/reader/noise_seek_tests.rs gives the seek the straight decode's noise and asks for
        // the same bits; here only the positions are checked.
        let noise_only = !r.sbr() && r.noise_substituted();
        let mut seeds = 0x51u64;
        let mut positions = vec![
            0,
            1,
            1000,
            total / 3,
            total / 2 + 517,
            total.saturating_sub(1),
            total.saturating_sub(300),
        ];
        for _ in 0..3 {
            seeds = seeds
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            positions.push((seeds >> 33) % total.max(1));
        }
        let mut buf = Vec::new();
        for &p in &positions {
            let p = p.min(total);
            assert_eq!(r.seek_frame(p).unwrap(), p, "{}", name(&path));
            let mut got = Vec::new();
            let mut at = p;
            while let Some(b) = r.read_block(&mut buf).unwrap() {
                assert_eq!(b.start, at, "{}: seek to {p}", name(&path));
                at += b.frames as u64;
                got.extend_from_slice(&buf);
                if got.len() as u64 >= 2 * rate * ch as u64 {
                    break;
                }
            }
            if got.is_empty() {
                assert!(p >= total, "{}: nothing after a seek to {p}", name(&path));
                continue;
            }
            let want = &straight[p as usize * ch..p as usize * ch + got.len()];
            if exact_expected {
                assert!(
                    got == want,
                    "{}: seek to {p} differs from a straight decode",
                    name(&path)
                );
                exact += 1;
                continue;
            }
            if noise_only {
                noisy += 1;
                continue;
            }
            // SBR: the noise generators run on through the stream and SBR waits for its next
            // header after a reset, so the output after a seek is held to the energy of a
            // straight decode (the phone's own test bound, 0.8..1.25, over what was read) and
            // its signal-to-difference ratio is reported.
            let (mut sd, mut sw, mut sg) = (0.0f64, 0.0f64, 0.0f64);
            for (a, b) in got.iter().zip(want.iter()) {
                sd += (*a as f64 - *b as f64).powi(2);
                sw += (*b as f64).powi(2);
                sg += (*a as f64).powi(2);
            }
            if sw > 1e-6 * got.len() as f64 * 1e-3 && got.len() > 4096 * ch {
                let ratio = sg / sw;
                assert!(
                    (0.8..=1.25).contains(&ratio),
                    "{}: energy ratio {ratio} after a seek to {p}",
                    name(&path)
                );
                let snr = if sd == 0.0 {
                    300.0
                } else {
                    10.0 * (sw / sd).log10()
                };
                let e = bounded.entry(category(&path)).or_insert((0, f64::MAX));
                e.0 += 1;
                e.1 = e.1.min(snr);
            }
        }
        // The Decoder trait: milliseconds, and an exact duration.
        let mut d = AacDecoder::new(open_reader(&path).unwrap());
        let ms = d.duration_ms().unwrap();
        assert_eq!(ms, (total * 1000 + rate / 2) / rate, "{}", name(&path));
        let to = d.seek(ms / 2).unwrap();
        assert!(to.abs_diff(ms / 2) <= 1, "{}", name(&path));
    }
    eprintln!("seek: {exact} seeks bit-identical with a straight decode");
    eprintln!("seek: {noisy} seeks in AAC-LC with noise substitution: positions only");
    for (c, (n, snr)) in &bounded {
        eprintln!("seek: {c}: {n} seeks bounded, worst signal-to-difference {snr:.1} dB");
    }
    assert!(exact > 0);
}

// ------------------------------------------------------------------------------- damage

fn damage(data: &[u8], seed: &mut u64) -> Vec<u8> {
    let mut next = || {
        *seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (*seed >> 33) as usize
    };
    let mut d = data.to_vec();
    match next() % 6 {
        0 => {
            for _ in 0..1 + next() % 40 {
                let i = next() % d.len();
                d[i] ^= 1 << (next() % 8);
            }
        }
        1 => {
            let i = next() % d.len();
            let n = (next() % 2000).min(d.len() - i);
            d[i..i + n].fill(0);
        }
        2 => d.truncate(next() % d.len()),
        3 => {
            let i = next() % d.len();
            let n = (next() % 3000).min(d.len() - i);
            let copy = d[i..i + n].to_vec();
            let at = next() % d.len();
            d.splice(at..at, copy);
        }
        4 => {
            for _ in 0..1 + next() % 8 {
                let i = next() % d.len();
                let n = (next() % 64).min(d.len() - i);
                for b in &mut d[i..i + n] {
                    *b = next() as u8;
                }
            }
        }
        _ => {
            let i = next() % d.len();
            let n = (next() % 500).min(d.len() - i);
            d.drain(i..i + n);
        }
    }
    d
}

#[test]
#[ignore = "needs LJ_AAC_FIXTURES, see make-fixtures.sh"]
fn thousands_of_damaged_files_never_panic_hang_or_give_nan() {
    let dir = corpus();
    let per_file = if cfg!(debug_assertions) { 60 } else { 700 };
    let bases = [
        "lc_44100_2.m4a",
        "lc_adts.aac",
        "lc_frag.mp4",
        "fdklc_adts_crc.aac",
        "applehe_44100.m4a",
        "applehev2_44100.m4a",
        "applehev2_adts.aac",
        "applelc_mono.m4a",
    ];
    let (mut variants, mut refused, mut opened, mut decode_errors) = (0, 0, 0, 0);
    let mut seed = 0x5eed_u64;
    for b in bases {
        let Ok(data) = fs::read(dir.join(b)) else {
            continue;
        };
        for _ in 0..per_file {
            let bad = damage(&data, &mut seed);
            variants += 1;
            let outcome = catch_unwind(AssertUnwindSafe(|| -> (bool, bool) {
                let mut r = match reader_from(Cursor::new(bad)) {
                    Ok(r) => r,
                    Err(_) => return (false, false),
                };
                let limit = (r.packet_count() as u64 + 10) * 4;
                let mut buf = Vec::new();
                let mut blocks = 0u64;
                let mut total = 0u64;
                loop {
                    match r.read_block(&mut buf) {
                        Ok(Some(f)) => {
                            assert!(buf.iter().all(|v| v.is_finite()), "not finite");
                            total += f.frames as u64;
                        }
                        Ok(None) => break,
                        Err(_) => return (true, true),
                    }
                    blocks += 1;
                    assert!(blocks <= limit, "does not end");
                }
                assert!(total <= r.total_frames());
                // A seek into the damage must work too.
                if r.total_frames() > 0 {
                    r.seek_frame(r.total_frames() / 2).unwrap();
                    let _ = r.read_block(&mut buf);
                }
                (true, false)
            }));
            match outcome {
                Ok((true, err)) => {
                    opened += 1;
                    decode_errors += err as usize;
                }
                Ok((false, _)) => refused += 1,
                Err(_) => panic!("{b}: a damaged variant panicked (seed state {seed:#x})"),
            }
        }
    }
    eprintln!(
        "damage: {variants} variants of {} files: {opened} opened ({decode_errors} ended in an error), {refused} refused at open; no panic, no hang, every sample finite",
        bases.len()
    );
    assert!(variants > 0);
}

// -------------------------------------------------------------------------------- speed

#[test]
#[ignore = "needs LJ_AAC_FIXTURES, see make-fixtures.sh"]
fn speed() {
    let dir = corpus();
    for file in ["long_lc.m4a", "applehev2_long.m4a"] {
        let path = dir.join(file);
        if !path.exists() {
            eprintln!("speed: {file} missing");
            continue;
        }
        let mut d = lj_codec_aac::open(&path).unwrap();
        let rate = d.format().sample_rate as f64;
        let ch = d.format().channels as usize;
        let mut buf = Vec::new();
        let start = Instant::now();
        let mut frames = 0usize;
        loop {
            let n = d.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            assert_eq!(buf.len(), n * ch);
            frames += n;
        }
        let secs = start.elapsed().as_secs_f64();
        let audio = frames as f64 / rate;
        eprintln!(
            "speed: {file}: {audio:.1} s of audio in {secs:.3} s = {:.0}x realtime ({})",
            audio / secs,
            if cfg!(debug_assertions) {
                "debug build"
            } else {
                "release build"
            }
        );
        assert!(audio > 290.0);
    }
}

// ------------------------------------------------------------------------- other formats

#[test]
#[ignore = "needs LJ_AAC_FIXTURES, see make-fixtures.sh"]
fn other_formats_are_not_ours_and_refused_aac_says_why() {
    let dir = corpus();
    let mut n = 0;
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let file = name(&path);
        if file.ends_with(".wav") || file.starts_with("other_") {
            let e = lj_codec_aac::open(&path)
                .err()
                .unwrap_or_else(|| panic!("{file} opened"));
            assert!(lj_codec_aac::is_not_our_format(&e), "{file}: {e}");
            assert!(!lj_codec_aac::sniff(&path).unwrap());
            n += 1;
        } else if file.starts_with("refused_") {
            let e = lj_codec_aac::open(&path)
                .err()
                .unwrap_or_else(|| panic!("{file} opened"));
            assert!(!lj_codec_aac::is_not_our_format(&e), "{file}: {e}");
            assert!(matches!(e, lj_core::Error::Unsupported(_)), "{file}: {e}");
            eprintln!("refused: {file}: {e}");
            n += 1;
        }
    }
    for path in streams(&dir) {
        assert!(lj_codec_aac::sniff(&path).unwrap(), "{}", name(&path));
    }
    assert!(n > 0);
}

// ------------------------------------------------------------- the phone repo's golden files

fn golden() -> PathBuf {
    env_path("LJ_AAC_GOLDEN")
}

/// The phone's int16 conversion (lj_aac_jni.cpp): lrintf(v * 32768), clamped.
fn to_i16(v: f32) -> i16 {
    let x = (v * 32768.0).round_ties_even();
    x.clamp(-32768.0, 32767.0) as i16
}

fn assert_close(pcm: &[u8], ours: &[f32], what: &str) {
    let want: Vec<i16> = pcm
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| i16::from_le_bytes(*c))
        .collect();
    assert_eq!(want.len(), ours.len(), "{what}: length");
    let worst = want
        .iter()
        .zip(ours)
        .map(|(w, o)| (*w as i32 - to_i16(*o) as i32).abs())
        .max()
        .unwrap();
    assert!(worst <= 1, "{what}: off by {worst}");
}

#[test]
#[ignore = "needs LJ_AAC_GOLDEN, the phone tests' files"]
fn the_phone_tests_golden_pcm_is_matched() {
    let g = golden();
    for (file, rate, channels) in [
        ("lc", 44100, 2),
        ("lc_apple", 44100, 2),
        ("he", 44100, 2),
        ("hev2", 44100, 2),
    ] {
        let path = g.join(format!("{file}.m4a"));
        let (raw, r, c, errors) = decode_raw(&path);
        assert_eq!((r, c, errors), (rate, channels, 0), "{file}");
        assert_close(
            &fs::read(g.join(format!("{file}.pcm"))).unwrap(),
            &raw,
            file,
        );
    }
    // thePrimingTheEncoderWroteStaysNamedForThePlayerToCut: 2112 of priming and some padding.
    let r = open_reader(&g.join("lc_apple.m4a")).unwrap();
    let ((start, end), _) = r.gapless_trims();
    assert_eq!(start, 2112);
    assert!(end > 0);
    assert_eq!(r.start_trim(), 2112);
}

#[test]
#[ignore = "needs LJ_AAC_GOLDEN, the phone tests' files"]
fn a_stream_that_does_not_name_its_high_band_is_recognised_by_its_first_packet() {
    let g = golden();
    let mut r = open_reader(&g.join("hev2.m4a")).unwrap();
    let mut d = FrameDecoder::new();
    assert!(d.configure(&[0x13, 0x88]), "plain LC 22.05 kHz mono");
    assert!(
        !d.format_known(),
        "nothing is known before the first packet"
    );
    let mut pcm = vec![0.0f32; MAX_OUTPUT];
    assert!(d.decode(&[0xff; 64], &mut pcm).is_err());
    assert!(!d.format_known(), "a damaged packet settles nothing");
    let mut all = Vec::new();
    let mut p = Vec::new();
    for i in 0..r.packet_count() {
        r.packet_payload(i, &mut p).unwrap();
        d.decode(&p, &mut pcm).unwrap();
        assert!(d.format_known());
        assert_eq!((d.sample_rate(), d.channels()), (44100, 2));
        all.extend_from_slice(&pcm[..d.frame_samples() * 2]);
    }
    assert_close(
        &fs::read(g.join("hev2.pcm")).unwrap(),
        &all,
        "hev2 with an implicit config",
    );
}

#[test]
#[ignore = "needs LJ_AAC_GOLDEN, the phone tests' files"]
fn a_damaged_packet_is_a_frame_of_silence_and_the_next_ones_play() {
    let g = golden();
    let mut r = open_reader(&g.join("lc.m4a")).unwrap();
    let mut d = FrameDecoder::new();
    assert!(d.configure(r.audio_specific_config()));
    let mut pcm = vec![0.0f32; MAX_OUTPUT];
    let mut p = Vec::new();
    r.packet_payload(0, &mut p).unwrap();
    assert!(d.decode(&p, &mut pcm).is_ok());
    let broken = vec![0xffu8; p.len()];
    assert!(d.decode(&broken, &mut pcm).is_err());
    assert!(pcm[..2048].iter().all(|&v| v == 0.0));
    let mut loud = false;
    for i in 1..r.packet_count() {
        r.packet_payload(i, &mut p).unwrap();
        assert!(d.decode(&p, &mut pcm).is_ok());
        loud |= pcm[..2048].iter().any(|v| v.abs() > 0.01);
    }
    assert!(loud);
}
