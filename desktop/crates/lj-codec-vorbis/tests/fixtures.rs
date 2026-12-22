// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tests over the corpus `make-fixtures.sh` generates. Ignored unless
//! asked for (`-- --ignored`, with `LJ_VORBIS_FIXTURES`). Run them with `--release` for speed;
//! `--nocapture` prints the per-file numbers.

use std::fs;
use std::io::Cursor;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::Instant;

use lj_codec_vorbis::{is_not_our_format, open, output_channel_order, VorbisReader};

fn corpus() -> PathBuf {
    PathBuf::from(std::env::var_os("LJ_VORBIS_FIXTURES").expect("LJ_VORBIS_FIXTURES is not set"))
}

fn ogg_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .expect("fixture dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "ogg"))
        .filter(|p| !name(p).starts_with("speed_"))
        .collect();
    v.sort();
    v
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

fn read_s16(p: &Path) -> Option<Vec<i16>> {
    let b = fs::read(p).ok()?;
    Some(
        b.as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes(*c))
            .collect(),
    )
}

/// Decodes a whole file; checks that block positions are contiguous from 0. A chained link
/// that cannot be played ends decoding with an error, returned as the second value.
fn decode_bytes(data: Vec<u8>) -> (Vec<f32>, Option<String>, u64, usize) {
    let mut r = VorbisReader::new(Cursor::new(data)).expect("open");
    let ch = r.info().channels as usize;
    let total = r.total_frames();
    let mut all = Vec::new();
    let mut out = Vec::new();
    let mut pos = 0u64;
    let err = loop {
        match r.read_frames(&mut out) {
            Ok(Some(f)) => {
                assert_eq!(f.start, pos, "contiguous positions");
                assert_eq!(out.len(), f.frames * ch);
                pos += f.frames as u64;
                all.extend_from_slice(&out);
            }
            Ok(None) => break None,
            Err(e) => break Some(e.to_string()),
        }
    };
    (all, err, total, ch)
}

fn decode(p: &Path) -> (Vec<f32>, Option<String>, u64, usize) {
    decode_bytes(fs::read(p).unwrap())
}

const RMS_LIMIT: f64 = 8.809_8e-6; // 2^-15 / sqrt(12)
const MAX_LIMIT: f64 = 1.0 / 16384.0; // 2^-14

/// Every file against both references: ffmpeg's float decoder (sample values, conventional
/// channel order) and oggdec/libvorbis (exact sample count; values within 16-bit rounding).
#[test]
#[ignore = "needs LJ_VORBIS_FIXTURES, the files make-fixtures.sh makes"]
fn accuracy_and_sample_counts() {
    let dir = corpus();
    let mut worst_rms = (0f64, String::new());
    let mut worst_max = (0f64, String::new());
    let mut checked = 0;
    let mut skipped = 0;
    for p in ogg_files(&dir) {
        let n = name(&p);
        let (got, err, total, ch) = decode(&p);
        let frames = got.len() / ch;
        if n.starts_with("cut_") {
            // A file cut mid-page plays a prefix of the whole file, sample for sample.
            let whole = dir.join(n.trim_start_matches("cut_"));
            let (full, ..) = decode(&whole);
            assert!(err.is_none(), "{n}: {err:?}");
            assert!(!got.is_empty() && got.len() < full.len(), "{n}");
            assert!(
                got.iter()
                    .zip(&full)
                    .all(|(a, b)| a.to_bits() == b.to_bits()),
                "{n}: not a prefix of the whole file's decode"
            );
            assert_eq!(frames as u64, total, "{n}: duration");
            eprintln!("{n}: {frames} of {} frames", full.len() / ch);
            continue;
        }
        if n.starts_with("chain_rate") {
            let e = err.unwrap_or_else(|| panic!("{n}: no error at the format change"));
            eprintln!("{n}: stops with: {e}");
        } else {
            assert!(err.is_none(), "{n}: {err:?}");
        }
        assert_eq!(frames as u64, total, "{n}: total_frames");

        if n.starts_with("nonconf_") {
            // Granules moved against the spec's rules: oggdec keeps the start, we trim it by
            // the granule as for a valid file. The reference is made by hand for that.
            let r = read_f32(&with_ext(&p, "f32")).unwrap();
            assert_eq!(got.len(), r.len(), "{n}: frames");
            let max = got
                .iter()
                .zip(&r)
                .map(|(a, b)| (a - b).abs())
                .fold(0f32, f32::max);
            assert!((max as f64) < MAX_LIMIT, "{n}: max {max}");
            eprintln!("{n}: {frames} frames, max {max:.3e} against the trimmed reference");
            continue;
        }

        // Exact count against libvorbis.
        let s16 = read_s16(&with_ext(&p, "s16")).unwrap_or_else(|| panic!("{n}: .s16"));
        assert_eq!(frames, s16.len() / ch, "{n}: frames vs oggdec");
        // oggdec writes the stream's channel order and rounds to 16 bits.
        let order = output_channel_order(ch);
        let mut worst16 = 0f64;
        for f in 0..frames {
            for (o, &sc) in order.iter().enumerate() {
                let v = got[f * ch + o] as f64 * 32768.0;
                let r = s16[f * ch + sc] as f64;
                if (r == 32767.0 && v >= 32767.0) || (r == -32768.0 && v <= -32768.0) {
                    continue;
                }
                worst16 = worst16.max((v - r).abs());
            }
        }
        assert!(worst16 <= 1.0, "{n}: {worst16} LSB from oggdec");

        // Values against ffmpeg's float decoder, where that decoder agrees with libvorbis.
        // On files from ffmpeg's own experimental encoder it does not (thousands of LSB off
        // oggdec), and libvorbis is the reference implementation, so those files are held to
        // the 16-bit check above only.
        let f32ref = read_f32(&with_ext(&p, "f32")).unwrap_or_else(|| panic!("{n}: .f32"));
        // ffmpeg's count differs from oggdec's on some short files (it does not trim them the
        // same way); the count was checked against oggdec above. Compare what both have.
        if got.len() != f32ref.len() {
            eprintln!(
                "{n}: ffmpeg gives {} frames, oggdec and we {frames}",
                f32ref.len() / ch
            );
        }
        let frames = frames.min(f32ref.len() / ch);
        let mut ff_vs_libvorbis = 0f64;
        for f in 0..frames {
            for (o, &sc) in order.iter().enumerate() {
                let v = f32ref[f * ch + o] as f64 * 32768.0;
                let r = s16[f * ch + sc] as f64;
                if v.abs() < 32767.0 {
                    ff_vs_libvorbis = ff_vs_libvorbis.max((v - r).abs());
                }
            }
        }
        if ff_vs_libvorbis > 1.0 {
            assert!(n.starts_with("ff_native_"), "{n}: references disagree");
            eprintln!(
                "{n}: {frames} frames x {ch} ch, oggdec {worst16:.3} LSB; ffmpeg's decoder is \
                 {ff_vs_libvorbis:.0} LSB off libvorbis here, float check skipped"
            );
            skipped += 1;
            continue;
        }
        let mut sum = 0f64;
        let mut max = 0f64;
        for (&a, &b) in got.iter().zip(&f32ref).take(frames * ch) {
            let d = (a as f64 - b as f64).abs();
            sum += d * d;
            max = max.max(d);
        }
        let rms = (sum / (frames * ch).max(1) as f64).sqrt();
        eprintln!(
            "{n}: {frames} frames x {ch} ch, rms {rms:.3e}, max {max:.3e}, oggdec {worst16:.3} LSB"
        );
        assert!(rms < RMS_LIMIT, "{n}: rms {rms}");
        assert!(max < MAX_LIMIT, "{n}: max {max}");
        if rms > worst_rms.0 {
            worst_rms = (rms, n.clone());
        }
        if max > worst_max.0 {
            worst_max = (max, n.clone());
        }
        checked += 1;
    }
    eprintln!(
        "{checked} files against ffmpeg float ({skipped} against libvorbis 16-bit only); worst rms {:.3e} ({}), worst max {:.3e} ({})",
        worst_rms.0, worst_rms.1, worst_max.0, worst_max.1
    );
    assert!(checked > 40);
}

/// After a seek the samples are bit for bit those of a straight decode, at many positions.
#[test]
#[ignore = "needs LJ_VORBIS_FIXTURES, the files make-fixtures.sh makes"]
fn seek_matches_straight_decode() {
    let dir = corpus();
    let mut seeks = 0;
    for p in ogg_files(&dir) {
        let n = name(&p);
        if n.starts_with("chain_rate") {
            continue;
        }
        let (all, _, total, ch) = decode(&p);
        let mut r = VorbisReader::open(&p).unwrap();
        let mut rng = Rng(n.len() as u64 * 7919 + 1);
        let mut targets = vec![0, 1, total.saturating_sub(1), total, total + 100];
        // Inside the first and last packets, and around page boundaries.
        for t in [100, 1000, 2047, 2048, 4000] {
            targets.push(t.min(total));
            targets.push(total.saturating_sub(t));
        }
        let random = if n.starts_with("oe_long") { 80 } else { 12 };
        targets.extend((0..random).map(|_| rng.below(total.max(1))));
        let mut out = Vec::new();
        for t in targets {
            let landed = r.seek_frame(t).unwrap();
            assert_eq!(landed, t.min(total), "{n}: seek {t}");
            let mut got = Vec::new();
            while got.len() < 3000 * ch {
                match r.read_frames(&mut out).unwrap() {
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
            assert!(
                got.iter()
                    .zip(&all[s..end])
                    .all(|(a, b)| a.to_bits() == b.to_bits()),
                "{n}: seek {t}: samples differ"
            );
            seeks += 1;
        }
    }
    eprintln!("{seeks} seeks matched");
}

/// The `lj_core::Decoder` face: format, duration, millisecond seeks, and the
/// not-our-format answer for other content.
#[test]
#[ignore = "needs LJ_VORBIS_FIXTURES, the files make-fixtures.sh makes"]
fn decoder_trait_and_sniffing() {
    let dir = corpus();
    let p = dir.join("oe_long40_q5.ogg");
    let mut d = open(&p).unwrap();
    assert_eq!(d.format().sample_rate, 44100);
    assert_eq!(d.format().channels, 2);
    assert_eq!(d.duration_ms(), Some(40_000));
    assert_eq!(d.seek(12_345).unwrap(), 12_345);
    let mut out = Vec::new();
    assert!(d.read(&mut out).unwrap() > 0);
    assert_eq!(d.seek(99_000).unwrap(), 40_000);
    assert_eq!(d.read(&mut out).unwrap(), 0);
    for other in ["oe_long40_q5.ogg.s16", "oe_long40_q5.ogg.f32"] {
        match open(&dir.join(other)) {
            Err(e) => assert!(is_not_our_format(&e), "{other}: {e}"),
            Ok(_) => panic!("{other} opened"),
        }
    }
}

/// The chained file plays its three links; the multiplexed files play their first Vorbis
/// stream (checked by `accuracy_and_sample_counts` against separately encoded references).
#[test]
#[ignore = "needs LJ_VORBIS_FIXTURES, the files make-fixtures.sh makes"]
fn chained_and_multiplexed() {
    let dir = corpus();
    let r = VorbisReader::open(&dir.join("chain_same_three.ogg")).unwrap();
    assert_eq!(r.links(), 3);
    assert!(r.stop_reason().is_none());
    let r = VorbisReader::open(&dir.join("chain_rate_change.ogg")).unwrap();
    assert_eq!(r.links(), 1);
    eprintln!("chain_rate_change: {}", r.stop_reason().unwrap());
    for m in ["mux_two_vorbis.ogg", "mux_opus_vorbis.ogg"] {
        if let Ok(r) = VorbisReader::open(&dir.join(m)) {
            assert_eq!(r.links(), 1, "{m}");
        }
    }
}

/// Decodes a damaged copy; it must neither panic nor run away. Returns false on a panic.
fn survive(data: Vec<u8>, limit: usize) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        let Ok(mut r) = VorbisReader::new(Cursor::new(data)) else {
            return;
        };
        let mut out = Vec::new();
        let mut n = 0usize;
        while let Ok(Some(f)) = r.read_frames(&mut out) {
            n += f.frames;
            assert!(n <= limit, "runaway output");
            assert!(out.iter().all(|v| v.is_finite()), "non-finite output");
        }
        let _ = r.seek_frame(n as u64 / 2);
        let _ = r.read_frames(&mut out);
    }))
    .is_ok()
}

/// Truncations and bit flips (half of them in the first 8 KiB, where the setup header is),
/// with no CRC fix-up (pages get dropped) and with CRCs recomputed (garbage reaches the
/// decoder).
#[test]
#[ignore = "needs LJ_VORBIS_FIXTURES, the files make-fixtures.sh makes"]
fn damaged_files_never_panic() {
    let dir = corpus();
    let mut variants = 0;
    let mut failed = Vec::new();
    for p in ogg_files(&dir) {
        let n = name(&p);
        let data = fs::read(&p).unwrap();
        let len = data.len() as u64;
        let (all, _, _, ch) = decode(&p);
        // Damage can add silence for lost pages (at most 10 s each) but not much more.
        let limit = all.len() / ch.max(1) + 200 * 192_000;
        let mut rng = Rng(len ^ 0x5DEE_CE66);
        for k in 0..60 {
            let mut d = data.clone();
            if k < 12 {
                d.truncate(rng.below(len) as usize);
            } else {
                let area = if k % 2 == 0 { len.min(8192) } else { len };
                for _ in 0..1 + rng.below(8) {
                    let i = rng.below(area) as usize;
                    d[i] ^= 1 << rng.below(8);
                }
                if k % 3 == 0 {
                    fix_crcs(&mut d);
                }
            }
            variants += 1;
            if !survive(d, limit) {
                failed.push(format!("{n} variant {k}"));
            }
        }
    }
    eprintln!("{variants} damaged variants decoded");
    assert!(failed.is_empty(), "panics: {failed:?}");
}

/// Lost pages: the timeline keeps its length (silence fills the hole) and the audio around
/// the hole is the clean decode's.
#[test]
#[ignore = "needs LJ_VORBIS_FIXTURES, the files make-fixtures.sh makes"]
fn lost_pages_keep_the_timeline() {
    let dir = corpus();
    for f in ["oe_long40_q5.ogg", "oe_music_6ch.ogg", "oe_clicks_q5.ogg"] {
        let p = dir.join(f);
        let data = fs::read(&p).unwrap();
        let (clean, _, _, ch) = decode(&p);
        let pages = page_ranges(&data);
        // Not the page just before the last one: after that hole only the end-of-stream
        // granule is left to place the audio, and it may be cut short by an end trim (the
        // audio then lands early by that trim, less than one block).
        for k in [pages.len() / 3, pages.len() / 2, pages.len() * 3 / 4] {
            let k = k.min(pages.len() - 3);
            let (a, b) = pages[k];
            let mut cut = data[..a].to_vec();
            cut.extend_from_slice(&data[b..]);
            let (got, err, _, _) = decode_bytes(cut);
            assert!(err.is_none(), "{f}");
            assert_eq!(got.len(), clean.len(), "{f}: page {k} dropped, length");
            let same_head = got
                .iter()
                .zip(&clean)
                .take_while(|(x, y)| x.to_bits() == y.to_bits())
                .count();
            let same_tail = got
                .iter()
                .rev()
                .zip(clean.iter().rev())
                .take_while(|(x, y)| x.to_bits() == y.to_bits())
                .count();
            let hole = got.len() - same_head.min(got.len()) - same_tail.min(got.len());
            assert!(
                got[same_head..got.len() - same_tail]
                    .iter()
                    .all(|&v| v == 0.0),
                "{f}: page {k}: the hole is not silent"
            );
            eprintln!(
                "{f}: page {k} of {} dropped: {} silent frames",
                pages.len(),
                hole / ch
            );
        }
    }
}

fn page_ranges(d: &[u8]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 27 <= d.len() && &d[i..i + 4] == b"OggS" {
        let nseg = d[i + 26] as usize;
        let size = 27
            + nseg
            + d[i + 27..i + 27 + nseg]
                .iter()
                .map(|&l| l as usize)
                .sum::<usize>();
        out.push((i, i + size));
        i += size;
    }
    out
}

/// Ogg page CRC.
fn ogg_crc(data: &[u8]) -> u32 {
    let mut c = 0u32;
    for &b in data {
        c ^= (b as u32) << 24;
        for _ in 0..8 {
            c = if c & 0x8000_0000 != 0 {
                (c << 1) ^ 0x04C1_1DB7
            } else {
                c << 1
            };
        }
    }
    c
}

/// Recomputes the CRC of each page found by walking the file from the start.
fn fix_crcs(d: &mut [u8]) {
    let mut i = 0;
    while i + 27 <= d.len() && &d[i..i + 4] == b"OggS" {
        let nseg = d[i + 26] as usize;
        let Some(lacing) = d.get(i + 27..i + 27 + nseg) else {
            return;
        };
        let size = 27 + nseg + lacing.iter().map(|&l| l as usize).sum::<usize>();
        if i + size > d.len() {
            return;
        }
        d[i + 22..i + 26].fill(0);
        let c = ogg_crc(&d[i..i + size]);
        d[i + 22..i + 26].copy_from_slice(&c.to_le_bytes());
        i += size;
    }
}

/// Decode speed on the 5-minute 44.1 kHz stereo q5 file (best of 5). Run with
/// `cargo test --release -p lj-codec-vorbis --test fixtures -- --ignored --nocapture speed`.
#[test]
#[ignore = "speed measurement; needs LJ_VORBIS_FIXTURES, the files make-fixtures.sh makes; run in release with --nocapture"]
fn speed() {
    let dir = corpus();
    let data = fs::read(dir.join("speed_5min_q5.ogg")).unwrap();
    let mut best = f64::MAX;
    let mut frames = 0;
    for _ in 0..5 {
        let t = Instant::now();
        let mut r = VorbisReader::new(Cursor::new(data.clone())).unwrap();
        let mut out = Vec::new();
        frames = 0;
        while let Some(f) = r.read_frames(&mut out).unwrap() {
            frames += f.frames;
        }
        best = best.min(t.elapsed().as_secs_f64());
    }
    let mut open_best = f64::MAX;
    for _ in 0..5 {
        let t = Instant::now();
        let r = VorbisReader::new(Cursor::new(&data[..])).unwrap();
        assert!(r.total_frames() > 0);
        open_best = open_best.min(t.elapsed().as_secs_f64());
    }
    eprintln!("open (links, headers, duration): {:.2} ms", open_best * 1e3);
    let secs = frames as f64 / 44100.0;
    eprintln!(
        "{frames} frames ({secs:.1} s) in {best:.3} s: {:.0}x realtime",
        secs / best
    );
}
