// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tests on hand-built files.

use std::io::Cursor;

use super::*;

fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    v.extend_from_slice(kind);
    v.extend_from_slice(body);
    v
}

fn bx64(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = 1u32.to_be_bytes().to_vec();
    v.extend_from_slice(kind);
    v.extend_from_slice(&((body.len() + 16) as u64).to_be_bytes());
    v.extend_from_slice(body);
    v
}

fn full(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut b = ((version as u32) << 24 | flags).to_be_bytes().to_vec();
    b.extend_from_slice(body);
    bx(kind, &b)
}

fn cat(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}

fn be32(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_be_bytes()).collect()
}

/// A 24-byte ALACSpecificConfig.
fn alac_config(frame: u32, bits: u8, ch: u8, rate: u32) -> Vec<u8> {
    let mut c = frame.to_be_bytes().to_vec();
    c.extend_from_slice(&[0, bits, 40, 10, 14, ch]);
    c.extend_from_slice(&255u16.to_be_bytes());
    c.extend_from_slice(&0u32.to_be_bytes());
    c.extend_from_slice(&0u32.to_be_bytes());
    c.extend_from_slice(&rate.to_be_bytes());
    c
}

/// Fields of a version-0 audio sample entry (28 bytes), then `ext`.
fn audio_entry(kind: &[u8; 4], version: u16, extra: &[u8], ext: &[u8]) -> Vec<u8> {
    let mut b = vec![0u8; 6];
    b.extend_from_slice(&1u16.to_be_bytes());
    b.extend_from_slice(&version.to_be_bytes());
    b.extend_from_slice(&[0; 6]);
    b.extend_from_slice(&2u16.to_be_bytes());
    b.extend_from_slice(&16u16.to_be_bytes());
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&(44100u32 << 16).to_be_bytes());
    b.extend_from_slice(extra);
    b.extend_from_slice(ext);
    bx(kind, &b)
}

fn alac_entry() -> Vec<u8> {
    audio_entry(
        b"alac",
        0,
        &[],
        &full(b"alac", 0, 0, &alac_config(4096, 16, 2, 44100)),
    )
}

struct Spec {
    entry: Vec<u8>,
    sizes: Vec<u32>,
    durations: Vec<u32>,
    per_chunk: u32,
    moov_first: bool,
    extra_trak: Vec<u8>,
    udta: Vec<u8>,
}

impl Default for Spec {
    fn default() -> Self {
        Spec {
            entry: alac_entry(),
            sizes: vec![10, 20, 30, 40, 5],
            durations: vec![4096, 4096, 4096, 4096, 100],
            per_chunk: 2,
            moov_first: true,
            extra_trak: Vec::new(),
            udta: Vec::new(),
        }
    }
}

fn stts(durations: &[u32]) -> Vec<u8> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for &d in durations {
        match runs.last_mut() {
            Some(r) if r.1 == d => r.0 += 1,
            _ => runs.push((1, d)),
        }
    }
    let mut b = be32(&[runs.len() as u32]);
    for (c, d) in runs {
        b.extend_from_slice(&be32(&[c, d]));
    }
    full(b"stts", 0, 0, &b)
}

/// Builds a whole file and the payload bytes of every packet (each packet's bytes are its index
/// repeated).
fn build(s: &Spec) -> (Vec<u8>, Vec<Vec<u8>>) {
    let packets: Vec<Vec<u8>> = s
        .sizes
        .iter()
        .enumerate()
        .map(|(i, &n)| vec![i as u8 + 1; n as usize])
        .collect();
    let mdat_body: Vec<u8> = packets.concat();
    let ftyp = bx(b"ftyp", b"M4A \0\0\0\0M4A mp42isom");
    let make_moov = |mdat_data_start: u64| -> Vec<u8> {
        let n = s.sizes.len() as u32;
        let chunks = n.div_ceil(s.per_chunk);
        let mut offs = Vec::new();
        let mut off = mdat_data_start;
        for c in 0..chunks {
            offs.push(off as u32);
            for i in c * s.per_chunk..((c + 1) * s.per_chunk).min(n) {
                off += s.sizes[i as usize] as u64;
            }
        }
        let mut stsz = be32(&[0, n]);
        stsz.extend_from_slice(&be32(&s.sizes));
        let stbl = cat(&[
            full(b"stsd", 0, 0, &cat(&[be32(&[1]), s.entry.clone()])),
            stts(&s.durations),
            full(b"stsc", 0, 0, &be32(&[1, 1, s.per_chunk, 1])),
            full(b"stsz", 0, 0, &stsz),
            full(
                b"stco",
                0,
                0,
                &cat(&[be32(&[offs.len() as u32]), be32(&offs)]),
            ),
        ]);
        let mdia = cat(&[
            full(b"mdhd", 0, 0, &be32(&[0, 0, 44100, 16484, 0])),
            full(
                b"hdlr",
                0,
                0,
                &cat(&[be32(&[0]), b"soun".to_vec(), vec![0; 13]]),
            ),
            bx(b"minf", &bx(b"stbl", &stbl)),
        ]);
        let trak = bx(
            b"trak",
            &cat(&[
                full(b"tkhd", 0, 7, &be32(&[0, 0, 1, 0, 0])),
                bx(b"mdia", &mdia),
            ]),
        );
        bx(
            b"moov",
            &cat(&[
                full(b"mvhd", 0, 0, &be32(&[0, 0, 1000, 373, 0x10000])),
                s.extra_trak.clone(),
                trak,
                s.udta.clone(),
            ]),
        )
    };
    let free = bx(b"free", &[0; 7]);
    if s.moov_first {
        let probe = make_moov(0);
        let start = (ftyp.len() + probe.len() + free.len() + 8) as u64;
        let moov = make_moov(start);
        (cat(&[ftyp, moov, free, bx(b"mdat", &mdat_body)]), packets)
    } else {
        // mdat (size 64-bit) first, moov last.
        let start = (ftyp.len() + 16) as u64;
        let moov = make_moov(start);
        (cat(&[ftyp, bx64(b"mdat", &mdat_body), moov]), packets)
    }
}

fn demux(data: Vec<u8>) -> Result<Mp4Demuxer<Cursor<Vec<u8>>>> {
    Mp4Demuxer::new(Cursor::new(data))
}

fn check_packets(d: &mut Mp4Demuxer<Cursor<Vec<u8>>>, packets: &[Vec<u8>], durations: &[u32]) {
    assert_eq!(d.packet_count(), packets.len());
    let mut buf = Vec::new();
    let mut t = 0;
    for (i, p) in packets.iter().enumerate() {
        let info = d.read_packet(i, &mut buf).unwrap();
        assert_eq!(&buf, p, "packet {i}");
        assert_eq!(info.time, t);
        assert_eq!(info.duration, durations[i]);
        t += durations[i] as u64;
    }
    assert_eq!(d.total_duration(), t);
}

#[test]
fn basic_file() {
    let s = Spec::default();
    let (data, packets) = build(&s);
    let mut d = demux(data).unwrap();
    let t = d.track().clone();
    assert_eq!(t.timescale, 44100);
    assert_eq!(t.movie_timescale, 1000);
    assert_eq!(t.track_id, 1);
    assert_eq!(t.entry.fourcc, *b"alac");
    assert_eq!(t.entry.channels, 2);
    assert_eq!(t.entry.sample_size, 16);
    assert_eq!(t.entry.sample_rate, 44100.0);
    assert_eq!(
        t.entry.alac_cookie().unwrap(),
        &alac_config(4096, 16, 2, 44100)[..]
    );
    assert!(t.gapless.is_none());
    check_packets(&mut d, &packets, &s.durations);
    // Time to packet.
    assert_eq!(d.packet_at(0), Some(0));
    assert_eq!(d.packet_at(4095), Some(0));
    assert_eq!(d.packet_at(4096), Some(1));
    assert_eq!(d.packet_at(4 * 4096 + 99), Some(4));
    assert_eq!(d.packet_at(4 * 4096 + 100), None);
    assert_eq!(d.file_info().major_brand, Some(*b"M4A "));
    assert!(!d.file_info().fragmented);
    // Random access out of order.
    let mut buf = Vec::new();
    d.read_packet(3, &mut buf).unwrap();
    assert_eq!(buf, packets[3]);
    d.read_packet(0, &mut buf).unwrap();
    assert_eq!(buf, packets[0]);
    assert!(d.read_packet(5, &mut buf).is_err());
}

#[test]
fn moov_after_64bit_mdat_and_other_tracks_skipped() {
    // A video-like track first (handler 'vide'), then the audio one.
    let vide = bx(
        b"trak",
        &bx(
            b"mdia",
            &full(
                b"hdlr",
                0,
                0,
                &cat(&[be32(&[0]), b"vide".to_vec(), vec![0; 13]]),
            ),
        ),
    );
    let s = Spec {
        moov_first: false,
        extra_trak: vide,
        ..Spec::default()
    };
    let (data, packets) = build(&s);
    let mut d = demux(data).unwrap();
    check_packets(&mut d, &packets, &s.durations);
}

#[test]
fn size_zero_last_box() {
    let s = Spec::default();
    let (mut data, packets) = build(&s);
    // The mdat is the last box: write its size as 0 ("to the end of the file").
    let mdat_len: usize = s.sizes.iter().sum::<u32>() as usize + 8;
    let at = data.len() - mdat_len;
    assert_eq!(&data[at + 4..at + 8], b"mdat");
    data[at..at + 4].copy_from_slice(&[0, 0, 0, 0]);
    let mut d = demux(data).unwrap();
    check_packets(&mut d, &packets, &s.durations);
}

#[test]
fn quicktime_v1_and_v2_with_wave() {
    let cookie = alac_config(4096, 24, 6, 96000);
    let wave = bx(
        b"wave",
        &cat(&[
            bx(b"frma", b"alac"),
            full(b"alac", 0, 0, &cookie),
            full(b"chan", 0, 0, &be32(&[(124 << 16) | 6, 0, 0])),
            vec![0; 8],
        ]),
    );
    // Version 1: four extra 32-bit fields.
    let e1 = audio_entry(b"alac", 1, &be32(&[4096, 0, 18, 3]), &wave);
    let s = Spec {
        entry: e1,
        ..Spec::default()
    };
    let (data, packets) = build(&s);
    let mut d = demux(data).unwrap();
    let e = &d.track().entry;
    assert_eq!(e.version, 1);
    assert_eq!(e.original_format, Some(*b"alac"));
    assert_eq!(e.alac_cookie().unwrap(), &cookie[..]);
    assert_eq!(e.channel_layout.unwrap().tag, (124 << 16) | 6);
    check_packets(&mut d, &packets, &s.durations);

    // Version 2: struct size, f64 rate, channels, 0x7F000000, bits, flags, bytes, frames.
    let mut v2 = be32(&[72]);
    v2.extend_from_slice(&96000f64.to_bits().to_be_bytes());
    v2.extend_from_slice(&be32(&[6, 0x7F00_0000, 24, 0, 0, 4096]));
    let e2 = audio_entry(b"alac", 2, &v2, &wave);
    let s = Spec {
        entry: e2,
        ..Spec::default()
    };
    let (data, _) = build(&s);
    let d = demux(data).unwrap();
    let e = &d.track().entry;
    assert_eq!(e.version, 2);
    assert_eq!(e.sample_rate, 96000.0);
    assert_eq!(e.channels, 6);
    assert_eq!(e.sample_size, 24);
    assert_eq!(e.alac_cookie().unwrap(), &cookie[..]);
}

/// ES_Descriptor with every optional field, then the DecoderConfigDescriptor and an
/// AudioSpecificConfig, lengths in the 4-byte form.
fn esds_body() -> Vec<u8> {
    let dsi = [0x05, 0x80, 0x80, 0x80, 0x02, 0x12, 0x10];
    let mut dcd = vec![0x40, 0x15, 0, 0x18, 0];
    dcd.extend_from_slice(&be32(&[128_000, 96_000]));
    dcd.extend_from_slice(&dsi);
    let mut dcd_desc = vec![0x04, 0x80, 0x80, 0x80, dcd.len() as u8];
    dcd_desc.extend_from_slice(&dcd);
    let mut es = vec![0, 7, 0xE0, 0, 3, 3, b'a', b'b', b'c', 0, 9];
    es.extend_from_slice(&dcd_desc);
    es.extend_from_slice(&[0x06, 0x01, 0x02]); // SLConfigDescriptor
    let mut es_desc = vec![0x03, es.len() as u8];
    es_desc.extend_from_slice(&es);
    es_desc
}

#[test]
fn mp4a_esds() {
    let entry = audio_entry(b"mp4a", 0, &[], &full(b"esds", 0, 0, &esds_body()));
    let s = Spec {
        entry,
        ..Spec::default()
    };
    let (data, _) = build(&s);
    let d = demux(data).unwrap();
    let e = d.track().entry.esds().unwrap();
    assert_eq!(e.es_id, 7);
    assert_eq!(e.object_type, 0x40);
    assert_eq!(e.stream_type, 5);
    assert_eq!(e.buffer_size, 0x1800);
    assert_eq!(e.max_bitrate, 128_000);
    assert_eq!(e.avg_bitrate, 96_000);
    assert_eq!(e.decoder_specific, vec![0x12, 0x10]);
    assert!(d.track().entry.alac_cookie().is_none());

    // QuickTime style: esds inside wave after an 'mp4a' atom of 4 zero bytes.
    let wave = bx(
        b"wave",
        &cat(&[
            bx(b"frma", b"mp4a"),
            bx(b"mp4a", &[0; 4]),
            full(b"esds", 0, 0, &esds_body()),
            vec![0; 8],
        ]),
    );
    let entry = audio_entry(b"mp4a", 1, &be32(&[1024, 0, 4, 2]), &wave);
    let s = Spec {
        entry,
        ..Spec::default()
    };
    let (data, _) = build(&s);
    let d = demux(data).unwrap();
    assert_eq!(
        d.track().entry.esds().unwrap().decoder_specific,
        vec![0x12, 0x10]
    );
}

fn smpb_udta(text: &str) -> Vec<u8> {
    let item = bx(
        b"----",
        &cat(&[
            full(b"mean", 0, 0, b"com.apple.iTunes"),
            full(b"name", 0, 0, b"iTunSMPB"),
            bx(b"data", &cat(&[be32(&[1, 0]), text.as_bytes().to_vec()])),
        ]),
    );
    let meta = full(
        b"meta",
        0,
        0,
        &cat(&[
            full(
                b"hdlr",
                0,
                0,
                &cat(&[be32(&[0]), b"mdirappl".to_vec(), vec![0; 9]]),
            ),
            bx(b"ilst", &item),
        ]),
    );
    bx(b"udta", &meta)
}

#[test]
fn itunsmpb_gapless() {
    let s = Spec {
        udta: smpb_udta(" 00000000 00000840 000001CA 0000000000003000 00000000 00000000"),
        ..Spec::default()
    };
    let (data, _) = build(&s);
    let d = demux(data).unwrap();
    let t = d.track();
    let smpb = t.smpb.unwrap();
    assert_eq!(smpb.delay, 0x840);
    assert_eq!(smpb.padding, 0x1CA);
    assert_eq!(smpb.original_samples, 0x3000);
    let g = t.gapless.unwrap();
    assert_eq!(g.source, GaplessSource::ITunSmpb);
    assert_eq!(g.start_trim, 0x840);
    let total = 4 * 4096 + 100;
    assert_eq!(g.end_trim, total - 0x840 - 0x3000);
}

#[test]
fn the_itunes_tag_counts_samples_whatever_the_timescale() {
    let tag = gapless::ITunSmpb {
        delay: 2112,
        padding: 0,
        original_samples: 441_000,
    };
    let kept = |scale: u32, rate: f64, total: u64| {
        let tag = gapless::in_timescale(tag, rate, scale);
        let g = gapless::derive(Some(tag), &[], total, scale, 1000).unwrap();
        (g.start_trim, total - g.start_trim - g.end_trim)
    };
    assert_eq!(kept(44_100, 44_100.0, 444_416), (2112, 441_000));
    // HE-AAC: the entry may name the core's rate.
    assert_eq!(kept(44_100, 22_050.0, 444_416), (2112, 441_000));
    assert_eq!(kept(90_000, 44_100.0, 906_971), (4310, 900_000));
}

#[test]
fn edit_list_gapless() {
    let e = |seg: u64, mt: i64| Edit {
        segment_duration: seg,
        media_time: mt,
        rate: 0x10000,
    };
    // total 44100 samples, 1024 delay, 1000 kept at movie scale 1000 (44100 samples).
    assert_eq!(
        gapless::derive(None, &[e(500, 1024)], 30000, 44100, 1000),
        Some(Gapless {
            start_trim: 1024,
            end_trim: 30000 - 1024 - 22050,
            source: GaplessSource::EditList
        })
    );
    // The end within one movie tick is rounding: no end trim.
    assert_eq!(
        gapless::derive(None, &[e(1000, 0)], 44120, 44100, 1000),
        None
    );
    // A leading empty edit is skipped; two normal edits are not understood.
    assert_eq!(
        gapless::derive(None, &[e(10, -1), e(0, 2112)], 50000, 48000, 600).map(|g| g.start_trim),
        Some(2112)
    );
    assert_eq!(
        gapless::derive(None, &[e(10, 0), e(10, 50)], 50000, 48000, 600),
        None
    );
    // A version 1 elst parses.
    let mut b = vec![1, 0, 0, 0];
    b.extend_from_slice(&be32(&[1]));
    b.extend_from_slice(&7u64.to_be_bytes());
    b.extend_from_slice(&9u64.to_be_bytes());
    b.extend_from_slice(&be32(&[0x10000]));
    assert_eq!(gapless::parse_elst(&b), vec![e(7, 9)]);
}

#[test]
fn compact_sizes_and_co64() {
    // Build a file by hand with stz2 (4-bit) and co64.
    let sizes = [3u32, 15, 1, 7, 2];
    let packets: Vec<Vec<u8>> = sizes
        .iter()
        .enumerate()
        .map(|(i, &n)| vec![i as u8; n as usize])
        .collect();
    let ftyp = bx(b"ftyp", b"isom\0\0\0\0isom");
    let mk = |data_start: u64, field: u8| {
        let mut stz2 = be32(&[field as u32, 5]);
        match field {
            4 => stz2.extend_from_slice(&[0x3F, 0x17, 0x20]),
            8 => stz2.extend_from_slice(&[3, 15, 1, 7, 2]),
            _ => stz2.extend_from_slice(&[0, 3, 0, 15, 0, 1, 0, 7, 0, 2]),
        }
        let mut co64 = be32(&[1]);
        co64.extend_from_slice(&data_start.to_be_bytes());
        let stbl = cat(&[
            full(b"stsd", 0, 0, &cat(&[be32(&[1]), alac_entry()])),
            stts(&[1000; 5]),
            full(b"stsc", 0, 0, &be32(&[1, 1, 5, 1])),
            full(b"stz2", 0, 0, &stz2),
            full(b"co64", 0, 0, &co64),
        ]);
        let mdia = cat(&[
            full(
                b"mdhd",
                1,
                0,
                &cat(&[
                    vec![0; 16],
                    be32(&[8000]),
                    5000u64.to_be_bytes().to_vec(),
                    be32(&[0]),
                ]),
            ),
            full(
                b"hdlr",
                0,
                0,
                &cat(&[be32(&[0]), b"soun".to_vec(), vec![0; 13]]),
            ),
            bx(b"minf", &bx(b"stbl", &stbl)),
        ]);
        bx(b"moov", &bx(b"trak", &bx(b"mdia", &mdia)))
    };
    for field in [4u8, 8, 16] {
        let probe = mk(0, field);
        let start = (ftyp.len() + probe.len() + 8) as u64;
        let data = cat(&[
            ftyp.clone(),
            mk(start, field),
            bx(b"mdat", &packets.concat()),
        ]);
        let mut d = demux(data).unwrap();
        assert_eq!(d.track().timescale, 8000);
        assert_eq!(d.track().media_duration, 5000);
        check_packets(&mut d, &packets, &[1000; 5]);
    }
}

/// A fragmented file: an empty sample table, trex defaults, two moofs (one with
/// default-base-is-moof and an explicit data offset, one with per-sample sizes and durations).
fn fragmented() -> (Vec<u8>, Vec<Vec<u8>>, Vec<u32>) {
    let ftyp = bx(b"ftyp", b"iso6\0\0\0\0iso6dash");
    let stbl = cat(&[
        full(b"stsd", 0, 0, &cat(&[be32(&[1]), alac_entry()])),
        full(b"stts", 0, 0, &be32(&[0])),
        full(b"stsc", 0, 0, &be32(&[0])),
        full(b"stsz", 0, 0, &be32(&[0, 0])),
        full(b"stco", 0, 0, &be32(&[0])),
    ]);
    let mdia = cat(&[
        full(b"mdhd", 0, 0, &be32(&[0, 0, 44100, 0, 0])),
        full(
            b"hdlr",
            0,
            0,
            &cat(&[be32(&[0]), b"soun".to_vec(), vec![0; 13]]),
        ),
        bx(b"minf", &bx(b"stbl", &stbl)),
    ]);
    let trak = bx(
        b"trak",
        &cat(&[
            full(b"tkhd", 0, 7, &be32(&[0, 0, 2, 0, 0])),
            bx(b"mdia", &mdia),
        ]),
    );
    let mvex = bx(b"mvex", &full(b"trex", 0, 0, &be32(&[2, 1, 4096, 6, 0])));
    let moov = bx(
        b"moov",
        &cat(&[
            full(b"mvhd", 0, 0, &be32(&[0, 0, 1000, 0, 0x10000])),
            trak,
            mvex,
        ]),
    );

    let p: Vec<Vec<u8>> = (0..5u8)
        .map(|i| vec![i + 10; [6, 6, 6, 9, 4][i as usize]])
        .collect();
    // Fragment 1: three packets of the trex default size and duration, data offset from moof.
    let moof1 = |off: i32| {
        bx(
            b"moof",
            &cat(&[
                full(b"mfhd", 0, 0, &be32(&[1])),
                bx(
                    b"traf",
                    &cat(&[
                        full(b"tfhd", 0, 0x02_0000, &be32(&[2])),
                        full(b"tfdt", 0, 0, &be32(&[0])),
                        full(
                            b"trun",
                            0,
                            0x01,
                            &cat(&[be32(&[3]), (off as u32).to_be_bytes().to_vec()]),
                        ),
                    ]),
                ),
            ]),
        )
    };
    let m1_len = moof1(0).len();
    let m1 = moof1((m1_len + 8) as i32);
    let mdat1 = bx(b"mdat", &p[..3].concat());
    // Fragment 2: explicit base offset, per-sample duration and size.
    let base2 = (ftyp.len() + moov.len() + m1.len() + mdat1.len()) as u64;
    let moof2 = |base: u64| {
        let mut tfhd = be32(&[2]);
        tfhd.extend_from_slice(&base.to_be_bytes());
        bx(
            b"moof",
            &cat(&[
                full(b"mfhd", 0, 0, &be32(&[2])),
                bx(
                    b"traf",
                    &cat(&[
                        full(b"tfhd", 0, 0x01, &tfhd),
                        full(b"trun", 0, 0x300, &be32(&[2, 4096, 9, 777, 4])),
                    ]),
                ),
            ]),
        )
    };
    let m2_len = moof2(0).len() as u64;
    let m2 = moof2(base2 + m2_len + 8);
    let mdat2 = bx(b"mdat", &p[3..].concat());
    (
        cat(&[ftyp, moov, m1, mdat1, m2, mdat2]),
        p,
        vec![4096, 4096, 4096, 4096, 777],
    )
}

#[test]
fn fragmented_file() {
    let (data, packets, durations) = fragmented();
    let mut d = demux(data).unwrap();
    assert!(d.file_info().fragmented);
    assert_eq!(d.file_info().fragments, 2);
    assert_eq!(d.track().track_id, 2);
    check_packets(&mut d, &packets, &durations);
}

#[test]
fn not_mp4_and_no_audio() {
    for junk in [
        &b"OggS\0\x02"[..],
        b"fLaC\0\0\0\x22",
        b"",
        b"ID3\x04\0\0\0\0\0\0RIFF",
    ] {
        match demux(junk.to_vec()) {
            Err(e) => assert!(is_not_mp4(&e), "{e}"),
            Ok(_) => panic!("opened"),
        }
    }
    let ftyp = bx(b"ftyp", b"isom\0\0\0\0isom");
    let data = cat(&[
        ftyp,
        bx(b"moov", &full(b"mvhd", 0, 0, &be32(&[0, 0, 1000, 0, 0]))),
    ]);
    match demux(data) {
        Err(Error::Unsupported(m)) => assert!(m.contains("no audio track")),
        other => panic!("{:?}", other.err()),
    }
}

#[test]
fn huge_counts_are_refused_without_allocating() {
    // stsz: constant size 1, 4 billion samples, in a tiny file.
    let s = Spec::default();
    let (data, _) = build(&s);
    let pos = data.windows(4).position(|w| w == b"stsz").unwrap();
    let mut d1 = data.clone();
    d1[pos + 8..pos + 12].copy_from_slice(&1u32.to_be_bytes());
    d1[pos + 12..pos + 16].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(demux(d1).is_err());
    // stco count huge.
    let pos = data.windows(4).position(|w| w == b"stco").unwrap();
    let mut d2 = data.clone();
    d2[pos + 8..pos + 12].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(demux(d2).is_err());
    // stsc samples per chunk huge: the walk stops at the sample count, then the chunks are short.
    let pos = data.windows(4).position(|w| w == b"stsc").unwrap();
    let mut d3 = data.clone();
    d3[pos + 16..pos + 20].copy_from_slice(&u32::MAX.to_be_bytes());
    let d = demux(d3).unwrap();
    assert_eq!(d.packet_count(), 5);
    // moov claiming 4 GB.
    let pos = data.windows(4).position(|w| w == b"moov").unwrap();
    let mut d4 = data.clone();
    d4[pos - 4..pos].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(demux(d4).is_err());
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

fn exercise(data: Vec<u8>) {
    if let Ok(mut d) = demux(data) {
        let mut buf = Vec::new();
        for i in 0..d.packet_count().min(64) {
            let _ = d.read_packet(i, &mut buf);
        }
        let total = d.total_duration();
        for t in [0, total / 2, total.saturating_sub(1), total, u64::MAX] {
            if let Some(i) = d.packet_at(t) {
                assert!(i < d.packet_count());
            }
        }
    }
}

#[test]
fn damaged_files_never_panic() {
    let files = [
        build(&Spec::default()).0,
        build(&Spec {
            moov_first: false,
            udta: smpb_udta(" 0 840 1CA 3FA2"),
            ..Spec::default()
        })
        .0,
        fragmented().0,
    ];
    let mut rng = Rng(0x1234_5678);
    let mut n = 0;
    for data in &files {
        for cut in 0..data.len() {
            exercise(data[..cut].to_vec());
            n += 1;
        }
        for _ in 0..3000 {
            let mut d = data.clone();
            for _ in 0..1 + rng.below(6) {
                let i = rng.below(d.len() as u64) as usize;
                match rng.below(3) {
                    0 => d[i] ^= 1 << rng.below(8),
                    1 => d[i] = rng.next() as u8,
                    _ => {
                        // A run of random bytes.
                        let len = (1 + rng.below(12) as usize).min(d.len() - i);
                        for b in &mut d[i..i + len] {
                            *b = rng.next() as u8;
                        }
                    }
                }
            }
            exercise(d);
            n += 1;
        }
    }
    assert!(n > 9000);
}

/// A source that counts its reads and fails for the bytes from `bad` on.
struct Source {
    data: Cursor<Vec<u8>>,
    reads: usize,
    bad: u64,
}

impl Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.reads += 1;
        let left = self.bad.saturating_sub(self.data.position()) as usize;
        if left == 0 {
            return Err(std::io::Error::other("bad"));
        }
        let n = buf.len().min(left);
        self.data.read(&mut buf[..n])
    }
}

impl Seek for Source {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.data.seek(to)
    }
}

#[test]
fn reads_ahead_give_the_bytes_of_single_reads() {
    let data: Vec<u8> = (0..200_000u32)
        .map(|i| (i.wrapping_mul(i) / 7) as u8)
        .collect();
    let len = data.len() as u64;
    let source = |bad| Source {
        data: Cursor::new(data.clone()),
        reads: 0,
        bad,
    };
    let mut seed = 1u32;
    let mut below = |n: u32| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) % n
    };
    for bad in [u64::MAX, 150_001] {
        let mut r = ReadAhead::new(source(bad));
        let mut at = 0u64;
        for _ in 0..5000 {
            at = match below(12) {
                0 => below(210_000) as u64,
                1 => at.saturating_sub(below(5000) as u64),
                _ => at,
            };
            let want = [0, 1, below(900), below(40_000)][below(4) as usize] as usize;
            let mut buf = vec![0xaa; want];
            let got = r.read_at(at, &mut buf);
            let end = (at + want as u64).min(len);
            if want > 0 && end > bad {
                assert!(got.is_err(), "{at} {want}");
                continue;
            }
            let there = &data[at.min(len) as usize..end.max(at.min(len)) as usize];
            assert_eq!(got.unwrap(), there.len());
            assert_eq!(&buf[..there.len()], there);
            at += want as u64;
        }
    }
    // One after another: few reads. Here and there: what is asked for.
    let mut r = ReadAhead::new(source(u64::MAX));
    for i in 0..400 {
        assert_eq!(r.read_at(i * 500, &mut [0; 500]).unwrap(), 500);
    }
    assert!(r.into_inner().reads < 45);
    let mut r = ReadAhead::new(source(u64::MAX));
    for i in (0..400).rev() {
        r.read_at(i * 500, &mut [0; 500]).unwrap();
        assert_eq!(r.position(), Some(i * 500 + 500));
    }
}

#[test]
fn junk_after_the_last_box_does_not_refuse_the_file() {
    let s = Spec::default();
    let (data, packets) = build(&s);
    for size in 1..8u32 {
        let mut file = data.clone();
        file.extend_from_slice(&be32(&[size]));
        file.extend_from_slice(b"junk");
        let mut d = demux(file).unwrap_or_else(|e| panic!("size {size}: {e}"));
        check_packets(&mut d, &packets, &s.durations);
    }
    // A second `moov` cut short, after a whole one.
    let mut file = data.clone();
    file.extend_from_slice(&be32(&[500]));
    file.extend_from_slice(b"moov");
    check_packets(&mut demux(file).unwrap(), &packets, &s.durations);
    // The same junk with no `moov` before it is still a damaged file.
    let mut file = bx(b"ftyp", b"M4A \0\0\0\0M4A mp42isom");
    file.extend_from_slice(&be32(&[3]));
    file.extend_from_slice(&data);
    assert!(demux(file).is_err());
}
