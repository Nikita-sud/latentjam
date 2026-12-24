// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! An Ogg Opus file whose OpusTags packet (a large cover in it) is longer than the packet reader
//! keeps: the packet is skipped and the sound is that of the same file with short tags. The audio
//! packets are synthetic: a CELT-only TOC and seeded bytes, which decode to noise.

use std::io::Cursor;

use lj_codec_opus::OpusReader;

fn crc(data: &[u8]) -> u32 {
    data.iter().fold(0u32, |c, &b| {
        (0..8).fold(c ^ (b as u32) << 24, |c, _| {
            (c << 1) ^ if c >> 31 == 1 { 0x04C1_1DB7 } else { 0 }
        })
    })
}

fn page(flags: u8, granule: u64, seq: u32, lacing: &[u8], body: &[u8]) -> Vec<u8> {
    let mut p = b"OggS\0".to_vec();
    p.push(flags);
    p.extend(granule.to_le_bytes());
    p.extend(7u32.to_le_bytes());
    p.extend(seq.to_le_bytes());
    p.extend([0; 4]);
    p.push(lacing.len() as u8);
    p.extend(lacing);
    p.extend(body);
    let c = crc(&p);
    p[22..26].copy_from_slice(&c.to_le_bytes());
    p
}

/// A file whose tags are `long` full pages and a short one.
fn file(long: u32) -> Vec<u8> {
    let mut head = b"OpusHead\x01\x01".to_vec();
    head.extend(312u16.to_le_bytes());
    head.extend(48_000u32.to_le_bytes());
    head.extend([0, 0, 0]);
    let mut out = page(2, 0, 0, &[head.len() as u8], &head);
    let mut tags = vec![0u8; 255 * 255];
    tags[..8].copy_from_slice(b"OpusTags");
    for k in 0..long {
        let flags = u8::from(k > 0);
        out.extend(page(flags, u64::MAX, 1 + k, &[255; 255], &tags));
    }
    let last = &tags[..20];
    out.extend(page(u8::from(long > 0), 0, 1 + long, &[20], last));
    let mut state = 0x2545_F491u32;
    for k in 0..30u32 {
        // Config 31: CELT, full band, 20 ms, mono, one frame.
        let mut p = vec![31 << 3];
        for _ in 0..120 {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            p.push(state as u8);
        }
        let flags = if k == 29 { 4 } else { 0 };
        let granule = 960 * u64::from(k + 1);
        out.extend(page(flags, granule, 2 + long + k, &[121], &p));
    }
    out
}

fn decoded(file: Vec<u8>) -> Vec<u32> {
    let mut r = OpusReader::new(Cursor::new(file)).expect("opens");
    let (mut all, mut out) = (Vec::new(), Vec::new());
    while r.read_frames(&mut out).unwrap().is_some() {
        all.extend(out.iter().map(|s| s.to_bits()));
    }
    assert_eq!(r.total_frames(), all.len() as u64);
    all
}

#[test]
fn tags_too_long_to_keep_are_skipped() {
    let want = decoded(file(0));
    assert_eq!(want.len(), 30 * 960 - 312);
    let long = (lj_codecs::ogg::MAX_PACKET / (255 * 255) + 2) as u32;
    assert!(decoded(file(long)) == want);
}
