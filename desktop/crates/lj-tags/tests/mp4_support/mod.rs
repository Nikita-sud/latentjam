// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Mp4BoxesTest.kt (Mp4Fixtures), PicturesTest.kt (TestImages)
//
// Builds MP4 files box by box. Shares no code with the codec. Each test file uses a part of it.
#![allow(dead_code)]

use lj_tags::mp4_boxes;
use lj_tags::tag_io::{Bytes, Source};

/// Kotlin `be32(Int)`: the low 32 bits, big-endian.
pub fn be32(value: i64) -> Vec<u8> {
    (value as u32).to_be_bytes().to_vec()
}

pub fn be64(value: i64) -> Vec<u8> {
    value.to_be_bytes().to_vec()
}

pub fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

pub fn leaf(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    cat(&[&be32(8 + payload.len() as i64), kind, payload])
}

/// Kotlin `box(type, vararg children)` (`box` is a Rust keyword).
pub fn container(kind: &[u8; 4], children: &[Vec<u8>]) -> Vec<u8> {
    leaf(kind, &children.concat())
}

pub fn data(code: u8, value: &[u8]) -> Vec<u8> {
    leaf(b"data", &cat(&[&[0, 0, 0, code], &[0; 4], value]))
}

pub fn text(kind: &[u8; 4], value: &str) -> Vec<u8> {
    container(kind, &[data(1, value.as_bytes())])
}

pub fn pair(kind: &[u8; 4], number: i32, total: i32, length: usize) -> Vec<u8> {
    let mut value = vec![0u8; length];
    value[2] = (number >> 8) as u8;
    value[3] = number as u8;
    value[4] = (total >> 8) as u8;
    value[5] = total as u8;
    container(kind, &[data(0, &value)])
}

pub fn freeform(name: &str, values: &[&str]) -> Vec<u8> {
    let mut children = vec![
        leaf(b"mean", &cat(&[&[0; 4], b"com.apple.iTunes"])),
        leaf(b"name", &cat(&[&[0; 4], name.as_bytes()])),
    ];
    children.extend(values.iter().map(|v| data(1, v.as_bytes())));
    container(b"----", &children)
}

pub fn covers(images: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let children: Vec<Vec<u8>> = images
        .iter()
        .map(|(code, bytes)| data(*code, bytes))
        .collect();
    container(b"covr", &children)
}

pub fn free(size: usize) -> Vec<u8> {
    leaf(b"free", &vec![0; size - 8])
}

pub fn hdlr() -> Vec<u8> {
    leaf(b"hdlr", &cat(&[&[0; 8], b"mdirappl", &[0; 9]]))
}

pub fn meta(items: &[Vec<u8>], free_after_ilst: usize, iso: bool) -> Vec<u8> {
    let prefix: &[u8] = if iso { &[0; 4] } else { &[] };
    let tail = if free_after_ilst > 0 {
        free(free_after_ilst)
    } else {
        Vec::new()
    };
    leaf(
        b"meta",
        &cat(&[prefix, &hdlr(), &container(b"ilst", items), &tail]),
    )
}

pub fn ftyp() -> Vec<u8> {
    leaf(b"ftyp", &cat(&[b"M4A ", &[0; 4], b"M4A mp42isom"]))
}

pub fn samples() -> Vec<u8> {
    (0..2000).map(|i: i32| (i * 3 + 1) as u8).collect()
}

/// The optional arguments of Kotlin's `trak`, `moov` and `file`.
#[derive(Clone)]
pub struct Opts {
    pub moov_first: bool,
    pub free_after_ilst: usize,
    pub free_after_moov: usize,
    pub iso: bool,
    pub sample_entry: [u8; 4],
    pub extra_stbl: Vec<u8>,
    pub co64: bool,
    pub trak_extra: Vec<u8>,
    /// Top-level boxes placed between ftyp and moov (moov first) or after the mdat (moov last).
    pub extra_top_level: Vec<u8>,
}

impl Default for Opts {
    fn default() -> Opts {
        Opts {
            moov_first: true,
            free_after_ilst: 0,
            free_after_moov: 0,
            iso: true,
            sample_entry: *b"mp4a",
            extra_stbl: Vec::new(),
            co64: false,
            trak_extra: Vec::new(),
            extra_top_level: Vec::new(),
        }
    }
}

pub fn trak(offsets: &[i64], o: &Opts) -> Vec<u8> {
    let table = if o.co64 {
        let entries: Vec<u8> = offsets.iter().flat_map(|&x| be64(x)).collect();
        leaf(
            b"co64",
            &cat(&[&[0; 4], &be32(offsets.len() as i64), &entries]),
        )
    } else {
        let entries: Vec<u8> = offsets.iter().flat_map(|&x| be32(x)).collect();
        leaf(
            b"stco",
            &cat(&[&[0; 4], &be32(offsets.len() as i64), &entries]),
        )
    };
    let stsd = leaf(
        b"stsd",
        &cat(&[&[0; 4], &be32(1), &leaf(&o.sample_entry, &[0; 28])]),
    );
    let stbl = container(
        b"stbl",
        &[
            stsd,
            leaf(b"stts", &[0; 8]),
            leaf(b"stsz", &[0; 12]),
            table,
            o.extra_stbl.clone(),
        ],
    );
    container(
        b"trak",
        &[
            leaf(b"tkhd", &[0; 84]),
            container(
                b"mdia",
                &[leaf(b"mdhd", &[0; 24]), container(b"minf", &[stbl])],
            ),
            o.trak_extra.clone(),
        ],
    )
}

pub fn moov(offsets: &[i64], items: Option<&[Vec<u8>]>, o: &Opts) -> Vec<u8> {
    let udta = match items {
        None => Vec::new(),
        Some(items) => container(b"udta", &[meta(items, o.free_after_ilst, o.iso)]),
    };
    container(b"moov", &[leaf(b"mvhd", &[0; 100]), trak(offsets, o), udta])
}

/// ftyp, then moov and one mdat in either order, and optionally a top-level free after moov.
/// The two chunk offsets point at samples[0] and samples[1000] inside the mdat.
pub fn file(items: Option<&[Vec<u8>]>, o: &Opts) -> Vec<u8> {
    let ftyp = ftyp();
    let mdat = leaf(b"mdat", &samples());
    let free = if o.free_after_moov > 0 {
        free(o.free_after_moov)
    } else {
        Vec::new()
    };
    let moov_at = |mdat_start: usize| {
        let start = mdat_start as i64;
        moov(&[start + 8, start + 8 + 1000], items, o)
    };
    let moov_size = moov_at(0).len();
    let extra = &o.extra_top_level;
    if o.moov_first {
        let at = ftyp.len() + extra.len() + moov_size + free.len();
        cat(&[&ftyp, extra, &moov_at(at), &free, &mdat])
    } else {
        cat(&[&ftyp, &mdat, extra, &moov_at(ftyp.len()), &free])
    }
}

/// The chunk offsets of the first stco (or co64) in `file`.
pub fn chunk_offsets(file: &[u8]) -> Vec<i64> {
    let source = Bytes(file);
    let atoms = mp4_boxes::top_level(&source).expect("top level");
    let atom = atoms.iter().find(|a| &a.kind == b"moov").expect("moov");
    let moov =
        mp4_boxes::parse(&source.read(atom.offset, atom.size).unwrap(), false).expect("parse");
    let walked = mp4_boxes::walk(&moov);
    let table = walked
        .iter()
        .find(|b| &b.kind == b"stco" || &b.kind == b"co64")
        .expect("chunk table");
    let count = mp4_boxes::be32(&table.payload, 4).unwrap() as usize;
    if &table.kind == b"co64" {
        (0..count)
            .map(|i| mp4_boxes::be64(&table.payload, 8 + 8 * i).unwrap())
            .collect()
    } else {
        (0..count)
            .map(|i| mp4_boxes::be32(&table.payload, 8 + 4 * i).unwrap())
            .collect()
    }
}

/// Kotlin `Mp4Boxes.putBe32`.
pub fn put_be32(b: &mut [u8], at: usize, value: i64) {
    b[at..at + 4].copy_from_slice(&be32(value));
}

/// Kotlin `Mp4Boxes.putBe64`.
pub fn put_be64(b: &mut [u8], at: usize, value: i64) {
    b[at..at + 8].copy_from_slice(&be64(value));
}

/// The first index of `needle` in `hay`.
pub fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Header-accurate test images: enough for the image probe, filler after.
pub mod test_images {
    fn be16(v: i32) -> [u8; 2] {
        (v as u16).to_be_bytes()
    }

    fn be32(v: i32) -> [u8; 4] {
        (v as u32).to_be_bytes()
    }

    pub fn png(width: i32, height: i32) -> Vec<u8> {
        let mut out = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
        out.extend_from_slice(&be32(13));
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&be32(width));
        out.extend_from_slice(&be32(height));
        out.extend_from_slice(&[8, 6, 0, 0, 0]);
        out.extend_from_slice(&be32(0));
        out.extend((0..64).map(|i| (i % 97) as u8));
        out
    }

    pub fn jpeg(width: i32, height: i32) -> Vec<u8> {
        let mut out = vec![0xFF, 0xD8];
        out.extend_from_slice(&[0xFF, 0xE0, 0, 16]);
        out.extend_from_slice(b"JFIF");
        out.extend_from_slice(&[0, 1, 1, 0, 0, 1, 0, 1, 0, 0]);
        out.extend_from_slice(&[0xFF, 0xC0, 0, 17, 8]);
        out.extend_from_slice(&be16(height));
        out.extend_from_slice(&be16(width));
        out.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        out.extend((0..64).map(|i| (i % 89) as u8));
        out.extend_from_slice(&[0xFF, 0xD9]);
        out
    }
}
