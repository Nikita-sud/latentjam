// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Mp4BoxesTest.kt (Mp4Fixtures), Id3TestTags.kt
//
// Test fixtures built byte by byte, sharing no code with the crate. Each test file uses a part.

#![allow(dead_code)]

/// Kotlin's `Mp4Fixtures`.
pub mod mp4 {
    pub fn be32(value: i32) -> Vec<u8> {
        value.to_be_bytes().to_vec()
    }

    pub fn be64(value: i64) -> Vec<u8> {
        value.to_be_bytes().to_vec()
    }

    /// Four characters, each its code as one byte ("©" is 0xA9), as Kotlin's `type`.
    pub fn typ(name: &str) -> Vec<u8> {
        let bytes: Vec<u8> = name.chars().map(|c| c as u32 as u8).collect();
        assert_eq!(4, bytes.len(), "box type {name}");
        bytes
    }

    pub fn leaf(name: &str, payload: &[u8]) -> Vec<u8> {
        let mut out = be32(8 + payload.len() as i32);
        out.extend(typ(name));
        out.extend_from_slice(payload);
        out
    }

    pub fn container(name: &str, children: &[Vec<u8>]) -> Vec<u8> {
        leaf(name, &children.concat())
    }

    pub fn data(code: u8, value: &[u8]) -> Vec<u8> {
        let mut payload = vec![0, 0, 0, code, 0, 0, 0, 0];
        payload.extend_from_slice(value);
        leaf("data", &payload)
    }

    pub fn text(name: &str, value: &str) -> Vec<u8> {
        container(name, &[data(1, value.as_bytes())])
    }

    pub fn freeform(name: &str, values: &[&str]) -> Vec<u8> {
        let mut children = vec![
            leaf("mean", &[&[0u8; 4][..], b"com.apple.iTunes"].concat()),
            leaf("name", &[&[0u8; 4][..], name.as_bytes()].concat()),
        ];
        children.extend(values.iter().map(|v| data(1, v.as_bytes())));
        container("----", &children)
    }

    pub fn hdlr() -> Vec<u8> {
        leaf("hdlr", &[&[0u8; 8][..], b"mdirappl", &[0u8; 9]].concat())
    }

    pub fn meta(items: &[Vec<u8>]) -> Vec<u8> {
        leaf(
            "meta",
            &[vec![0u8; 4], hdlr(), container("ilst", items)].concat(),
        )
    }

    pub fn ftyp() -> Vec<u8> {
        leaf("ftyp", &[&b"M4A "[..], &[0u8; 4], b"M4A mp42isom"].concat())
    }

    pub fn samples() -> Vec<u8> {
        (0..2000).map(|i: i32| (i * 3 + 1) as u8).collect()
    }

    pub fn trak(offsets: &[i32]) -> Vec<u8> {
        let mut stco = vec![0u8; 4];
        stco.extend(be32(offsets.len() as i32));
        for &o in offsets {
            stco.extend(be32(o));
        }
        let stsd = [vec![0u8; 4], be32(1), leaf("mp4a", &[0u8; 28])].concat();
        container(
            "trak",
            &[
                leaf("tkhd", &[0u8; 84]),
                container(
                    "mdia",
                    &[
                        leaf("mdhd", &[0u8; 24]),
                        container(
                            "minf",
                            &[container(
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

    pub fn moov(offsets: &[i32], items: Option<&[Vec<u8>]>) -> Vec<u8> {
        let mut children = vec![leaf("mvhd", &[0u8; 100]), trak(offsets)];
        if let Some(items) = items {
            children.push(container("udta", &[meta(items)]));
        }
        container("moov", &children)
    }

    /// ftyp, then moov and one mdat in either order; the chunk offsets point into the mdat.
    pub fn file(items: Option<&[Vec<u8>]>, moov_first: bool) -> Vec<u8> {
        let ftyp = ftyp();
        let mdat = leaf("mdat", &samples());
        let moov_at = |mdat_start: i32| moov(&[mdat_start + 8, mdat_start + 8 + 1000], items);
        let moov_size = moov_at(0).len() as i32;
        if moov_first {
            let moov = moov_at(ftyp.len() as i32 + moov_size);
            [ftyp, moov, mdat].concat()
        } else {
            let moov = moov_at(ftyp.len() as i32);
            [ftyp, mdat, moov].concat()
        }
    }
}

/// The parts of Kotlin's `Id3TestTags` these tests use.
pub mod id3 {
    pub fn latin1_body(text: &str) -> Vec<u8> {
        let mut out = vec![0u8];
        out.extend(text.chars().map(|c| c as u32 as u8));
        out
    }

    /// Fake MPEG audio: an MPEG sync word plus filler.
    pub fn mp3_payload() -> Vec<u8> {
        let mut out = vec![0xFF, 0xFB, 0x90, 0x00];
        out.extend((0..1024).map(|i: i32| (i % 256) as u8));
        out
    }

    pub fn syncsafe(value: usize) -> Vec<u8> {
        vec![
            ((value >> 21) & 0x7F) as u8,
            ((value >> 14) & 0x7F) as u8,
            ((value >> 7) & 0x7F) as u8,
            (value & 0x7F) as u8,
        ]
    }

    /// An ID3v2 tag with these frames (id, body), sizes as the spec says, no padding.
    pub fn build(major: u8, frames: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut body = Vec::new();
        for (id, frame) in frames {
            body.extend_from_slice(id.as_bytes());
            if major >= 4 {
                body.extend(syncsafe(frame.len()));
            } else {
                body.extend((frame.len() as u32).to_be_bytes());
            }
            body.extend([0, 0]);
            body.extend_from_slice(frame);
        }
        let mut out = b"ID3".to_vec();
        out.extend([major, 0, 0]);
        out.extend(syncsafe(body.len()));
        out.extend(body);
        out
    }
}
