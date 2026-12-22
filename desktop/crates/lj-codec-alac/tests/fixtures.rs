// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tests over the corpus `make-fixtures.sh` generates. Ignored: run with `LJ_ALAC_FIXTURES` set
//! and `-- --ignored`, with `--release` for speed; `--nocapture` prints the per-file numbers.

use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::Instant;

use lj_codec_alac::{is_not_our_format, open, open_reader, reader_from, AlacReader, Features};

fn corpus() -> PathBuf {
    PathBuf::from(std::env::var_os("LJ_ALAC_FIXTURES").expect("LJ_ALAC_FIXTURES is not set"))
}

fn name(p: &Path) -> String {
    p.file_name().unwrap().to_string_lossy().into_owned()
}

fn with_ext(p: &Path, ext: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".");
    s.push(ext);
    PathBuf::from(s)
}

fn info(p: &Path) -> Option<BTreeMap<String, String>> {
    let t = fs::read_to_string(with_ext(p, "info")).ok()?;
    Some(
        t.lines()
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    )
}

fn media(dir: &Path) -> Vec<(PathBuf, BTreeMap<String, String>)> {
    let mut v: Vec<_> = fs::read_dir(dir)
        .expect("fixture dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e, "m4a" | "mov" | "mp4" | "caf"))
        })
        .filter_map(|p| info(&p).map(|i| (p, i)))
        .collect();
    v.sort();
    v
}

fn alac_files(dir: &Path) -> Vec<(PathBuf, BTreeMap<String, String>)> {
    media(dir)
        .into_iter()
        .filter(|(p, i)| i["codec"] == "alac" && !name(p).starts_with("speed_"))
        .collect()
}

/// Deterministic pseudo-random numbers (xorshift64*).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

fn add(sum: &mut Features, f: Features) {
    sum.sce += f.sce;
    sum.cpe += f.cpe;
    sum.lfe += f.lfe;
    sum.dse += f.dse;
    sum.fil += f.fil;
    sum.partial += f.partial;
    sum.escape += f.escape;
    sum.shifted += f.shifted;
    sum.matrixed += f.matrixed;
    sum.mode_nonzero += f.mode_nonzero;
    sum.order31 += f.order31;
    sum.max_order = sum.max_order.max(f.max_order);
    sum.silent_channels += f.silent_channels;
    sum.ffmpeg_mean += f.ffmpeg_mean;
}

/// Decodes everything; checks contiguous positions. Returns the integers and the summed features.
fn decode_all<R: std::io::Read + std::io::Seek>(
    r: &mut AlacReader<R>,
) -> (Vec<i32>, Features, usize) {
    let mut all = Vec::new();
    let mut out = Vec::new();
    let mut pos = 0u64;
    let mut feats = Features::default();
    let mut packets = 0;
    while let Some(f) = r.read_i32(&mut out).expect("decode") {
        assert_eq!(f.start, pos, "contiguous positions");
        assert_eq!(out.len(), f.frames * r.channels());
        pos += f.frames as u64;
        all.extend_from_slice(&out);
        add(&mut feats, r.last_features());
        packets += 1;
    }
    (all, feats, packets)
}

/// The master's integers, in the decoder's scale (24-bit references are stored left-justified in
/// 32 bits).
fn reference(p: &Path, depth: u32) -> Vec<i32> {
    let b = fs::read(with_ext(p, "ref")).expect("ref");
    if depth == 16 {
        b.as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes(*c) as i32)
            .collect()
    } else {
        b.as_chunks::<4>()
            .0
            .iter()
            .map(|c| i32::from_le_bytes(*c) >> 8)
            .collect()
    }
}

/// Every ALAC file decodes to exactly the integers it was encoded from (after gapless trimming),
/// with the length the container promises and the length ffmpeg's decoder gives.
#[test]
#[ignore = "needs LJ_ALAC_FIXTURES, files made by tests/make-fixtures.sh"]
fn lossless_against_the_original_pcm() {
    let dir = corpus();
    let mut total = Features::default();
    let mut checked = 0;
    for (p, i) in alac_files(&dir) {
        let n = name(&p);
        let depth: u32 = i["depth"].parse().unwrap();
        let ch: usize = i["channels"].parse().unwrap();
        let rate: u32 = i["rate"].parse().unwrap();
        let frames: u64 = i["frames"].parse().unwrap();
        let skip: usize = i["skip"].parse().unwrap();
        let mut r = open_reader(&p).unwrap_or_else(|e| panic!("{n}: {e}"));
        assert_eq!(r.channels(), ch, "{n}");
        assert_eq!(r.sample_rate(), rate, "{n}");
        assert_eq!(r.bit_depth(), depth, "{n}");
        assert_eq!(r.total_frames(), frames, "{n}: total_frames");
        let cfg = *r.config();
        let (got, feats, packets) = decode_all(&mut r);
        assert_eq!(got.len() as u64, frames * ch as u64, "{n}: decoded length");
        let want = reference(&p, depth);
        let want = &want[skip * ch..skip * ch + got.len()];
        if got != want {
            let k = got.iter().zip(want).position(|(a, b)| a != b).unwrap();
            panic!(
                "{n}: not lossless at sample {} channel {}: got {} want {}",
                k / ch,
                k % ch,
                got[k],
                want[k]
            );
        }
        if i["ffcount"] != "skip" {
            assert_eq!(
                i["ffcount"].parse::<u64>().unwrap(),
                frames,
                "{n}: ffmpeg's length"
            );
        }
        eprintln!(
            "{n}: {frames} frames x {ch} ch, {depth} bit, {rate} Hz, frame {} kb {} mb {} pb {}, {packets} packets, {feats:?}",
            cfg.frame_length, cfg.kb, cfg.mb, cfg.pb
        );
        add(&mut total, feats);
        checked += 1;
    }
    eprintln!("{checked} files lossless; features over the corpus: {total:?}");
    assert!(checked > 100);
}

/// After a seek the samples are exactly those of a straight decode, at many positions.
#[test]
#[ignore = "needs LJ_ALAC_FIXTURES, files made by tests/make-fixtures.sh"]
fn seek_matches_straight_decode() {
    let dir = corpus();
    let mut seeks = 0;
    for (p, _) in alac_files(&dir) {
        let n = name(&p);
        let mut r = open_reader(&p).unwrap();
        let ch = r.channels();
        let (all, ..) = decode_all(&mut r);
        let total = r.total_frames();
        let mut rng = Rng(n.len() as u64 * 7919 + 1);
        let mut targets = vec![0, 1, total.saturating_sub(1), total, total + 100];
        for t in [100, 4095, 4096, 4097, 8191, 8192] {
            targets.push(t.min(total));
            targets.push(total.saturating_sub(t));
        }
        targets.extend((0..12).map(|_| rng.below(total.max(1))));
        let mut out = Vec::new();
        for t in targets {
            let landed = r.seek_frame(t).unwrap();
            assert_eq!(landed, t.min(total), "{n}: seek {t}");
            let mut got = Vec::new();
            while got.len() < 5000 * ch {
                match r.read_i32(&mut out).unwrap() {
                    Some(f) => {
                        assert_eq!(f.start, landed + (got.len() / ch) as u64, "{n}: seek {t}");
                        got.extend_from_slice(&out);
                    }
                    None => break,
                }
            }
            let s = landed as usize * ch;
            let end = (s + got.len()).min(all.len());
            assert_eq!(got.len(), end - s, "{n}: seek {t}: length");
            assert_eq!(got[..], all[s..end], "{n}: seek {t}: samples differ");
            seeks += 1;
        }
    }
    eprintln!("{seeks} seeks matched");
    assert!(seeks > 1000);
}

/// The `lj_core::Decoder` face, and "not our format" for other content.
#[test]
#[ignore = "needs LJ_ALAC_FIXTURES, files made by tests/make-fixtures.sh"]
fn decoder_trait_and_sniffing() {
    let dir = corpus();
    let p = dir.join("music_44_2_16_cl2.m4a");
    let mut d = open(&p).unwrap();
    assert_eq!(d.format().sample_rate, 44100);
    assert_eq!(d.format().channels, 2);
    assert_eq!(d.duration_ms(), Some(4000));
    assert_eq!(d.seek(1234).unwrap(), 1234);
    let mut out = Vec::new();
    let k = d.read(&mut out).unwrap();
    assert!(k > 0);
    // f32 is integer / 32768: the first frame after the seek, from the reference.
    let want = reference(&p, 16);
    let s = (1234 * 44100 / 1000) * 2;
    assert_eq!(out[0], want[s] as f32 / 32768.0);
    assert_eq!(out[1], want[s + 1] as f32 / 32768.0);
    assert_eq!(d.seek(99_000).unwrap(), 4000);
    assert_eq!(d.read(&mut out).unwrap(), 0);

    let mut others = 0;
    for (p, i) in media(&dir) {
        if i["codec"] == "alac" {
            continue;
        }
        match open(&p) {
            Err(e) => assert!(is_not_our_format(&e), "{}: {e}", name(&p)),
            Ok(_) => panic!("{} opened", name(&p)),
        }
        others += 1;
    }
    for other in [
        "music_44_2_16_cl2.m4a.ref",
        "music_44_2_16_cl2.m4a.info",
        "m_music_44_2_16.wav",
    ] {
        match open(&dir.join(other)) {
            Err(e) => assert!(is_not_our_format(&e), "{other}: {e}"),
            Ok(_) => panic!("{other} opened"),
        }
    }
    assert!(others >= 8);
}

/// Decodes a damaged copy; it must neither panic nor run away. False on a panic.
fn survive(data: Vec<u8>, limit: u64) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        let Ok(mut r) = reader_from(Cursor::new(data)) else {
            return;
        };
        let mut out = Vec::new();
        let mut n = 0u64;
        while let Ok(Some(f)) = r.read_i32(&mut out) {
            n += f.frames as u64;
            assert!(n <= limit, "runaway output");
        }
        let _ = r.seek_frame(n / 2);
        let _ = r.read_i32(&mut out);
    }))
    .is_ok()
}

/// Truncations, bit flips and runs of random bytes, half of them in the first 4 KiB (where
/// `moov` is for faststart files) or the last 4 KiB (where it is otherwise).
#[test]
#[ignore = "needs LJ_ALAC_FIXTURES, files made by tests/make-fixtures.sh"]
fn damaged_files_never_panic() {
    let dir = corpus();
    let mut variants = 0;
    let mut failed = Vec::new();
    let start = Instant::now();
    let files: Vec<_> = alac_files(&dir)
        .into_iter()
        .filter(|(p, _)| fs::metadata(p).unwrap().len() < 1_500_000)
        .collect();
    for (p, i) in &files {
        let n = name(p);
        let data = fs::read(p).unwrap();
        let len = data.len() as u64;
        let frames: u64 = i["frames"].parse().unwrap();
        let limit = frames + 1_000_000;
        let mut rng = Rng(len ^ 0x5DEE_CE66);
        for k in 0..40 {
            let mut d = data.clone();
            if k < 6 {
                d.truncate(rng.below(len) as usize);
            } else {
                let area = match k % 3 {
                    0 => (0, len.min(4096)),
                    1 => (len.saturating_sub(4096), len),
                    _ => (0, len),
                };
                for _ in 0..1 + rng.below(8) {
                    let at = (area.0 + rng.below(area.1 - area.0)) as usize;
                    match rng.below(3) {
                        0 => d[at] ^= 1 << rng.below(8),
                        1 => d[at] = rng.next() as u8,
                        _ => {
                            let end = (at + 1 + rng.below(32) as usize).min(d.len());
                            for b in &mut d[at..end] {
                                *b = rng.next() as u8;
                            }
                        }
                    }
                }
            }
            variants += 1;
            if !survive(d, limit) {
                failed.push(format!("{n} variant {k}"));
            }
        }
    }
    eprintln!(
        "{variants} damaged variants of {} files in {:.1} s",
        files.len(),
        start.elapsed().as_secs_f64()
    );
    assert!(failed.is_empty(), "panics: {failed:?}");
    assert!(variants >= 3000);
}

/// Decoding speed in multiples of real time.
#[test]
#[ignore = "needs LJ_ALAC_FIXTURES, files made by tests/make-fixtures.sh"]
fn speed() {
    let dir = corpus();
    for f in ["speed_44_2_16.m4a", "speed_96_2_24.m4a"] {
        let p = dir.join(f);
        if !p.exists() {
            continue;
        }
        let i = info(&p).unwrap();
        let rate: f64 = i["rate"].parse().unwrap();
        let frames: u64 = i["frames"].parse().unwrap();
        let mut best = f64::MAX;
        for _ in 0..3 {
            let t = Instant::now();
            let mut d = open(&p).unwrap();
            let mut out = Vec::new();
            let mut n = 0u64;
            loop {
                let k = d.read(&mut out).unwrap();
                if k == 0 {
                    break;
                }
                n += k as u64;
            }
            assert_eq!(n, frames, "{f}");
            best = best.min(t.elapsed().as_secs_f64());
        }
        let secs = frames as f64 / rate;
        eprintln!(
            "{f}: {secs:.0} s of audio in {best:.3} s = {:.0}x real time (f32 output, best of 3)",
            secs / best
        );
    }
}
