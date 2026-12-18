// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Ogg reader (RFC 3533) over damaged copies of streams written here (pages and their CRC
//! from the RFC) and of `tools/fuzz/corpus/ogg`: no panic, no allocation past a cap, no
//! endless loop, and every way out a clean `Err` (see `support/mutate.rs`).

#[path = "support/mutate.rs"]
mod mutate;

use std::io::Cursor;
use std::time::Duration;

use lj_codecs::ogg::{PacketReader, Page, PageReader};

/// CRC-32 of an Ogg page: polynomial 0x04C11DB7, no reflection, initial value 0, no final xor.
fn crc(data: &[u8]) -> u32 {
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

/// One page: `segments` lacing values over `body`.
fn page(flags: u8, granule: u64, serial: u32, seq: u32, segments: &[u8], body: &[u8]) -> Vec<u8> {
    let mut p = b"OggS".to_vec();
    p.push(0);
    p.push(flags);
    p.extend(granule.to_le_bytes());
    p.extend(serial.to_le_bytes());
    p.extend(seq.to_le_bytes());
    p.extend([0; 4]);
    p.push(segments.len() as u8);
    p.extend_from_slice(segments);
    p.extend_from_slice(body);
    let c = crc(&p);
    p[22..26].copy_from_slice(&c.to_le_bytes());
    p
}

/// Packets laced onto pages of at most `per_page` lacing values (packets span pages where
/// they do not fit), the first page BOS, the last EOS, granules counting packets.
fn stream(serial: u32, packets: &[Vec<u8>], per_page: usize) -> Vec<Vec<u8>> {
    let mut lacing: Vec<(u8, bool)> = Vec::new(); // (value, ends a packet)
    let mut body = Vec::new();
    for p in packets {
        let mut n = p.len();
        loop {
            let v = n.min(255);
            n -= v;
            lacing.push((v as u8, v < 255));
            if v < 255 {
                break;
            }
        }
        body.extend_from_slice(p);
    }
    let mut pages = Vec::new();
    let (mut at, mut ended, mut seq, mut continued) = (0usize, 0u64, 0u32, false);
    for chunk in lacing.chunks(per_page) {
        let len: usize = chunk.iter().map(|l| l.0 as usize).sum();
        ended += chunk.iter().filter(|l| l.1).count() as u64;
        let mut flags = if continued { 1 } else { 0 };
        if seq == 0 {
            flags |= 2;
        }
        let last = at + len == body.len();
        if last {
            flags |= 4;
        }
        let granule = if chunk.iter().any(|l| l.1) {
            ended * 100
        } else {
            u64::MAX
        };
        let values: Vec<u8> = chunk.iter().map(|l| l.0).collect();
        pages.push(page(
            flags,
            granule,
            serial,
            seq,
            &values,
            &body[at..at + len],
        ));
        continued = !chunk.last().unwrap().1;
        at += len;
        seq += 1;
    }
    pages
}

fn packets(n: usize, seed: u64) -> Vec<Vec<u8>> {
    let mut r = mutate::Rng(seed | 1);
    (0..n)
        .map(|i| {
            let len = match i % 5 {
                0 => 255,
                1 => 600,
                2 => 0,
                _ => r.below(300) as usize,
            };
            let mut p: Vec<u8> = (0..len).map(|_| r.next() as u8).collect();
            if i == 0 {
                p = b"\x01test-codec-head".to_vec();
            }
            p
        })
        .collect()
}

fn seeds() -> Vec<(String, Vec<u8>)> {
    let one: Vec<u8> = stream(7, &packets(30, 3), 9).concat();
    // Two streams multiplexed page by page.
    let a = stream(1, &packets(12, 5), 4);
    let mut b = stream(2, &packets(12, 6), 4);
    b[0] = {
        let mut p = packets(1, 9);
        p[0] = b"\x01other-head".to_vec();
        stream(2, &p, 4).remove(0)
    };
    let mut two = Vec::new();
    for i in 0..a.len().max(b.len()) {
        for s in [&a, &b] {
            if let Some(p) = s.get(i) {
                two.extend_from_slice(p);
            }
        }
    }
    // A chain: a second link after the first one's end.
    let mut chain = stream(3, &packets(8, 7), 3).concat();
    chain.extend(stream(4, &packets(8, 8), 3).concat());
    let mut out = vec![
        ("one stream".to_string(), one),
        ("two streams".to_string(), two),
        ("a chain".to_string(), chain),
    ];
    out.extend(mutate::corpus("ogg"));
    out
}

fn exercise(data: &[u8]) {
    let len = data.len() as u64;
    // Every page and every packet takes bytes of its own: more than one per byte is a loop.
    let bound = data.len() + 16;
    if let Ok(mut pages) = PageReader::new(Cursor::new(data.to_vec())) {
        let mut page = Page::default();
        let mut n = 0;
        while let Ok(true) = pages.next_page(&mut page) {
            n += 1;
            assert!(n <= bound, "pages");
        }
        for at in [
            0,
            1,
            len / 2,
            len.saturating_sub(1),
            len,
            len + 100,
            u64::MAX,
        ] {
            if pages.seek_to(at).is_ok() {
                let mut n = 0;
                while let Ok(true) = pages.next_page(&mut page) {
                    n += 1;
                    assert!(n <= bound, "pages after a seek");
                }
            }
        }
    }
    for want in [&b"\x01test"[..], b"\x01other", b""] {
        let Ok(mut r) = PacketReader::open(Cursor::new(data.to_vec()), |p| p.starts_with(want))
        else {
            continue;
        };
        let mut n = 0;
        while let Ok(Some(_)) = r.next_packet() {
            n += 1;
            assert!(n <= bound, "packets");
        }
        let _ = r.last_granule();
        for at in [0, len / 3, len / 2, len, u64::MAX / 2] {
            let _ = r.granule_page_after(at, len);
            if r.seek_bytes(at).is_ok() {
                let mut n = 0;
                while let Ok(Some(_)) = r.next_packet() {
                    n += 1;
                    assert!(n <= bound, "packets after a seek");
                }
            }
        }
    }
}

/// The reader holds a page (at most 64 KiB), the packet being put together (whose bytes the
/// input must hold) and the file source's window: a few times the input and a megabyte of
/// buffers at most. A packet or page grown from a damaged length would pass it.
fn cap(len: usize) -> i64 {
    (8 * len + (1 << 20)) as i64
}

#[test]
fn damaged_ogg_streams_never_panic_loop_or_overallocate() {
    let seeds = seeds();
    // The well-formed seeds read back whole first: the sweep starts from valid streams.
    let mut r = PacketReader::open(Cursor::new(seeds[0].1.clone()), |p| {
        p.starts_with(b"\x01test")
    })
    .unwrap();
    let mut n = 0;
    while r.next_packet().unwrap().is_some() {
        n += 1;
    }
    assert_eq!(n, 30);
    mutate::run(
        "ogg",
        seeds,
        2500,
        4096,
        cap,
        Duration::from_secs(30),
        exercise,
    );
}
