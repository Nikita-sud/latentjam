// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Matroska files written by `lj_mkv::mux` around packets from the codec crates' test
//! encoders, decoded here and compared with the same packets through the crates' own paths
//! (Ogg, ADTS, native FLAC, raw frames), whole and after seeks.

use std::io::Cursor;

use lj_core::{Decoder, SeekWarmup};
use lj_mkv::mux::{mux, Lacing, MuxPacket, MuxTrack, Options};

use crate::{is_not_our_format, MkvDecoder};

type Dec = MkvDecoder<Cursor<Vec<u8>>>;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

fn open(file: &[u8]) -> Dec {
    MkvDecoder::new(Cursor::new(file.to_vec())).expect("open")
}

fn drain(d: &mut dyn Decoder) -> Vec<f32> {
    let mut all = Vec::new();
    let mut buf = Vec::new();
    for _ in 0..1_000_000 {
        if d.read(&mut buf).expect("read") == 0 {
            return all;
        }
        all.extend_from_slice(&buf);
    }
    panic!("no end");
}

/// Packets with timestamps from their lengths in samples.
fn timed(packets: &[Vec<u8>], lens: &[u64], rate: u64) -> Vec<MuxPacket> {
    let mut at = 0u64;
    packets
        .iter()
        .zip(lens)
        .map(|(p, &n)| {
            let ts = (at as u128 * 1_000_000_000 / rate as u128) as i64;
            at += n;
            MuxPacket {
                ts_ns: ts,
                data: p.clone(),
                discard_padding_ns: 0,
            }
        })
        .collect()
}

/// Seeks to each target and checks the landing and the rest of the output against the whole
/// decode `full`: sample for sample when `exact`, else only its length.
fn check_seeks(file: &[u8], full: &[f32], ch: usize, targets: &[u64], exact: bool) {
    let mut d = open(file);
    let total = (full.len() / ch) as u64;
    for &t in targets {
        let landed = d.seek_sample(t).expect("seek");
        let t = t.min(total);
        assert_eq!(landed, t, "landed for target {t}");
        let rest = drain(&mut d);
        assert_eq!(rest.len(), full.len() - t as usize * ch, "length after {t}");
        if exact {
            assert!(rest == full[t as usize * ch..], "samples after {t}");
        }
    }
}

/// As [`check_seeks`] with `exact`, but compares only the first few thousand samples after
/// each landing (and the length when the end is that near).
fn check_seeks_near(file: &[u8], full: &[f32], ch: usize, targets: &[u64]) {
    const NEAR: usize = 3000;
    let mut d = open(file);
    let total = full.len() / ch;
    let mut buf = Vec::new();
    for &t in targets {
        let landed = d.seek_sample(t).expect("seek") as usize;
        let t = (t as usize).min(total);
        assert_eq!(landed, t, "landed for target {t}");
        let mut got = Vec::new();
        while got.len() < NEAR * ch {
            if d.read(&mut buf).expect("read") == 0 {
                assert_eq!(got.len(), (total - t) * ch, "length after {t}");
                break;
            }
            got.extend_from_slice(&buf);
        }
        let n = got.len().min(full.len() - t * ch);
        assert!(got[..n] == full[t * ch..t * ch + n], "samples after {t}");
    }
}

fn max_diff(a: &[f32], b: &[f32]) -> f32 {
    a.iter()
        .zip(b)
        .map(|(x, y)| (x - y).abs())
        .fold(0.0, f32::max)
}

// --- PCM ----------------------------------------------------------------------------------

fn pcm_track(id: &str, bits: u64, ch: u64) -> MuxTrack {
    let mut t = MuxTrack::audio(id, Vec::new(), 44100.0, ch);
    t.bit_depth = Some(bits);
    t
}

#[test]
fn pcm_is_bit_exact_in_every_layout() {
    let mut r = Rng(3);
    let frames = 10_000usize;
    for (id, bits, ch) in [
        ("A_PCM/INT/LIT", 16, 2),
        ("A_PCM/INT/BIG", 24, 1),
        ("A_PCM/INT/LIT", 8, 2),
        ("A_PCM/FLOAT/IEEE", 32, 2),
        ("A_PCM/FLOAT/IEEE", 64, 1),
    ] {
        let bytes = bits as usize / 8;
        let fb = bytes * ch as usize;
        let mut raw: Vec<u8> = (0..frames * fb).map(|_| r.next() as u8).collect();
        let enc = match (id, bits) {
            ("A_PCM/FLOAT/IEEE", 32) => {
                for (i, c) in raw.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    c.copy_from_slice(&((i as f32 * 0.01).sin() * 0.7).to_le_bytes());
                }
                lj_codecs::pcm::Encoding::F32 { big_endian: false }
            }
            ("A_PCM/FLOAT/IEEE", _) => {
                for (i, c) in raw.as_chunks_mut::<8>().0.iter_mut().enumerate() {
                    c.copy_from_slice(&((i as f64 * 0.01).cos() * 0.7).to_le_bytes());
                }
                lj_codecs::pcm::Encoding::F64 { big_endian: false }
            }
            _ => lj_codecs::pcm::Encoding::Int {
                bytes: bytes as u8,
                big_endian: id.ends_with("BIG"),
                unsigned: bits == 8,
            },
        };
        let mut want = Vec::new();
        lj_codecs::pcm::samples_to_f32(&raw, enc, &mut want);
        let packets: Vec<Vec<u8>> = raw.chunks(441 * fb).map(|c| c.to_vec()).collect();
        let lens: Vec<u64> = packets.iter().map(|p| (p.len() / fb) as u64).collect();
        let p = timed(&packets, &lens, 44100);
        for o in [
            Options::default(),
            Options {
                lacing: Lacing::Ebml,
                per_block: 3,
                cues: false,
                unknown_sizes: true,
                ..Options::default()
            },
            Options {
                lacing: Lacing::Fixed,
                per_block: 4,
                block_groups: true,
                decoy_video: true,
                ..Options::default()
            },
        ] {
            let f = mux(&pcm_track(id, bits, ch), &p, &o);
            let mut d = open(&f);
            assert_eq!(d.format().channels as u64, ch);
            assert_eq!(d.format().sample_rate, 44100);
            let got = drain(&mut d);
            assert!(got == want, "{id} {bits} {o:?}");
            check_seeks(
                &f,
                &want,
                ch as usize,
                &[0, 1, 440, 441, 5000, 9999, 20_000],
                true,
            );
        }
    }
}

// --- FLAC ---------------------------------------------------------------------------------

#[test]
fn flac_in_matroska_is_bit_exact_with_native_flac() {
    use lj_codecs::flac::testenc::*;
    let mut rng = Rng(9);
    let mut trng = lj_codecs::flac::testenc::Rng(5);
    let mut frames = Vec::new();
    let mut all = vec![Vec::new(), Vec::new()];
    let mut lens = Vec::new();
    for i in 0..40u64 {
        let n = 1152;
        let chans = vec![
            signal(&mut trng, n, 16, 0, i as f64),
            signal(&mut trng, n, 16, 0, i as f64 + 0.4),
        ];
        let s = Sub::new(Kind::Fixed((rng.next() % 4) as usize));
        let h = Header {
            variable: false,
            number: i,
            rate_code: 0,
            rate: 0,
            size_code: 0,
            block_code: None,
        };
        frames.push(frame(&h, Assign::LeftSide, 16, &chans, &[s.clone(), s]));
        for (a, c) in all.iter_mut().zip(&chans) {
            a.extend(c);
        }
        lens.push(n as u64);
    }
    let info = Info {
        rate: 48000,
        channels: 2,
        bits: 16,
        total: 40 * 1152,
        min_block: 1152,
        max_block: 1152,
        md5: md5_of(&all, 16),
    };
    let native = stream(&info, &[], &frames);
    let mut r = lj_codecs::flac::FlacReader::new(Cursor::new(native)).unwrap();
    let mut ints = Vec::new();
    let mut buf = Vec::new();
    while r.read_block(&mut buf).unwrap() > 0 {
        ints.extend_from_slice(&buf);
    }
    let want: Vec<f32> = ints.iter().map(|&v| v as f32 / 32768.0).collect();
    let mut cp = b"fLaC".to_vec();
    cp.extend([0x80, 0, 0, 34]);
    cp.extend(streaminfo(&info));
    let track = MuxTrack::audio("A_FLAC", cp, 48000.0, 2);
    for o in [
        Options::default(),
        Options {
            lacing: Lacing::Xiph,
            per_block: 3,
            cues: false,
            ..Options::default()
        },
    ] {
        let f = mux(&track, &timed(&frames, &lens, 48000), &o);
        let got = drain(&mut open(&f));
        assert!(got == want);
        check_seeks(
            &f,
            &want,
            2,
            &[0, 1, 1151, 1152, 30_000, 46_079, 46_080],
            true,
        );
    }
}

/// A 48 kHz stereo FLAC track of 1152-sample frames with these frame numbers, and its samples.
fn numbered_flac(numbers: &[u64]) -> (MuxTrack, Vec<Vec<u8>>, Vec<f32>) {
    use lj_codecs::flac::testenc::*;
    let mut rng = lj_codecs::flac::testenc::Rng(11);
    let mut frames = Vec::new();
    let mut want = Vec::new();
    for (i, &number) in numbers.iter().enumerate() {
        let chans = vec![
            signal(&mut rng, 1152, 16, 0, i as f64),
            signal(&mut rng, 1152, 16, 0, i as f64 + 0.4),
        ];
        let h = Header {
            variable: false,
            number,
            rate_code: 0,
            rate: 0,
            size_code: 0,
            block_code: None,
        };
        let s = Sub::new(Kind::Fixed(2));
        frames.push(frame(&h, Assign::LeftSide, 16, &chans, &[s.clone(), s]));
        for (l, r) in chans[0].iter().zip(&chans[1]) {
            want.extend([*l as f32 / 32768.0, *r as f32 / 32768.0]);
        }
    }
    let info = Info {
        rate: 48000,
        channels: 2,
        bits: 16,
        total: 0,
        min_block: 1152,
        max_block: 1152,
        md5: [0; 16],
    };
    let mut cp = b"fLaC".to_vec();
    cp.extend([0x80, 0, 0, 34]);
    cp.extend(streaminfo(&info));
    (MuxTrack::audio("A_FLAC", cp, 48000.0, 2), frames, want)
}

/// Short clusters, so that a seek starts near its target; one frame per block, and three.
fn short_clusters() -> [Options; 2] {
    let one = Options {
        cluster_ns: 100_000_000,
        ..Options::default()
    };
    let laced = Options {
        lacing: Lacing::Xiph,
        per_block: 3,
        cues: false,
        ..one.clone()
    };
    [one, laced]
}

/// Seeks to `t` where only a timestamp tells the place: the output starts within a tick (48
/// samples) of it.
fn check_seek_within_a_tick(d: &mut Dec, full: &[f32], t: usize) {
    assert_eq!(d.seek_sample(t as u64).expect("seek"), t as u64);
    let rest = drain(d);
    let start = (full.len() - rest.len()) / 2;
    assert!(start.abs_diff(t) <= 48, "{start} for target {t}");
    assert!(rest == full[start * 2..], "samples after {t}");
}

/// A piece cut out of a longer file without encoding again keeps the frame numbers it had.
#[test]
fn flac_cut_from_a_longer_file_seeks_exactly() {
    let numbers: Vec<u64> = (1000..1040).collect();
    let (track, mut frames, want) = numbered_flac(&numbers);
    for o in short_clusters() {
        let f = mux(&track, &timed(&frames, &[1152; 40], 48000), &o);
        assert!(drain(&mut open(&f)) == want);
        check_seeks(&f, &want, 2, &[0, 1, 1152, 30_000, 46_079, 46_080, 5], true);
    }
    // With its first frame damaged the timestamps say where the others are.
    *frames[0].last_mut().unwrap() ^= 0x55;
    let [o, _] = short_clusters();
    let f = mux(&track, &timed(&frames, &[1152; 40], 48000), &o);
    let mut d = open(&f);
    assert!(drain(&mut d) == want[1152 * 2..]);
    for t in [30_000, 45_000, 2000] {
        check_seek_within_a_tick(&mut d, &want, t);
    }
}

/// Two files joined without encoding again: the frame numbers start again at the join.
#[test]
fn flac_joined_from_two_files_seeks_in_both() {
    // The first part is over a second long, and ends inside a block of three.
    let join = 61 * 1152;
    let numbers: Vec<u64> = (0..121).map(|i| i % 61).collect();
    let (track, frames, want) = numbered_flac(&numbers);
    for o in short_clusters() {
        let f = mux(&track, &timed(&frames, &[1152; 121], 48000), &o);
        assert!(drain(&mut open(&f)) == want);
        // From a start in the first part, over the join.
        let near = [
            50_000,
            join - 1,
            join,
            join + 1,
            80 * 1152 + 3,
            40_000,
            100,
            0,
        ];
        check_seeks(&f, &want, 2, &near, true);
        // From a start in the second part, and back into the first.
        let mut d = open(&f);
        for _ in 0..2 {
            check_seek_within_a_tick(&mut d, &want, 120 * 1152 + 100);
            for t in [60 * 1152 + 3, 40_000, 5000] {
                assert_eq!(d.seek_sample(t).unwrap(), t);
                assert!(drain(&mut d) == want[t as usize * 2..], "samples after {t}");
            }
        }
    }
}

/// As above with parts of under a second: the join is seen where the decode passes it.
#[test]
fn flac_joined_from_short_files_plays_on_over_the_join() {
    let numbers: Vec<u64> = (0..80).map(|i| i % 40).collect();
    let (track, frames, want) = numbered_flac(&numbers);
    for o in short_clusters() {
        let f = mux(&track, &timed(&frames, &[1152; 80], 48000), &o);
        let near = [34_567, 46_079, 46_080, 46_081, 60 * 1152 + 3, 100, 0];
        check_seeks(&f, &want, 2, &near, true);
    }
}

/// Frames missing from a file leave a hole in the numbers and in the timestamps alike: what
/// follows keeps its place.
#[test]
fn flac_with_lost_frames_keeps_the_places_of_the_rest() {
    let numbers: Vec<u64> = (0..120).collect();
    let (track, frames, want) = numbered_flac(&numbers);
    // 60 frames are 1.44 s.
    let (from, to) = (20, 80);
    for o in short_clusters() {
        let mut packets = timed(&frames, &[1152; 120], 48000);
        packets.drain(from..to);
        let f = mux(&track, &packets, &o);
        let (before, after) = (&want[..from * 1152 * 2], &want[to * 1152 * 2..]);
        let mut d = open(&f);
        assert!(drain(&mut d) == [before, after].concat());
        for t in [119 * 1152 + 7, 90 * 1152, to * 1152, 137_000] {
            assert_eq!(d.seek_sample(t as u64).unwrap(), t as u64);
            assert!(drain(&mut d) == want[t * 2..], "samples after {t}");
        }
        assert_eq!(d.seek_sample(5000).unwrap(), 5000);
        assert!(drain(&mut d) == [&before[5000 * 2..], after].concat());
        // Into the hole: what comes after it.
        assert_eq!(d.seek_sample(50 * 1152).unwrap(), to as u64 * 1152);
        assert!(drain(&mut d) == after);
    }
}

// --- Vorbis -------------------------------------------------------------------------------

fn xiph_private(parts: &[&[u8]]) -> Vec<u8> {
    let mut v = vec![(parts.len() - 1) as u8];
    for p in &parts[..parts.len() - 1] {
        let mut n = p.len();
        while n >= 255 {
            v.push(255);
            n -= 255;
        }
        v.push(n as u8);
    }
    for p in parts {
        v.extend_from_slice(p);
    }
    v
}

#[test]
fn vorbis_matches_the_ogg_path() {
    use lj_codec_vorbis::testenc::*;
    let cfg = Config {
        channels: 2,
        rate: 8000,
        exps: [6, 8],
        residue_type: 2,
        couple: true,
    };
    let blocks: Vec<bool> = (0..60).map(|i| (i / 3) % 2 == 1).collect();
    let s = stream(cfg, 17, &blocks);
    let ogg = mux(&s, 7, 4, 0, None);
    let want = drain(&mut lj_codec_vorbis::VorbisDecoder::new(
        lj_codec_vorbis::VorbisReader::new(Cursor::new(ogg)).unwrap(),
    ));
    assert!(!want.is_empty());
    let private = xiph_private(&[&ident_packet(&cfg), &comment_packet(), &setup_packet(&cfg)]);
    let track = MuxTrack::audio("A_VORBIS", private, 8000.0, 2);
    // A packet's timestamp is where its output starts.
    let p: Vec<MuxPacket> = s
        .packets
        .iter()
        .enumerate()
        .map(|(k, d)| MuxPacket {
            ts_ns: if k == 0 {
                0
            } else {
                s.ends[k - 1] * 1_000_000_000 / 8000
            },
            data: d.clone(),
            discard_padding_ns: 0,
        })
        .collect();
    for o in [
        Options::default(),
        Options {
            lacing: Lacing::Xiph,
            per_block: 4,
            cluster_ns: 300_000_000,
            ..Options::default()
        },
    ] {
        let f = lj_mkv::mux::mux(&track, &p, &o);
        let got = drain(&mut open(&f));
        assert!(got == want);
        let total = (want.len() / 2) as u64;
        check_seeks(&f, &want, 2, &[0, 1, 100, 1000, 3333, total - 1], true);
    }
}

/// A Vorbis stream in Matroska. `floor_ticks`: the writer truncates timestamps to the tick
/// instead of rounding them.
fn vorbis_file(s: &lj_codec_vorbis::testenc::Stream, o: &Options, floor_ticks: bool) -> Vec<u8> {
    use lj_codec_vorbis::testenc::*;
    let cfg = s.cfg;
    let private = xiph_private(&[&ident_packet(&cfg), &comment_packet(), &setup_packet(&cfg)]);
    let track = MuxTrack::audio("A_VORBIS", private, cfg.rate as f64, cfg.channels as u64);
    let tick = o.timestamp_scale as i64;
    let p: Vec<MuxPacket> = s
        .packets
        .iter()
        .enumerate()
        .map(|(k, d)| {
            let start = if k == 0 { 0 } else { s.ends[k - 1] };
            let mut ns = start * 1_000_000_000 / cfg.rate as i64;
            if floor_ticks {
                // The muxer rounds to the tick: hand it the tick's start.
                ns = ns / tick * tick;
            }
            MuxPacket {
                ts_ns: ns,
                data: d.clone(),
                discard_padding_ns: 0,
            }
        })
        .collect();
    lj_mkv::mux::mux(&track, &p, o)
}

/// Seeks into Vorbis whose packet grid (a quarter of the short block) is finer than the
/// TimestampScale: the landing and every sample after it match the straight decode, with and
/// without Cues, at the start, the end and around cluster boundaries, for writers that round
/// and that truncate timestamps.
#[test]
fn vorbis_seeks_are_sample_exact_on_a_grid_finer_than_a_tick() {
    use lj_codec_vorbis::testenc::Config;
    let mut r = Rng(41);
    for (rate, exps) in [
        (48000, [7, 10]),
        (44100, [7, 9]),
        (96000, [8, 11]),
        (44100, [8, 11]),
    ] {
        let cfg = Config {
            channels: 2,
            rate,
            exps,
            residue_type: 2,
            couple: true,
        };
        let blocks: Vec<bool> = (0..240).map(|_| !r.next().is_multiple_of(3)).collect();
        let s = lj_codec_vorbis::testenc::stream(cfg, 23, &blocks);
        for floor_ticks in [false, true] {
            for o in [
                Options {
                    cluster_ns: 250_000_000,
                    ..Options::default()
                },
                Options {
                    lacing: Lacing::Xiph,
                    per_block: 3,
                    cluster_ns: 200_000_000,
                    cues: false,
                    ..Options::default()
                },
                Options {
                    cues: false,
                    unknown_sizes: true,
                    cluster_ns: 300_000_000,
                    ..Options::default()
                },
            ] {
                let f = vorbis_file(&s, &o, floor_ticks);
                let want = drain(&mut open(&f));
                let total = (want.len() / 2) as u64;
                let mut targets =
                    vec![0, 1, 31, 32, 33, total / 3, total / 2 + 7, total - 1, total];
                // Around each cluster boundary.
                let c = rate as u64 * o.cluster_ns / 1_000_000_000;
                for k in 1..total / c {
                    targets.extend([k * c - 1, k * c, k * c + 1]);
                }
                for _ in 0..20 {
                    targets.push(r.next() % total);
                }
                check_seeks_near(&f, &want, 2, &targets);
            }
        }
    }
}

// --- Opus ---------------------------------------------------------------------------------

fn opus_head(ch: u8, pre_skip: u16) -> Vec<u8> {
    let mut h = b"OpusHead".to_vec();
    h.push(1);
    h.push(ch);
    h.extend(pre_skip.to_le_bytes());
    h.extend(48000u32.to_le_bytes());
    h.extend(0i16.to_le_bytes());
    h.push(0);
    h
}

/// CELT-only packets (20 ms and 10 ms, full band) with random payloads.
fn opus_packets(n: usize, stereo: bool) -> (Vec<Vec<u8>>, Vec<u64>) {
    let mut r = Rng(77);
    let mut packets = Vec::new();
    let mut lens = Vec::new();
    for i in 0..n {
        let (config, len) = if i % 5 == 4 { (30u8, 480) } else { (31u8, 960) };
        let mut p = vec![config << 3 | (stereo as u8) << 2];
        p.extend((0..40 + r.next() % 80).map(|_| r.next() as u8));
        packets.push(p);
        lens.push(len);
    }
    (packets, lens)
}

#[test]
fn opus_matches_the_ogg_path_with_delay_and_end_trim() {
    use lj_codec_vorbis::testenc::page;
    let pre_skip = 312u64;
    let end_trim = 480u64;
    let (packets, lens) = opus_packets(150, true);
    let total: u64 = lens.iter().sum();
    // Ogg: pre-skip in the head, the end trimmed by the last granule position.
    let head = opus_head(2, pre_skip as u16);
    let mut tags = b"OpusTags".to_vec();
    tags.extend([0u8; 8]);
    let mut ogg = page(2, 0, 1, 0, &[&head]);
    ogg.extend(page(0, 0, 1, 1, &[&tags]));
    let mut g = 0;
    for (k, chunk) in packets.chunks(10).enumerate() {
        g += lens[k * 10..k * 10 + chunk.len()].iter().sum::<u64>();
        let last = (k + 1) * 10 >= packets.len();
        let granule = if last { g - end_trim } else { g };
        let refs: Vec<&[u8]> = chunk.iter().map(|p| &p[..]).collect();
        ogg.extend(page(
            if last { 4 } else { 0 },
            granule as i64,
            1,
            k as u32 + 2,
            &refs,
        ));
    }
    let want = drain(&mut lj_codec_opus::OpusFileDecoder::new(
        lj_codec_opus::OpusReader::new(Cursor::new(ogg)).unwrap(),
    ));
    let frames = total - pre_skip - end_trim;
    assert_eq!(want.len() as u64, frames * 2);

    let mut track = MuxTrack::audio("A_OPUS", head, 48000.0, 2);
    track.codec_delay_ns = pre_skip * 1_000_000_000 / 48000;
    track.seek_preroll_ns = 80_000_000;
    let mut p = timed(&packets, &lens, 48000);
    p.last_mut().unwrap().discard_padding_ns = (end_trim * 1_000_000_000 / 48000) as i64;
    for o in [
        Options {
            duration_ns: Some(total * 1_000_000_000 / 48000),
            ..Options::default()
        },
        Options {
            lacing: Lacing::Ebml,
            per_block: 5,
            cues: false,
            unknown_sizes: true,
            doc_type: "webm".into(),
            ..Options::default()
        },
    ] {
        let f = mux(&track, &p, &o);
        let mut d = open(&f);
        if o.duration_ns.is_some() {
            assert_eq!(d.duration_ms(), Some((total - pre_skip) * 1000 / 48000));
        }
        let got = drain(&mut d);
        assert!(got == want);
        // Opus converges after its pre-roll but is not bit-exact: landing and length only.
        check_seeks(
            &f,
            &want,
            2,
            &[0, 1, 4000, 48_000, 100_000, frames - 1],
            false,
        );
        // From the start it is exact.
        check_seeks(&f, &want, 2, &[0, 100, 3000], true);
        // After the pre-roll the output is the straight decode's, within float tolerance.
        let mut d = open(&f);
        for t in [4000u64, 7777, 48_000, 100_000, frames - 3000] {
            assert_eq!(d.seek_sample(t).unwrap(), t);
            let rest = drain(&mut d);
            assert_eq!(rest.len(), want.len() - t as usize * 2);
            let worst = max_diff(&rest, &want[t as usize * 2..]);
            assert!(worst <= 1e-4, "Opus after {t}: {worst}");
        }
    }
}

// --- AAC ----------------------------------------------------------------------------------

#[derive(Default)]
struct BitWriter {
    bytes: Vec<u8>,
    used: usize,
}

impl BitWriter {
    fn put(&mut self, value: u32, count: u32) {
        for i in (0..count).rev() {
            if self.used.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if (value >> i) & 1 != 0 {
                *self.bytes.last_mut().unwrap() |= 0x80 >> (self.used % 8);
            }
            self.used += 1;
        }
    }
}

/// A mono AAC-LC access unit: one long-window channel whose first 30 scalefactor bands are
/// noise (perceptual noise substitution) at `level`.
fn aac_noise_frame(level: u32) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.put(0, 3); // SCE
    w.put(0, 4);
    w.put(120, 8); // global gain
    w.put(0, 1);
    w.put(0, 2);
    w.put(0, 1);
    w.put(30, 6);
    w.put(0, 1);
    w.put(13, 4); // noise codebook for one section
    w.put(30, 5);
    w.put(level, 9);
    for _ in 1..30 {
        w.put(0, 1);
    }
    w.put(0, 1);
    w.put(0, 1);
    w.put(0, 1);
    w.put(7, 3); // END
    w.bytes
}

fn adts(au: &[u8]) -> Vec<u8> {
    let len = au.len() + 7;
    let mut h = vec![
        0xFF,
        0xF1,
        (1 << 6) | (4 << 2), // LC, 44.1 kHz
        (1 << 6) | ((len >> 11) & 3) as u8,
        ((len >> 3) & 0xFF) as u8,
        (((len & 7) << 5) | 0x1F) as u8,
        0xFC,
    ];
    h.extend_from_slice(au);
    h
}

#[test]
fn aac_matches_the_adts_path_with_and_without_codec_private() {
    let packets: Vec<Vec<u8>> = (0..120)
        .map(|i| aac_noise_frame(286 + (i % 7) * 4))
        .collect();
    let lens = vec![1024u64; packets.len()];
    let file: Vec<u8> = packets.iter().flat_map(|p| adts(p)).collect();
    let mut r = lj_codec_aac::reader_from(Cursor::new(file)).unwrap();
    let mut want = Vec::new();
    let mut buf = Vec::new();
    while r.read_block(&mut buf).unwrap().is_some() {
        want.extend_from_slice(&buf);
    }
    assert_eq!(want.len(), 120 * 1024);
    let p = timed(&packets, &lens, 44100);
    for (id, private) in [
        ("A_AAC", vec![0x12, 0x08]),
        ("A_AAC/MPEG4/LC", Vec::new()),
        ("A_AAC/MPEG2/LC", Vec::new()),
    ] {
        let track = MuxTrack::audio(id, private, 44100.0, 1);
        let f = mux(&track, &p, &Options::default());
        let mut d = open(&f);
        assert_eq!((d.format().sample_rate, d.format().channels), (44100, 1));
        assert!(drain(&mut d) == want, "{id}");
        // Noise substitution draws from the decoder's generator, which a seek restarts.
        check_seeks(&f, &want, 1, &[0, 1, 1024, 50_000, 122_879], false);
    }
    assert_eq!(
        crate::codecs::legacy_asc(2, 44100, 1, None),
        vec![0x12, 0x08]
    );
    assert_eq!(
        crate::codecs::legacy_asc(2, 24000, 2, Some(48000)),
        vec![0x2B, 0x11, 0x88, 0x00]
    );
    let main = MuxTrack::audio("A_AAC/MPEG4/MAIN", Vec::new(), 44100.0, 1);
    let f = mux(&main, &p, &Options::default());
    assert!(matches!(
        MkvDecoder::new(Cursor::new(f)),
        Err(lj_core::Error::Unsupported(_))
    ));
}

/// The first blocks after a seek to `target` on a fresh decoder, eight thousand frames.
fn he_after_seek(file: &[u8], warmup: Option<SeekWarmup>, target: u64) -> Vec<f32> {
    let mut d = open(file);
    if let Some(w) = warmup {
        d.set_seek_warmup(w);
    }
    assert_eq!(d.seek_sample(target).unwrap(), target);
    let (mut out, mut block) = (Vec::new(), Vec::new());
    while out.len() < 2 * 8000 {
        assert!(d.read(&mut block).unwrap() > 0);
        out.extend_from_slice(&block);
    }
    out.truncate(2 * 8000);
    out
}

fn he_file(packets: &[Vec<u8>], cluster_ns: u64) -> Vec<u8> {
    use lj_codec_aac::testenc::{CONFIG, PACKET_FRAMES};
    let p = timed(packets, &vec![PACKET_FRAMES as u64; packets.len()], 44100);
    let mut track = MuxTrack::audio("A_AAC", CONFIG.to_vec(), 22050.0, 2);
    track.output_rate = Some(44100.0);
    let options = Options {
        cluster_ns,
        ..Options::default()
    };
    mux(&track, &p, &options)
}

/// The error of `got` against the start of `want`, relative to `want`'s power.
fn relative_error(got: &[f32], want: &[f32]) -> f32 {
    let e: f32 = got.iter().zip(want).map(|(a, b)| (a - b).powi(2)).sum();
    let p: f32 = want[..got.len()].iter().map(|b| b * b).sum();
    e / p
}

#[test]
fn a_full_warm_up_reaches_the_headers_he_aac_needs() {
    use lj_codec_aac::testenc::stream;
    // HE-AAC v2 with a stereo header every 50 packets, HE-AAC with an SBR header every 50;
    // clusters shorter than the warm-up and longer than several headers' distance.
    for (packets, stereo) in [
        (stream(240, 5, Some(50)), true),
        (stream(240, 50, None), false),
    ] {
        for cluster_ns in [100_000_000, 1_000_000_000, 5_000_000_000] {
            let file = he_file(&packets, cluster_ns);
            let full = drain(&mut open(&file));
            let mut late = 0;
            for packet in [40u64, 95, 130, 180, 199] {
                let target = packet * 2048 + 700;
                let truth = &full[2 * target as usize..];
                let plain = he_after_seek(&file, None, target);
                assert!(plain == he_after_seek(&file, Some(SeekWarmup::Frozen), target));
                late += usize::from(relative_error(&plain, truth) > 1e-3);
                let settled = he_after_seek(&file, Some(SeekWarmup::Full), target);
                let e = relative_error(&settled, truth);
                assert!(e < 1e-4, "stereo {stereo}, packet {packet}: {e}");
            }
            // What the default lacks shows wherever a cluster does not start far enough back.
            assert!(late > 0 || cluster_ns > 1_000_000_000, "stereo {stereo}");
        }
    }
}

/// Two seconds are missing before the target (packets and timestamps): the way back to a header
/// leads over the hole, and the seek still lands where the timestamps say.
#[test]
fn a_hole_on_the_way_back_to_a_header_does_not_move_the_target() {
    use lj_codec_aac::testenc::{stream, CONFIG, PACKET_FRAMES};
    let packets = stream(240, 5, Some(50));
    let full = drain(&mut open(&he_file(&packets, 100_000_000)));
    let mut p = timed(&packets, &vec![PACKET_FRAMES as u64; packets.len()], 44100);
    p.drain(105..148);
    // The hole is no whole number of packets long.
    for late in &mut p[105..] {
        late.ts_ns += 17_000_000;
    }
    let mut track = MuxTrack::audio("A_AAC", CONFIG.to_vec(), 22050.0, 2);
    track.output_rate = Some(44100.0);
    let options = Options {
        cluster_ns: 100_000_000,
        ..Options::default()
    };
    let file = mux(&track, &p, &options);
    // Packet 149 needs the header of packet 100; 150 brings the next one.
    let shift = 17 * 44_100 / 1000;
    let target = 149 * PACKET_FRAMES as u64 + 300 + shift;
    let got = he_after_seek(&file, Some(SeekWarmup::Full), target);
    // The first packets behind the hole overlap ones that are not there: a packet further on.
    let got = &got[2 * PACKET_FRAMES..];
    let from = target - shift + PACKET_FRAMES as u64;
    // The place is known to a tick of the timestamps, 44 samples and some.
    let error = |by: usize| relative_error(got, &full[2 * (from as usize - 60 + by)..]);
    let nearest = (0..120).map(error).fold(f32::MAX, f32::min);
    assert!(nearest < 1e-2, "{nearest}");
}

/// A stream whose stereo header never comes again: the seek gives up and lands all the same.
#[test]
fn a_seek_without_a_header_in_reach_still_lands() {
    let packets = lj_codec_aac::testenc::stream(700, 5, Some(0));
    for cluster_ns in [40_000_000, 5_000_000_000] {
        let file = he_file(&packets, cluster_ns);
        let v = he_after_seek(&file, Some(SeekWarmup::Full), 600 * 2048 + 9);
        assert!(v.iter().any(|&x| x != 0.0));
        assert!(v.chunks(2).all(|c| c[0] == c[1]));
    }
}

// --- MPEG audio ---------------------------------------------------------------------------

#[test]
fn mp3_matches_the_raw_frames() {
    use lj_codec_mp3::header::Layer;
    use lj_codec_mp3::testgen::{layer3_stream, GenMode, GenOptions};
    let o = GenOptions {
        layer: Layer::III,
        sample_rate: 44100,
        mode: GenMode::Joint { ext: 0b1111 },
        crc: false,
        frames: 80,
        bitrate: (9, 11),
        reservoir: true,
        short_blocks: true,
        mixed_blocks: false,
        stuffing: false,
        same_blocks: true,
    };
    let bytes = layer3_stream(&o, 5);
    let mut r = lj_codec_mp3::Mp3Reader::new(Cursor::new(bytes.clone())).unwrap();
    let mut want = Vec::new();
    let mut offsets = Vec::new();
    let mut buf = Vec::new();
    while let Some(f) = r.next_raw_frame(&mut buf).unwrap() {
        offsets.push(f.offset.unwrap() as usize);
        want.extend_from_slice(&buf);
    }
    offsets.push(bytes.len());
    let packets: Vec<Vec<u8>> = offsets
        .windows(2)
        .map(|w| bytes[w[0]..w[1]].to_vec())
        .collect();
    let lens = vec![1152u64; packets.len()];
    let track = MuxTrack::audio("A_MPEG/L3", Vec::new(), 44100.0, 2);
    let f = mux(&track, &timed(&packets, &lens, 44100), &Options::default());
    assert!(drain(&mut open(&f)) == want);
    let total = (want.len() / 2) as u64;
    check_seeks(&f, &want, 2, &[0, 1, 30_000, 60_000, total - 1], true);
}

// --- ALAC ---------------------------------------------------------------------------------

#[test]
fn alac_matches_its_frame_decoder() {
    use lj_codec_alac::testenc::{config, cookie, standard_layout, ElemOpts, Encoder};
    let cfg = config(4096, 16, 2, 44100);
    let mut r = Rng(1);
    let x: Vec<i32> = (0..4096 * 2 * 12 + 1000)
        .map(|i| ((i as f64 * 0.003).sin() * 20000.0) as i32 + (r.next() % 64) as i32)
        .collect();
    let enc = Encoder::new(cfg);
    let packets: Vec<Vec<u8>> = x
        .chunks(4096 * 2)
        .map(|c| enc.frame(c, &standard_layout(2), &|_| ElemOpts::default()))
        .collect();
    let lens: Vec<u64> = x.chunks(4096 * 2).map(|c| (c.len() / 2) as u64).collect();
    let want: Vec<f32> = x.iter().map(|&v| v as f32 / 32768.0).collect();
    let track = MuxTrack::audio("A_ALAC", cookie(&cfg), 44100.0, 2);
    let f = mux(&track, &timed(&packets, &lens, 44100), &Options::default());
    assert!(drain(&mut open(&f)) == want);
    check_seeks(&f, &want, 2, &[0, 5, 4096, 40_000, 50_151], true);
}

// --- Files from another writer --------------------------------------------------------------

/// Matroska files written by ffmpeg (run as a black box on a generated two-tone chirp: its own
/// muxer, libvorbis, libopus, its AAC and FLAC encoders), with Cues (a file) and without them
/// (written to a pipe, so the muxer cannot go back), small clusters: every seek lands on its
/// target and gives the straight decode's samples, exactly for Vorbis and FLAC, within a small
/// tolerance for Opus and AAC (their decoders restart from a pre-roll). Run with `--ignored
/// --nocapture`; needs ffmpeg, writes only temporary files.
#[test]
#[ignore]
fn seeks_in_ffmpeg_files_match_the_straight_decode() {
    use std::process::{Command, Stdio};
    let Some(ff) = [
        "/opt/homebrew/bin/ffmpeg",
        "/usr/local/bin/ffmpeg",
        "/usr/bin/ffmpeg",
    ]
    .into_iter()
    .find(|p| std::path::Path::new(p).exists()) else {
        eprintln!("no ffmpeg");
        return;
    };
    let dir = std::env::temp_dir().join(format!("lj-mkv-seek-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cases: [(&str, u32, &[&str], bool); 7] = [
        ("vorbis", 44100, &["-c:a", "libvorbis", "-q:a", "4"], true),
        ("vorbis", 48000, &["-c:a", "libvorbis", "-q:a", "2"], true),
        ("vorbis", 22050, &["-c:a", "libvorbis"], true),
        ("vorbis", 96000, &["-c:a", "libvorbis"], true),
        ("opus", 48000, &["-c:a", "libopus", "-b:a", "96k"], false),
        ("aac", 44100, &["-c:a", "aac", "-b:a", "128k"], false),
        ("flac", 44100, &["-c:a", "flac"], true),
    ];
    let mut r = Rng(99);
    for (name, rate, codec, exact) in cases {
        let src = format!(
            "aevalsrc=0.3*sin(2*PI*440*t)+0.2*sin(2*PI*(200+300*t)*t)|0.3*sin(2*PI*660*t)+0.1*sin(2*PI*3000*t*t/8):s={rate}:d=8"
        );
        for cues in [true, false] {
            let mut args: Vec<String> = [
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                &src,
            ]
            .iter()
            .map(|s| s.to_string())
            .collect();
            args.extend(codec.iter().map(|s| s.to_string()));
            args.extend(["-cluster_time_limit", "300", "-f", "matroska"].map(String::from));
            let bytes = if cues {
                let out = dir.join(format!("{name}-{rate}.mka"));
                args.push("-y".into());
                args.push(out.display().to_string());
                assert!(Command::new(ff).args(&args).status().unwrap().success());
                std::fs::read(&out).unwrap()
            } else {
                args.push("pipe:1".into());
                let o = Command::new(ff)
                    .args(&args)
                    .stdout(Stdio::piped())
                    .output()
                    .unwrap();
                assert!(o.status.success());
                o.stdout
            };
            let mut d = open(&bytes);
            assert_eq!(d.demuxer().has_cues(), cues, "{name} {rate}");
            let ch = d.format().channels as usize;
            let full = drain(&mut d);
            let total = (full.len() / ch) as u64;
            let mut targets = vec![0, 1, 63, 64, 65, 1000, total / 2, total - 1, total];
            for _ in 0..60 {
                targets.push(r.next() % total);
            }
            let mut worst = 0f32;
            for &t in &targets {
                let landed = d.seek_sample(t).expect("seek");
                assert_eq!(landed, t, "{name} {rate} cues {cues}: landed");
                let mut got = Vec::new();
                let mut buf = Vec::new();
                while got.len() < 4096 * ch && d.read(&mut buf).unwrap() > 0 {
                    got.extend_from_slice(&buf);
                }
                let from = t as usize * ch;
                if got.len() < 4096 * ch {
                    assert_eq!(
                        got.len(),
                        full.len() - from,
                        "{name} {rate}: length after {t}"
                    );
                }
                let n = got.len().min(full.len() - from);
                let diff = max_diff(&got[..n], &full[from..from + n]);
                if exact {
                    assert!(
                        diff == 0.0,
                        "{name} {rate} cues {cues}: samples after {t} differ by {diff}"
                    );
                }
                worst = worst.max(diff);
            }
            eprintln!(
                "{name} {rate} Hz, cues {cues}: {} targets, worst difference {worst}",
                targets.len()
            );
            if !exact {
                assert!(worst < 5e-3, "{name} {rate}: {worst}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// --- Not ours, damage ---------------------------------------------------------------------

#[test]
fn other_content_is_not_ours() {
    for junk in [
        &b"OggS\0\x02"[..],
        b"fLaC\0\0\0\x22",
        b"",
        b"\x1a\x45\xdf\xa3",
    ] {
        match MkvDecoder::new(Cursor::new(junk.to_vec())) {
            Err(e) => assert!(is_not_our_format(&e)),
            Ok(_) => panic!("opened junk"),
        }
    }
    // Matroska with an undecodable codec is ours, and says why.
    let f = mux(
        &MuxTrack::audio("A_DTS", Vec::new(), 48000.0, 2),
        &timed(&[vec![1, 2, 3]], &[512], 48000),
        &Options::default(),
    );
    match MkvDecoder::new(Cursor::new(f)) {
        Err(e) => assert!(!is_not_our_format(&e) && e.to_string().contains("A_DTS")),
        Ok(_) => panic!("decoded DTS"),
    }
}

/// Every truncation and many random byte changes of small PCM and FLAC files: no panic, and
/// reading and seeking end.
#[test]
fn damaged_files_never_panic() {
    use lj_codecs::flac::testenc::*;
    let mut trng = lj_codecs::flac::testenc::Rng(2);
    let mut frames = Vec::new();
    let mut all = vec![Vec::new()];
    for i in 0..8u64 {
        let chans = vec![signal(&mut trng, 192, 16, 0, i as f64)];
        let h = Header {
            variable: false,
            number: i,
            rate_code: 0,
            rate: 0,
            size_code: 0,
            block_code: None,
        };
        frames.push(frame(
            &h,
            Assign::Independent,
            16,
            &chans,
            &[Sub::new(Kind::Fixed(2))],
        ));
        all[0].extend(chans[0].clone());
    }
    let info = Info {
        rate: 8000,
        channels: 1,
        bits: 16,
        total: 8 * 192,
        min_block: 192,
        max_block: 192,
        md5: md5_of(&all, 16),
    };
    let mut cp = b"fLaC".to_vec();
    cp.extend([0x80, 0, 0, 34]);
    cp.extend(streaminfo(&info));
    let flac = mux(
        &MuxTrack::audio("A_FLAC", cp, 8000.0, 1),
        &timed(&frames, &[192; 8], 8000),
        &Options {
            lacing: Lacing::Ebml,
            per_block: 2,
            cluster_ns: 50_000_000,
            ..Options::default()
        },
    );
    let pcm_packets: Vec<Vec<u8>> = (0..10).map(|i| vec![i as u8; 200]).collect();
    let pcm = mux(
        &pcm_track("A_PCM/INT/LIT", 16, 1),
        &timed(&pcm_packets, &[100; 10], 44100),
        &Options::default(),
    );
    let run = |b: Vec<u8>| {
        if let Ok(mut d) = MkvDecoder::new(Cursor::new(b)) {
            let mut buf = Vec::new();
            for _ in 0..10_000 {
                match d.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
            let _ = d.seek(50);
            for _ in 0..10_000 {
                match d.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        }
    };
    for f in [&flac, &pcm] {
        for cut in 0..f.len() {
            run(f[..cut].to_vec());
        }
        let mut r = Rng(0xBAD);
        for _ in 0..2000 {
            let mut b = f.clone();
            for _ in 0..1 + r.next() % 3 {
                let i = (r.next() % b.len() as u64) as usize;
                b[i] = r.next() as u8;
            }
            run(b);
        }
    }
}

/// A file built element by element with header values at their extremes: 8-byte
/// TimestampScale, CodecDelay, SeekPreRoll and cluster Timestamps (raw, so a value past
/// `i64::MAX` reads negative), DiscardPadding at either end. PCM, 16-bit stereo, 100 frames
/// per block.
fn extreme_file(scale: u64, delay: u64, preroll: u64, clusters: &[u64], discard: i64) -> Vec<u8> {
    use lj_mkv::ebml::*;
    use lj_mkv::mux::{el, uint_el};
    let w = false;
    let raw8 = |id: u32, v: u64| el(id, &v.to_be_bytes(), w);
    let mut head = el(DOC_TYPE, b"matroska", w);
    head.extend(uint_el(EBML_MAX_ID_LENGTH, 4, w));
    head.extend(uint_el(EBML_MAX_SIZE_LENGTH, 8, w));
    let mut file = el(EBML, &head, w);
    let mut seg = el(INFO, &raw8(TIMESTAMP_SCALE, scale), w);
    let mut audio = el(SAMPLING_FREQUENCY, &44100f64.to_be_bytes(), w);
    audio.extend(uint_el(CHANNELS, 2, w));
    audio.extend(uint_el(BIT_DEPTH, 16, w));
    let mut entry = uint_el(TRACK_NUMBER, 1, w);
    entry.extend(uint_el(TRACK_TYPE, 2, w));
    entry.extend(el(CODEC_ID, b"A_PCM/INT/LIT", w));
    entry.extend(raw8(CODEC_DELAY, delay));
    entry.extend(raw8(SEEK_PRE_ROLL, preroll));
    entry.extend(el(AUDIO, &audio, w));
    seg.extend(el(TRACKS, &el(TRACK_ENTRY, &entry, w), w));
    for (k, &ts) in clusters.iter().enumerate() {
        let mut c = raw8(TIMESTAMP, ts);
        for (j, rel) in [0i16, 2, i16::MAX, i16::MIN].into_iter().enumerate() {
            let mut b = vec![0x81];
            b.extend(rel.to_be_bytes());
            b.push(0x80);
            b.extend(vec![(k * 4 + j) as u8; 400]);
            if j == 1 {
                let mut g = el(BLOCK, &b, w);
                g.extend(el(DISCARD_PADDING, &discard.to_be_bytes(), w));
                c.extend(el(BLOCK_GROUP, &g, w));
            } else {
                c.extend(el(SIMPLE_BLOCK, &b, w));
            }
        }
        seg.extend(el(CLUSTER, &c, w));
    }
    file.extend(el(SEGMENT, &seg, w));
    file
}

/// Header values at their extremes never overflow the position arithmetic (debug builds check
/// every operation): reading, seeking and the duration all end.
#[test]
fn extreme_header_values_never_overflow() {
    let big = [0, 1, 1 << 20, i64::MAX as u64, u64::MAX];
    let clusters: [&[u64]; 4] = [
        &[0, 1, 2],
        &[i64::MAX as u64, 0, u64::MAX],
        &[u64::MAX, u64::MAX - 1],
        &[1 << 62, 1 << 63, 3 << 62],
    ];
    let mut opened = 0;
    for &scale in &big {
        for &delay in &[0, 1000, u64::MAX] {
            for &preroll in &[0, u64::MAX] {
                for c in clusters {
                    for discard in [0, i64::MIN, i64::MAX, -1, 1] {
                        let f = extreme_file(scale, delay, preroll, c, discard);
                        let Ok(mut d) = MkvDecoder::new(Cursor::new(f)) else {
                            continue;
                        };
                        opened += 1;
                        let _ = d.duration_ms();
                        let mut buf = Vec::new();
                        let mut n = 0;
                        while matches!(d.read(&mut buf), Ok(k) if k > 0) {
                            n += 1;
                            assert!(n < 1000);
                        }
                        for t in [0, 1, 150, 1 << 40, u64::MAX] {
                            let _ = d.seek_sample(t);
                            let mut n = 0;
                            while matches!(d.read(&mut buf), Ok(k) if k > 0) {
                                n += 1;
                                assert!(n < 1000);
                            }
                            let _ = d.seek(t);
                        }
                    }
                }
            }
        }
    }
    assert!(opened > 100, "{opened}");
}

// --- Channel layouts ----------------------------------------------------------------------

/// The decoder names the speakers the codec's own configuration gives, as the codec's own
/// container path does: integer PCM has the conventional layout for its count, an Opus head of
/// mapping family 255 names none.
#[test]
fn channel_layouts_follow_the_codec_configuration() {
    let pcm: Vec<u8> = (0..6 * 2 * 1024).map(|i| i as u8).collect();
    let file = mux(
        &pcm_track("A_PCM/INT/LIT", 16, 6),
        &timed(&[pcm], &[1024], 44100),
        &Options::default(),
    );
    let d = open(&file);
    assert_eq!(d.format().channels, 6);
    assert_eq!(d.channel_layout(), lj_core::ChannelLayout::default_for(6));

    let mut head = opus_head(1, 0);
    *head.last_mut().unwrap() = 255; // mapping family
    head.extend([1u8, 0, 0]); // one stream, none coupled, channel 0 from stream 0
    let (packets, lens) = opus_packets(10, false);
    let file = mux(
        &MuxTrack::audio("A_OPUS", head, 48000.0, 1),
        &timed(&packets, &lens, 48000),
        &Options::default(),
    );
    let d = open(&file);
    assert_eq!(d.channel_layout().mask, 0);
    assert_eq!(d.channel_layout().channels, 1);
}
