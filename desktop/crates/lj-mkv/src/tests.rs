// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The demuxer and the metadata reader over files written by [`crate::mux`]: every lacing,
//! with and without Cues and SeekHead, unknown sizes, 8-byte sizes, a decoy video track, header
//! stripping, damage and truncation.

use std::io::Cursor;

use crate::mux::{mux, Lacing, MuxAttachment, MuxPacket, MuxTag, MuxTrack, Options};
use crate::{read_attachment, read_meta, sniff_bytes, MkvDemuxer, MkvError};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// Packets of varied sizes (some over 255 and over 8 KiB, to cross lace size boundaries), 20 ms
/// apart.
fn packets(n: usize, seed: u64) -> Vec<MuxPacket> {
    let mut r = Rng(seed | 1);
    (0..n)
        .map(|i| {
            let len = match i % 7 {
                0 => 255,
                1 => 510,
                2 => 9000,
                3 => 1,
                _ => 20 + (r.next() % 600) as usize,
            };
            MuxPacket {
                ts_ns: i as i64 * 20_000_000,
                data: (0..len).map(|_| r.next() as u8).collect(),
                discard_padding_ns: 0,
            }
        })
        .collect()
}

fn track() -> MuxTrack {
    MuxTrack::audio("A_TEST", vec![1, 2, 3], 48000.0, 2)
}

/// Every frame of every block, with the block's timestamp.
fn demux_all(file: &[u8]) -> Vec<(i64, Vec<u8>)> {
    let mut d = MkvDemuxer::new(Cursor::new(file.to_vec())).expect("open");
    let mut out = Vec::new();
    while let Some(b) = d.next_block().expect("block") {
        for i in 0..b.frames {
            out.push((b.timestamp, d.frame(i).to_vec()));
        }
    }
    out
}

fn frames_of(file: &[u8]) -> Vec<Vec<u8>> {
    demux_all(file).into_iter().map(|(_, f)| f).collect()
}

fn data(p: &[MuxPacket]) -> Vec<Vec<u8>> {
    p.iter().map(|p| p.data.clone()).collect()
}

#[test]
fn every_layout_gives_the_same_frames() {
    let p = packets(300, 7);
    let want = data(&p);
    for lacing in [Lacing::None, Lacing::Xiph, Lacing::Fixed, Lacing::Ebml] {
        for (cues, seek_head, unknown, wide, groups, decoy, voids) in [
            (true, true, false, false, false, false, false),
            (false, false, false, false, false, false, false),
            (true, true, true, false, false, true, false),
            (false, false, true, true, true, false, true),
            (true, false, false, true, false, true, true),
        ] {
            let o = Options {
                lacing,
                per_block: 5,
                cues,
                seek_head,
                unknown_sizes: unknown,
                wide_sizes: wide,
                block_groups: groups,
                decoy_video: decoy,
                voids,
                cluster_ns: 500_000_000,
                ..Options::default()
            };
            let f = mux(&track(), &p, &o);
            assert!(sniff_bytes(&f[..f.len().min(256)]));
            assert_eq!(frames_of(&f), want, "{lacing:?} {o:?}");
        }
    }
}

#[test]
fn fixed_lacing_of_equal_frames() {
    let p: Vec<MuxPacket> = (0..40)
        .map(|i| MuxPacket {
            ts_ns: i * 10_000_000,
            data: vec![i as u8; 400],
            discard_padding_ns: 0,
        })
        .collect();
    let o = Options {
        lacing: Lacing::Fixed,
        per_block: 8,
        ..Options::default()
    };
    let f = mux(&track(), &p, &o);
    let mut d = MkvDemuxer::new(Cursor::new(f)).unwrap();
    let b = d.next_block().unwrap().unwrap();
    assert_eq!(b.frames, 8);
    assert_eq!(d.frame(7), &[7u8; 400][..]);
}

#[test]
fn track_fields_and_header_stripping() {
    let mut t = track();
    t.codec_delay_ns = 6_500_000;
    t.seek_preroll_ns = 80_000_000;
    t.bit_depth = Some(24);
    t.header_stripping = vec![0xFF, 0xFB];
    let p: Vec<MuxPacket> = (0..10)
        .map(|i| MuxPacket {
            ts_ns: i * 26_000_000,
            data: vec![0xFF, 0xFB, i as u8, 9, 9],
            discard_padding_ns: 0,
        })
        .collect();
    let o = Options {
        decoy_video: true,
        duration_ns: Some(260_000_000),
        title: Some("A title".into()),
        ..Options::default()
    };
    let f = mux(&t, &p, &o);
    let d = MkvDemuxer::new(Cursor::new(f.clone())).unwrap();
    let tr = d.track();
    assert_eq!(tr.codec_id, "A_TEST");
    assert_eq!(tr.codec_private, vec![1, 2, 3]);
    assert_eq!(
        (tr.codec_delay_ns, tr.seek_preroll_ns),
        (6_500_000, 80_000_000)
    );
    assert_eq!(
        (tr.sampling_frequency, tr.channels, tr.bit_depth),
        (48000.0, 2, Some(24))
    );
    assert_eq!(d.tracks().len(), 2);
    assert_eq!(d.info().duration_ns(), Some(260_000_000));
    assert_eq!(d.info().title.as_deref(), Some("A title"));
    assert_eq!(frames_of(&f), data(&p));
    // Timestamps: 26 ms apart at a 1 ms scale.
    let ts: Vec<i64> = demux_all(&f).iter().map(|x| x.0).collect();
    assert_eq!(ts, (0..10).map(|i| i * 26).collect::<Vec<_>>());
}

/// A small block of 256 empty frames with a long beginning to put back before each is damaged,
/// not 256 times as long.
#[test]
fn a_stripped_header_does_not_fill_the_memory() {
    let mut t = track();
    t.header_stripping = vec![0; 1 << 20];
    let packet = |i: i64, data: Vec<u8>| MuxPacket {
        ts_ns: i * 1_000_000,
        data,
        discard_padding_ns: 0,
    };
    let mut p: Vec<MuxPacket> = (0..256).map(|i| packet(i, Vec::new())).collect();
    let mut last = t.header_stripping.clone();
    last.push(7);
    p.push(packet(5_000, last.clone()));
    let o = Options {
        lacing: Lacing::Xiph,
        per_block: 256,
        duration_ns: Some(5_100_000_000),
        ..Options::default()
    };
    let mut d = MkvDemuxer::new(Cursor::new(mux(&t, &p, &o))).unwrap();
    let block = d.next_block().unwrap().unwrap();
    assert_eq!((block.frames, d.damaged()), (1, 1));
    assert!(d.frame(0) == last.as_slice());
    assert!(d.next_block().unwrap().is_none());
}

#[test]
fn discard_padding_and_block_duration() {
    let mut p = packets(20, 3);
    p[19].discard_padding_ns = 4_000_000;
    let f = mux(&track(), &p, &Options::default());
    let mut d = MkvDemuxer::new(Cursor::new(f)).unwrap();
    let mut last = None;
    while let Some(b) = d.next_block().unwrap() {
        last = Some(b);
    }
    assert_eq!(last.unwrap().discard_padding_ns, 4_000_000);
}

fn seek_case(o: &Options) {
    let p = packets(500, 11);
    let f = mux(&track(), &p, o);
    let mut d = MkvDemuxer::new(Cursor::new(f)).unwrap();
    assert_eq!(d.has_cues(), o.cues);
    for target in [0i64, 1, 999, 1000, 3333, 9_980, 5000, 20, 100_000] {
        let first = d.seek(target).unwrap();
        let b = d.next_block().unwrap().unwrap();
        assert!(b.timestamp <= target.max(0), "landed after {target}");
        assert!(
            target.min(9_980) - b.timestamp < 600,
            "landed far before {target}: {}",
            b.timestamp
        );
        assert_eq!(first, b.timestamp == 0, "{target}");
        // Reading on from a seek gives the packets in order.
        let i = (b.timestamp / 20) as usize;
        assert_eq!(d.frame(0), &p[i].data[..]);
    }
    d.rewind();
    assert_eq!(d.next_block().unwrap().unwrap().timestamp, 0);
}

#[test]
fn seeks_with_and_without_cues_and_with_unknown_sizes() {
    seek_case(&Options {
        cluster_ns: 500_000_000,
        ..Options::default()
    });
    seek_case(&Options {
        cues: false,
        seek_head: false,
        cluster_ns: 500_000_000,
        ..Options::default()
    });
    seek_case(&Options {
        cues: false,
        unknown_sizes: true,
        cluster_ns: 500_000_000,
        lacing: Lacing::Xiph,
        per_block: 1,
        ..Options::default()
    });
    seek_case(&Options {
        unknown_sizes: true,
        cluster_ns: 500_000_000,
        ..Options::default()
    });
}

#[test]
fn not_matroska_and_no_audio() {
    for junk in [
        &b""[..],
        b"OggS\0\0\0",
        b"\x1a\x45\xdf\xa3\x84\x42\x82\x81x",
        b"fLaC",
    ] {
        assert!(matches!(
            MkvDemuxer::new(Cursor::new(junk.to_vec())),
            Err(MkvError::NotMatroska)
        ));
        assert!(matches!(
            read_meta(Cursor::new(junk.to_vec())),
            Err(MkvError::NotMatroska)
        ));
    }
    // DocType "webm" is ours.
    let o = Options {
        doc_type: "webm".into(),
        ..Options::default()
    };
    let f = mux(&track(), &packets(3, 1), &o);
    assert_eq!(MkvDemuxer::new(Cursor::new(f)).unwrap().doc_type(), "webm");
    // A video-only file: no audio track.
    let mut t = track();
    t.number = 3;
    let mut f = mux(&t, &packets(3, 1), &Options::default());
    // Turn the audio TrackType (0x83 0x81 0x02) into video.
    let at = f.windows(3).position(|w| w == [0x83, 0x81, 0x02]).unwrap();
    f[at + 2] = 1;
    assert!(matches!(
        MkvDemuxer::new(Cursor::new(f)),
        Err(MkvError::Unsupported(_))
    ));
}

#[test]
fn huge_sizes_are_capped_by_the_file() {
    // A level-1 element claiming 2^40 bytes after the Tracks, before the first Cluster: the
    // demuxer must open, not allocate, and end cleanly.
    let f = mux(&track(), &packets(30, 5), &Options::default());
    let mut d = MkvDemuxer::new(Cursor::new(f.clone())).unwrap();
    let mut n = 0;
    while d.next_block().unwrap().is_some() {
        n += 1;
    }
    assert_eq!(n, 30);
    // Replace the first Cluster's size with 2^40 (8-byte size).
    let o = Options {
        wide_sizes: true,
        cues: false,
        ..Options::default()
    };
    let mut f = mux(&track(), &packets(30, 5), &o);
    let at = f
        .windows(4)
        .position(|w| w == [0x1F, 0x43, 0xB6, 0x75])
        .unwrap();
    f[at + 4..at + 12].copy_from_slice(&((1u64 << 40) | (1u64 << 56)).to_be_bytes());
    let mut d = MkvDemuxer::new(Cursor::new(f)).unwrap();
    let mut n = 0;
    while let Ok(Some(_)) = d.next_block() {
        n += 1;
        assert!(n < 100);
    }
    assert_eq!(n, 30, "the clamped cluster still yields its blocks");
}

fn meta_file(o: Options) -> Vec<u8> {
    mux(&track(), &packets(20, 2), &o)
}

#[test]
fn tags_and_attachments() {
    let jpeg = {
        let mut v = vec![0xFF, 0xD8, 0xFF, 0xE0];
        v.extend(vec![7u8; 5000]);
        v
    };
    let png = {
        let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
        v.extend(vec![1u8; 300]);
        v
    };
    let mut album = MuxTag::new(Some(50), &[("TITLE", "The Album"), ("ARTIST", "Band")]);
    album.simple[1]
        .2
        .push(("SORT_WITH".into(), "Band, The".into()));
    let mut song = MuxTag::new(
        Some(30),
        &[
            ("TITLE", "Song"),
            ("ARTIST", "A"),
            ("ARTIST", "B"),
            ("PART_NUMBER", "3"),
        ],
    );
    song.track_uid = Some(track().uid);
    for seek_head in [true, false] {
        let o = Options {
            seek_head,
            tags: vec![album.clone(), song.clone()],
            attachments: vec![
                MuxAttachment {
                    name: "small_cover.png".into(),
                    mime: "image/png".into(),
                    data: png.clone(),
                },
                MuxAttachment {
                    name: "font.ttf".into(),
                    mime: "font/ttf".into(),
                    data: vec![0; 100],
                },
                MuxAttachment {
                    name: "Cover.JPG".into(),
                    mime: "image/jpeg".into(),
                    data: jpeg.clone(),
                },
            ],
            duration_ns: Some(400_000_000),
            ..Options::default()
        };
        let f = meta_file(o);
        let m = read_meta(Cursor::new(f.clone())).unwrap();
        assert_eq!(m.tags.len(), 2);
        assert_eq!(m.tags[0].target_type_value, 50);
        assert_eq!(m.tags[0].simple[1].children[0].name, "SORT_WITH");
        assert_eq!(m.tags[1].track_uids, vec![track().uid]);
        let names: Vec<&str> = m.tags[1].simple.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["TITLE", "ARTIST", "ARTIST", "PART_NUMBER"]);
        assert_eq!(m.attachments.len(), 3);
        let c = m.cover().unwrap();
        assert_eq!(c.name, "Cover.JPG");
        assert_eq!(
            read_attachment(Cursor::new(f.clone()), c, 1 << 20).unwrap(),
            Some(jpeg.clone())
        );
        assert_eq!(
            read_attachment(Cursor::new(f.clone()), c, 100).unwrap(),
            None
        );
        assert_eq!(m.playing_duration_ns(), Some(400_000_000));
        assert_eq!(m.audio.as_ref().unwrap().codec_id, "A_TEST");
    }
    // Only a thumbnail: it is still a cover.
    let o = Options {
        attachments: vec![MuxAttachment {
            name: "small_cover.png".into(),
            mime: "image/png".into(),
            data: png,
        }],
        ..Options::default()
    };
    let m = read_meta(Cursor::new(meta_file(o))).unwrap();
    assert_eq!(m.cover().unwrap().name, "small_cover.png");
}

/// Every truncation and many byte flips of a small file: no panic, and reading ends.
#[test]
fn damaged_files_never_panic() {
    let o = Options {
        lacing: Lacing::Ebml,
        per_block: 3,
        cluster_ns: 100_000_000,
        tags: vec![MuxTag::new(Some(30), &[("TITLE", "x")])],
        attachments: vec![MuxAttachment {
            name: "cover.jpg".into(),
            mime: "image/jpeg".into(),
            data: vec![0xFF, 0xD8, 1, 2, 3],
        }],
        ..Options::default()
    };
    let mut p = packets(40, 9);
    for q in &mut p {
        q.data.truncate(60);
    }
    let f = mux(&track(), &p, &o);
    let run = |b: Vec<u8>| {
        if let Ok(mut d) = MkvDemuxer::new(Cursor::new(b.clone())) {
            let mut n = 0;
            while let Ok(Some(_)) = d.next_block() {
                n += 1;
                assert!(n < 10_000);
            }
            let _ = d.seek(500);
            while let Ok(Some(_)) = d.next_block() {
                n += 1;
                assert!(n < 20_000);
            }
        }
        if let Ok(m) = read_meta(Cursor::new(b.clone())) {
            if let Some(c) = m.cover() {
                let _ = read_attachment(Cursor::new(b), c, 1 << 20);
            }
        }
    };
    for cut in 0..f.len() {
        run(f[..cut].to_vec());
    }
    let mut r = Rng(0x5EED);
    for _ in 0..3000 {
        let mut b = f.clone();
        for _ in 0..1 + r.next() % 4 {
            let i = (r.next() % b.len() as u64) as usize;
            b[i] = r.next() as u8;
        }
        run(b);
    }
}

/// A file without a Duration (a recording cut short) gets the end of its last audio block as
/// its length, from the clusters at its end or from the Cues, in every layout; a stated
/// Duration is kept as stated; the demuxer reads on from its first block afterwards.
#[test]
fn a_missing_duration_is_estimated_from_the_last_block() {
    let p = packets(500, 5);
    let last_ms = 499 * 20;
    for o in [
        Options::default(),
        Options {
            cues: false,
            seek_head: false,
            ..Options::default()
        },
        Options {
            cues: false,
            unknown_sizes: true,
            lacing: Lacing::Xiph,
            per_block: 4,
            ..Options::default()
        },
        Options {
            block_groups: true,
            voids: true,
            wide_sizes: true,
            cluster_ns: 5_000_000_000,
            ..Options::default()
        },
        Options {
            timestamp_scale: 100_000,
            decoy_video: true,
            ..Options::default()
        },
    ] {
        let f = mux(&track(), &p, &o);
        let mut d = MkvDemuxer::new(Cursor::new(f.clone())).unwrap();
        let ms = d.info().duration_ns().expect("estimated") / 1_000_000;
        assert!(d.info().duration_estimated);
        // The last block's start; lacing puts the last packets in one block that starts earlier.
        let laced = (o.per_block as u64 - 1) * 20;
        assert!(
            (last_ms - laced..=last_ms).contains(&ms),
            "{ms} ms for {} ms",
            last_ms
        );
        assert_eq!(
            d.next_block().unwrap().unwrap().timestamp,
            0,
            "from the start"
        );
        let m = read_meta(Cursor::new(f)).unwrap();
        assert_eq!(m.info.duration_ns().map(|n| n / 1_000_000), Some(ms));
        assert!(m.info.duration_estimated);
    }
    // The track's DefaultDuration counts the last block's length.
    let f = mux(
        &MuxTrack {
            default_duration_ns: Some(20_000_000),
            ..track()
        },
        &p,
        &Options::default(),
    );
    let d = MkvDemuxer::new(Cursor::new(f)).unwrap();
    assert_eq!(d.info().duration_ns(), Some(10_000_000_000));
    // Stated: kept.
    let f = mux(
        &track(),
        &p,
        &Options {
            duration_ns: Some(10_000_000_000),
            ..Options::default()
        },
    );
    let d = MkvDemuxer::new(Cursor::new(f)).unwrap();
    assert_eq!(d.info().duration_ns(), Some(10_000_000_000));
    assert!(!d.info().duration_estimated);
}

/// A live stream saved part-way starts hours into its own time: the estimate counts from the
/// first block, as positions do.
#[test]
fn an_estimated_duration_counts_from_the_first_block() {
    let mut p = packets(500, 5);
    for packet in &mut p {
        packet.ts_ns += 36_000_000_000_000;
    }
    for cues in [true, false] {
        let o = Options {
            cues,
            ..Options::default()
        };
        let f = mux(&track(), &p, &o);
        let mut d = MkvDemuxer::new(Cursor::new(f.clone())).unwrap();
        assert!(d.info().duration_estimated);
        assert_eq!(d.info().duration_ns(), Some(499 * 20_000_000));
        let first = d.next_block().unwrap().unwrap();
        assert_eq!(first.timestamp, 36_000_000, "from the start");
        let m = read_meta(Cursor::new(f)).unwrap();
        assert_eq!(m.info.duration_ns(), Some(499 * 20_000_000));
    }
}
