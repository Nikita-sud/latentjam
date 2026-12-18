// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The MP4 demuxer over damaged copies of files built here (as the unit tests build them:
//! `moov` before and after a 64-bit `mdat`, a fragmented file) and of `tools/fuzz/corpus/mp4`:
//! no panic, no allocation past a cap, no endless loop, and every way out a clean `Err` (see
//! lj-codecs' `tests/support/mutate.rs`).

#[path = "../../lj-codecs/tests/support/mutate.rs"]
mod mutate;

use std::io::Cursor;
use std::time::Duration;

use lj_mp4::Mp4Demuxer;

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

fn be32(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_be_bytes()).collect()
}

/// An `alac` sample entry with its magic cookie.
fn alac_entry() -> Vec<u8> {
    let mut cookie = 4096u32.to_be_bytes().to_vec();
    cookie.extend_from_slice(&[0, 16, 40, 10, 14, 2]);
    cookie.extend_from_slice(&255u16.to_be_bytes());
    cookie.extend_from_slice(&[0; 8]);
    cookie.extend_from_slice(&44100u32.to_be_bytes());
    let mut b = vec![0u8; 6];
    b.extend_from_slice(&1u16.to_be_bytes());
    b.extend_from_slice(&[0; 8]);
    b.extend_from_slice(&2u16.to_be_bytes());
    b.extend_from_slice(&16u16.to_be_bytes());
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&(44100u32 << 16).to_be_bytes());
    b.extend_from_slice(&full(b"alac", 0, 0, &cookie));
    bx(b"alac", &b)
}

fn trak(stbl: &[u8], id: u32) -> Vec<u8> {
    let mdia = [
        full(b"mdhd", 0, 0, &be32(&[0, 0, 44100, 16484, 0])),
        full(
            b"hdlr",
            0,
            0,
            &[be32(&[0]), b"soun".to_vec(), vec![0; 13]].concat(),
        ),
        bx(b"minf", &bx(b"stbl", stbl)),
    ]
    .concat();
    bx(
        b"trak",
        &[
            full(b"tkhd", 0, 7, &be32(&[0, 0, id, 0, 0])),
            bx(b"mdia", &mdia),
        ]
        .concat(),
    )
}

/// Seven packets in chunks of two, `moov` first or after a 64-bit `mdat`, with an edit list.
fn plain(moov_first: bool) -> Vec<u8> {
    let sizes = [10u32, 20, 30, 40, 5, 300, 7];
    let mdat_body: Vec<u8> = sizes
        .iter()
        .enumerate()
        .flat_map(|(i, &n)| vec![i as u8 + 1; n as usize])
        .collect();
    let ftyp = bx(b"ftyp", b"M4A \0\0\0\0M4A mp42isom");
    let moov = |data_start: u64| {
        let mut offs = Vec::new();
        let mut off = data_start;
        for (i, &s) in sizes.iter().enumerate() {
            if i % 2 == 0 {
                offs.push(off as u32);
            }
            off += s as u64;
        }
        let mut stsz = be32(&[0, sizes.len() as u32]);
        stsz.extend_from_slice(&be32(&sizes));
        let stbl = [
            full(b"stsd", 0, 0, &[be32(&[1]), alac_entry()].concat()),
            full(b"stts", 0, 0, &be32(&[2, 6, 4096, 1, 100])),
            full(b"stsc", 0, 0, &be32(&[1, 1, 2, 1])),
            full(b"stsz", 0, 0, &stsz),
            full(
                b"stco",
                0,
                0,
                &[be32(&[offs.len() as u32]), be32(&offs)].concat(),
            ),
        ]
        .concat();
        let elst = full(b"elst", 0, 0, &be32(&[1, 400, 2112, 0x10000]));
        let mut t = trak(&stbl, 1);
        t.extend(bx(b"edts", &elst));
        let len = t.len() as u32;
        t[..4].copy_from_slice(&len.to_be_bytes());
        bx(
            b"moov",
            &[full(b"mvhd", 0, 0, &be32(&[0, 0, 1000, 373, 0x10000])), t].concat(),
        )
    };
    if moov_first {
        let start = (ftyp.len() + moov(0).len() + 8) as u64;
        [ftyp, moov(start), bx(b"mdat", &mdat_body)].concat()
    } else {
        let start = (ftyp.len() + 16) as u64;
        let m = moov(start);
        [ftyp, bx64(b"mdat", &mdat_body), m].concat()
    }
}

/// Two movie fragments after an empty sample table, defaults from `trex`.
fn fragmented() -> Vec<u8> {
    let ftyp = bx(b"ftyp", b"iso6\0\0\0\0iso6dash");
    let stbl = [
        full(b"stsd", 0, 0, &[be32(&[1]), alac_entry()].concat()),
        full(b"stts", 0, 0, &be32(&[0])),
        full(b"stsc", 0, 0, &be32(&[0])),
        full(b"stsz", 0, 0, &be32(&[0, 0])),
        full(b"stco", 0, 0, &be32(&[0])),
    ]
    .concat();
    let mvex = bx(b"mvex", &full(b"trex", 0, 0, &be32(&[2, 1, 4096, 6, 0])));
    let moov = bx(
        b"moov",
        &[
            full(b"mvhd", 0, 0, &be32(&[0, 0, 1000, 0, 0x10000])),
            trak(&stbl, 2),
            mvex,
        ]
        .concat(),
    );
    let moof = |seq: u32, off: u32| {
        bx(
            b"moof",
            &[
                full(b"mfhd", 0, 0, &be32(&[seq])),
                bx(
                    b"traf",
                    &[
                        full(b"tfhd", 0, 0x02_0000, &be32(&[2])),
                        full(b"tfdt", 0, 0, &be32(&[0])),
                        full(b"trun", 0, 0x01, &be32(&[3, off])),
                    ]
                    .concat(),
                ),
            ]
            .concat(),
        )
    };
    let m_len = moof(1, 0).len() as u32;
    let mut out = [ftyp, moov].concat();
    for seq in 1..=2 {
        out.extend(moof(seq, m_len + 8));
        out.extend(bx(b"mdat", &[seq as u8; 18]));
    }
    out
}

fn seeds() -> Vec<(String, Vec<u8>)> {
    let mut out = vec![
        ("moov first".to_string(), plain(true)),
        ("moov last".to_string(), plain(false)),
        ("fragmented".to_string(), fragmented()),
    ];
    out.extend(mutate::corpus("mp4"));
    out
}

fn exercise(data: &[u8]) {
    let _ = lj_mp4::sniff_bytes(data);
    let _ = lj_mp4::sniff_reader(&mut Cursor::new(data.to_vec()));
    let Ok(mut d) = Mp4Demuxer::new(Cursor::new(data.to_vec())) else {
        return;
    };
    let n = d.packet_count();
    assert_eq!(d.packets().take(n + 1).count(), n);
    let mut buf = Vec::new();
    for i in (0..n.min(64)).chain([n / 2, n.saturating_sub(1), n, n + 1, usize::MAX]) {
        let _ = d.packet(i);
        let _ = d.packet_in_file(i);
        if let Ok(p) = d.read_packet(i, &mut buf) {
            assert_eq!(buf.len(), p.size as usize);
        }
    }
    let total = d.total_duration();
    for t in [0, 1, total / 2, total.saturating_sub(1), total, u64::MAX] {
        if let Some(i) = d.packet_at(t) {
            assert!(i < n);
        }
    }
    let _ = (d.track().gapless, d.file_info().fragments);
}

/// The demuxer holds the `moov` and `moof` boxes it reads (whose bytes the input must hold),
/// a packet table of a few dozen bytes per packet, and a packet: a packet count grown from a
/// damaged field, or a box read whole past the file, would pass this.
fn cap(len: usize) -> i64 {
    (64 * len + (1 << 20)) as i64
}

#[test]
fn damaged_mp4_files_never_panic_loop_or_overallocate() {
    for (name, s) in &seeds()[..3] {
        let d = Mp4Demuxer::new(Cursor::new(s.clone())).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(d.packet_count() >= 6, "{name}");
    }
    mutate::run(
        "mp4",
        seeds(),
        6000,
        4096,
        cap,
        Duration::from_secs(30),
        exercise,
    );
}
