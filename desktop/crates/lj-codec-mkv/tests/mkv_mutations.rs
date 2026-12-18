// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Matroska demuxer, metadata and attachment readers (lj-mkv) and the decoder over them,
//! on damaged copies of files `lj_mkv::mux` writes in its layouts (every lacing, BlockGroups
//! with DiscardPadding, no Cues, no SeekHead, unknown sizes, 8-byte sizes, Void elements, a
//! decoy video track, header stripping, Tags and attachments): no panic, no allocation past a
//! cap, no endless loop, and every way out a clean `Err` (see lj-codecs'
//! `tests/support/mutate.rs`). The fuzz corpus has no Matroska target; its Ogg and MP4 seeds
//! are run here too, as content the sniffing must refuse cleanly.

#[path = "../../lj-codecs/tests/support/mutate.rs"]
mod mutate;

use std::io::Cursor;
use std::time::Duration;

use lj_codec_mkv::MkvDecoder;
use lj_core::Decoder;
use lj_mkv::mux::{mux, Lacing, MuxAttachment, MuxPacket, MuxTag, MuxTrack, Options};
use lj_mkv::{read_attachment, read_meta, MkvDemuxer};

/// 16-bit stereo PCM packets of 100 to 400 frames, 10 ms apart, some with DiscardPadding.
fn pcm_packets(n: usize, seed: u64) -> Vec<MuxPacket> {
    let mut r = mutate::Rng(seed | 1);
    (0..n)
        .map(|i| {
            let frames = 100 + r.below(300) as usize;
            MuxPacket {
                ts_ns: i as i64 * 10_000_000,
                data: (0..frames * 4).map(|_| r.next() as u8).collect(),
                discard_padding_ns: if i % 9 == 8 { 1_000_000 } else { 0 },
            }
        })
        .collect()
}

fn pcm_track() -> MuxTrack {
    let mut t = MuxTrack::audio("A_PCM/INT/LIT", Vec::new(), 44100.0, 2);
    t.bit_depth = Some(16);
    t
}

fn seeds() -> Vec<(String, Vec<u8>)> {
    let p = pcm_packets(40, 3);
    let tags = vec![
        MuxTag::new(Some(50), &[("TITLE", "t"), ("ARTIST", "a")]),
        MuxTag::new(Some(30), &[("TITLE", "x")]),
    ];
    let attachments = vec![MuxAttachment {
        name: "cover.jpg".into(),
        mime: "image/jpeg".into(),
        data: vec![0xFF, 0xD8, 0xFF, 1, 2, 3, 4, 5],
    }];
    let layouts: Vec<(&str, MuxTrack, Options)> = vec![
        (
            "plain, Cues, tags, cover",
            pcm_track(),
            Options {
                cluster_ns: 100_000_000,
                tags: tags.clone(),
                attachments: attachments.clone(),
                duration_ns: Some(400_000_000),
                ..Options::default()
            },
        ),
        (
            "Xiph lacing, no Cues, no SeekHead",
            pcm_track(),
            Options {
                lacing: Lacing::Xiph,
                per_block: 3,
                cues: false,
                seek_head: false,
                cluster_ns: 80_000_000,
                ..Options::default()
            },
        ),
        (
            "EBML lacing, unknown sizes",
            pcm_track(),
            Options {
                lacing: Lacing::Ebml,
                per_block: 4,
                cues: false,
                unknown_sizes: true,
                cluster_ns: 100_000_000,
                ..Options::default()
            },
        ),
        (
            "fixed lacing, block groups, decoy video, voids, wide sizes",
            pcm_track(),
            Options {
                lacing: Lacing::Fixed,
                per_block: 2,
                block_groups: true,
                decoy_video: true,
                voids: true,
                wide_sizes: true,
                cluster_ns: 120_000_000,
                tags: tags.clone(),
                ..Options::default()
            },
        ),
        (
            "header stripping, 100 µs ticks, webm",
            MuxTrack {
                header_stripping: vec![0, 0],
                ..pcm_track()
            },
            Options {
                timestamp_scale: 100_000,
                doc_type: "webm".into(),
                attachments,
                ..Options::default()
            },
        ),
    ];
    let mut out: Vec<(String, Vec<u8>)> = layouts
        .into_iter()
        .map(|(name, t, o)| {
            let mut q = p.clone();
            if !t.header_stripping.is_empty() {
                for x in &mut q {
                    x.data[..2].fill(0);
                }
            }
            (name.to_string(), mux(&t, &q, &o))
        })
        .collect();
    for target in ["ogg", "mp4"] {
        out.extend(
            mutate::corpus(target)
                .into_iter()
                .map(|(n, b)| (format!("{target} {n}"), b)),
        );
    }
    out
}

fn exercise(data: &[u8]) {
    let bound = data.len() + 16;
    let _ = lj_mkv::sniff_bytes(data);
    if let Ok(mut d) = MkvDemuxer::new(Cursor::new(data.to_vec())) {
        let mut n = 0;
        let mut walk = |d: &mut MkvDemuxer<Cursor<Vec<u8>>>| {
            while let Ok(Some(b)) = d.next_block() {
                for i in 0..b.frames + 1 {
                    let _ = d.frame(i);
                }
                n += 1;
                assert!(n <= bound, "blocks");
            }
        };
        walk(&mut d);
        for ticks in [i64::MIN, -1, 0, 1, 150, 999, 2500, 1 << 40, i64::MAX] {
            if d.seek(ticks).is_ok() {
                walk(&mut d);
            }
        }
        d.rewind();
        walk(&mut d);
    }
    if let Ok(m) = read_meta(Cursor::new(data.to_vec())) {
        let _ = m.playing_duration_ns();
        for a in &m.attachments {
            let _ = read_attachment(Cursor::new(data.to_vec()), a, 1 << 20);
        }
    }
    if let Ok(mut d) = MkvDecoder::new(Cursor::new(data.to_vec())) {
        let mut buf = Vec::new();
        let mut read = |d: &mut MkvDecoder<Cursor<Vec<u8>>>| {
            let mut n = 0;
            while let Ok(k) = d.read(&mut buf) {
                if k == 0 {
                    break;
                }
                n += 1;
                assert!(n <= bound, "reads");
            }
        };
        read(&mut d);
        for t in [0, 1, 4410, 17_000, u64::MAX / 2, u64::MAX] {
            let _ = d.seek_sample(t);
            read(&mut d);
        }
        let _ = d.seek(u64::MAX);
        let _ = d.duration_ms();
    }
}

/// The demuxer reads an element whole only when the file holds it, and a block at a time; the
/// decoder holds a packet's samples and the output pending: a few dozen times the input and
/// a few megabytes of buffers at most. A size grown from a damaged field would pass it.
fn cap(len: usize) -> i64 {
    (64 * len + (4 << 20)) as i64
}

#[test]
fn damaged_matroska_files_never_panic_loop_or_overallocate() {
    let seeds = seeds();
    for (name, s) in &seeds[..5] {
        let mut d =
            MkvDecoder::new(Cursor::new(s.clone())).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut buf = Vec::new();
        let mut frames = 0;
        while d.read(&mut buf).unwrap() > 0 {
            frames += buf.len() / 2;
        }
        assert!(frames > 40 * 100, "{name}");
    }
    mutate::run(
        "mkv",
        seeds,
        1500,
        2048,
        cap,
        Duration::from_secs(60),
        exercise,
    );
}
