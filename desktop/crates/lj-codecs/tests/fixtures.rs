// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tests over the corpus `make-fixtures.sh` generates. Skipped (passing) when `LJ_CODEC_FIXTURES`
//! is not set. Every sample is compared bit for bit with the reference next to each file.

use std::fs;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::Instant;

use lj_codecs::flac::FlacReader;
use lj_codecs::oggflac::OggFlacReader;
use lj_codecs::pcm::{Encoding, PcmReader};
use lj_codecs::{aiff, wav, Format};

fn corpus() -> Option<PathBuf> {
    let dir = std::env::var_os("LJ_CODEC_FIXTURES")?;
    Some(PathBuf::from(dir))
}

fn files(dir: &Path, exts: &[&str]) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .expect("fixture dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| exts.contains(&e))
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

/// The reference samples of a FLAC-family file, at the stream's own bit depth.
fn flac_reference(path: &Path, bits: u32) -> Vec<i32> {
    let raw = with_ext(path, "raw");
    if let Ok(b) = fs::read(&raw) {
        let n = bits.div_ceil(8) as usize;
        return b
            .chunks_exact(n)
            .map(|c| {
                let mut v = [0u8; 4];
                v[4 - n..].copy_from_slice(c);
                i32::from_le_bytes(v) >> (32 - 8 * n)
            })
            .collect();
    }
    let s32 = fs::read(with_ext(path, "s32")).expect("reference .raw or .s32");
    s32.as_chunks::<4>()
        .0
        .iter()
        .map(|c| i32::from_le_bytes(*c) >> (32 - bits))
        .collect()
}

/// Shared shape of the two FLAC readers, for the tests.
trait IntReader {
    fn block(&mut self, out: &mut Vec<i32>) -> usize;
    fn seek(&mut self, s: u64) -> u64;
    fn bits(&self) -> u32;
    fn channels(&self) -> usize;
    fn total(&self) -> Option<u64>;
    fn md5_ok(&self) -> Option<bool>;
    fn md5_stored(&self) -> bool;
    fn damaged(&self) -> u64;
}

macro_rules! int_reader {
    ($t:ty) => {
        impl IntReader for $t {
            fn block(&mut self, out: &mut Vec<i32>) -> usize {
                self.read_block(out).expect("read")
            }
            fn seek(&mut self, s: u64) -> u64 {
                self.seek_sample(s).expect("seek")
            }
            fn bits(&self) -> u32 {
                self.info().bits_per_sample
            }
            fn channels(&self) -> usize {
                self.info().channels as usize
            }
            fn total(&self) -> Option<u64> {
                self.total_samples()
            }
            fn md5_ok(&self) -> Option<bool> {
                self.md5_ok()
            }
            fn md5_stored(&self) -> bool {
                self.info().md5 != [0; 16]
            }
            fn damaged(&self) -> u64 {
                self.damaged_frames()
            }
        }
    };
}
int_reader!(FlacReader<fs::File>);
int_reader!(OggFlacReader<fs::File>);

fn open_int(path: &Path) -> Box<dyn IntReader> {
    if path.extension().is_some_and(|e| e == "oga") {
        Box::new(OggFlacReader::open(path).expect("open ogg flac"))
    } else {
        Box::new(FlacReader::open(path).expect("open flac"))
    }
}

fn check_flac_file(path: &Path) {
    let name = path.file_name().unwrap().to_string_lossy().to_string();
    let mut r = open_int(path);
    let want = flac_reference(path, r.bits());
    let ch = r.channels();
    let mut got = Vec::with_capacity(want.len());
    let mut buf = Vec::new();
    while r.block(&mut buf) > 0 {
        got.extend_from_slice(&buf);
    }
    assert_eq!(r.damaged(), 0, "{name}: damaged frames");
    assert_eq!(got.len(), want.len(), "{name}: sample count");
    if let Some(i) = (0..got.len()).find(|&i| got[i] != want[i]) {
        panic!(
            "{name}: first mismatch at sample {i}: {} vs {}",
            got[i], want[i]
        );
    }
    assert_eq!(
        r.total(),
        Some((want.len() / ch) as u64),
        "{name}: total samples"
    );
    if r.md5_stored() {
        assert_eq!(r.md5_ok(), Some(true), "{name}: MD5");
    } else {
        assert_eq!(r.md5_ok(), None, "{name}: MD5 unset");
    }

    // Seeking: random positions plus the edges, each checked over two blocks.
    let total = (want.len() / ch) as u64;
    let mut rng = Rng(total ^ 0x9E37_79B9);
    let mut targets: Vec<u64> = (0..25).map(|_| rng.below(total)).collect();
    targets.extend([0, 1, total.saturating_sub(1), total, total + 10]);
    for t in targets {
        let landed = r.seek(t);
        assert_eq!(landed, t.min(total), "{name}: seek to {t}");
        let mut seen = Vec::new();
        for _ in 0..2 {
            if r.block(&mut buf) == 0 {
                break;
            }
            seen.extend_from_slice(&buf);
        }
        let start = (t.min(total) as usize) * ch;
        let end = (start + seen.len()).min(want.len());
        assert_eq!(seen.len(), end - start, "{name}: length after seek to {t}");
        assert!(
            seen[..] == want[start..end],
            "{name}: samples after seek to {t}"
        );
    }
}

#[test]
fn flac_and_ogg_flac_bit_exact_md5_and_seeking() {
    let Some(dir) = corpus() else {
        eprintln!("LJ_CODEC_FIXTURES not set: skipped");
        return;
    };
    let list = files(&dir, &["flac", "oga"]);
    let list: Vec<_> = list
        .into_iter()
        .filter(|p| {
            !p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("speed_")
        })
        .collect();
    assert!(
        list.len() >= 40,
        "corpus looks incomplete: {} files",
        list.len()
    );
    for p in &list {
        check_flac_file(p);
    }
    eprintln!(
        "{} FLAC/Ogg FLAC files bit-exact, MD5 and seeks checked",
        list.len()
    );
}

fn pcm_reader(path: &Path) -> PcmReader<fs::File> {
    match lj_codecs::sniff(path).expect("sniff") {
        Format::Wav => wav::open_reader(path).expect("open wav"),
        Format::Aiff => aiff::open_reader(path).expect("open aiff"),
        f => panic!("{path:?}: unexpected format {f:?}"),
    }
}

fn read_ref<T>(path: &Path, ext: &str, n: usize, f: impl Fn(&[u8]) -> T) -> Option<Vec<T>> {
    fs::read(with_ext(path, ext))
        .ok()
        .map(|b| b.chunks_exact(n).map(f).collect())
}

#[test]
fn wav_and_aiff_bit_exact_and_seeking() {
    let Some(dir) = corpus() else {
        eprintln!("LJ_CODEC_FIXTURES not set: skipped");
        return;
    };
    let list = files(&dir, &["wav", "aiff", "aif", "aifc"]);
    assert!(list.len() >= 20, "corpus looks incomplete");
    for path in &list {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let mut r = pcm_reader(path);
        let ch = r.layout().channels as usize;
        let enc = r.layout().encoding;
        let total = r.total_frames();
        if let Some(want) = read_ref(path, "s32", 4, |c| {
            i32::from_le_bytes([c[0], c[1], c[2], c[3]])
        }) {
            let shift = 32 - enc.int_bits();
            let mut got = Vec::new();
            let mut buf = Vec::new();
            while r.read_i32(&mut buf, 3000).unwrap() > 0 {
                got.extend(buf.iter().map(|&v| v << shift));
            }
            assert_eq!(got.len(), want.len(), "{name}: sample count");
            assert!(got == want, "{name}: samples differ");
            assert_eq!(total as usize * ch, want.len(), "{name}: total frames");
            let mut rng = Rng(want.len() as u64);
            for _ in 0..20 {
                let t = rng.below(total + 5);
                let landed = r.seek_frame(t).unwrap();
                assert_eq!(landed, t.min(total));
                r.read_i32(&mut buf, 500).unwrap();
                let s = landed as usize * ch;
                let g: Vec<i32> = buf.iter().map(|&v| v << shift).collect();
                assert!(g[..] == want[s..s + g.len()], "{name}: after seek to {t}");
            }
        } else if let Some(want) = read_ref(path, "f32", 4, |c| {
            f32::from_le_bytes([c[0], c[1], c[2], c[3]])
        }) {
            let mut got = Vec::new();
            let mut buf = Vec::new();
            while r.read_f32(&mut buf, 3000).unwrap() > 0 {
                got.extend_from_slice(&buf);
            }
            assert_eq!(got.len(), want.len(), "{name}");
            assert!(
                got.iter()
                    .zip(&want)
                    .all(|(a, b)| a.to_bits() == b.to_bits()),
                "{name}"
            );
        } else if let Some(want) = read_ref(path, "f64", 8, |c| {
            f64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]])
        }) {
            assert!(matches!(enc, Encoding::F64 { .. }), "{name}");
            let mut got = Vec::new();
            let mut buf = Vec::new();
            while r.read_f64(&mut buf, 3000).unwrap() > 0 {
                got.extend_from_slice(&buf);
            }
            assert_eq!(got.len(), want.len(), "{name}");
            assert!(
                got.iter()
                    .zip(&want)
                    .all(|(a, b)| a.to_bits() == b.to_bits()),
                "{name}"
            );
        } else {
            panic!("{name}: no reference");
        }
    }
    eprintln!("{} WAV/AIFF files bit-exact", list.len());
}

#[test]
fn decoder_trait_matches_integer_output() {
    let Some(dir) = corpus() else {
        eprintln!("LJ_CODEC_FIXTURES not set: skipped");
        return;
    };
    for path in files(&dir, &["flac", "oga", "wav", "aiff"]) {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if name.starts_with("speed_") {
            continue;
        }
        let mut d = lj_codecs::open(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
        let fmt = d.format();
        let mut out = Vec::new();
        let mut frames = 0u64;
        let mut peak = 0f32;
        loop {
            let n = d.read(&mut out).unwrap();
            if n == 0 {
                break;
            }
            assert_eq!(out.len(), n * fmt.channels as usize, "{name}");
            peak = out.iter().fold(peak, |m, &v| m.max(v.abs()));
            frames += n as u64;
        }
        assert!(peak <= 1.0, "{name}: peak {peak}");
        let dur = d.duration_ms().expect("duration");
        let expect = (frames * 1000 + fmt.sample_rate as u64 / 2) / fmt.sample_rate as u64;
        assert_eq!(dur, expect, "{name}: duration");
        // Seek by time and land within a millisecond.
        for ms in [0, dur / 3, dur / 2, dur.saturating_sub(1)] {
            let landed = d.seek(ms).unwrap();
            assert!(
                landed.abs_diff(ms) <= 1,
                "{name}: seek {ms} landed {landed}"
            );
        }
    }
}

#[test]
fn sniffing_ignores_the_file_name() {
    let Some(dir) = corpus() else {
        eprintln!("LJ_CODEC_FIXTURES not set: skipped");
        return;
    };
    let tmp = std::env::temp_dir().join(format!("ljcodecs-sniff-{}", std::process::id()));
    fs::create_dir_all(&tmp).unwrap();
    let cases = [
        ("flac_s16_44k_st_sweep_l5.flac", "song.wav", Format::Flac),
        ("flac_id3v2_prefix.flac", "song.mp3", Format::Flac),
        ("wav_s16_44k_st.wav", "song.flac", Format::Wav),
        ("aifc_sowt_44k_st.aiff", "song", Format::Aiff),
        ("ogg_s16_sweep.oga", "song.ogg", Format::OggFlac),
    ];
    for (src, dst, fmt) in cases {
        let to = tmp.join(dst);
        fs::copy(dir.join(src), &to).unwrap();
        assert_eq!(lj_codecs::sniff(&to).unwrap(), fmt, "{src}");
        assert!(lj_codecs::open(&to).is_ok());
    }
    // Not ours: an MPEG audio frame header, and a text file.
    let mp3 = tmp.join("x.flac");
    fs::write(&mp3, [0xFFu8, 0xFB, 0x90, 0x64, 0, 0, 0, 0]).unwrap();
    let Err(e) = lj_codecs::open(&mp3) else {
        panic!("mp3 bytes accepted");
    };
    assert!(lj_codecs::is_not_our_format(&e));
    fs::remove_dir_all(&tmp).ok();
}

/// Feeds a damaged copy through the matching reader and drains it; any panic fails the test.
fn survive(bytes: Vec<u8>, kind: &str) {
    let cur = std::io::Cursor::new(bytes);
    let mut out = Vec::new();
    let cap = 50_000_000usize;
    match kind {
        "flac" => {
            if let Ok(mut r) = FlacReader::new(cur) {
                let mut n = 0;
                while let Ok(k) = r.read_block(&mut out) {
                    if k == 0 {
                        break;
                    }
                    n += k;
                    assert!(n < cap, "runaway output");
                }
                let _ = r.seek_sample(12_345);
                let _ = r.read_block(&mut out);
            }
        }
        "oga" => {
            if let Ok(mut r) = OggFlacReader::new(cur) {
                let mut n = 0;
                while let Ok(k) = r.read_block(&mut out) {
                    if k == 0 {
                        break;
                    }
                    n += k;
                    assert!(n < cap, "runaway output");
                }
                let _ = r.seek_sample(12_345);
                let _ = r.read_block(&mut out);
            }
        }
        _ => {
            let r = if kind == "wav" {
                wav::reader_from(cur)
            } else {
                aiff::reader_from(cur)
            };
            if let Ok(mut r) = r {
                let mut f = Vec::new();
                while let Ok(k) = r.read_f32(&mut f, 4096) {
                    if k == 0 {
                        break;
                    }
                }
                let _ = r.seek_frame(1000);
            }
        }
    }
}

#[test]
fn corrupted_corpus_files_never_panic() {
    let Some(dir) = corpus() else {
        eprintln!("LJ_CODEC_FIXTURES not set: skipped");
        return;
    };
    let mut cases = 0;
    let mut slowest = (0f64, String::new());
    for path in files(&dir, &["flac", "oga", "wav", "aiff"]) {
        let data = fs::read(&path).unwrap();
        if data.len() > 3_000_000 {
            continue;
        }
        let kind = path.extension().unwrap().to_str().unwrap().to_string();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let mut rng = Rng(data.len() as u64 | 1);
        let mut variants: Vec<(String, Vec<u8>)> = Vec::new();
        for _ in 0..12 {
            let cut = rng.below(data.len() as u64) as usize;
            variants.push((format!("cut at {cut}"), data[..cut].to_vec()));
        }
        for _ in 0..24 {
            let mut d = data.clone();
            let flips = 1 + rng.below(8);
            // Half the time aim at the header area, where lengths and formats live.
            let span = if rng.below(2) == 0 {
                d.len().min(8192)
            } else {
                d.len()
            };
            for _ in 0..flips {
                let i = rng.below(span as u64) as usize;
                d[i] ^= 1 << rng.below(8);
            }
            variants.push((format!("{flips} flips"), d));
        }
        for (what, d) in variants {
            cases += 1;
            let k = kind.clone();
            let t = Instant::now();
            if catch_unwind(AssertUnwindSafe(|| survive(d, &k))).is_err() {
                panic!("{name}: panicked with {what}");
            }
            let took = t.elapsed().as_secs_f64();
            if took > slowest.0 {
                slowest = (took, format!("{name} {what}"));
            }
        }
    }
    eprintln!(
        "{cases} damaged variants survived; slowest {:.3} s: {}",
        slowest.0, slowest.1
    );
}

#[test]
fn damaged_flac_keeps_its_length() {
    let Some(dir) = corpus() else {
        eprintln!("LJ_CODEC_FIXTURES not set: skipped");
        return;
    };
    let path = dir.join("flac_s16_44k_st_sweep_l5.flac");
    let mut data = fs::read(&path).unwrap();
    let want_len = flac_reference(&path, 16).len();
    let mid = data.len() / 2;
    data[mid] ^= 0x55;
    let mut r = FlacReader::new(std::io::Cursor::new(data)).unwrap();
    let mut n = 0;
    let mut buf = Vec::new();
    while r.read_block(&mut buf).unwrap() > 0 {
        n += buf.len();
    }
    assert!(r.damaged_frames() >= 1);
    assert_eq!(r.md5_ok(), None);
    // The lost frame is replaced by silence, so the timeline is intact.
    assert_eq!(n, want_len);
}

#[test]
#[ignore = "speed measurement; run in release with --ignored --nocapture"]
fn speed_five_minute_flac() {
    let Some(dir) = corpus() else {
        return;
    };
    let path = dir.join("speed_5min.flac");
    let mut best = f64::MAX;
    let mut frames = 0u64;
    let mut rate = 0;
    for _ in 0..5 {
        let t = Instant::now();
        let mut d = lj_codecs::open(&path).unwrap();
        rate = d.format().sample_rate;
        let mut out = Vec::new();
        frames = 0;
        loop {
            let n = d.read(&mut out).unwrap();
            if n == 0 {
                break;
            }
            frames += n as u64;
        }
        best = best.min(t.elapsed().as_secs_f64());
    }
    let audio = frames as f64 / rate as f64;
    eprintln!(
        "Decoder (f32 out, no MD5): {audio:.1} s of audio in {best:.3} s (best of 5): {:.0}x realtime",
        audio / best
    );
    // The integer reader with its MD5 check, as the tests use it.
    let mut best_md5 = f64::MAX;
    for _ in 0..5 {
        let t = Instant::now();
        let mut r = FlacReader::open(&path).unwrap();
        let mut out = Vec::new();
        while r.read_block(&mut out).unwrap() > 0 {}
        assert_eq!(r.md5_ok(), Some(true));
        best_md5 = best_md5.min(t.elapsed().as_secs_f64());
    }
    eprintln!(
        "FlacReader (i32 out, MD5 checked): {best_md5:.3} s: {:.0}x realtime",
        audio / best_md5
    );
}
