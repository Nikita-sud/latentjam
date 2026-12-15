// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Shared helpers of the text tests: repository paths and a small gzip reader for the Kotlin
//! golden fixtures (no workspace crate inflates, and the tests add no external crate).

#![allow(dead_code)]

pub mod oracle;

use std::path::PathBuf;

/// The repository root (the Kotlin sources and their test resources live there).
pub fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// A file under the repository root, if present.
pub fn repo_file(relative: &str) -> Option<Vec<u8>> {
    std::fs::read(repo_root().join(relative)).ok()
}

/// A Kotlin host-test resource of core/smart.
pub fn smart_resource(name: &str) -> Vec<u8> {
    let path = format!("core/smart/src/androidHostTest/resources/{name}");
    repo_file(&path).unwrap_or_else(|| panic!("missing {path}"))
}

/// The lines of a gzip-compressed UTF-8 text file.
pub fn gzip_lines(bytes: &[u8]) -> Vec<String> {
    let raw = gunzip(bytes);
    String::from_utf8(raw)
        .expect("utf-8")
        .lines()
        .map(str::to_string)
        .collect()
}

/// The payload of a single-member gzip file.
pub fn gunzip(bytes: &[u8]) -> Vec<u8> {
    assert!(bytes.len() > 18 && bytes[0] == 0x1f && bytes[1] == 0x8b && bytes[2] == 8);
    let flags = bytes[3];
    let mut at = 10;
    if flags & 4 != 0 {
        let n = usize::from(bytes[at]) | (usize::from(bytes[at + 1]) << 8);
        at += 2 + n;
    }
    for bit in [8u8, 16] {
        if flags & bit != 0 {
            while bytes[at] != 0 {
                at += 1;
            }
            at += 1;
        }
    }
    if flags & 2 != 0 {
        at += 2;
    }
    inflate(&bytes[at..])
}

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    bit: u32,
    held: u32,
}

impl Bits<'_> {
    fn need(&mut self, n: u32) -> u32 {
        while self.bit < n {
            let byte = u32::from(self.data[self.pos]);
            self.pos += 1;
            self.held |= byte << self.bit;
            self.bit += 8;
        }
        let v = self.held & ((1u32 << n) - 1);
        self.held >>= n;
        self.bit -= n;
        v
    }

    fn align(&mut self) {
        self.held = 0;
        self.bit = 0;
    }
}

/// Canonical Huffman decoding table: counts per length and symbols in code order.
struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Huffman {
        let mut counts = [0u16; 16];
        for &l in lengths {
            counts[usize::from(l)] += 1;
        }
        counts[0] = 0;
        let mut offs = [0u16; 16];
        for i in 1..16 {
            offs[i] = offs[i - 1] + counts[i - 1];
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (s, &l) in lengths.iter().enumerate() {
            if l != 0 {
                symbols[usize::from(offs[usize::from(l)])] = s as u16;
                offs[usize::from(l)] += 1;
            }
        }
        Huffman { counts, symbols }
    }

    fn decode(&self, bits: &mut Bits<'_>) -> u16 {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= bits.need(1) as i32;
            let count = i32::from(self.counts[len]);
            if code - count < first {
                return self.symbols[(index + (code - first)) as usize];
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        panic!("bad huffman code");
    }
}

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

/// Raw DEFLATE (RFC 1951).
pub fn inflate(data: &[u8]) -> Vec<u8> {
    let mut bits = Bits {
        data,
        pos: 0,
        bit: 0,
        held: 0,
    };
    let mut out: Vec<u8> = Vec::new();
    loop {
        let last = bits.need(1);
        match bits.need(2) {
            0 => {
                bits.align();
                let p = bits.pos;
                let len = usize::from(data[p]) | (usize::from(data[p + 1]) << 8);
                out.extend_from_slice(&data[p + 4..p + 4 + len]);
                bits.pos = p + 4 + len;
            }
            kind @ (1 | 2) => {
                let (lit, dist) = if kind == 1 {
                    let mut l = [0u8; 288];
                    l[..144].fill(8);
                    l[144..256].fill(9);
                    l[256..280].fill(7);
                    l[280..].fill(8);
                    (Huffman::new(&l), Huffman::new(&[5u8; 30]))
                } else {
                    dynamic_tables(&mut bits)
                };
                loop {
                    let sym = lit.decode(&mut bits);
                    if sym < 256 {
                        out.push(sym as u8);
                    } else if sym == 256 {
                        break;
                    } else {
                        let i = usize::from(sym - 257);
                        let len =
                            usize::from(LEN_BASE[i]) + bits.need(u32::from(LEN_EXTRA[i])) as usize;
                        let d = usize::from(dist.decode(&mut bits));
                        let back = usize::from(DIST_BASE[d])
                            + bits.need(u32::from(DIST_EXTRA[d])) as usize;
                        let start = out.len() - back;
                        for k in 0..len {
                            out.push(out[start + k]);
                        }
                    }
                }
            }
            _ => panic!("bad block type"),
        }
        if last == 1 {
            return out;
        }
    }
}

fn dynamic_tables(bits: &mut Bits<'_>) -> (Huffman, Huffman) {
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let hlit = bits.need(5) as usize + 257;
    let hdist = bits.need(5) as usize + 1;
    let hclen = bits.need(4) as usize + 4;
    let mut code_lengths = [0u8; 19];
    for &o in ORDER.iter().take(hclen) {
        code_lengths[o] = bits.need(3) as u8;
    }
    let code = Huffman::new(&code_lengths);
    let mut lengths: Vec<u8> = Vec::with_capacity(hlit + hdist);
    while lengths.len() < hlit + hdist {
        let sym = code.decode(bits);
        match sym {
            0..=15 => lengths.push(sym as u8),
            16 => {
                let prev = *lengths.last().expect("repeat without a length");
                for _ in 0..3 + bits.need(2) {
                    lengths.push(prev);
                }
            }
            17 => {
                let n = 3 + bits.need(3) as usize;
                lengths.extend(std::iter::repeat_n(0, n));
            }
            _ => {
                let n = 11 + bits.need(7) as usize;
                lengths.extend(std::iter::repeat_n(0, n));
            }
        }
    }
    (
        Huffman::new(&lengths[..hlit]),
        Huffman::new(&lengths[hlit..]),
    )
}

/// The ArtistSetsGoldenTest field unescape: `\t`, `\n`, and `\x` for any other `x`.
pub fn unescape_field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' {
            if let Some(&n) = it.peek() {
                it.next();
                out.push(match n {
                    't' => '\t',
                    'n' => '\n',
                    other => other,
                });
                continue;
            }
        }
        out.push(c);
    }
    out
}

// Fixture writers of the Kotlin tests (KnowledgePackBytes.kt, EntityIndexBytes.kt).

fn u16_le(out: &mut Vec<u8>, v: u32) {
    out.push((v & 0xff) as u8);
    out.push(((v >> 8) & 0xff) as u8);
}

fn u32_le(out: &mut Vec<u8>, v: u32) {
    u16_le(out, v & 0xffff);
    u16_le(out, v >> 16);
}

fn language_byte(language: Option<&str>) -> u8 {
    use lj_analysis::text::knowledge::LANGUAGES;
    language.map_or(0, |l| {
        LANGUAGES
            .iter()
            .position(|x| *x == l)
            .map_or(0, |i| i as u8 + 1)
    })
}

fn decade_byte(decade: Option<i32>) -> u8 {
    decade.map_or(0, |d| ((d - 1000) / 10 + 1) as u8)
}

/// `KnowledgePackBytes.tiny`: dimension 4, two sub-spaces of two, two centroids each; Alpha
/// (codes 0 1, ro, 1980s), Beta (1 0, en), Gamma (unconfident, ru, 1990s), then `fillers`.
pub fn knowledge_pack_tiny(fillers: usize) -> Vec<u8> {
    use lj_analysis::text::knowledge::fingerprint;
    let mut out = b"LJKNOW1\0".to_vec();
    u32_le(&mut out, 2);
    u16_le(&mut out, 4);
    out.push(2);
    u16_le(&mut out, 2);
    u32_le(&mut out, 3 + fillers as u32);
    for _ in 0..2 {
        for v in [0x3C00, 0, 0, 0x3C00] {
            u16_le(&mut out, v);
        }
    }
    let mut record =
        |first: u8, second: u8, name: &str, lang: Option<&str>, dec: Option<i32>, conf: u8| {
            out.push(first);
            out.push(second);
            u16_le(&mut out, fingerprint(name));
            out.push(language_byte(lang));
            out.push(0);
            out.push(decade_byte(dec));
            out.push(conf);
        };
    record(0, 1, "Alpha", Some("ro"), Some(1980), 200);
    record(1, 0, "Beta", Some("en"), None, 200);
    record(0, 0, "Gamma", Some("ru"), Some(1990), 0);
    for filler in 1..=fillers {
        record(1, 1, &format!("Filler {filler}"), None, None, 200);
    }
    out
}

/// `KnowledgePackBytes.tinyCompact`: the same entities in the version-3 layout, Gamma left out.
pub fn knowledge_pack_tiny_compact(fillers: usize) -> Vec<u8> {
    use lj_analysis::text::knowledge::fingerprint;
    let entities = 3 + fillers;
    let mut out = b"LJKNOW1\0".to_vec();
    u32_le(&mut out, 3);
    u16_le(&mut out, 4);
    out.push(2);
    u16_le(&mut out, 2);
    u32_le(&mut out, entities as u32);
    for _ in 0..2 {
        for v in [0x3C00, 0, 0, 0x3C00] {
            u16_le(&mut out, v);
        }
    }
    let present = |id: usize| id != 2;
    let words = entities.div_ceil(64);
    for word in 0..words {
        for byte in 0..8 {
            let mut bits = 0u8;
            for bit in 0..8 {
                let id = word * 64 + byte * 8 + bit;
                if id < entities && present(id) {
                    bits |= 1 << bit;
                }
            }
            out.push(bits);
        }
    }
    let blocks = entities.div_ceil(512) + 1;
    for block in 0..blocks {
        let n = (0..(block * 512).min(entities))
            .filter(|&i| present(i))
            .count();
        u32_le(&mut out, n as u32);
    }
    let mut record = |first: u8, second: u8, name: &str, lang: Option<&str>, dec: Option<i32>| {
        out.push(first);
        out.push(second);
        u16_le(&mut out, fingerprint(name));
        out.push(language_byte(lang));
        out.push(decade_byte(dec));
    };
    record(0, 1, "Alpha", Some("ro"), Some(1980));
    record(1, 0, "Beta", Some("en"), None);
    for filler in 1..=fillers {
        record(1, 1, &format!("Filler {filler}"), None, None);
    }
    out
}

/// `EntityIndexBytes.of`: an LJENT2 index of already-normalised names → entity ids.
pub fn entity_index_bytes(mappings: &[(&str, &[i32])], entity_count: u32) -> Vec<u8> {
    use lj_analysis::text::entities::fnv1a64;
    const HEADER: usize = 24;
    const KEYS: usize = HEADER + 65_537 * 4;
    let mut ordered: Vec<(u64, &[i32])> = mappings
        .iter()
        .map(|(k, ids)| (fnv1a64(k.as_bytes()) & 0xffff_ffff_ffff, *ids))
        .collect();
    ordered.sort_by_key(|e| e.0);
    let values: usize = ordered.iter().map(|e| e.1.len()).sum();
    let mut bytes = vec![0u8; KEYS + ordered.len() * 7 + values * 3];
    bytes[..8].copy_from_slice(b"LJENT2\0\0");
    let put = |b: &mut Vec<u8>, at: usize, v: u32, n: usize| {
        for i in 0..n {
            b[at + i] = (v >> (8 * i)) as u8;
        }
    };
    put(&mut bytes, 8, ordered.len() as u32, 4);
    put(&mut bytes, 12, values as u32, 4);
    put(&mut bytes, 16, entity_count, 4);
    let mut per_bucket = vec![0u32; 65_537];
    for (hash, _) in &ordered {
        per_bucket[(hash >> 32) as usize + 1] += 1;
    }
    for bucket in 0..65_536 {
        per_bucket[bucket + 1] += per_bucket[bucket];
    }
    for (bucket, start) in per_bucket.iter().enumerate() {
        put(&mut bytes, HEADER + bucket * 4, *start, 4);
    }
    let values_start = KEYS + ordered.len() * 7;
    let mut offset = 0usize;
    for (index, (hash, ids)) in ordered.iter().enumerate() {
        let key = KEYS + index * 7;
        put(&mut bytes, key, (*hash & 0xffff_ffff) as u32, 4);
        put(&mut bytes, key + 4, offset as u32, 3);
        for (o, id) in ids.iter().enumerate() {
            put(&mut bytes, values_start + (offset + o) * 3, *id as u32, 3);
        }
        offset += ids.len();
    }
    bytes
}

/// An ArtistAdapter v1 asset: `width` x `width` identity layers, zero biases.
pub fn identity_adapter(width: u32) -> Vec<u8> {
    let mut out = b"LJADPT1\0".to_vec();
    u16_le(&mut out, 1);
    u16_le(&mut out, 0);
    u16_le(&mut out, width);
    u16_le(&mut out, width);
    for _ in 0..2 {
        for row in 0..width {
            for col in 0..width {
                u16_le(&mut out, if row == col { 0x3C00 } else { 0 });
            }
        }
        for _ in 0..width {
            u16_le(&mut out, 0);
        }
    }
    out
}

/// ArtistAdapterTest.cqAdapter: 32 x 32 in both layers, 2-bit codes in one group per row, levels
/// -3 -1 1 3, every code 3; W1 at length 1, W2 at length 1/32.
pub fn cq_adapter() -> Vec<u8> {
    let mut out = b"LJADPT1\0".to_vec();
    for v in [2, 0, 32, 32] {
        u16_le(&mut out, v);
    }
    out.push(2);
    out.push(32);
    u16_le(&mut out, 4);
    for level in [-3f32, -1.0, 1.0, 3.0] {
        u32_le(&mut out, level.to_bits());
    }
    for length in [0x3C00, 0x2800] {
        out.extend(std::iter::repeat_n(0xffu8, 32 * 32 * 2 / 8));
        for _ in 0..32 {
            u16_le(&mut out, length);
        }
        for _ in 0..32 {
            u16_le(&mut out, 0);
        }
    }
    out
}
