// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: FlacTagCodecTest.kt (FlacFixtures), OggTagCodecTest.kt (OggFixtures), PicturesTest.kt
// (TestImages), plus hand-built copies of the write-path encoders the fixtures need
// (VorbisComments.encode, FlacPicture.encode, OggPages.serialize/lacingOf/layout/minimumPages).

#![allow(dead_code)]

use lj_tags::checksums::ogg_crc;
use lj_tags::ogg_tag_codec::Base64Codec;
use lj_tags::pictures::FlacPicture;
use lj_tags::vorbis_comments::VorbisEntry;

// ---- Vorbis comments and FLAC pictures, encoded by hand ----

/// Kotlin `VorbisEntry.of(key, value)`.
pub fn entry(key: &str, value: &str) -> VorbisEntry {
    VorbisEntry::new(format!("{key}={value}").into_bytes())
}

pub fn entries(pairs: &[(&str, &str)]) -> Vec<VorbisEntry> {
    pairs.iter().map(|(k, v)| entry(k, v)).collect()
}

fn put_le32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

/// Kotlin `VorbisComments(vendor, entries).encode()`.
pub fn encode_comments(vendor: &[u8], entries: &[VorbisEntry]) -> Vec<u8> {
    let mut out = Vec::new();
    put_le32(&mut out, vendor.len() as u32);
    out.extend_from_slice(vendor);
    put_le32(&mut out, entries.len() as u32);
    for e in entries {
        put_le32(&mut out, e.raw.len() as u32);
        out.extend_from_slice(&e.raw);
    }
    out
}

/// Kotlin `FlacPicture.encode()`.
pub fn encode_picture(p: &FlacPicture) -> Vec<u8> {
    let mut out = Vec::new();
    let put32 = |out: &mut Vec<u8>, v: i32| out.extend_from_slice(&v.to_be_bytes());
    put32(&mut out, p.kind);
    put32(&mut out, p.mime.len() as i32);
    out.extend_from_slice(p.mime.as_bytes());
    put32(&mut out, p.description.len() as i32);
    out.extend_from_slice(p.description.as_bytes());
    put32(&mut out, p.width);
    put32(&mut out, p.height);
    put32(&mut out, p.depth);
    put32(&mut out, p.colors);
    put32(&mut out, p.data.len() as i32);
    out.extend_from_slice(&p.data);
    out
}

#[allow(clippy::too_many_arguments)]
pub fn picture(
    kind: i32,
    mime: &str,
    description: &str,
    width: i32,
    height: i32,
    depth: i32,
    colors: i32,
    data: Vec<u8>,
) -> FlacPicture {
    FlacPicture {
        kind,
        mime: mime.to_string(),
        description: description.to_string(),
        width,
        height,
        depth,
        colors,
        data,
    }
}

// ---- TestImages ----

fn be16(v: i32) -> [u8; 2] {
    [(v >> 8) as u8, v as u8]
}

fn be32(v: i32) -> [u8; 4] {
    v.to_be_bytes()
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

// ---- FlacFixtures ----

pub mod flac {
    use super::{encode_comments, encode_picture, entries, picture as flac_picture};

    pub const STREAMINFO: u8 = 0;
    pub const PADDING: u8 = 1;
    pub const APPLICATION: u8 = 2;
    pub const SEEKTABLE: u8 = 3;
    pub const VORBIS_COMMENT: u8 = 4;
    pub const PICTURE: u8 = 6;

    pub fn stream_info() -> Vec<u8> {
        (0..34).map(|i| (i + 1) as u8).collect()
    }

    /// The checksum of a frame header.
    pub fn crc8(bytes: &[u8]) -> u8 {
        bytes.iter().fold(0, |crc, &b| {
            (0..8).fold(crc ^ b, |c: u8, _| (c << 1) ^ if c > 127 { 7 } else { 0 })
        })
    }

    /// The header of frame `number` (up to 127): 512 samples, 7 channels, the rest as STREAMINFO.
    pub fn frame_header(number: u8) -> Vec<u8> {
        let mut out = vec![0xFF, 0xF8, 0x90, 0x60, number];
        out.push(crc8(&out));
        out
    }

    pub fn audio() -> Vec<u8> {
        let mut out = frame_header(0);
        out.extend((0..3000u32).map(|i| (i * 7 % 256) as u8));
        out
    }

    pub fn block(kind: u8, body: &[u8], last: bool) -> Vec<u8> {
        let n = body.len();
        let mut out = vec![
            (if last { 0x80 } else { 0 }) | kind,
            (n >> 16) as u8,
            (n >> 8) as u8,
            n as u8,
        ];
        out.extend_from_slice(body);
        out
    }

    /// Kotlin `FlacFixtures.file(blocks...)` with STREAMINFO first.
    pub fn file(blocks: &[(u8, Vec<u8>)]) -> Vec<u8> {
        file_with_first((STREAMINFO, stream_info()), blocks)
    }

    pub fn file_with_first(first: (u8, Vec<u8>), blocks: &[(u8, Vec<u8>)]) -> Vec<u8> {
        let mut all = vec![first];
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
        encode_comments(b"reference libFLAC", &entries(pairs))
    }

    pub fn picture(kind: i32, data: &[u8]) -> Vec<u8> {
        encode_picture(&flac_picture(
            kind,
            "image/png",
            "",
            1,
            1,
            24,
            0,
            data.to_vec(),
        ))
    }

    pub fn audio_start(file: &[u8]) -> usize {
        let mut position = 4;
        loop {
            let last = file[position] & 0x80 != 0;
            let length = (usize::from(file[position + 1]) << 16)
                | (usize::from(file[position + 2]) << 8)
                | usize::from(file[position + 3]);
            position += 4 + length;
            if last {
                return position;
            }
        }
    }
}

// ---- Ogg pages, written by hand ----

pub mod ogg {
    use super::ogg_crc;

    pub const HEADER_SIZE: usize = 27;
    pub const MAX_SEGMENTS: usize = 255;

    pub fn put_le32(b: &mut [u8], at: usize, value: u32) {
        b[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// Kotlin `OggPages.serialize`.
    pub fn serialize(
        header_type: u8,
        granule: i64,
        serial: i32,
        sequence: i32,
        lacing: &[u8],
        payload: &[u8],
    ) -> Vec<u8> {
        let mut out = vec![0u8; HEADER_SIZE];
        out[..4].copy_from_slice(b"OggS");
        out[5] = header_type;
        out[6..14].copy_from_slice(&granule.to_le_bytes());
        put_le32(&mut out, 14, serial as u32);
        put_le32(&mut out, 18, sequence as u32);
        out[26] = lacing.len() as u8;
        out.extend_from_slice(lacing);
        out.extend_from_slice(payload);
        let crc = ogg_crc(&out);
        put_le32(&mut out, 22, crc);
        out
    }

    /// Kotlin `OggPages.lacingOf`.
    pub fn lacing_of(length: usize) -> Vec<u8> {
        let full = length / 255;
        let mut out = vec![255u8; full];
        out.push((length % 255) as u8);
        out
    }

    pub struct PageContent {
        pub lacing: Vec<u8>,
        pub payload: Vec<u8>,
        pub continues: bool,
        pub completes_packet: bool,
    }

    /// Kotlin `OggPages.layout`: exactly `page_count` pages, balanced, extra segments up front.
    pub fn layout(packets: &[Vec<u8>], page_count: usize) -> Option<Vec<PageContent>> {
        // (packet, offset, length, closes)
        let mut segments: Vec<(usize, usize, usize, bool)> = Vec::new();
        for (index, packet) in packets.iter().enumerate() {
            let lacing = lacing_of(packet.len());
            let mut offset = 0;
            for (i, &value) in lacing.iter().enumerate() {
                segments.push((index, offset, usize::from(value), i == lacing.len() - 1));
                offset += usize::from(value);
            }
        }
        let total = segments.len();
        if page_count == 0 || total < page_count || total > page_count * MAX_SEGMENTS {
            return None;
        }
        let base = total / page_count;
        let remainder = total % page_count;
        let mut pages = Vec::with_capacity(page_count);
        let mut index = 0;
        for page in 0..page_count {
            let take = base + usize::from(page < remainder);
            let mut payload = Vec::new();
            for &(p, o, l, _) in &segments[index..index + take] {
                payload.extend_from_slice(&packets[p][o..o + l]);
            }
            pages.push(PageContent {
                lacing: segments[index..index + take]
                    .iter()
                    .map(|s| s.2 as u8)
                    .collect(),
                payload,
                continues: index > 0 && !segments[index - 1].3,
                completes_packet: segments[index..index + take].iter().any(|s| s.3),
            });
            index += take;
        }
        Some(pages)
    }

    /// Kotlin `OggPages.minimumPages`.
    pub fn minimum_pages(packets: &[Vec<u8>]) -> usize {
        let segments: usize = packets.iter().map(|p| p.len() / 255 + 1).sum();
        segments.div_ceil(MAX_SEGMENTS)
    }
}

// ---- OggFixtures ----

pub mod ogg_fixtures {
    use super::ogg::{lacing_of, layout, minimum_pages, serialize};
    use super::{encode_comments, encode_picture, entries, picture as flac_picture, Base64Codec};

    pub const SERIAL: i32 = 0x1234567;

    pub fn opus_head() -> Vec<u8> {
        let mut out = b"OpusHead".to_vec();
        out.extend_from_slice(&[1, 2, 0x38, 1, 0x80, 0xBB, 0, 0, 0, 0, 0]);
        out
    }

    fn comments(pairs: &[(&str, &str)]) -> Vec<u8> {
        encode_comments(b"libopus 1.5", &entries(pairs))
    }

    pub fn opus_tags(pairs: &[(&str, &str)], tail: &[u8]) -> Vec<u8> {
        let mut out = b"OpusTags".to_vec();
        out.extend(comments(pairs));
        out.extend_from_slice(tail);
        out
    }

    pub fn vorbis_identification() -> Vec<u8> {
        let mut out = vec![1];
        out.extend_from_slice(b"vorbis");
        out.extend_from_slice(&[1u8; 23]);
        out
    }

    pub fn vorbis_comment(pairs: &[(&str, &str)], tail: &[u8]) -> Vec<u8> {
        let mut out = vec![3];
        out.extend_from_slice(b"vorbis");
        out.extend(comments(pairs));
        out.push(1);
        out.extend_from_slice(tail);
        out
    }

    pub fn vorbis_setup() -> Vec<u8> {
        let mut out = vec![5];
        out.extend_from_slice(b"vorbis");
        out.extend((0..300).map(|i| i as u8));
        out
    }

    /// A METADATA_BLOCK_PICTURE (key, value) pair.
    pub fn picture(kind: i32, data: &[u8]) -> (String, String) {
        let body = encode_picture(&flac_picture(
            kind,
            "image/png",
            "",
            1,
            1,
            24,
            0,
            data.to_vec(),
        ));
        (
            "METADATA_BLOCK_PICTURE".to_string(),
            Base64Codec::encode(&body),
        )
    }

    pub fn stream(first: &[u8], headers: &[Vec<u8>], audio_pages: usize, serial: i32) -> Vec<u8> {
        let mut out = serialize(0x02, 0, serial, 0, &lacing_of(first.len()), first);
        let laid = layout(headers, minimum_pages(headers)).expect("headers must lay out");
        let mut sequence = 1;
        for page in laid {
            out.extend(serialize(
                u8::from(page.continues),
                if page.completes_packet { 0 } else { -1 },
                serial,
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
                serial,
                sequence,
                &lacing_of(packet.len()),
                &packet,
            ));
            sequence += 1;
        }
        out
    }

    pub fn opus(pairs: &[(&str, &str)], padding: usize) -> Vec<u8> {
        stream(
            &opus_head(),
            &[opus_tags(pairs, &vec![0u8; padding])],
            5,
            SERIAL,
        )
    }

    pub fn vorbis(pairs: &[(&str, &str)], padding: usize) -> Vec<u8> {
        stream(
            &vorbis_identification(),
            &[vorbis_comment(pairs, &vec![0u8; padding]), vorbis_setup()],
            5,
            SERIAL,
        )
    }
}
