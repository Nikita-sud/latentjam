// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3TestTags.kt, FlacFixtures, OggFixtures, Mp4Fixtures (test fixtures) and kotlin.random.Random

//! Test fixtures for the facts group, built byte by byte as the Kotlin fixtures build them. Each
//! test file uses a part of this module.

#![allow(dead_code)]

use lj_tags::checksums::ogg_crc;

// ------------------------------------------------------------------ Id3TestTags

pub struct TestFrame {
    pub id: &'static str,
    pub body: Vec<u8>,
    pub flags: [u8; 2],
}

impl TestFrame {
    pub fn new(id: &'static str, body: Vec<u8>) -> TestFrame {
        TestFrame {
            id,
            body,
            flags: [0, 0],
        }
    }
}

/// Kotlin `String` as UTF-16 code units.
fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

pub fn latin1_body(text: &str) -> Vec<u8> {
    let mut out = vec![0u8];
    out.extend(utf16(text).iter().map(|&c| c as u8));
    out
}

pub fn utf16_body(text: &str) -> Vec<u8> {
    let mut out = vec![1u8, 0xFF, 0xFE];
    for c in utf16(text) {
        out.push((c & 0xFF) as u8);
        out.push((c >> 8) as u8);
    }
    out
}

pub fn utf8_body(text: &str) -> Vec<u8> {
    let mut out = vec![3u8];
    out.extend_from_slice(text.as_bytes());
    out
}

/// An APIC frame shaped like a real one, with `size` bytes of "image".
pub fn art_frame(size: usize) -> TestFrame {
    let mut body = vec![0u8];
    body.extend_from_slice(b"image/jpeg");
    body.push(0);
    body.push(3);
    body.push(0);
    body.extend((0..size).map(|i| (i % 251) as u8));
    TestFrame::new("APIC", body)
}

/// Fake MPEG audio: an MPEG sync word plus filler.
pub fn mp3_payload() -> Vec<u8> {
    let mut out = vec![0xFF, 0xFB, 0x90, 0x00];
    out.extend((0..1024).map(|i| (i % 256) as u8));
    out
}

pub fn syncsafe(value: usize) -> [u8; 4] {
    [
        ((value >> 21) & 0x7F) as u8,
        ((value >> 14) & 0x7F) as u8,
        ((value >> 7) & 0x7F) as u8,
        (value & 0x7F) as u8,
    ]
}

pub fn plain(value: usize) -> [u8; 4] {
    (value as u32).to_be_bytes()
}

/// `Id3TestTags.build` with its defaults: sizes per spec, no padding, no footer.
pub fn build_id3(major: u8, frames: &[TestFrame]) -> Vec<u8> {
    let mut body = Vec::new();
    for frame in frames {
        body.extend_from_slice(frame.id.as_bytes());
        let size = if major >= 4 {
            syncsafe(frame.body.len())
        } else {
            plain(frame.body.len())
        };
        body.extend_from_slice(&size);
        body.extend_from_slice(&frame.flags);
        body.extend_from_slice(&frame.body);
    }
    let mut out = b"ID3".to_vec();
    out.extend_from_slice(&[major, 0, 0]);
    out.extend_from_slice(&syncsafe(body.len()));
    out.extend(body);
    out
}

// ------------------------------------------------------------------ Vorbis comments

/// `VorbisComments(vendor, pairs.map { "$key=$value" }).encode()`.
pub fn vorbis_comments(vendor: &str, pairs: &[(&str, &str)]) -> Vec<u8> {
    let mut out = (vendor.len() as u32).to_le_bytes().to_vec();
    out.extend_from_slice(vendor.as_bytes());
    out.extend_from_slice(&(pairs.len() as u32).to_le_bytes());
    for (key, value) in pairs {
        let entry = format!("{key}={value}");
        out.extend_from_slice(&(entry.len() as u32).to_le_bytes());
        out.extend_from_slice(entry.as_bytes());
    }
    out
}

// ------------------------------------------------------------------ FlacFixtures

pub mod flac {
    pub const STREAMINFO: u8 = 0;
    pub const VORBIS_COMMENT: u8 = 4;
    pub const PICTURE: u8 = 6;

    pub fn stream_info() -> Vec<u8> {
        (0..34).map(|i| (i + 1) as u8).collect()
    }

    pub fn audio() -> Vec<u8> {
        // A frame header, its checksum last.
        let mut out = vec![0xFF, 0xF8, 0x90, 0x60, 0, 0xD6];
        out.extend((0..3000).map(|i| (i * 7 % 256) as u8));
        out
    }

    pub fn block(kind: u8, body: &[u8], last: bool) -> Vec<u8> {
        let size = body.len() as u32;
        let mut out = vec![
            (if last { 0x80 } else { 0 }) | kind,
            (size >> 16) as u8,
            (size >> 8) as u8,
            size as u8,
        ];
        out.extend_from_slice(body);
        out
    }

    /// `FlacFixtures.file(blocks)`: STREAMINFO first, the blocks, then the audio.
    pub fn file(blocks: &[(u8, Vec<u8>)]) -> Vec<u8> {
        let mut all = vec![(STREAMINFO, stream_info())];
        all.extend(blocks.iter().cloned());
        let mut out = b"fLaC".to_vec();
        let last = all.len() - 1;
        for (i, (kind, body)) in all.iter().enumerate() {
            out.extend(block(*kind, body, i == last));
        }
        out.extend(audio());
        out
    }

    pub fn comments(pairs: &[(&str, &str)]) -> Vec<u8> {
        super::vorbis_comments("reference libFLAC", pairs)
    }
}

// ------------------------------------------------------------------ OggFixtures

pub mod ogg {
    use super::ogg_crc;

    pub const SERIAL: i32 = 0x1234567;
    const MAX_SEGMENTS: usize = 255;

    pub fn opus_head() -> Vec<u8> {
        let mut out = b"OpusHead".to_vec();
        out.extend_from_slice(&[1, 2, 0x38, 1, 0x80, 0xBB, 0, 0, 0, 0, 0]);
        out
    }

    fn comments(pairs: &[(&str, &str)]) -> Vec<u8> {
        super::vorbis_comments("libopus 1.5", pairs)
    }

    pub fn opus_tags(pairs: &[(&str, &str)], tail: &[u8]) -> Vec<u8> {
        let mut out = b"OpusTags".to_vec();
        out.extend(comments(pairs));
        out.extend_from_slice(tail);
        out
    }

    pub fn vorbis_identification() -> Vec<u8> {
        let mut out = vec![1u8];
        out.extend_from_slice(b"vorbis");
        out.extend([1u8; 23]);
        out
    }

    pub fn vorbis_comment(pairs: &[(&str, &str)], tail: &[u8]) -> Vec<u8> {
        let mut out = vec![3u8];
        out.extend_from_slice(b"vorbis");
        out.extend(comments(pairs));
        out.push(1);
        out.extend_from_slice(tail);
        out
    }

    pub fn vorbis_setup() -> Vec<u8> {
        let mut out = vec![5u8];
        out.extend_from_slice(b"vorbis");
        out.extend((0..300).map(|i| i as u8));
        out
    }

    /// `OggPages.serialize`.
    pub fn serialize(
        header_type: u8,
        granule: i64,
        serial: i32,
        sequence: i32,
        lacing: &[usize],
        payload: &[u8],
    ) -> Vec<u8> {
        let mut out = b"OggS".to_vec();
        out.push(0);
        out.push(header_type);
        out.extend_from_slice(&granule.to_le_bytes());
        out.extend_from_slice(&serial.to_le_bytes());
        out.extend_from_slice(&sequence.to_le_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.push(lacing.len() as u8);
        out.extend(lacing.iter().map(|&v| v as u8));
        out.extend_from_slice(payload);
        let crc = ogg_crc(&out);
        out[22..26].copy_from_slice(&crc.to_le_bytes());
        out
    }

    /// `OggPages.lacingOf`.
    pub fn lacing_of(length: usize) -> Vec<usize> {
        let full = length / 255;
        (0..=full)
            .map(|i| if i < full { 255 } else { length % 255 })
            .collect()
    }

    pub struct PageContent {
        pub lacing: Vec<usize>,
        pub payload: Vec<u8>,
        pub continues: bool,
        pub completes_packet: bool,
    }

    /// `OggPages.layout`.
    pub fn layout(packets: &[Vec<u8>], page_count: usize) -> Option<Vec<PageContent>> {
        let mut packet_of = Vec::new();
        let mut offset_of = Vec::new();
        let mut length_of = Vec::new();
        let mut closes = Vec::new();
        for (index, packet) in packets.iter().enumerate() {
            let lacing = lacing_of(packet.len());
            let mut offset = 0;
            let last = lacing.len() - 1;
            for (i, &value) in lacing.iter().enumerate() {
                packet_of.push(index);
                offset_of.push(offset);
                length_of.push(value);
                closes.push(i == last);
                offset += value;
            }
        }
        let total = length_of.len();
        if page_count == 0 || total < page_count || total > page_count * MAX_SEGMENTS {
            return None;
        }
        let base = total / page_count;
        let remainder = total % page_count;
        let mut pages = Vec::new();
        let mut index = 0;
        for page in 0..page_count {
            let take = base + usize::from(page < remainder);
            let mut payload = Vec::new();
            for s in index..index + take {
                payload.extend_from_slice(
                    &packets[packet_of[s]][offset_of[s]..offset_of[s] + length_of[s]],
                );
            }
            pages.push(PageContent {
                lacing: length_of[index..index + take].to_vec(),
                payload,
                continues: index > 0 && !closes[index - 1],
                completes_packet: (index..index + take).any(|s| closes[s]),
            });
            index += take;
        }
        Some(pages)
    }

    /// `OggPages.minimumPages`.
    pub fn minimum_pages(packets: &[Vec<u8>]) -> usize {
        let segments: usize = packets.iter().map(|p| p.len() / 255 + 1).sum();
        segments.div_ceil(MAX_SEGMENTS)
    }

    pub fn stream(first: &[u8], headers: &[Vec<u8>]) -> Vec<u8> {
        let audio_pages = 5;
        let mut out = serialize(0x02, 0, SERIAL, 0, &lacing_of(first.len()), first);
        let laid = layout(headers, minimum_pages(headers)).expect("layout");
        let mut sequence = 1;
        for page in laid {
            out.extend(serialize(
                u8::from(page.continues),
                if page.completes_packet { 0 } else { -1 },
                SERIAL,
                sequence,
                &page.lacing,
                &page.payload,
            ));
            sequence += 1;
        }
        for i in 0..audio_pages {
            let packet: Vec<u8> = (0..200).map(|j| (j + i) as u8).collect();
            out.extend(serialize(
                if i == audio_pages - 1 { 0x04 } else { 0 },
                960 * (i as i64 + 1),
                SERIAL,
                sequence,
                &lacing_of(packet.len()),
                &packet,
            ));
            sequence += 1;
        }
        out
    }

    /// `OggFixtures.opus(pairs)` with its default padding of 500.
    pub fn opus(pairs: &[(&str, &str)]) -> Vec<u8> {
        stream(&opus_head(), &[opus_tags(pairs, &[0u8; 500])])
    }

    /// `OggFixtures.vorbis(pairs)` with its default padding of 200.
    pub fn vorbis(pairs: &[(&str, &str)]) -> Vec<u8> {
        stream(
            &vorbis_identification(),
            &[vorbis_comment(pairs, &[0u8; 200]), vorbis_setup()],
        )
    }
}

// ------------------------------------------------------------------ Mp4Fixtures

pub mod mp4 {
    pub fn be32(value: u32) -> [u8; 4] {
        value.to_be_bytes()
    }

    pub fn leaf(kind: &str, payload: &[u8]) -> Vec<u8> {
        let mut out = be32(8 + payload.len() as u32).to_vec();
        out.extend_from_slice(kind.as_bytes());
        out.extend_from_slice(payload);
        out
    }

    pub fn boxed(kind: &str, children: &[Vec<u8>]) -> Vec<u8> {
        leaf(kind, &children.concat())
    }

    pub fn data(code: u8, value: &[u8]) -> Vec<u8> {
        let mut payload = vec![0, 0, 0, code, 0, 0, 0, 0];
        payload.extend_from_slice(value);
        leaf("data", &payload)
    }

    pub fn freeform(name: &str, values: &[&str]) -> Vec<u8> {
        let mut children = vec![
            leaf("mean", &[&[0u8; 4][..], b"com.apple.iTunes"].concat()),
            leaf("name", &[&[0u8; 4][..], name.as_bytes()].concat()),
        ];
        children.extend(values.iter().map(|v| data(1, v.as_bytes())));
        boxed("----", &children)
    }

    pub fn hdlr() -> Vec<u8> {
        leaf("hdlr", &[&[0u8; 8][..], b"mdirappl", &[0u8; 9]].concat())
    }

    pub fn meta(items: &[Vec<u8>]) -> Vec<u8> {
        leaf(
            "meta",
            &[vec![0u8; 4], hdlr(), boxed("ilst", items)].concat(),
        )
    }

    pub fn ftyp() -> Vec<u8> {
        leaf("ftyp", &[&b"M4A "[..], &[0u8; 4], b"M4A mp42isom"].concat())
    }

    pub fn samples() -> Vec<u8> {
        (0..2000).map(|i| (i * 3 + 1) as u8).collect()
    }

    fn trak(offsets: &[u32]) -> Vec<u8> {
        let mut stco = vec![0u8; 4];
        stco.extend_from_slice(&be32(offsets.len() as u32));
        for &o in offsets {
            stco.extend_from_slice(&be32(o));
        }
        let mut stsd = vec![0u8; 4];
        stsd.extend_from_slice(&be32(1));
        stsd.extend(leaf("mp4a", &[0u8; 28]));
        boxed(
            "trak",
            &[
                leaf("tkhd", &[0u8; 84]),
                boxed(
                    "mdia",
                    &[
                        leaf("mdhd", &[0u8; 24]),
                        boxed(
                            "minf",
                            &[boxed(
                                "stbl",
                                &[
                                    leaf("stsd", &stsd),
                                    leaf("stts", &[0u8; 8]),
                                    leaf("stsz", &[0u8; 12]),
                                    leaf("stco", &stco),
                                ],
                            )],
                        ),
                    ],
                ),
            ],
        )
    }

    fn moov(offsets: &[u32], items: Option<&[Vec<u8>]>) -> Vec<u8> {
        let mut children = vec![leaf("mvhd", &[0u8; 100]), trak(offsets)];
        if let Some(items) = items {
            children.push(boxed("udta", &[meta(items)]));
        }
        boxed("moov", &children)
    }

    /// `Mp4Fixtures.file(items, moovFirst)` with every other parameter at its default.
    pub fn file(items: Option<&[Vec<u8>]>, moov_first: bool) -> Vec<u8> {
        let ftyp = ftyp();
        let mdat = leaf("mdat", &samples());
        let moov_at = |mdat_start: usize| {
            let start = (mdat_start + 8) as u32;
            moov(&[start, start + 1000], items)
        };
        let moov_size = moov_at(0).len();
        if moov_first {
            [ftyp.clone(), moov_at(ftyp.len() + moov_size), mdat].concat()
        } else {
            [ftyp.clone(), mdat, moov_at(ftyp.len())].concat()
        }
    }

    /// The chunk offsets of the first `stco` in `file`.
    pub fn chunk_offsets(file: &[u8]) -> Vec<u64> {
        let at = file.windows(4).position(|w| w == b"stco").expect("stco");
        let payload = &file[at + 4..];
        let count = u32::from_be_bytes(payload[4..8].try_into().unwrap()) as usize;
        (0..count)
            .map(|i| {
                u64::from(u32::from_be_bytes(
                    payload[8 + 4 * i..12 + 4 * i].try_into().unwrap(),
                ))
            })
            .collect()
    }
}

// ------------------------------------------------------------------ kotlin.random.Random

/// Kotlin's `Random(seed)`: the XorWow generator, so seeded runs draw the same numbers.
pub struct KtRandom {
    x: i32,
    y: i32,
    z: i32,
    w: i32,
    v: i32,
    addend: i32,
}

impl KtRandom {
    pub fn new(seed: i32) -> KtRandom {
        let seed1 = seed;
        let seed2 = seed >> 31;
        let mut random = KtRandom {
            x: seed1,
            y: seed2,
            z: 0,
            w: 0,
            v: !seed1,
            addend: (seed1 << 10) ^ ((seed2 as u32) >> 4) as i32,
        };
        for _ in 0..64 {
            random.next_int();
        }
        random
    }

    pub fn next_int(&mut self) -> i32 {
        let mut t = self.x;
        t ^= ((t as u32) >> 2) as i32;
        self.x = self.y;
        self.y = self.z;
        self.z = self.w;
        let v0 = self.v;
        self.w = v0;
        t = (t ^ (t << 1)) ^ v0 ^ (v0 << 4);
        self.v = t;
        self.addend = self.addend.wrapping_add(362_437);
        t.wrapping_add(self.addend)
    }

    fn next_bits(&mut self, bit_count: u32) -> i32 {
        let value = self.next_int();
        if bit_count == 0 {
            return 0;
        }
        ((value as u32) >> (32 - bit_count)) as i32
    }

    /// `nextInt(until)` for a positive `until`.
    pub fn next_int_until(&mut self, until: i32) -> i32 {
        assert!(until > 0);
        let n = until;
        // A power of two (Kotlin: n and -n == n).
        if n.count_ones() == 1 {
            return self.next_bits(31 - n.leading_zeros());
        }
        loop {
            let bits = ((self.next_int() as u32) >> 1) as i32;
            let v = bits % n;
            if bits.wrapping_sub(v).wrapping_add(n - 1) >= 0 {
                return v;
            }
        }
    }
}
