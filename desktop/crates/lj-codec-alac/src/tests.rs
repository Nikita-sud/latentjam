// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Round trips through the test encoder, hand-made bit vectors, the reader over test MP4 and CAF
//! files, and damaged input.

use std::io::Cursor;
use std::panic::{catch_unwind, AssertUnwindSafe};

use crate::bits::BitReader;
use crate::config::AlacConfig;
use crate::frame::FrameDecoder;
use crate::predictor::sext;
use crate::rice::{dyn_decomp, AgParams};
use crate::testenc::*;
use crate::{reader_from, AlacDecoder};
use lj_core::Decoder;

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

/// Test signals in `bits`-bit range: 0 noise, 1 sine chord, 2 silence, 3 extremes, 4 square,
/// 5 sparse clicks (long zero runs), 6 slow ramp.
fn signal(kind: u32, n: usize, ch: usize, bits: u32, rng: &mut Rng) -> Vec<i32> {
    let max = ((1i64 << (bits - 1)) - 1) as f64;
    let mut v = Vec::with_capacity(n * ch);
    for i in 0..n {
        for c in 0..ch {
            let x: i64 = match kind {
                0 => sext(rng.next() as i32, bits) as i64,
                1 => {
                    let t = i as f64 / 44100.0;
                    let f = 220.0 * (1.0 + c as f64 * 0.25);
                    (max * (0.5 * (2.0 * std::f64::consts::PI * f * t).sin()
                        + 0.3 * (2.0 * std::f64::consts::PI * f * 1.5 * t).sin()))
                        as i64
                }
                2 => 0,
                3 => {
                    if (i + c) % 2 == 0 {
                        max as i64
                    } else {
                        -(max as i64) - 1
                    }
                }
                4 => {
                    if (i / (20 + c)) % 2 == 0 {
                        (max * 0.9) as i64
                    } else {
                        -(max * 0.9) as i64
                    }
                }
                5 => {
                    if rng.below(997) == 0 {
                        sext(rng.next() as i32, bits) as i64
                    } else {
                        0
                    }
                }
                _ => ((i as i64 * 37 + c as i64 * 1000) % (2 * max as i64 + 1)) - max as i64,
            };
            v.push(x as i32);
        }
    }
    v
}

fn decode(cfg: AlacConfig, packet: &[u8]) -> Result<Vec<i32>, String> {
    let mut d = FrameDecoder::new(cfg);
    let mut out = Vec::new();
    d.decode(packet, &mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

fn roundtrip(cfg: AlacConfig, x: &[i32], layout: &[Elem], opts: &dyn Fn(usize) -> ElemOpts) {
    let pkt = Encoder::new(cfg).frame(x, layout, opts);
    let got = decode(cfg, &pkt).unwrap_or_else(|e| panic!("{cfg:?}: {e}"));
    assert_eq!(got.len(), x.len(), "{cfg:?}");
    if got != x {
        let i = got.iter().zip(x).position(|(a, b)| a != b).unwrap();
        panic!("{cfg:?}: sample {i}: got {} want {}", got[i], x[i]);
    }
}

#[test]
fn hand_made_rice_vector() {
    // mb 10, pb 40, kb 14: first value +1 (zigzag 2, k 1): "110"; the mean drops into
    // zero-run mode (k 2): run 0 is "0" + one zero; then -1 (zigzag 1, minus zmode = 0): "0".
    let data = [0b1100_0000u8];
    let mut br = BitReader::new(&data);
    let mut out = [9i32; 2];
    dyn_decomp(
        &mut br,
        AgParams {
            mb: 10,
            pb: 40,
            kb: 14,
        },
        &mut out,
        16,
    )
    .unwrap();
    assert_eq!(out, [1, -1]);
    assert_eq!(br.pos(), 6);

    // An escape: nine ones, then the value in 16 bits (zigzag 0x1234 -> +0x91A).
    let mut w = BitWriter::new();
    w.ones(9);
    w.write(0x1234, 16);
    let data = w.into_bytes();
    let mut br = BitReader::new(&data);
    let mut out = [0i32; 1];
    dyn_decomp(
        &mut br,
        AgParams {
            mb: 10,
            pb: 40,
            kb: 14,
        },
        &mut out,
        16,
    )
    .unwrap();
    assert_eq!(out, [0x91A]);

    // Running off the end, and a zero run longer than the frame, are errors.
    let mut br = BitReader::new(&[0xFF]);
    assert!(dyn_decomp(
        &mut br,
        AgParams {
            mb: 10,
            pb: 40,
            kb: 14
        },
        &mut [0; 4],
        16
    )
    .is_err());
    let mut w = BitWriter::new();
    w.write(0b110, 3); // +1, then zero-run mode
    w.ones(9);
    w.write(5, 16); // run of 5 in a frame of 3
    let data = w.into_bytes();
    let mut br = BitReader::new(&data);
    assert!(dyn_decomp(
        &mut br,
        AgParams {
            mb: 10,
            pb: 40,
            kb: 14
        },
        &mut [0; 3],
        16
    )
    .is_err());
}

#[test]
fn hand_made_packets() {
    // A mono 16-bit escape frame of 2 samples with a partial count: SCE, escape, END.
    let cfg = config(4096, 16, 1, 44100);
    let mut w = BitWriter::new();
    w.write(0, 3);
    w.write(0, 4);
    w.write(0, 12);
    w.write(0b1001, 4); // partial, no shift, escape
    w.write(2, 32);
    w.write(0x8000, 16);
    w.write(0x7FFF, 16);
    w.write(7, 3);
    w.align();
    assert_eq!(decode(cfg, &w.into_bytes()).unwrap(), vec![-32768, 32767]);

    // Stereo 24-bit escape: samples are read as top 16 bits (sign-extended) and the rest.
    let cfg = config(4096, 24, 2, 44100);
    let mut w = BitWriter::new();
    w.write(1, 3);
    w.write(0, 16);
    w.write(0b1001, 4);
    w.write(1, 32);
    w.write(0x80_0001, 24);
    w.write(0x12_3456, 24);
    w.write(7, 3);
    w.align();
    assert_eq!(
        decode(cfg, &w.into_bytes()).unwrap(),
        vec![-0x7F_FFFF, 0x12_3456]
    );

    // Unused header bits set, three bytes shifted, a CCE, no END: errors.
    for (tag, unused, flags) in [(0u64, 1u64, 0b1001u64), (0, 0, 0b0111), (2, 0, 0)] {
        let mut w = BitWriter::new();
        w.write(tag, 3);
        w.write(0, 4);
        w.write(unused, 12);
        w.write(flags, 4);
        w.write(0, 64);
        assert!(decode(config(4096, 16, 1, 8000), &w.into_bytes()).is_err());
    }
    assert!(decode(config(16, 16, 1, 8000), &[]).is_err());
    // A partial count over the frame length.
    let mut w = BitWriter::new();
    w.write(0, 19);
    w.write(0b1001, 4);
    w.write(17, 32);
    w.write(0, 300);
    assert!(decode(config(16, 16, 1, 8000), &w.into_bytes()).is_err());
}

#[test]
fn every_depth_channel_count_and_signal() {
    let mut rng = Rng(7);
    for depth in [16u8, 20, 24, 32] {
        for ch in 1..=8u8 {
            for kind in 0..7 {
                let n = [4096usize, 1000, 1, 37][kind as usize % 4];
                let cfg = config(4096, depth, ch, 48000);
                let x = signal(kind, n, ch as usize, depth as u32, &mut rng);
                let layout = standard_layout(ch as usize);
                // Element options vary with the element index: matrixing, mode and order.
                let opts = |i: usize| {
                    let mut o = ElemOpts {
                        mix_bits: 2,
                        mix_res: (i as i32 % 3) + 1,
                        ..ElemOpts::default()
                    };
                    o.u.mode = (i % 2) as u32;
                    o.v.coefs = vec![300, -100, 40, -10];
                    o
                };
                roundtrip(cfg, &x, &layout, &opts);
            }
        }
    }
}

#[test]
fn escape_shift_and_matrix_paths() {
    let mut rng = Rng(11);
    for depth in [16u8, 20, 24, 32] {
        for ch in [1u8, 2] {
            let layout = standard_layout(ch as usize);
            let max_shift = if depth > 16 { 2 } else { 1 };
            for shift in 0..=max_shift {
                for &(mb, mr) in &[
                    (0u32, 0i32),
                    (2, 1),
                    (2, 3),
                    (1, -2),
                    (7, 100),
                    (0, 1),
                    (40, 5),
                    (3, -128),
                ] {
                    for kind in [0u32, 1, 3, 5] {
                        let cfg = config(4096, depth, ch, 44100);
                        let x = signal(kind, 513, ch as usize, depth as u32, &mut rng);
                        let opts = |_| ElemOpts {
                            shift,
                            mix_bits: mb,
                            mix_res: mr,
                            ..ElemOpts::default()
                        };
                        roundtrip(cfg, &x, &layout, &opts);
                    }
                }
            }
            // Escape frames at every depth.
            for kind in 0..7 {
                let cfg = config(4096, depth, ch, 44100);
                let x = signal(kind, 777, ch as usize, depth as u32, &mut rng);
                roundtrip(cfg, &x, &layout, &|_| ElemOpts {
                    escape: true,
                    ..ElemOpts::default()
                });
            }
        }
    }
}

#[test]
fn shifted_bytes_are_used() {
    let cfg = config(64, 24, 2, 44100);
    let x: Vec<i32> = (0..128)
        .map(|i| (i * 7919 % 4096 - 2048) * 256 + (i * 13 % 256))
        .collect();
    let pkt = Encoder::new(cfg).frame(&x, &standard_layout(2), &|_| ElemOpts {
        shift: 1,
        mix_bits: 2,
        mix_res: 2,
        ..ElemOpts::default()
    });
    let mut d = FrameDecoder::new(cfg);
    let mut out = Vec::new();
    d.decode(&pkt, &mut out).unwrap();
    assert_eq!(out, x);
    let f = d.features();
    assert_eq!(
        (f.cpe, f.shifted, f.matrixed, f.partial, f.escape),
        (1, 1, 1, 0, 0)
    );
}

#[test]
fn predictor_orders_modes_and_parameters() {
    let mut rng = Rng(3);
    let orders: Vec<Vec<i16>> = vec![
        vec![],
        vec![512],
        vec![1000, -500],
        vec![160, -190, 170, -130],
        vec![160, -190, 170, -130, 80, -25, 10, -3],
        (0..12).map(|i| (300 - i * 50) as i16).collect(),
        (0..16).map(|i| (i * 31 % 200 - 100) as i16).collect(),
        (0..20).map(|i| (i * 17 % 90 - 45) as i16).collect(),
        (0..30).map(|i| (i * 7 % 40 - 20) as i16).collect(),
        vec![99; 31],
        vec![i16::MAX, i16::MIN, i16::MAX],
    ];
    for depth in [16u8, 24, 32] {
        for coefs in &orders {
            for mode in [0u32, 1, 9] {
                for den in [0u32, 1, 5, 9, 15] {
                    for pbf in [0u32, 1, 4, 7] {
                        let cfg = config(300, depth, 1, 44100);
                        let x = signal(rng.below(7) as u32, 300, 1, depth as u32, &mut rng);
                        let opts = |_| ElemOpts {
                            u: ChanOpts {
                                mode,
                                den,
                                pb_factor: pbf,
                                coefs: coefs.clone(),
                                escape_every: 0,
                            },
                            ..ElemOpts::default()
                        };
                        roundtrip(cfg, &x, &standard_layout(1), &opts);
                    }
                }
            }
        }
    }
}

#[test]
fn cookie_rice_parameters() {
    let mut rng = Rng(5);
    for kb in [1u8, 2, 5, 10, 14, 16] {
        for mb in [0u8, 1, 10, 255] {
            for pb in [0u8, 1, 40, 255] {
                let mut cfg = config(2048, 16, 2, 44100);
                cfg.kb = kb;
                cfg.mb = mb;
                cfg.pb = pb;
                for kind in [0u32, 1, 5] {
                    let x = signal(kind, 2048, 2, 16, &mut rng);
                    roundtrip(cfg, &x, &standard_layout(2), &|_| ElemOpts {
                        u: ChanOpts {
                            escape_every: 5,
                            ..ChanOpts::default()
                        },
                        ..ElemOpts::default()
                    });
                }
            }
        }
    }
}

#[test]
fn frame_lengths_and_long_zero_runs() {
    let mut rng = Rng(13);
    for fl in [1u32, 2, 3, 17, 255, 1152, 4096, 4097, 16384] {
        for n in [fl as usize, (fl as usize).div_ceil(2), 1] {
            let cfg = config(fl, 16, 2, 22050);
            let x = signal(rng.below(7) as u32, n, 2, 16, &mut rng);
            roundtrip(cfg, &x, &standard_layout(2), &|_| ElemOpts::default());
        }
    }
    // Zero runs of more than 65535 samples (the run counter restarts), silence and clicks.
    let fl = 200_000u32;
    for kind in [2u32, 5] {
        let cfg = config(fl, 16, 1, 44100);
        let x = signal(kind, fl as usize, 1, 16, &mut rng);
        roundtrip(cfg, &x, &standard_layout(1), &|_| ElemOpts::default());
    }
    let cfg = config(fl, 16, 1, 44100);
    let mut x = vec![0i32; fl as usize];
    x[65535] = 5;
    x[65536 + 65535] = -3;
    roundtrip(cfg, &x, &standard_layout(1), &|_| ElemOpts::default());
}

#[test]
fn odd_layouts_and_extra_elements() {
    let mut rng = Rng(17);
    let cfg = config(1024, 16, 4, 44100);
    let x = signal(1, 1024, 4, 16, &mut rng);
    use Elem::*;
    // Four single channels (one LFE), with data and fill elements between them.
    let layout = vec![
        Data {
            bytes: vec![1, 2, 3],
            align: true,
        },
        Single { ch: 0, lfe: false },
        Fill(3),
        Single { ch: 1, lfe: true },
        Data {
            bytes: (0..300).map(|i| i as u8).collect(),
            align: false,
        },
        Single { ch: 2, lfe: false },
        Fill(40),
        Single { ch: 3, lfe: false },
    ];
    roundtrip(cfg, &x, &layout, &|_| ElemOpts::default());
    // A pair first, then two singles.
    let layout = vec![
        Pair { ch: 0 },
        Single { ch: 2, lfe: false },
        Single { ch: 3, lfe: true },
    ];
    roundtrip(cfg, &x, &layout, &|_| ElemOpts::default());

    // A partial count only in the first element: the next keeps it.
    let cfg2 = config(1024, 16, 3, 44100);
    let x3 = signal(0, 100, 3, 16, &mut rng);
    roundtrip(cfg2, &x3, &standard_layout(3), &|i| ElemOpts {
        no_partial: i > 0,
        ..ElemOpts::default()
    });

    // Fewer elements than channels: the rest is silent. A pair that would pass the last channel
    // stops decoding there.
    let x1 = signal(0, 50, 3, 16, &mut rng);
    let pkt = Encoder::new(cfg2).frame(&x1, &[Pair { ch: 0 }], &|_| ElemOpts::default());
    let got = decode(cfg2, &pkt).unwrap();
    for i in 0..50 {
        assert_eq!(&got[i * 3..i * 3 + 2], &x1[i * 3..i * 3 + 2]);
        assert_eq!(got[i * 3 + 2], 0);
    }
    let pkt = Encoder::new(cfg2).frame(
        &x1,
        &[
            Single { ch: 0, lfe: false },
            Single { ch: 1, lfe: false },
            Pair { ch: 1 },
        ],
        &|_| ElemOpts::default(),
    );
    let got = decode(cfg2, &pkt).unwrap();
    for i in 0..50 {
        assert_eq!(&got[i * 3..i * 3 + 2], &x1[i * 3..i * 3 + 2]);
        assert_eq!(got[i * 3 + 2], 0);
    }
}

/// Encodes a whole track into packets of the config's frame length.
fn encode_track(cfg: AlacConfig, x: &[i32], rng: &mut Rng) -> (Vec<Vec<u8>>, Vec<u32>) {
    let ch = cfg.num_channels as usize;
    let fl = cfg.frame_length as usize;
    let enc = Encoder::new(cfg);
    let layout = standard_layout(ch);
    let mut packets = Vec::new();
    let mut durs = Vec::new();
    for chunk in x.chunks(fl * ch) {
        let r = rng.below(4);
        packets.push(enc.frame(chunk, &layout, &|_| ElemOpts {
            escape: r == 3,
            mix_bits: 2,
            mix_res: r as i32,
            ..ElemOpts::default()
        }));
        durs.push((chunk.len() / ch) as u32);
    }
    (packets, durs)
}

/// The bitstream-order samples in the conventional output order.
fn reorder(cfg: &AlacConfig, x: &[i32]) -> Vec<i32> {
    let ch = cfg.num_channels as usize;
    let order = cfg.output_order();
    x.chunks(ch)
        .flat_map(|f| order.iter().map(|&c| f[c]).collect::<Vec<_>>())
        .collect()
}

fn read_all<R: std::io::Read + std::io::Seek>(r: &mut crate::AlacReader<R>) -> Vec<i32> {
    let mut all = Vec::new();
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(f) = r.read_i32(&mut out).unwrap() {
        assert_eq!(f.start, pos);
        pos += f.frames as u64;
        all.extend_from_slice(&out);
    }
    all
}

#[test]
fn reader_over_mp4_variants() {
    let mut rng = Rng(23);
    for (ch, depth, rate) in [
        (2u8, 16u8, 44100u32),
        (6, 24, 96000),
        (8, 20, 48000),
        (1, 32, 8000),
        (3, 16, 192000),
    ] {
        let cfg = config(4096, depth, ch, rate);
        let n = 4096 * 3 + 1234;
        let x = signal(1, n, ch as usize, depth as u32, &mut rng);
        let (packets, durs) = encode_track(cfg, &x, &mut rng);
        let want = reorder(&cfg, &x);
        let variants = [
            Mp4Opts::default(),
            Mp4Opts {
                fragment: Some(2),
                ..Mp4Opts::default()
            },
            Mp4Opts {
                quicktime_wave: true,
                ..Mp4Opts::default()
            },
            Mp4Opts {
                timescale: Some(rate * 2),
                ..Mp4Opts::default()
            },
        ];
        for o in &variants {
            let file = mp4(&cfg, &packets, &durs, o);
            let mut r = reader_from(Cursor::new(file.clone())).unwrap();
            assert_eq!(r.total_frames(), n as u64, "{o:?}");
            let got = read_all(&mut r);
            assert_eq!(got, want, "{ch} ch {depth} bit {o:?}");
            // Seeks land exactly.
            for t in [
                0u64,
                1,
                4095,
                4096,
                4097,
                8191,
                10000,
                n as u64 - 1,
                n as u64,
                n as u64 + 9,
            ] {
                let landed = r.seek_frame(t).unwrap();
                assert_eq!(landed, t.min(n as u64));
                let mut out = Vec::new();
                match r.read_i32(&mut out).unwrap() {
                    Some(f) => {
                        assert_eq!(f.start, landed);
                        let s = landed as usize * ch as usize;
                        assert_eq!(&out[..], &want[s..s + out.len()], "seek {t} {o:?}");
                    }
                    None => assert_eq!(landed, n as u64),
                }
            }
            // The Decoder face.
            let mut d = AlacDecoder::new(reader_from(Cursor::new(file)).unwrap());
            assert_eq!(d.format().sample_rate, rate);
            assert_eq!(d.format().channels, ch as u16);
            let ms = (n as u64 * 1000 + rate as u64 / 2) / rate as u64;
            assert_eq!(d.duration_ms(), Some(ms));
            let mut f = Vec::new();
            let k = d.read(&mut f).unwrap();
            assert_eq!(f.len(), k * ch as usize);
            let scale = (1u64 << (depth - 1)) as f32;
            assert_eq!(f[0] * scale, want[0] as f32);
            assert_eq!(d.seek(ms + 50).unwrap(), ms);
            assert_eq!(d.read(&mut f).unwrap(), 0);
            let landed = d.seek(ms / 2).unwrap();
            assert!(landed.abs_diff(ms / 2) <= 1);
        }
    }
}

#[test]
fn gapless_trims() {
    let mut rng = Rng(29);
    let cfg = config(4096, 16, 2, 44100);
    let n = 4096 * 4 + 100;
    let x = signal(0, n, 2, 16, &mut rng);
    let (packets, durs) = encode_track(cfg, &x, &mut rng);
    // iTunSMPB: 1000 delay, 2000 valid samples... original count 12000.
    let o = Mp4Opts {
        smpb: Some(format!(" 00000000 {:08X} {:08X} {:016X}", 1000, 500, 12000)),
        ..Mp4Opts::default()
    };
    let mut r = reader_from(Cursor::new(mp4(&cfg, &packets, &durs, &o))).unwrap();
    assert_eq!(r.total_frames(), 12000);
    let got = read_all(&mut r);
    assert_eq!(got, x[1000 * 2..13000 * 2]);
    assert_eq!(r.seek_frame(5000).unwrap(), 5000);
    let mut out = Vec::new();
    r.read_i32(&mut out).unwrap();
    assert_eq!(out[..20], x[6000 * 2..6010 * 2]);

    // Edit list: media time 3000, segment 200 ms (8820 samples).
    let o = Mp4Opts {
        edit: Some((200, 3000)),
        ..Mp4Opts::default()
    };
    let mut r = reader_from(Cursor::new(mp4(&cfg, &packets, &durs, &o))).unwrap();
    assert_eq!(r.total_frames(), 8820);
    assert_eq!(read_all(&mut r), x[3000 * 2..11820 * 2]);

    // CAF: priming 700, valid 15000.
    let mut r = reader_from(Cursor::new(caf(
        &cfg,
        &packets,
        15000,
        700,
        (n as u32 + 100) - 15000 - 700,
    )))
    .unwrap();
    assert_eq!(r.total_frames(), 15000);
    assert_eq!(read_all(&mut r), x[700 * 2..15700 * 2]);
    for t in [0u64, 3395, 3396, 14999, 15000] {
        assert_eq!(r.seek_frame(t).unwrap(), t);
        let mut out = Vec::new();
        if let Some(f) = r.read_i32(&mut out).unwrap() {
            assert_eq!(f.start, t);
            let s = (700 + t as usize) * 2;
            assert_eq!(out[..], x[s..s + out.len()]);
        }
    }
    // CAF without trims plays every sample.
    let mut r = reader_from(Cursor::new(caf(
        &cfg,
        &packets,
        n as u64,
        0,
        4096 * 5 - n as u32,
    )))
    .unwrap();
    assert_eq!(read_all(&mut r), x);
}

#[test]
fn not_our_format() {
    for data in [
        b"OggS\0\x02\0\0\0\0\0\0".to_vec(),
        b"fLaC".to_vec(),
        vec![],
        vec![0; 100],
    ] {
        match reader_from(Cursor::new(data)) {
            Err(e) => assert!(crate::is_not_our_format(&e), "{e}"),
            Ok(_) => panic!("opened"),
        }
    }
}

#[test]
fn cut_files_play_their_prefix() {
    let mut rng = Rng(31);
    let cfg = config(4096, 16, 2, 44100);
    let n = 4096 * 5;
    let x = signal(1, n, 2, 16, &mut rng);
    let (packets, durs) = encode_track(cfg, &x, &mut rng);
    let file = mp4(&cfg, &packets, &durs, &Mp4Opts::default());
    let cut = file.len() - packets[4].len() - 3;
    let mut r = reader_from(Cursor::new(file[..cut].to_vec())).unwrap();
    assert_eq!(r.total_frames(), 4096 * 3);
    assert_eq!(read_all(&mut r), x[..4096 * 3 * 2]);
}

/// Runs a damaged input through the reader; it must neither panic nor run away.
fn survive(data: Vec<u8>, limit: usize) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        let Ok(mut r) = reader_from(Cursor::new(data)) else {
            return;
        };
        let mut out = Vec::new();
        let mut n = 0usize;
        while let Ok(Some(f)) = r.read_i32(&mut out) {
            n += f.frames;
            assert!(n <= limit, "runaway output");
        }
        let _ = r.seek_frame(n as u64 / 2);
        let _ = r.read_i32(&mut out);
    }))
    .is_ok()
}

#[test]
fn damaged_input_never_panics() {
    let mut rng = Rng(37);
    // Raw packets of random bytes into decoders of many shapes.
    for i in 0..4000 {
        let depth = [16u8, 20, 24, 32][i % 4];
        let ch = 1 + (i % 8) as u8;
        let fl = [1u32, 16, 4096, 300][i / 8 % 4];
        let mut cfg = config(fl, depth, ch, 44100);
        cfg.kb = [14, 1, 31, 255][i / 32 % 4];
        let len = rng.below(600) as usize;
        let pkt: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
        let ok = catch_unwind(AssertUnwindSafe(|| {
            let _ = decode(cfg, &pkt);
        }));
        assert!(ok.is_ok(), "panic on packet {i}");
    }
    // Damaged whole files.
    let cfg = config(1024, 24, 3, 48000);
    let x = signal(1, 5000, 3, 24, &mut rng);
    let (packets, durs) = encode_track(cfg, &x, &mut rng);
    let files = [
        mp4(&cfg, &packets, &durs, &Mp4Opts::default()),
        mp4(
            &cfg,
            &packets,
            &durs,
            &Mp4Opts {
                fragment: Some(2),
                ..Mp4Opts::default()
            },
        ),
        caf(&cfg, &packets, 5000, 0, 120),
    ];
    let mut failed = 0;
    let mut variants = 0;
    for f in &files {
        for k in 0..1500 {
            let mut d = f.clone();
            if k < 200 {
                d.truncate(rng.below(f.len() as u64) as usize);
            } else {
                for _ in 0..1 + rng.below(8) {
                    let i = rng.below(d.len() as u64) as usize;
                    match rng.below(3) {
                        0 => d[i] ^= 1 << rng.below(8),
                        1 => d[i] = rng.next() as u8,
                        _ => {
                            let end = (i + 1 + rng.below(16) as usize).min(d.len());
                            for b in &mut d[i..end] {
                                *b = rng.next() as u8;
                            }
                        }
                    }
                }
            }
            variants += 1;
            if !survive(d, 1 << 22) {
                failed += 1;
            }
        }
    }
    assert!(variants >= 4500);
    assert_eq!(failed, 0);
}

/// Round trip that also returns what the decoder saw.
fn roundtrip_features(
    cfg: AlacConfig,
    x: &[i32],
    layout: &[Elem],
    opts: &dyn Fn(usize) -> ElemOpts,
) -> crate::Features {
    let pkt = Encoder::new(cfg).frame(x, layout, opts);
    let mut d = FrameDecoder::new(cfg);
    let mut out = Vec::new();
    d.decode(&pkt, &mut out)
        .unwrap_or_else(|e| panic!("{cfg:?}: {e}"));
    assert_eq!(out, x, "{cfg:?}");
    d.features()
}

/// Each decoder path the test encoder is meant to reach is reached (the encoder never silently
/// falls back to escape frames where it should not).
#[test]
fn encoder_paths_reach_the_decoder() {
    let mut rng = Rng(41);
    use Elem::*;
    for depth in [16u8, 20, 24, 32] {
        let cfg = config(1000, depth, 2, 44100);
        let x = signal(1, 1000, 2, depth as u32, &mut rng);
        // Compressed pair, matrixed, shifted where the depth allows, mode 1 on both channels.
        let shift = if depth > 16 { 2 } else { 1 };
        let f = roundtrip_features(cfg, &x, &standard_layout(2), &|_| {
            let mut o = ElemOpts {
                shift,
                mix_bits: 2,
                mix_res: 1,
                ..ElemOpts::default()
            };
            o.u.mode = 1;
            o.v.mode = 1;
            o
        });
        assert_eq!(
            (
                f.cpe,
                f.escape,
                f.shifted,
                f.matrixed,
                f.mode_nonzero,
                f.partial
            ),
            (1, 0, 1, 1, 2, 0),
            "{depth}"
        );
        // Order 31 (integrator) and a long general-order predictor.
        let f = roundtrip_features(cfg, &x, &standard_layout(2), &|_| {
            let mut o = ElemOpts::default();
            o.u.coefs = vec![5; 31];
            o.v.coefs = (0..24).map(|i| i as i16).collect();
            o
        });
        assert_eq!((f.order31, f.max_order, f.escape), (1, 24, 0), "{depth}");
        // Escape frames when asked.
        let f = roundtrip_features(cfg, &x, &standard_layout(2), &|_| ElemOpts {
            escape: true,
            ..ElemOpts::default()
        });
        assert_eq!(f.escape, 1);
        // A single channel at full depth, compressed.
        let cfg1 = config(1000, depth, 1, 44100);
        let x1 = signal(1, 999, 1, depth as u32, &mut rng);
        let f = roundtrip_features(cfg1, &x1, &standard_layout(1), &|_| ElemOpts::default());
        assert_eq!((f.sce, f.escape, f.partial), (1, 0, 1), "{depth}");
    }
    // LFE, DSE, FIL and the standard 5.1 and 7.1 layouts.
    let cfg = config(512, 24, 8, 48000);
    let x = signal(1, 512, 8, 24, &mut rng);
    let mut layout = standard_layout(8);
    layout.insert(
        1,
        Data {
            bytes: vec![9; 260],
            align: true,
        },
    );
    layout.insert(3, Fill(20));
    let f = roundtrip_features(cfg, &x, &layout, &|_| ElemOpts {
        shift: 1,
        mix_bits: 2,
        mix_res: 2,
        ..ElemOpts::default()
    });
    assert_eq!(
        (
            f.sce,
            f.cpe,
            f.lfe,
            f.dse,
            f.fil,
            f.escape,
            f.silent_channels
        ),
        (1, 3, 1, 1, 1, 0, 0)
    );
    // Silent channels.
    let cfg = config(64, 16, 6, 48000);
    let x = signal(0, 64, 6, 16, &mut rng);
    let pkt = Encoder::new(cfg).frame(&x, &[Single { ch: 0, lfe: false }, Pair { ch: 1 }], &|_| {
        ElemOpts::default()
    });
    let mut d = FrameDecoder::new(cfg);
    let mut out = Vec::new();
    d.decode(&pkt, &mut out).unwrap();
    assert_eq!(d.features().silent_channels, 3);
    // Rice escapes inside compressed data, and a 32-bit pair without shift (33-bit channels).
    let cfg = config(800, 32, 2, 44100);
    let x = signal(1, 800, 2, 32, &mut rng);
    let f = roundtrip_features(cfg, &x, &standard_layout(2), &|_| ElemOpts {
        mix_bits: 2,
        mix_res: 1,
        u: ChanOpts {
            escape_every: 3,
            ..ChanOpts::default()
        },
        ..ElemOpts::default()
    });
    assert_eq!((f.escape, f.shifted, f.matrixed), (0, 0, 1));
}

/// Packets from the test encoder, decoded by Apple's reference decoder (tests/apple-ref; ignored:
/// run with `LJ_ALAC_APPLE_REF` naming its binary and `-- --ignored`) and by this crate: the output must match byte for
/// byte. Covers what ffmpeg's encoder never writes: 20- and 32-bit, mode != 0, order 31, LFE,
/// DSE, FIL, frame lengths other than 4096, partial counts in the first element only, Rice
/// escapes, any `mixRes`, `kb`/`mb`/`pb`. Stays inside what Apple's code defines (no shift at 16
/// and 20 bits, `denshift` >= 1, `kb` <= 16, no 33-bit channels, `mixBits` < 32).
#[test]
#[ignore = "needs LJ_ALAC_APPLE_REF, Apple's decoder built by tests/apple-ref/build.sh"]
fn apple_reference_agrees() {
    let bin = std::env::var_os("LJ_ALAC_APPLE_REF").expect("LJ_ALAC_APPLE_REF is not set");
    let tmp = std::env::temp_dir().join(format!("lj-alac-apple-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let mut rng = Rng(0xA11CE);
    let mut cases = 0;
    let mut packets_total = 0;
    let mut sum = crate::Features::default();
    for case in 0..400 {
        let depth = [16u8, 20, 24, 32][case % 4];
        let ch = 1 + rng.below(8) as u8;
        let fl = [32u32, 100, 1152, 4096, 4097, 9000][rng.below(6) as usize];
        let mut cfg = config(
            fl,
            depth,
            ch,
            [8000, 44100, 96000, 192000][rng.below(4) as usize],
        );
        cfg.kb = 1 + rng.below(16) as u8;
        cfg.mb = rng.next() as u8;
        cfg.pb = rng.next() as u8;
        let enc = Encoder::new(cfg);
        let mut layout = standard_layout(ch as usize);
        if rng.below(3) == 0 {
            let at = rng.below(layout.len() as u64 + 1) as usize;
            layout.insert(
                at,
                Elem::Data {
                    bytes: vec![0x5A; rng.below(300) as usize],
                    align: rng.below(2) == 0,
                },
            );
        }
        if rng.below(3) == 0 {
            let at = rng.below(layout.len() as u64 + 1) as usize;
            layout.insert(at, Elem::Fill(rng.below(40) as usize));
        }
        let elems = layout.len();
        let first_audio = layout
            .iter()
            .position(|e| matches!(e, Elem::Single { .. } | Elem::Pair { .. }))
            .unwrap();
        let mut packets = Vec::new();
        let mut wants = Vec::new();
        for _ in 0..3 {
            let n = if rng.below(3) == 0 {
                1 + rng.below(fl as u64) as usize
            } else {
                fl as usize
            };
            let x = signal(rng.below(7) as u32, n, ch as usize, depth as u32, &mut rng);
            let opts: Vec<ElemOpts> = (0..elems)
                .map(|e| {
                    let pair = matches!(layout[e], Elem::Pair { .. });
                    let shift = match depth {
                        24 => rng.below(3) as u32,
                        32 => {
                            if pair {
                                1 + rng.below(2) as u32
                            } else {
                                rng.below(3) as u32
                            }
                        }
                        _ => 0,
                    };
                    let mut chan = || ChanOpts {
                        mode: if rng.below(3) == 0 {
                            1 + rng.below(15) as u32
                        } else {
                            0
                        },
                        den: 1 + rng.below(15) as u32,
                        pb_factor: rng.below(8) as u32,
                        coefs: match rng.below(5) {
                            0 => vec![],
                            1 => vec![7; 31],
                            _ => (0..1 + rng.below(30))
                                .map(|_| (rng.next() as i16) >> 6)
                                .collect(),
                        },
                        escape_every: if rng.below(4) == 0 {
                            1 + rng.below(9) as usize
                        } else {
                            0
                        },
                    };
                    let u = chan();
                    let v = chan();
                    let escape = rng.below(8) == 0;
                    ElemOpts {
                        escape,
                        shift: if escape { 0 } else { shift },
                        mix_bits: rng.below(32) as u32,
                        mix_res: rng.next() as i8 as i32,
                        force_partial: rng.below(4) == 0,
                        no_partial: e > first_audio && rng.below(3) == 0,
                        u,
                        v,
                    }
                })
                .collect();
            let pkt = enc.frame(&x, &layout, &|e| opts[e].clone());
            let mut d = FrameDecoder::new(cfg);
            let mut out = Vec::new();
            d.decode(&pkt, &mut out)
                .unwrap_or_else(|e| panic!("case {case}: {e}"));
            assert_eq!(out, x, "case {case}: round trip");
            let f = d.features();
            sum.lfe += f.lfe;
            sum.dse += f.dse;
            sum.fil += f.fil;
            sum.mode_nonzero += f.mode_nonzero;
            sum.order31 += f.order31;
            sum.escape += f.escape;
            sum.shifted += f.shifted;
            sum.matrixed += f.matrixed;
            sum.partial += f.partial;
            packets.push(pkt);
            wants.push(out);
        }
        let ck = tmp.join("cookie");
        let pk = tmp.join("packets");
        let outp = tmp.join("out");
        std::fs::write(&ck, cookie(&cfg)).unwrap();
        let mut blob = Vec::new();
        for p in &packets {
            blob.extend_from_slice(&(p.len() as u32).to_le_bytes());
            blob.extend_from_slice(p);
        }
        std::fs::write(&pk, &blob).unwrap();
        let st = std::process::Command::new(&bin)
            .arg(&ck)
            .arg(&pk)
            .arg(&outp)
            .status()
            .unwrap();
        assert!(st.success(), "case {case}: alac_ref failed: {st}");
        let apple = std::fs::read(&outp).unwrap();
        let mut at = 0;
        for (k, want) in wants.iter().enumerate() {
            let frames = u32::from_le_bytes(apple[at..at + 4].try_into().unwrap());
            at += 4;
            assert_ne!(
                frames,
                u32::MAX,
                "case {case} packet {k}: Apple rejected it ({cfg:?})"
            );
            assert_eq!(
                frames as usize * ch as usize,
                want.len(),
                "case {case} packet {k}: frames"
            );
            let mine: Vec<u8> = want
                .iter()
                .flat_map(|&v| match depth {
                    16 => (v as i16).to_le_bytes().to_vec(),
                    20 => (v << 4).to_le_bytes()[..3].to_vec(),
                    24 => v.to_le_bytes()[..3].to_vec(),
                    _ => v.to_le_bytes().to_vec(),
                })
                .collect();
            let theirs = &apple[at..at + mine.len()];
            if mine != theirs {
                let i = mine.iter().zip(theirs).position(|(a, b)| a != b).unwrap();
                panic!("case {case} packet {k}: differs from Apple at byte {i} ({cfg:?})");
            }
            at += mine.len();
            packets_total += 1;
        }
        cases += 1;
    }
    std::fs::remove_dir_all(&tmp).ok();
    eprintln!(
        "{cases} configurations, {packets_total} packets identical to Apple's decoder; {sum:?}"
    );
}

#[test]
fn surround_comes_out_in_the_canonical_order_with_its_speakers() {
    // Apple's 5.1 is C L R Ls Rs LFE in the bitstream; the output is FL FR FC LFE BL BR.
    let mut rng = Rng(71);
    let cfg = config(4096, 16, 6, 48000);
    let n = 1000;
    let x: Vec<i32> = (0..n).flat_map(|_| (1..=6).map(|c| c * 1000)).collect();
    let (packets, durs) = encode_track(cfg, &x, &mut rng);
    let file = mp4(&cfg, &packets, &durs, &Mp4Opts::default());
    let mut d = AlacDecoder::new(reader_from(Cursor::new(file)).unwrap());
    assert_eq!(d.channel_layout(), lj_core::ChannelLayout::default_for(6));
    let mut out = Vec::new();
    assert!(d.read(&mut out).unwrap() > 0);
    let want: Vec<f32> = [2000, 3000, 1000, 6000, 4000, 5000]
        .iter()
        .map(|&v| v as f32 / 32768.0)
        .collect();
    assert_eq!(&out[..6], &want[..]);
    for (ch, mask) in [(4u8, 0x107), (7, 0x13F), (8, 0xFF), (3, 0x7), (1, 0x4)] {
        assert_eq!(
            config(4096, 16, ch, 48000).channel_layout().mask,
            mask,
            "{ch} ch"
        );
    }
    // A layout tag this decoder does not know: bitstream order, no known speakers.
    let mut odd = config(4096, 16, 6, 48000);
    odd.channel_layout_tag = Some((121 << 16) | 6);
    assert_eq!(odd.channel_layout().mask, 0);
}

/// A packet no reading makes sense of: it begins with an element ALAC does not have.
fn spoil(packet: &mut [u8]) {
    packet.fill(0xA0);
}

#[test]
fn a_damaged_packet_is_silence_and_the_song_goes_on() {
    let mut rng = Rng(41);
    for (ch, depth) in [(2u8, 16u8), (6, 24)] {
        let cfg = config(4096, depth, ch, 48000);
        let n = 4096 * 4 + 1000;
        let x = signal(1, n, ch as usize, depth as u32, &mut rng);
        let (packets, durs) = encode_track(cfg, &x, &mut rng);
        let want = reorder(&cfg, &x);
        // In the middle, two in a row, and the last, which is a short one.
        for broken in [&[1][..], &[2, 3], &[4]] {
            let mut damaged = packets.clone();
            let mut want = want.clone();
            for &k in broken {
                spoil(&mut damaged[k]);
                let end = want.len().min((k + 1) * 4096 * ch as usize);
                want[k * 4096 * ch as usize..end].fill(0);
            }
            for o in [
                Mp4Opts::default(),
                Mp4Opts {
                    timescale: Some(96000),
                    ..Mp4Opts::default()
                },
            ] {
                let file = mp4(&cfg, &damaged, &durs, &o);
                let mut r = reader_from(Cursor::new(file.clone())).unwrap();
                assert_eq!(r.total_frames(), n as u64);
                assert_eq!(read_all(&mut r), want, "{ch} channels, packets {broken:?}");
                // The first thing read after a seek into the damage.
                let mut r = reader_from(Cursor::new(file)).unwrap();
                let at = broken[0] * 4096 + 100;
                r.seek_frame(at as u64).unwrap();
                let mut out = Vec::new();
                let f = r.read_i32(&mut out).unwrap().unwrap();
                assert_eq!(f.start, at as u64);
                assert!(out.iter().all(|&v| v == 0));
            }
            let file = caf(&cfg, &damaged, n as u64, 0, 4096 * 5 - n as u32);
            let mut r = reader_from(Cursor::new(file)).unwrap();
            assert_eq!(read_all(&mut r), want, "CAF, packets {broken:?}");
        }
    }
}

#[test]
fn a_song_whose_first_packet_is_damaged_still_fails() {
    let mut rng = Rng(43);
    let cfg = config(4096, 16, 2, 44100);
    let x = signal(1, 4096 * 4, 2, 16, &mut rng);
    let (packets, durs) = encode_track(cfg, &x, &mut rng);
    let first_error = |packets: &[Vec<u8>]| {
        let file = mp4(&cfg, packets, &durs, &Mp4Opts::default());
        let mut r = reader_from(Cursor::new(file)).unwrap();
        let mut out = Vec::new();
        (0..packets.len()).find(|_| r.read_i32(&mut out).is_err())
    };
    assert_eq!(first_error(&packets), None);
    let mut first = packets.clone();
    spoil(&mut first[0]);
    assert_eq!(first_error(&first), Some(0));
    // Nothing in it is sound: an end where the first element belongs proves no more.
    let mut all = packets.clone();
    all.iter_mut().for_each(|p| spoil(p));
    assert_eq!(first_error(&all), Some(0));
    all[0].fill(0xFF);
    assert_eq!(first_error(&all), Some(1));
}
