// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tests over the corpus `make-fixtures.sh` generates. Ignored unless
//! asked for (`-- --ignored`, with `LJ_OPUS_FIXTURES`). Run them with `--release` for speed;
//! `--nocapture` prints the per-file numbers.

use std::fs;
use std::io::Cursor;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::Instant;

use lj_codec_opus::{is_not_our_format, open, output_channel_order, OpusReader, PREROLL};

fn corpus() -> PathBuf {
    PathBuf::from(std::env::var_os("LJ_OPUS_FIXTURES").expect("LJ_OPUS_FIXTURES is not set"))
}

fn opus_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .expect("fixture dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "opus"))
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

/// `key=value` from the `.ref` line ofref prints.
fn ref_value(p: &Path, key: &str) -> Option<i64> {
    let s = fs::read_to_string(with_ext(p, "ref")).ok()?;
    s.split_whitespace()
        .find_map(|kv| kv.strip_prefix(&format!("{key}=")))
        .and_then(|v| v.parse().ok())
}

struct Decoded {
    pcm: Vec<f32>,
    err: Option<String>,
    total: u64,
    ch: usize,
    family: u8,
    gaps: u64,
}

fn decode_bytes(data: Vec<u8>) -> Decoded {
    let mut r = OpusReader::new(Cursor::new(data)).expect("open");
    let ch = r.channels();
    let family = r.head().family;
    let total = r.total_frames();
    let mut pcm = Vec::new();
    let mut out = Vec::new();
    let mut pos = 0u64;
    let err = loop {
        match r.read_frames(&mut out) {
            Ok(Some(f)) => {
                assert_eq!(f.start, pos, "contiguous positions");
                assert_eq!(out.len(), f.frames * ch);
                pos += f.frames as u64;
                pcm.extend_from_slice(&out);
            }
            Ok(None) => break None,
            Err(e) => break Some(e.to_string()),
        }
    };
    Decoded {
        pcm,
        err,
        total,
        ch,
        family,
        gaps: r.gaps(),
    }
}

fn decode(p: &Path) -> Decoded {
    decode_bytes(fs::read(p).unwrap())
}

/// The reference (stream channel order) in this crate's output order.
fn reorder(reference: &[f32], family: u8, ch: usize) -> Vec<f32> {
    let order = output_channel_order(family, ch);
    let mut v = Vec::with_capacity(reference.len());
    for f in reference.chunks_exact(ch) {
        for &c in &order {
            v.push(f[c]);
        }
    }
    v
}

fn diff(a: &[f32], b: &[f32]) -> (f64, f64) {
    let mut max = 0f64;
    let mut sum = 0f64;
    for (x, y) in a.iter().zip(b) {
        let d = (*x as f64 - *y as f64).abs();
        max = max.max(d);
        sum += d * d;
    }
    (max, (sum / a.len().max(1) as f64).sqrt())
}

/// Every file with a reference against libopusfile over the reference libopus 1.3.1
/// (`-ffp-contract=off`, no intrinsics): bit for bit, and the same sample count, which is also
/// opusfile's `op_pcm_total`, and the master's length where the encoder trims exactly.
#[test]
#[ignore = "needs LJ_OPUS_FIXTURES made with LJ_OPUS_REF, a built libopus 1.3.1 (README.md)"]
fn matches_reference_decoder_bit_for_bit() {
    let dir = corpus();
    let mut exact = 0;
    let mut files = 0;
    let mut len_checked = 0;
    let mut bad = Vec::new();
    for p in opus_files(&dir) {
        let n = name(&p);
        let Some(reference) = read_f32(&with_ext(&p, "f32")) else {
            continue;
        };
        let d = decode(&p);
        files += 1;
        let reference = reorder(&reference, d.family, d.ch);
        if n.starts_with("chainch_") {
            // Plays the first link, then reports the channel change once.
            assert!(d.err.is_some(), "{n}: expected a stop at the second link");
        } else {
            assert!(d.err.is_none(), "{n}: {:?}", d.err);
            // opusfile's decoded sample count; its op_pcm_total agrees except for a chain that
            // repeats a serial number (`cat a.opus a.opus`), where it counts the first link only
            // but still decodes both.
            let decoded = ref_value(&p, "total").unwrap();
            assert_eq!(
                d.total as i64, decoded,
                "{n}: total vs opusfile's sample count"
            );
            let pcm_total = ref_value(&p, "pcm_total").unwrap();
            if pcm_total != decoded {
                eprintln!(
                    "{n}: op_pcm_total {pcm_total} differs from opusfile's own decode {decoded}"
                );
            }
        }
        if let Ok(s) = fs::read_to_string(with_ext(&p, "len")) {
            let want: u64 = s.trim().parse().unwrap();
            // ffmpeg's libopus wrapper and opusenc both trim to the input length.
            assert_eq!(d.total, want, "{n}: total vs the master's length");
            len_checked += 1;
        }
        if n == "chain_same.opus" {
            // `cat a.opus a.opus`: the serial number repeats. opusfile then keeps one decoder
            // running across the join; here the second link starts afresh (its own pre-skip and
            // decoder), so it must equal the first link bit for bit, and the first link must
            // equal the reference's.
            let half = d.pcm.len() / 2;
            assert!(d.pcm[..half] == d.pcm[half..], "{n}: links differ");
            assert!(
                d.pcm[..half]
                    .iter()
                    .zip(&reference[..half])
                    .all(|(a, b)| a.to_bits() == b.to_bits()),
                "{n}: first link differs from the reference"
            );
            let (max, rms) = diff(&d.pcm[half..], &reference[half..]);
            eprintln!("{n}: first link bit-exact; second link vs opusfile's continued decoder: max {max:.3e} rms {rms:.3e}");
            exact += 1;
            continue;
        }
        let same_len = d.pcm.len() == reference.len();
        let same = same_len
            && d.pcm
                .iter()
                .zip(&reference)
                .all(|(a, b)| a.to_bits() == b.to_bits());
        let (max, rms) = diff(&d.pcm, &reference);
        eprintln!(
            "{n}: {} ch, {} frames, {}",
            d.ch,
            d.total,
            if same {
                "bit-exact".to_string()
            } else {
                format!(
                    "len {} vs {}, max {max:.3e} rms {rms:.3e}",
                    d.pcm.len(),
                    reference.len()
                )
            }
        );
        if same {
            exact += 1;
        } else {
            bad.push(n);
        }
    }
    eprintln!("{exact}/{files} bit-exact; {len_checked} lengths checked against the masters");
    assert!(
        files > 0,
        "no reference decodes in the folder: make-fixtures.sh needs LJ_OPUS_REF for them"
    );
    assert!(bad.is_empty(), "not bit-exact: {bad:?}");
}

/// Every whole one-stream file against the libopus inside ffmpeg, and its length against the
/// master's. That libopus is any version, built with whatever float contraction its compiler
/// chose, so the samples are only close.
#[test]
#[ignore = "needs LJ_OPUS_FIXTURES, the files make-fixtures.sh makes"]
fn close_to_the_libopus_of_ffmpeg() {
    let dir = corpus();
    let mut files = 0;
    let mut lengths = 0;
    let mut worst = (0f64, String::new());
    let mut bad = Vec::new();
    for p in opus_files(&dir) {
        let n = name(&p);
        if n.starts_with("chain") || n.starts_with("drop_") {
            continue;
        }
        let near = read_f32(&with_ext(&p, "near.f32")).unwrap_or_else(|| panic!("{n}: .near.f32"));
        let d = decode(&p);
        assert!(d.err.is_none(), "{n}: {:?}", d.err);
        if let Ok(s) = fs::read_to_string(with_ext(&p, "len")) {
            assert_eq!(d.total, s.trim().parse::<u64>().unwrap(), "{n}: length");
            lengths += 1;
        }
        // Family 255 says nothing about its channels: here they stay in the stream's order, while
        // ffmpeg moves them as it does for family 1.
        let pcm = match d.family {
            255 => reorder(&d.pcm, 1, d.ch),
            _ => d.pcm,
        };
        let (max, rms) = diff(&pcm, &near);
        eprintln!(
            "{n}: {} ch, {} samples (ffmpeg {}), max {max:.3e} rms {rms:.3e}",
            d.ch,
            pcm.len(),
            near.len()
        );
        if pcm.len() != near.len() || max > MAX_NEAR_DIFF {
            bad.push(n.clone());
        }
        if max > worst.0 {
            worst = (max, n);
        }
        files += 1;
    }
    eprintln!(
        "{files} files, {lengths} lengths; worst max diff {:.3e} ({})",
        worst.0, worst.1
    );
    assert!(files > 100, "{files} files");
    assert!(bad.is_empty(), "not close: {bad:?}");
}

/// Four times the 1.6e-4 measured between two builds of one libopus (README.md, Bit-exactness).
const MAX_NEAR_DIFF: f64 = 6.4e-4;

/// Mapping family 255 (libopusfile does not implement it, so there is no reference): decodes to
/// the header's channel count and length with finite output; a two-stream family 255 file of a
/// stereo master must match the same master's family 0 encode closely is not checkable, so
/// only shape and sanity here.
#[test]
#[ignore = "needs LJ_OPUS_FIXTURES, the files make-fixtures.sh makes"]
fn family_255_decodes() {
    let dir = corpus();
    for n in ["mc_255_6ch.opus", "mc_255_2ch.opus"] {
        let p = dir.join(n);
        let d = decode(&p);
        assert!(d.err.is_none());
        assert_eq!(d.family, 255);
        assert_eq!(d.pcm.len() as u64, d.total * d.ch as u64);
        assert!(d.pcm.iter().all(|v| v.is_finite()));
        let want: u64 = fs::read_to_string(with_ext(&p, "len"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(d.total, want, "{n}");
        let energy: f64 = d.pcm.iter().map(|v| (*v as f64).powi(2)).sum();
        assert!(energy > 1.0, "{n}: silent");
    }
}

/// Duration against ffprobe (which prints seconds rounded to microseconds and counts pre-skip).
#[test]
#[ignore = "needs LJ_OPUS_FIXTURES, the files make-fixtures.sh makes"]
fn durations_match_ffprobe() {
    let dir = corpus();
    let mut checked = 0;
    for p in opus_files(&dir) {
        let n = name(&p);
        if n.starts_with("drop_") || n.starts_with("cut_") || n.starts_with("chain") {
            continue;
        }
        let Ok(s) = fs::read_to_string(with_ext(&p, "probe")) else {
            continue;
        };
        let Ok(secs) = s.trim().parse::<f64>() else {
            continue;
        };
        let dec = open(&p).unwrap();
        let ms = dec.duration_ms().unwrap();
        let r = OpusReader::open(&p).unwrap();
        let exact = r.total_frames() as f64 / 48000.0;
        // ffprobe 6.1 reports the last granule position over 48 kHz: pre-skip included, and
        // for a stream that starts mid-way the start offset too.
        let pre_skip = r.head().pre_skip as f64 / 48000.0;
        assert!(
            (exact + pre_skip - secs).abs() <= 1.5e-6 || n.starts_with("shift_"),
            "{n}: {exact} s (+ pre-skip {pre_skip} s) vs ffprobe {secs} s"
        );
        assert_eq!(ms, (r.total_frames() * 1000 + 24000) / 48000, "{n}");
        checked += 1;
    }
    eprintln!("{checked} durations agree with ffprobe");
}

/// Seeks: the landing position is exact; the output after a seek equals the straight decode bit
/// for bit when the target lies within the pre-roll after the link start (decoding restarts
/// from the link's start), and otherwise converges to it within the bound below.
#[test]
#[ignore = "needs LJ_OPUS_FIXTURES, the files make-fixtures.sh makes"]
fn seek_lands_exactly_and_converges() {
    let dir = corpus();
    let mut seeks = 0;
    let mut exact = 0;
    let mut worst = (0f64, String::new());
    let mut worst_snr = (f64::MAX, String::new());
    for p in opus_files(&dir) {
        let n = name(&p);
        if n.starts_with("chainch_") || n.starts_with("drop_") || n.starts_with("cut_") {
            continue;
        }
        let d = decode(&p);
        let (all, total, ch) = (d.pcm, d.total, d.ch);
        let mut r = OpusReader::open(&p).unwrap();
        let mut rng = Rng(n.len() as u64 * 7919 + 1);
        let mut targets = vec![0, 1, total.saturating_sub(1), total, total + 100];
        for t in [100, 960, 3839, 3840, 3841, 5000, 20000] {
            targets.push(t.min(total));
            targets.push(total.saturating_sub(t));
        }
        targets.extend((0..12).map(|_| rng.below(total.max(1))));
        let mut out = Vec::new();
        for t in targets {
            let landed = r.seek_frame(t).unwrap();
            assert_eq!(landed, t.min(total), "{n}: seek {t}");
            let mut got = Vec::new();
            while got.len() < 4800 * ch {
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
            let same = got
                .iter()
                .zip(&all[s..end])
                .all(|(a, b)| a.to_bits() == b.to_bits());
            seeks += 1;
            if same {
                exact += 1;
                continue;
            }
            // Within the first link's pre-roll the decode restarts at the link start.
            let first_link_preroll = !n.starts_with("chain") && landed < PREROLL as u64;
            assert!(
                !first_link_preroll,
                "{n}: seek {t} inside the pre-roll is not exact"
            );
            let (max, _) = diff(&got, &all[s..end]);
            let sig: f64 = all[s..end].iter().map(|v| (*v as f64).powi(2)).sum();
            let err: f64 = got
                .iter()
                .zip(&all[s..end])
                .map(|(a, b)| (*a as f64 - *b as f64).powi(2))
                .sum();
            let snr = 10.0 * (sig / err.max(1e-30)).log10();
            if max > worst.0 {
                worst = (max, format!("{n} @ {t}"));
            }
            if sig > 1e-3 && snr < worst_snr.0 {
                worst_snr = (snr, format!("{n} @ {t}"));
            }
            assert!(max < MAX_SEEK_DIFF, "{n}: seek {t}: max diff {max:.3e}");
        }
    }
    eprintln!(
        "{seeks} seeks, {exact} bit-exact; worst max diff {:.3e} ({}), worst SNR {:.1} dB ({})",
        worst.0, worst.1, worst_snr.0, worst_snr.1
    );
}

/// Bound on the difference between seek output and the straight decode (full scale is 1.0).
const MAX_SEEK_DIFF: f64 = 0.25;

/// The `lj_core::Decoder` face: format, duration, millisecond seeks, and the not-our-format
/// answer for other content.
#[test]
#[ignore = "needs LJ_OPUS_FIXTURES, the files make-fixtures.sh makes"]
fn decoder_trait_and_sniffing() {
    let dir = corpus();
    let p = dir.join("br_music_128k.opus");
    let mut d = open(&p).unwrap();
    assert_eq!(d.format().sample_rate, 48000);
    assert_eq!(d.format().channels, 2);
    assert_eq!(d.duration_ms(), Some(4000));
    assert_eq!(d.seek(1234).unwrap(), 1234);
    let mut out = Vec::new();
    assert!(d.read(&mut out).unwrap() > 0);
    assert_eq!(d.seek(99_000).unwrap(), 4000);
    assert_eq!(d.read(&mut out).unwrap(), 0);
    let d = open(&dir.join("mc_71.opus")).unwrap();
    assert_eq!(d.format().channels, 8);
    for other in ["br_music_128k.opus.near.f32", "br_music_128k.opus.bit"] {
        match open(&dir.join(other)) {
            Err(e) => assert!(is_not_our_format(&e), "{other}: {e}"),
            Ok(_) => panic!("{other} opened"),
        }
    }
}

#[test]
#[ignore = "needs LJ_OPUS_FIXTURES, the files make-fixtures.sh makes"]
fn chained_links() {
    let dir = corpus();
    let r = OpusReader::open(&dir.join("chain_3links_mono.opus")).unwrap();
    assert_eq!(r.links(), 3);
    assert!(r.stop_reason().is_none());
    let r = OpusReader::open(&dir.join("chain_same.opus")).unwrap();
    assert_eq!(r.links(), 2);
    let r = OpusReader::open(&dir.join("chainch_stereo_mono.opus")).unwrap();
    assert_eq!(r.links(), 1);
    eprintln!("chainch_stereo_mono: {}", r.stop_reason().unwrap());
}

/// Files with dropped pages: the hole is concealed so the length stays that of the intact file
/// (except when the last page, which carries the end position, is gone); output before the hole
/// is identical to the intact file's; everything is finite.
#[test]
#[ignore = "needs LJ_OPUS_FIXTURES, the files make-fixtures.sh makes"]
fn lost_pages_keep_the_timeline() {
    let dir = corpus();
    for p in opus_files(&dir)
        .into_iter()
        .filter(|p| name(p).starts_with("drop_"))
    {
        let n = name(&p);
        let d = decode(&p);
        let full = decode_bytes(fs::read(with_ext(&p, "full")).unwrap());
        assert!(d.pcm.iter().all(|v| v.is_finite()), "{n}");
        assert!(d.err.is_none(), "{n}: {:?}", d.err);
        let first_diff = d
            .pcm
            .iter()
            .zip(&full.pcm)
            .position(|(a, b)| a.to_bits() != b.to_bits())
            .map(|i| i / d.ch);
        eprintln!(
            "{n}: {} frames (intact {}), gaps {}, first difference at frame {:?}",
            d.pcm.len() / d.ch,
            full.pcm.len() / full.ch,
            d.gaps,
            first_diff
        );
        if let Some(plc) = read_f32(&with_ext(&p, "plcref.f32")) {
            // The reference decoder given the same lost packets (in-band FEC on, as opus_demo
            // does it); it keeps the pre-skip, so skip that before comparing.
            let skip = 312 * d.ch;
            let k = d.pcm.len().min(plc.len() - skip);
            let same = d.pcm[..k]
                .iter()
                .zip(&plc[skip..skip + k])
                .all(|(a, b)| a.to_bits() == b.to_bits());
            let (max, _) = diff(&d.pcm[..k], &plc[skip..skip + k]);
            eprintln!("{n}: concealment vs the reference with the same packets lost: {} frames compared, {}", k / d.ch, if same { "bit-exact".to_string() } else { format!("max diff {max:.3e}") });
            assert!(same, "{n}: concealment differs from the reference");
        }
        if n == "drop_first.opus" {
            // The first audio page is gone: the link starts at 0 with concealment (silence from
            // a decoder that has seen nothing) up to the first packet that survived.
            assert_eq!(d.total, full.total, "{n}");
            assert_eq!(d.pcm.len(), full.pcm.len(), "{n}");
            assert!(d.pcm[..960 * d.ch].iter().all(|&v| v == 0.0), "{n}");
        } else if n == "drop_last.opus" {
            assert!(d.total < full.total);
            assert_eq!(&d.pcm[..], &full.pcm[..d.pcm.len()], "{n}");
        } else {
            assert_eq!(d.total, full.total, "{n}");
            assert_eq!(d.pcm.len(), full.pcm.len(), "{n}: concealed length");
            assert!(d.gaps >= 1, "{n}");
        }
    }
}

fn survive(data: Vec<u8>, limit: usize) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        let Ok(mut r) = OpusReader::new(Cursor::new(data)) else {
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
        assert!(out.iter().all(|v| v.is_finite()), "non-finite output");
    }))
    .is_ok()
}

fn page_ranges(d: &[u8]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 27 <= d.len() && &d[i..i + 4] == b"OggS" {
        let nseg = d[i + 26] as usize;
        let Some(lacing) = d.get(i + 27..i + 27 + nseg) else {
            break;
        };
        let size = 27 + nseg + lacing.iter().map(|&l| l as usize).sum::<usize>();
        if i + size > d.len() {
            break;
        }
        out.push((i, i + size));
        i += size;
    }
    out
}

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

fn fix_crcs(d: &mut [u8]) {
    for (a, b) in page_ranges(d) {
        d[a + 22..a + 26].fill(0);
        let c = ogg_crc(&d[a..b]);
        d[a + 22..a + 26].copy_from_slice(&c.to_le_bytes());
    }
}

/// Damaged variants of every file: truncations, bit flips with and without CRC fix-up (with the
/// fix-up garbage reaches the decoder), zeroed spans, granule rewrites, dropped and repeated
/// pages. None may panic, hang or produce non-finite output.
#[test]
#[ignore = "needs LJ_OPUS_FIXTURES, the files make-fixtures.sh makes"]
fn damaged_files_never_panic() {
    let dir = corpus();
    let per_file: usize = std::env::var("LJ_OPUS_DAMAGE_PER_FILE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(40);
    let mut variants = 0;
    let mut failed = Vec::new();
    let t0 = Instant::now();
    for p in opus_files(&dir) {
        let n = name(&p);
        let data = fs::read(&p).unwrap();
        let len = data.len() as u64;
        let d = decode(&p);
        // Damage can add concealment (at most 10 s per hole) but not much more.
        let limit = d.pcm.len() / d.ch.max(1) + 400 * 480_000;
        let mut rng = Rng(len ^ 0x5DEE_CE66);
        let pages = page_ranges(&data);
        for k in 0..per_file {
            let mut v = data.clone();
            match k % 8 {
                0 => v.truncate(rng.below(len) as usize),
                1 | 2 => {
                    let area = if k % 2 == 0 { len.min(4096) } else { len };
                    for _ in 0..1 + rng.below(8) {
                        let i = rng.below(area) as usize;
                        v[i] ^= 1 << rng.below(8);
                    }
                }
                3 | 4 => {
                    // Payload garbage with valid CRCs.
                    for _ in 0..1 + rng.below(40) {
                        let i = rng.below(len) as usize;
                        v[i] = rng.next() as u8;
                    }
                    fix_crcs(&mut v);
                }
                5 => {
                    let a = rng.below(len) as usize;
                    let b = (a + rng.below(3000) as usize).min(v.len());
                    v[a..b].fill(0);
                    fix_crcs(&mut v);
                }
                6 => {
                    // Granule positions rewritten at random.
                    for &(a, _) in pages.iter().skip(2) {
                        if rng.below(4) == 0 {
                            let g = match rng.below(4) {
                                0 => u64::MAX,
                                1 => rng.next() >> 20,
                                2 => 0,
                                _ => rng.next(),
                            };
                            v[a + 6..a + 14].copy_from_slice(&g.to_le_bytes());
                        }
                    }
                    fix_crcs(&mut v);
                }
                _ => {
                    // Pages dropped and repeated.
                    let mut w = Vec::new();
                    for &(a, b) in &pages {
                        match rng.below(10) {
                            0 => {}
                            1 => {
                                w.extend_from_slice(&data[a..b]);
                                w.extend_from_slice(&data[a..b]);
                            }
                            _ => w.extend_from_slice(&data[a..b]),
                        }
                    }
                    v = w;
                }
            }
            variants += 1;
            if !survive(v, limit) {
                failed.push(format!("{n} #{k}"));
            }
        }
    }
    eprintln!(
        "{variants} damaged variants in {:.1} s, {} failed",
        t0.elapsed().as_secs_f64(),
        failed.len()
    );
    assert!(failed.is_empty(), "{failed:?}");
}

/// Decode speed on the 5-minute files (best of 3). Run with
/// `cargo test --release -p lj-codec-opus --test fixtures -- --ignored --nocapture speed`.
#[test]
#[ignore = "speed measurement; needs LJ_OPUS_FIXTURES, the files make-fixtures.sh makes; run in release with --nocapture"]
fn speed() {
    let dir = corpus();
    for f in ["speed_music_128k.opus", "speed_speech_silk.opus"] {
        let data = fs::read(dir.join(f)).unwrap();
        let mut best = f64::MAX;
        let mut frames = 0;
        for _ in 0..3 {
            let t = Instant::now();
            let mut r = OpusReader::new(Cursor::new(data.clone())).unwrap();
            let mut out = Vec::new();
            frames = 0;
            while let Some(fr) = r.read_frames(&mut out).unwrap() {
                frames += fr.frames;
            }
            best = best.min(t.elapsed().as_secs_f64());
        }
        let secs = frames as f64 / 48000.0;
        eprintln!(
            "{f}: {frames} frames ({secs:.1} s) in {best:.3} s: {:.0}x realtime",
            secs / best
        );
    }
}
