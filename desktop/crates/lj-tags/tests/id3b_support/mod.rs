// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3TestTags.kt (+ the TestImages, FlacFixtures, OggFixtures and Mp4Fixtures helpers)

// Each test file uses only part of this module.
#![allow(dead_code)]

use lj_tags::checksums::ogg_crc;

/// Kotlin's `ByteArray + ByteArray`.
pub fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

/// Kotlin's `String.encodeToByteArray()`.
pub fn utf8(text: &str) -> Vec<u8> {
    text.as_bytes().to_vec()
}

/// One char per byte, as Kotlin's `text[i].code.toByte()` takes it.
pub fn char_bytes(text: &str) -> Vec<u8> {
    text.chars().map(|c| c as u32 as u8).collect()
}

// ---------------------------------------------------------------- Id3TestTags

pub struct TestFrame {
    pub id: String,
    pub body: Vec<u8>,
    pub flags: [u8; 2],
}

impl TestFrame {
    pub fn new(id: &str, body: Vec<u8>) -> TestFrame {
        TestFrame {
            id: id.to_string(),
            body,
            flags: [0, 0],
        }
    }
}

/// How the fixture writes frame size fields, so wrong encodings can be tested.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FrameSizes {
    PerSpec,
    Syncsafe,
    Plain,
}

pub fn latin1_body(text: &str) -> Vec<u8> {
    let mut out = vec![0u8];
    out.extend(text.chars().map(|c| c as u32 as u8));
    out
}

pub fn utf16_body(text: &str) -> Vec<u8> {
    let mut out = vec![1u8, 0xFF, 0xFE];
    for c in text.encode_utf16() {
        out.push((c & 0xFF) as u8);
        out.push((c >> 8) as u8);
    }
    out
}

pub fn utf16be_body(text: &str) -> Vec<u8> {
    let mut out = vec![2u8];
    for c in text.encode_utf16() {
        out.push((c >> 8) as u8);
        out.push((c & 0xFF) as u8);
    }
    out
}

pub fn utf8_body(text: &str) -> Vec<u8> {
    cat(&[&[3], text.as_bytes()])
}

/// An APIC frame shaped like a real one, with `size` bytes of "image".
pub fn art_frame(size: usize) -> TestFrame {
    let mut body = vec![0u8];
    body.extend_from_slice(b"image/jpeg");
    body.push(0);
    body.push(3);
    body.push(0);
    for i in 0..size {
        body.push((i % 251) as u8);
    }
    TestFrame::new("APIC", body)
}

pub fn comment_frame(text: &str) -> TestFrame {
    let mut body = vec![0u8];
    body.extend_from_slice(b"eng");
    body.push(0);
    body.extend_from_slice(text.as_bytes());
    TestFrame::new("COMM", body)
}

/// Fake MPEG audio: an MPEG sync word plus filler.
pub fn mp3_payload_of(size: usize) -> Vec<u8> {
    let mut out = vec![0xFFu8, 0xFB, 0x90, 0x00];
    out.extend((0..size).map(|i| (i % 256) as u8));
    out
}

pub fn mp3_payload() -> Vec<u8> {
    mp3_payload_of(1024)
}

/// The fields of a 128-byte ID3v1 trailer; `Default` holds Kotlin's default arguments.
pub struct V1Trailer<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub album: &'a str,
    pub year: &'a str,
    pub comment: &'a str,
    pub genre: i32,
}

impl Default for V1Trailer<'_> {
    fn default() -> Self {
        V1Trailer {
            title: "Old v1 title",
            artist: "Old v1 artist",
            album: "Old v1 album",
            year: "1999",
            comment: "",
            genre: 17,
        }
    }
}

impl V1Trailer<'_> {
    pub fn bytes(&self) -> Vec<u8> {
        let mut out = b"TAG".to_vec();
        let mut field = |text: &str, width: usize| {
            let chars: Vec<char> = text.chars().collect();
            for i in 0..width {
                out.push(chars.get(i).map_or(0, |&c| c as u32 as u8));
            }
        };
        field(self.title, 30);
        field(self.artist, 30);
        field(self.album, 30);
        field(self.year, 4);
        field(self.comment, 30);
        out.push(self.genre as u8);
        out
    }
}

pub fn v1_trailer() -> Vec<u8> {
    V1Trailer::default().bytes()
}

/// ID3v1.2's 227-byte `TAG+` block.
pub fn v1_extended_trailer() -> Vec<u8> {
    let mut out = b"TAG+".to_vec();
    out.extend(std::iter::repeat_n(0u8, 223));
    out
}

#[allow(clippy::too_many_arguments)]
pub fn build_full(
    major: u8,
    frames: &[TestFrame],
    padding: usize,
    header_flags: u8,
    sizes: FrameSizes,
    extended_header: Option<&[u8]>,
    with_footer: bool,
    declared_size: Option<i32>,
) -> Vec<u8> {
    let mut body = Vec::new();
    if let Some(ext) = extended_header {
        body.extend_from_slice(ext);
    }
    for frame in frames {
        body.extend(frame.id.chars().map(|c| c as u32 as u8));
        let n = frame.body.len() as i32;
        let size_bytes = match sizes {
            FrameSizes::PerSpec => {
                if major >= 4 {
                    syncsafe(n)
                } else {
                    plain(n)
                }
            }
            FrameSizes::Syncsafe => syncsafe(n),
            FrameSizes::Plain => plain(n),
        };
        body.extend_from_slice(&size_bytes);
        body.push(frame.flags[0]);
        body.push(frame.flags[1]);
        body.extend_from_slice(&frame.body);
    }
    body.extend(std::iter::repeat_n(0u8, padding));

    let flags = header_flags | if with_footer { 0x10 } else { 0 };
    let size = declared_size.unwrap_or(body.len() as i32);
    let mut out = b"ID3".to_vec();
    out.push(major);
    out.push(0);
    out.push(flags);
    out.extend_from_slice(&syncsafe(size));
    out.extend_from_slice(&body);
    if with_footer {
        out.extend_from_slice(b"3DI");
        out.push(major);
        out.push(0);
        out.push(flags);
        out.extend_from_slice(&syncsafe(size));
    }
    out
}

pub fn build(major: u8, frames: &[TestFrame], padding: usize) -> Vec<u8> {
    build_full(
        major,
        frames,
        padding,
        0,
        FrameSizes::PerSpec,
        None,
        false,
        None,
    )
}

pub fn syncsafe(value: i32) -> [u8; 4] {
    [
        ((value >> 21) & 0x7F) as u8,
        ((value >> 14) & 0x7F) as u8,
        ((value >> 7) & 0x7F) as u8,
        (value & 0x7F) as u8,
    ]
}

pub fn plain(value: i32) -> [u8; 4] {
    (value as u32).to_be_bytes()
}

// ---------------------------------------------------------------- TestImages (PicturesTest.kt)

fn be16(v: i32) -> [u8; 2] {
    [(v >> 8) as u8, v as u8]
}

fn be32(v: i32) -> [u8; 4] {
    (v as u32).to_be_bytes()
}

pub fn png(width: i32, height: i32) -> Vec<u8> {
    png_with(width, height, 64)
}

pub fn png_with(width: i32, height: i32, filler: usize) -> Vec<u8> {
    let mut out = vec![0x89u8, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    out.extend_from_slice(&be32(13));
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&be32(width));
    out.extend_from_slice(&be32(height));
    out.extend_from_slice(&[8, 6, 0, 0, 0]);
    out.extend_from_slice(&be32(0));
    out.extend((0..filler).map(|i| (i % 97) as u8));
    out
}

pub fn jpeg(width: i32, height: i32) -> Vec<u8> {
    jpeg_with(width, height, 64)
}

pub fn jpeg_with(width: i32, height: i32, filler: usize) -> Vec<u8> {
    let mut out = vec![0xFFu8, 0xD8];
    out.extend_from_slice(&[0xFF, 0xE0, 0, 16]);
    out.extend_from_slice(b"JFIF");
    out.extend_from_slice(&[0, 1, 1, 0, 0, 1, 0, 1, 0, 0]);
    out.extend_from_slice(&[0xFF, 0xC0, 0, 17, 8]);
    out.extend_from_slice(&be16(height));
    out.extend_from_slice(&be16(width));
    out.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    out.extend((0..filler).map(|i| (i % 89) as u8));
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

// ---------------------------------------------------------------- shared encoders

/// Kotlin's `VorbisComments(vendor, entries).encode()`, with `VorbisEntry.of(key, value)` entries.
pub fn vorbis_comments(vendor: &str, pairs: &[(String, String)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    out.extend_from_slice(vendor.as_bytes());
    out.extend_from_slice(&(pairs.len() as u32).to_le_bytes());
    for (key, value) in pairs {
        let raw = format!("{key}={value}");
        out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        out.extend_from_slice(raw.as_bytes());
    }
    out
}

/// Kotlin's `FlacPicture(type, mime, "", 1, 1, 24, 0, data).encode()`.
pub fn flac_picture_body(kind: i32, mime: &str, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&be32(kind));
    out.extend_from_slice(&be32(mime.len() as i32));
    out.extend_from_slice(mime.as_bytes());
    out.extend_from_slice(&be32(0));
    out.extend_from_slice(&be32(1));
    out.extend_from_slice(&be32(1));
    out.extend_from_slice(&be32(24));
    out.extend_from_slice(&be32(0));
    out.extend_from_slice(&be32(data.len() as i32));
    out.extend_from_slice(data);
    out
}

/// Standard base64 with padding.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).map_or(0, |&b| u32::from(b));
        let b2 = chunk.get(2).map_or(0, |&b| u32::from(b));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

pub fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

// ---------------------------------------------------------------- FlacFixtures (FlacTagCodecTest.kt)

pub mod flac {
    pub const STREAMINFO: u8 = 0;
    pub const PADDING: u8 = 1;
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

    /// `fLaC`, STREAMINFO first, then `blocks`, then the audio.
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
        super::vorbis_comments("reference libFLAC", &super::pairs(pairs))
    }

    pub fn picture(kind: i32, data: &[u8]) -> Vec<u8> {
        picture_mime(kind, data, "image/png")
    }

    pub fn picture_mime(kind: i32, data: &[u8], mime: &str) -> Vec<u8> {
        super::flac_picture_body(kind, mime, data)
    }
}

// ---------------------------------------------------------------- OggFixtures (OggTagCodecTest.kt)

pub mod ogg {
    use super::ogg_crc;

    pub const SERIAL: i32 = 0x1234567;
    const MAX_SEGMENTS: usize = 255;

    pub fn opus_head() -> Vec<u8> {
        let mut out = b"OpusHead".to_vec();
        out.extend_from_slice(&[1, 2, 0x38, 1, 0x80, 0xBB, 0, 0, 0, 0, 0]);
        out
    }

    fn comments(pairs: &[(String, String)]) -> Vec<u8> {
        super::vorbis_comments("libopus 1.5", pairs)
    }

    pub fn opus_tags(pairs: &[(String, String)], tail: &[u8]) -> Vec<u8> {
        super::cat(&[b"OpusTags", &comments(pairs), tail])
    }

    pub fn vorbis_identification() -> Vec<u8> {
        let mut out = vec![1u8];
        out.extend_from_slice(b"vorbis");
        out.extend(std::iter::repeat_n(1u8, 23));
        out
    }

    pub fn vorbis_comment(pairs: &[(String, String)], tail: &[u8]) -> Vec<u8> {
        super::cat(&[&[3], b"vorbis", &comments(pairs), &[1], tail])
    }

    pub fn vorbis_setup() -> Vec<u8> {
        let mut out = vec![5u8];
        out.extend_from_slice(b"vorbis");
        out.extend((0..300).map(|i| i as u8));
        out
    }

    pub fn picture(kind: i32, data: &[u8]) -> (String, String) {
        (
            "METADATA_BLOCK_PICTURE".to_string(),
            super::base64(&super::flac_picture_body(kind, "image/png", data)),
        )
    }

    /// Kotlin's `OggPages.serialize`.
    pub fn serialize(
        header_type: u8,
        granule: i64,
        serial: i32,
        sequence: i32,
        lacing: &[u8],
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
        out.extend_from_slice(lacing);
        out.extend_from_slice(payload);
        let crc = ogg_crc(&out);
        out[22..26].copy_from_slice(&crc.to_le_bytes());
        out
    }

    /// A 255 per full segment, then the remainder (0 for an exact multiple).
    pub fn lacing_of(length: usize) -> Vec<u8> {
        let full = length / 255;
        (0..=full)
            .map(|i| if i < full { 255 } else { (length % 255) as u8 })
            .collect()
    }

    pub struct PageContent {
        pub lacing: Vec<u8>,
        pub payload: Vec<u8>,
        pub continues: bool,
        pub completes_packet: bool,
    }

    /// Kotlin's `OggPages.layout`: balanced, front-loaded pages.
    pub fn layout(packets: &[Vec<u8>], page_count: usize) -> Option<Vec<PageContent>> {
        let mut packet_of = Vec::new();
        let mut offset_of = Vec::new();
        let mut length_of = Vec::new();
        let mut closes = Vec::new();
        for (index, packet) in packets.iter().enumerate() {
            let lacing = lacing_of(packet.len());
            let mut offset = 0usize;
            for (i, &value) in lacing.iter().enumerate() {
                packet_of.push(index);
                offset_of.push(offset);
                length_of.push(usize::from(value));
                closes.push(i == lacing.len() - 1);
                offset += usize::from(value);
            }
        }
        let total = length_of.len();
        if page_count == 0 || total < page_count || total > page_count * MAX_SEGMENTS {
            return None;
        }
        let base = total / page_count;
        let remainder = total % page_count;
        let mut pages = Vec::new();
        let mut index = 0usize;
        for page in 0..page_count {
            let take = base + usize::from(page < remainder);
            let mut payload = Vec::new();
            for s in index..index + take {
                payload.extend_from_slice(
                    &packets[packet_of[s]][offset_of[s]..offset_of[s] + length_of[s]],
                );
            }
            pages.push(PageContent {
                lacing: (0..take).map(|i| length_of[index + i] as u8).collect(),
                payload,
                continues: index > 0 && !closes[index - 1],
                completes_packet: (index..index + take).any(|s| closes[s]),
            });
            index += take;
        }
        Some(pages)
    }

    pub fn minimum_pages(packets: &[Vec<u8>]) -> usize {
        let segments: usize = packets.iter().map(|p| p.len() / 255 + 1).sum();
        segments.div_ceil(MAX_SEGMENTS)
    }

    pub fn stream(first: &[u8], headers: &[Vec<u8>], audio_pages: usize, serial: i32) -> Vec<u8> {
        let mut out = serialize(0x02, 0, serial, 0, &lacing_of(first.len()), first);
        let laid = layout(headers, minimum_pages(headers)).expect("layout");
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

    pub fn opus(pairs: &[(String, String)]) -> Vec<u8> {
        opus_padded(pairs, 500)
    }

    pub fn opus_padded(pairs: &[(String, String)], padding: usize) -> Vec<u8> {
        stream(
            &opus_head(),
            &[opus_tags(pairs, &vec![0u8; padding])],
            5,
            SERIAL,
        )
    }

    pub fn vorbis(pairs: &[(String, String)]) -> Vec<u8> {
        vorbis_padded(pairs, 200)
    }

    pub fn vorbis_padded(pairs: &[(String, String)], padding: usize) -> Vec<u8> {
        stream(
            &vorbis_identification(),
            &[vorbis_comment(pairs, &vec![0u8; padding]), vorbis_setup()],
            5,
            SERIAL,
        )
    }
}

// ---------------------------------------------------------------- Mp4Fixtures (Mp4BoxesTest.kt)

pub mod mp4 {
    pub fn be32(value: i32) -> Vec<u8> {
        (value as u32).to_be_bytes().to_vec()
    }

    /// A box type, one byte per char (so "\u{a9}nam" is A9 6E 61 6D).
    pub fn typ(t: &str) -> Vec<u8> {
        super::char_bytes(t)
    }

    pub fn leaf(t: &str, payload: &[u8]) -> Vec<u8> {
        super::cat(&[&be32(8 + payload.len() as i32), &typ(t), payload])
    }

    pub fn boxed(t: &str, children: &[Vec<u8>]) -> Vec<u8> {
        leaf(t, &children.concat())
    }

    pub fn data(code: i32, value: &[u8]) -> Vec<u8> {
        leaf(
            "data",
            &super::cat(&[&[0, 0, 0, code as u8], &[0; 4], value]),
        )
    }

    pub fn text(t: &str, value: &str) -> Vec<u8> {
        boxed(t, &[data(1, value.as_bytes())])
    }

    pub fn covers(images: &[(i32, &[u8])]) -> Vec<u8> {
        let children: Vec<Vec<u8>> = images
            .iter()
            .map(|(code, bytes)| data(*code, bytes))
            .collect();
        boxed("covr", &children)
    }

    pub fn hdlr() -> Vec<u8> {
        leaf("hdlr", &super::cat(&[&[0; 8], b"mdirappl", &[0; 9]]))
    }

    pub fn meta(items: &[Vec<u8>]) -> Vec<u8> {
        leaf(
            "meta",
            &super::cat(&[&[0; 4], &hdlr(), &boxed("ilst", items)]),
        )
    }

    pub fn ftyp() -> Vec<u8> {
        leaf("ftyp", &super::cat(&[b"M4A ", &[0; 4], b"M4A mp42isom"]))
    }

    pub fn samples() -> Vec<u8> {
        (0..2000).map(|i: i32| (i * 3 + 1) as u8).collect()
    }

    pub fn trak(offsets: &[i32]) -> Vec<u8> {
        let mut stco = super::cat(&[&[0; 4], &be32(offsets.len() as i32)]);
        for &o in offsets {
            stco.extend(be32(o));
        }
        boxed(
            "trak",
            &[
                leaf("tkhd", &[0; 84]),
                boxed(
                    "mdia",
                    &[
                        leaf("mdhd", &[0; 24]),
                        boxed(
                            "minf",
                            &[boxed(
                                "stbl",
                                &[
                                    leaf(
                                        "stsd",
                                        &super::cat(&[&[0; 4], &be32(1), &leaf("mp4a", &[0; 28])]),
                                    ),
                                    leaf("stts", &[0; 8]),
                                    leaf("stsz", &[0; 12]),
                                    leaf("stco", &stco),
                                ],
                            )],
                        ),
                    ],
                ),
            ],
        )
    }

    pub fn moov(offsets: &[i32], items: Option<&[Vec<u8>]>) -> Vec<u8> {
        let mut children = vec![leaf("mvhd", &[0; 100]), trak(offsets)];
        if let Some(items) = items {
            children.push(boxed("udta", &[meta(items)]));
        }
        boxed("moov", &children)
    }

    /// ftyp, moov, then one mdat (Kotlin's `file(items)` with every other argument at its default).
    pub fn file(items: Option<&[Vec<u8>]>) -> Vec<u8> {
        let ftyp = ftyp();
        let mdat = leaf("mdat", &samples());
        let moov_at = |mdat_start: i32| moov(&[mdat_start + 8, mdat_start + 8 + 1000], items);
        let moov_size = moov_at(0).len() as i32;
        let moov = moov_at(ftyp.len() as i32 + moov_size);
        super::cat(&[&ftyp, &moov, &mdat])
    }
}
