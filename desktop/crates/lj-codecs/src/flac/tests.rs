// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Always-on FLAC tests over streams built in code by `testenc`.

use std::io::Cursor;

use super::testenc::*;
use super::FlacReader;

/// Decodes a whole stream to interleaved samples.
fn decode_all(data: Vec<u8>) -> (Vec<i32>, FlacReader<Cursor<Vec<u8>>>) {
    let mut r = FlacReader::new(Cursor::new(data)).expect("open");
    let mut all = Vec::new();
    let mut buf = Vec::new();
    while r.read_block(&mut buf).expect("read") > 0 {
        all.extend_from_slice(&buf);
    }
    (all, r)
}

fn interleave(chans: &[Vec<i64>]) -> Vec<i32> {
    let mut v = Vec::new();
    for i in 0..chans[0].len() {
        for c in chans {
            v.push(c[i] as i32);
        }
    }
    v
}

fn hdr(number: u64) -> Header {
    Header {
        variable: false,
        number,
        rate_code: 0,
        rate: 0,
        size_code: 0,
        block_code: None,
    }
}

/// Every subframe kind and option, for every bit depth and channel assignment.
fn kinds(rng: &mut Rng) -> Vec<Sub> {
    let mut v = vec![
        Sub::new(Kind::Verbatim),
        Sub::new(Kind::Fixed(0)),
        Sub::new(Kind::Fixed(1)),
        Sub::new(Kind::Fixed(2)),
        Sub::new(Kind::Fixed(3)),
        Sub::new(Kind::Fixed(4)),
    ];
    for order in [1usize, 2, 8, 12, 31, 32] {
        // Keep the prediction no larger than the signal so residuals stay codable.
        let log_order = (order as u32).next_power_of_two().trailing_zeros();
        let precision = 1 + rng.below((15 - log_order) as u64) as u32;
        let lim = 1i64 << (precision - 1);
        let coefs = (0..order)
            .map(|_| rng.below(2 * lim as u64) as i64 - lim)
            .collect();
        v.push(Sub::new(Kind::Lpc {
            coefs,
            precision,
            shift: (precision - 1 + log_order).min(15),
        }));
    }
    // A sensible LPC predictor for the sine, so residuals are small.
    v.push(Sub::new(Kind::Lpc {
        coefs: vec![7998, -3999],
        precision: 15,
        shift: 12,
    }));
    let mut out = Vec::new();
    for (i, mut s) in v.into_iter().enumerate() {
        s.rice5 = i % 2 == 1;
        s.part_order = (i % 4) as u32;
        if i % 3 == 0 {
            s.escape_parts = vec![0, 2];
        }
        out.push(s);
    }
    out
}

#[test]
fn every_subframe_kind_assignment_and_depth() {
    let mut rng = Rng(0x1234_5678);
    let block = 256;
    for bits in [4u32, 8, 12, 16, 20, 24, 32] {
        for assign in [
            Assign::Independent,
            Assign::LeftSide,
            Assign::SideRight,
            Assign::MidSide,
        ] {
            let mut frames = Vec::new();
            let mut all: Vec<Vec<i64>> = vec![Vec::new(), Vec::new()];
            let subs = kinds(&mut rng);
            for (n, sub) in subs.iter().enumerate() {
                let mut sub = sub.clone();
                let mut wasted = 0;
                if bits >= 12 && n % 5 == 4 {
                    wasted = 3;
                    // A mid channel of samples with 3 zero low bits keeps only 2 of them.
                    sub.wasted = if assign == Assign::MidSide { 2 } else { 3 };
                }
                let chans = vec![
                    signal(&mut rng, block, bits, wasted, n as f64),
                    signal(&mut rng, block, bits, wasted, n as f64 + 1.0),
                ];
                let subs2 = [sub.clone(), sub];
                frames.push(frame(&hdr(n as u64), assign, bits, &chans, &subs2));
                for (a, c) in all.iter_mut().zip(&chans) {
                    a.extend(c);
                }
            }
            // A constant frame to finish.
            let chans = vec![vec![-3i64; block], vec![5i64; block]];
            let c = Sub::new(Kind::Constant);
            frames.push(frame(
                &hdr(subs.len() as u64),
                assign,
                bits,
                &chans,
                &[c.clone(), c],
            ));
            for (a, c) in all.iter_mut().zip(&chans) {
                a.extend(c);
            }
            let total = all[0].len() as u64;
            let info = Info {
                rate: 44100,
                channels: 2,
                bits,
                total,
                min_block: block as u16,
                max_block: block as u16,
                md5: md5_of(&all, bits),
            };
            let (got, r) = decode_all(stream(&info, &[], &frames));
            assert_eq!(
                r.damaged_frames(),
                0,
                "bits {bits} {assign:?}: {:?}",
                r.last_damage()
            );
            assert_eq!(got, interleave(&all), "bits {bits} {assign:?}");
            assert_eq!(r.md5_ok(), Some(true), "bits {bits} {assign:?}");
        }
    }
}

#[test]
fn full_scale_32_bit_side_channel() {
    // Left and right at opposite extremes: the side channel needs all 33 bits.
    let left = vec![i32::MAX as i64, i32::MIN as i64, i32::MAX as i64, 0, -1, 1];
    let right = vec![i32::MIN as i64, i32::MAX as i64, i32::MIN as i64, 0, 1, -1];
    let chans = vec![left, right];
    for assign in [Assign::LeftSide, Assign::SideRight, Assign::MidSide] {
        for kind in [Kind::Verbatim, Kind::Fixed(1), Kind::Fixed(2)] {
            let s = Sub::new(kind.clone());
            let f = frame(&hdr(0), assign, 32, &chans, &[s.clone(), s]);
            let info = Info {
                rate: 48000,
                channels: 2,
                bits: 32,
                total: 6,
                min_block: 6,
                max_block: 6,
                md5: md5_of(&chans, 32),
            };
            let (got, r) = decode_all(stream(&info, &[], &[f]));
            assert_eq!(got, interleave(&chans), "{assign:?} {kind:?}");
            assert_eq!(r.md5_ok(), Some(true));
        }
    }
}

#[test]
fn many_channels_variable_blocks_and_header_codes() {
    let mut rng = Rng(99);
    let bits = 16;
    let mut frames = Vec::new();
    let mut all: Vec<Vec<i64>> = vec![Vec::new(); 8];
    let mut sample = 0u64;
    let sizes = [
        1usize, 2, 16, 17, 192, 255, 256, 257, 576, 1000, 4608, 4096, 3,
    ];
    for (n, &block) in sizes.iter().enumerate() {
        let chans: Vec<Vec<i64>> = (0..8)
            .map(|c| signal(&mut rng, block, bits, 0, c as f64))
            .collect();
        let order = 4.min(block);
        let subs: Vec<Sub> = (0..8).map(|_| Sub::new(Kind::Fixed(order))).collect();
        let (rate_code, rate) = match n % 4 {
            0 => (12, 96_000),
            1 => (13, 96_000),
            2 => (14, 96_000),
            _ => (11, 96_000),
        };
        let h = Header {
            variable: true,
            number: sample,
            rate_code,
            rate,
            size_code: 4,
            block_code: if n % 2 == 0 && block <= 256 {
                Some(6)
            } else {
                None
            },
        };
        frames.push(frame(&h, Assign::Independent, bits, &chans, &subs));
        sample += block as u64;
        for (a, c) in all.iter_mut().zip(&chans) {
            a.extend(c);
        }
    }
    let info = Info {
        rate: 96_000,
        channels: 8,
        bits,
        total: 0, // unknown: found by decoding the tail
        min_block: 1,
        max_block: 4608,
        md5: md5_of(&all, bits),
    };
    let data = stream(&info, &[(1, vec![0; 3000]), (4, b"junk".to_vec())], &frames);
    let mut with_id3 = b"ID3\x03\0\0\0\0\x01\x00".to_vec();
    with_id3.extend(vec![0u8; 128]);
    with_id3.extend(&data);
    let (got, r) = decode_all(with_id3);
    assert_eq!(r.total_samples(), Some(sample));
    assert_eq!(r.damaged_frames(), 0);
    assert_eq!(got, interleave(&all));
    assert_eq!(r.md5_ok(), Some(true));
}

/// A 2-channel 16-bit stream of `frames` fixed-size frames, with a SEEKTABLE when asked.
fn plain_stream(nframes: usize, block: usize, seektable: bool) -> (Vec<u8>, Vec<Vec<i64>>) {
    cut_stream(nframes, block, seektable, 0)
}

/// The same without its first `skip` frames, everything else left as it was: what cutting a file
/// without encoding it again makes.
fn cut_stream(
    nframes: usize,
    block: usize,
    seektable: bool,
    skip: usize,
) -> (Vec<u8>, Vec<Vec<i64>>) {
    let mut rng = Rng(7);
    let mut frames = Vec::new();
    let mut all: Vec<Vec<i64>> = vec![Vec::new(), Vec::new()];
    for n in 0..nframes {
        let len = if n + 1 == nframes { block / 3 } else { block };
        let chans = vec![
            signal(&mut rng, len, 16, 0, n as f64 * 2.56),
            signal(&mut rng, len, 16, 0, n as f64 * 2.56 + 0.5),
        ];
        let s = Sub {
            part_order: 2.min(len.trailing_zeros()),
            ..Sub::new(Kind::Fixed(2))
        };
        frames.push(frame(
            &hdr(n as u64),
            Assign::MidSide,
            16,
            &chans,
            &[s.clone(), s],
        ));
        for (a, c) in all.iter_mut().zip(&chans) {
            a.extend(c);
        }
    }
    let total = all[0].len() as u64;
    let info = Info {
        rate: 44100,
        channels: 2,
        bits: 16,
        total,
        min_block: block as u16,
        max_block: block as u16,
        md5: md5_of(&all, 16),
    };
    let mut extra = Vec::new();
    if seektable {
        let mut st = Vec::new();
        let mut off = 0u64;
        for (n, f) in frames.iter().enumerate() {
            if n % 5 == 0 {
                st.extend((n as u64 * block as u64).to_be_bytes());
                st.extend(off.to_be_bytes());
                st.extend((block as u16).to_be_bytes());
            }
            off += f.len() as u64;
        }
        // A placeholder point, which must be ignored.
        st.extend(u64::MAX.to_be_bytes());
        st.extend([0u8; 10]);
        extra.push((3u8, st));
    }
    for a in &mut all {
        a.drain(..skip * block);
    }
    (stream(&info, &extra, &frames[skip..]), all)
}

fn check_seeks(data: Vec<u8>, all: &[Vec<i64>]) {
    let want = interleave(all);
    let total = all[0].len() as u64;
    let mut r = FlacReader::new(Cursor::new(data)).unwrap();
    let mut rng = Rng(42);
    let mut buf = Vec::new();
    let mut targets: Vec<u64> = (0..60).map(|_| rng.below(total + 100)).collect();
    targets.extend([0, 1, total - 1, total, total + 5, 4095, 4096, 4097]);
    for t in targets {
        let landed = r.seek_sample(t).unwrap();
        assert_eq!(landed, t.min(total), "seek to {t}");
        let n = r.read_block(&mut buf).unwrap();
        if t >= total {
            assert_eq!(n, 0);
            continue;
        }
        assert!(n > 0);
        let start = t as usize * 2;
        assert_eq!(&buf[..], &want[start..start + buf.len()], "seek to {t}");
    }
}

#[test]
fn a_song_cut_out_of_a_longer_file_has_its_own_length_and_places() {
    for seektable in [true, false] {
        let (data, all) = cut_stream(120, 4096, seektable, 50);
        let r = FlacReader::new(Cursor::new(data.clone())).unwrap();
        assert_eq!(r.total_samples(), Some(all[0].len() as u64));
        check_seeks(data, &all);
    }
}

/// A shorter song joined behind a longer one is counted from 0 again: its end is not the end of
/// the whole. A file that is only cut short has the length it has.
#[test]
fn joined_songs_are_not_taken_for_one_cut_short() {
    let (long, all) = plain_stream(60, 4096, false);
    let stated = all[0].len() as u64;
    let mut joined = long.clone();
    joined.extend(plain_stream(20, 4096, false).0);
    let r = FlacReader::new(Cursor::new(joined)).unwrap();
    assert_eq!(r.total_samples(), Some(stated));
    // Of three, none of the places looked at lies past the end of the last one.
    let (first, all) = plain_stream(100, 4096, false);
    let joined = [&first[..], &first, &plain_stream(90, 4096, false).0].concat();
    let r = FlacReader::new(Cursor::new(joined)).unwrap();
    assert_eq!(r.total_samples(), Some(all[0].len() as u64));
    let cut = long[..long.len() / 3].to_vec();
    let total = FlacReader::new(Cursor::new(cut)).unwrap().total_samples();
    assert!(total.is_some_and(|t| t > 0 && t < stated / 2), "{total:?}");
}

#[test]
fn seeks_with_and_without_seektable() {
    for seektable in [true, false] {
        let (data, all) = plain_stream(120, 4096, seektable);
        check_seeks(data, &all);
    }
}

#[test]
fn bisection_on_a_long_stream() {
    // Large enough that bisection takes several steps.
    let (data, all) = plain_stream(400, 4096, false);
    assert!(data.len() > 1_000_000);
    check_seeks(data, &all);
}

#[test]
fn damaged_frame_is_skipped_and_replaced_by_silence() {
    let (mut data, all) = plain_stream(10, 4096, false);
    // Flip a byte in the middle of the file (inside some frame's subframe data).
    let mid = data.len() / 2;
    data[mid] ^= 0x10;
    let (got, r) = decode_all(data);
    assert_eq!(r.damaged_frames(), 1);
    assert!(r.last_damage().is_some());
    assert_eq!(r.md5_ok(), None);
    let want = interleave(&all);
    // Same length; exactly one frame (4096 * 2 samples) differs and is silent.
    assert_eq!(got.len(), want.len());
    let bad: Vec<usize> = (0..got.len()).filter(|&i| got[i] != want[i]).collect();
    let first = bad[0] / 8192 * 8192;
    assert!(got[first..first + 8192].iter().all(|&s| s == 0));
    assert!(bad.iter().all(|&i| i >= first && i < first + 8192));
}

#[test]
fn trailing_junk_and_id3v1_are_not_damage() {
    let (mut data, all) = plain_stream(3, 1024, false);
    data.extend(b"TAG");
    data.extend([0u8; 125]);
    let (got, r) = decode_all(data);
    assert_eq!(r.damaged_frames(), 0);
    assert_eq!(got, interleave(&all));
    assert_eq!(r.md5_ok(), Some(true));
}

/// Damaged inputs: errors or audio are fine, panics and endless loops are not.
fn survive(data: Vec<u8>) {
    let Ok(mut r) = FlacReader::new(Cursor::new(data)) else {
        return;
    };
    let mut buf = Vec::new();
    let mut frames = 0u64;
    let limit = 64 * 1024 * 1024;
    while let Ok(n) = r.read_block(&mut buf) {
        if n == 0 {
            break;
        }
        frames += n as u64;
        assert!(frames < limit, "runaway output");
    }
    let _ = r.seek_sample(1000);
    let _ = r.read_block(&mut buf);
    let _ = r.seek_sample(0);
    let _ = r.read_block(&mut buf);
}

#[test]
fn truncation_and_bit_flips_never_panic() {
    let (data, _) = plain_stream(12, 1152, true);
    let mut rng = Rng(2026);
    for _ in 0..300 {
        let cut = rng.below(data.len() as u64) as usize;
        survive(data[..cut].to_vec());
    }
    for _ in 0..600 {
        let mut d = data.clone();
        for _ in 0..1 + rng.below(4) {
            let i = rng.below(d.len() as u64) as usize;
            d[i] ^= 1 << rng.below(8);
        }
        survive(d);
    }
    // Header area specifically (metadata lengths, STREAMINFO fields).
    for i in 0..120.min(data.len()) {
        for bit in 0..8 {
            let mut d = data.clone();
            d[i] ^= 1 << bit;
            survive(d);
        }
    }
}

#[test]
fn crafted_candidates_hit_the_resync_budget() {
    // Every 64 bytes a valid header claiming a 65536-sample verbatim frame: each candidate
    // reads 128 KiB before its CRC fails. The search must give up instead of grinding on.
    let info = Info {
        rate: 44100,
        channels: 1,
        bits: 16,
        total: 0,
        min_block: 4096,
        max_block: 4096,
        md5: [0; 16],
    };
    let mut body = Vec::new();
    while body.len() < 3 << 20 {
        let mut h = vec![0xFF, 0xF8, 0x70, 0x00, 0x00, 0xFF, 0xFF];
        h.push(crate::crc::crc8(&h));
        h.push(0x02);
        h.resize(64, 0x11);
        body.extend(h);
    }
    let data = stream(&info, &[], &[body]);
    let t = std::time::Instant::now();
    let mut r = FlacReader::new(Cursor::new(data)).unwrap();
    let mut buf = Vec::new();
    // The first search ends with an error rather than audio or an endless grind.
    assert!(r.read_block(&mut buf).is_err());
    assert!(t.elapsed().as_secs() < 30, "took {:?}", t.elapsed());
}

#[test]
fn six_channels_keep_the_file_order_which_is_the_canonical_one() {
    use lj_core::Decoder;
    // RFC 9639 9.1.3: channel assignment 5 is FL FR FC LFE BL BR, the canonical order.
    let mut rng = Rng(61);
    let bits = 16;
    let chans: Vec<Vec<i64>> = (0..6)
        .map(|c| signal(&mut rng, 1152, bits, 0, c as f64))
        .collect();
    let subs: Vec<Sub> = (0..6).map(|_| Sub::new(Kind::Verbatim)).collect();
    let mut h = hdr(0);
    h.rate = 48_000;
    let frames = vec![frame(&h, Assign::Independent, bits, &chans, &subs)];
    let info = Info {
        rate: 48_000,
        channels: 6,
        bits,
        total: 1152,
        min_block: 1152,
        max_block: 1152,
        md5: md5_of(&chans, bits),
    };
    let data = stream(&info, &[], &frames);
    let mut d = super::FlacDecoder::new(super::FlacReader::new(Cursor::new(data)).unwrap());
    assert_eq!(d.channel_layout(), lj_core::ChannelLayout::default_for(6));
    let mut out = Vec::new();
    let n = d.read(&mut out).unwrap();
    assert_eq!(n, 1152);
    for (i, f) in out.as_chunks::<6>().0.iter().enumerate() {
        for c in 0..6 {
            assert_eq!(f[c], chans[c][i] as f32 / 32768.0, "frame {i} channel {c}");
        }
    }
}

/// The frame-at-a-time decoder gives what the stream reader gives, frame by frame, from the
/// codec configuration with and without the "fLaC" marker.
#[test]
fn frame_decoder_matches_the_stream_reader() {
    let mut rng = Rng(42);
    let mut frames = Vec::new();
    let mut chans_all = vec![Vec::new(), Vec::new()];
    for i in 0..12 {
        let chans = vec![
            signal(&mut rng, 1152, 16, 0, i as f64),
            signal(&mut rng, 1152, 16, 0, i as f64 + 0.5),
        ];
        let s = Sub::new(Kind::Fixed(2));
        frames.push(frame(&hdr(i), Assign::MidSide, 16, &chans, &[s.clone(), s]));
        for (a, c) in chans_all.iter_mut().zip(&chans) {
            a.extend(c);
        }
    }
    let info = Info {
        rate: 44100,
        channels: 2,
        bits: 16,
        total: 12 * 1152,
        min_block: 1152,
        max_block: 1152,
        md5: md5_of(&chans_all, 16),
    };
    let (want, _) = decode_all(stream(&info, &[], &frames));
    let mut config = vec![0x80, 0, 0, 34];
    config.extend(streaminfo(&info));
    for cfg in [config.clone(), [b"fLaC".to_vec(), config].concat()] {
        let mut d = super::FrameDecoder::from_metadata(&cfg).expect("config");
        assert_eq!(d.info().sample_rate, 44100);
        let mut got = Vec::new();
        let mut out = Vec::new();
        for (i, f) in frames.iter().enumerate() {
            let r = d.decode(f, &mut out).expect("frame");
            assert_eq!(
                (r.first_sample, r.frames, r.len),
                (i as u64 * 1152, 1152, f.len())
            );
            got.extend_from_slice(&out);
        }
        assert_eq!(got, want);
        assert!(d.decode(&frames[0][..10], &mut out).is_err());
    }
    assert!(super::FrameDecoder::from_metadata(b"fLaC").is_err());
}
