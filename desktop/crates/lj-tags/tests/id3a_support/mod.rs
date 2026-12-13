// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3TestTags.kt

#![allow(dead_code)]

use lj_tags::genre_tags::ByteSource;
use lj_tags::id3_codec;
use lj_tags::id3_model::{Id3Parse, Id3RawFrame};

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
    /// Syncsafe on 2.4, plain big-endian on 2.3, as the spec says.
    PerSpec,
    /// Always syncsafe, which is wrong for 2.3.
    Syncsafe,
    /// Always plain big-endian, which is wrong for 2.4.
    Plain,
}

/// Kotlin's `Char.code.toByte()` over each UTF-16 unit.
pub fn latin1(text: &str) -> Vec<u8> {
    text.encode_utf16().map(|u| u as u8).collect()
}

pub fn latin1_body(text: &str) -> Vec<u8> {
    let mut out = vec![0];
    out.extend(latin1(text));
    out
}

/// BOM FF FE, then little-endian UTF-16 units.
pub fn utf16le(text: &str) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFE];
    for u in text.encode_utf16() {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

pub fn utf16_body(text: &str) -> Vec<u8> {
    let mut out = vec![1];
    out.extend(utf16le(text));
    out
}

pub fn utf16be_body(text: &str) -> Vec<u8> {
    let mut out = vec![2];
    for u in text.encode_utf16() {
        out.extend_from_slice(&u.to_be_bytes());
    }
    out
}

pub fn utf8_body(text: &str) -> Vec<u8> {
    let mut out = vec![3];
    out.extend_from_slice(text.as_bytes());
    out
}

/// An APIC frame shaped like a real one, with `size` bytes of "image".
pub fn art_frame(size: usize) -> TestFrame {
    let mut body = vec![0];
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
    let mut body = vec![0];
    body.extend_from_slice(b"eng");
    body.push(0);
    body.extend_from_slice(text.as_bytes());
    TestFrame::new("COMM", body)
}

/// Fake MPEG audio: an MPEG sync word plus filler.
pub fn mp3_payload(size: usize) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFB, 0x90, 0x00];
    out.extend((0..size).map(|i| (i % 256) as u8));
    out
}

/// A 128-byte ID3v1 trailer.
pub fn v1_trailer(
    title: &str,
    artist: &str,
    album: &str,
    year: &str,
    comment: &str,
    genre: u8,
) -> Vec<u8> {
    let mut out = b"TAG".to_vec();
    let mut field = |text: &str, width: usize| {
        let units: Vec<u16> = text.encode_utf16().collect();
        for i in 0..width {
            out.push(units.get(i).map_or(0, |&u| u as u8));
        }
    };
    field(title, 30);
    field(artist, 30);
    field(album, 30);
    field(year, 4);
    field(comment, 30);
    out.push(genre);
    out
}

/// `v1Trailer()` with the Kotlin defaults.
pub fn v1_trailer_default() -> Vec<u8> {
    v1_trailer(
        "Old v1 title",
        "Old v1 artist",
        "Old v1 album",
        "1999",
        "",
        17,
    )
}

/// ID3v1.2's 227-byte `TAG+` block.
pub fn v1_extended_trailer() -> Vec<u8> {
    let mut out = b"TAG+".to_vec();
    out.extend(std::iter::repeat_n(0u8, 223));
    out
}

/// The optional arguments of Kotlin's `build`.
pub struct BuildOptions {
    pub padding: usize,
    pub header_flags: u8,
    pub sizes: FrameSizes,
    pub extended_header: Option<Vec<u8>>,
    pub with_footer: bool,
    pub declared_size: Option<i32>,
}

impl Default for BuildOptions {
    fn default() -> Self {
        BuildOptions {
            padding: 0,
            header_flags: 0,
            sizes: FrameSizes::PerSpec,
            extended_header: None,
            with_footer: false,
            declared_size: None,
        }
    }
}

pub fn build(major: u8, frames: &[TestFrame]) -> Vec<u8> {
    build_with(major, frames, BuildOptions::default())
}

pub fn build_padded(major: u8, frames: &[TestFrame], padding: usize) -> Vec<u8> {
    build_with(
        major,
        frames,
        BuildOptions {
            padding,
            ..BuildOptions::default()
        },
    )
}

pub fn build_with(major: u8, frames: &[TestFrame], o: BuildOptions) -> Vec<u8> {
    let mut body = Vec::new();
    if let Some(ext) = &o.extended_header {
        body.extend_from_slice(ext);
    }
    for frame in frames {
        body.extend(latin1(&frame.id));
        let size = frame.body.len() as i32;
        let size_bytes = match o.sizes {
            FrameSizes::PerSpec => {
                if major >= 4 {
                    syncsafe(size)
                } else {
                    plain(size)
                }
            }
            FrameSizes::Syncsafe => syncsafe(size),
            FrameSizes::Plain => plain(size),
        };
        body.extend_from_slice(&size_bytes);
        body.push(frame.flags[0]);
        body.push(frame.flags[1]);
        body.extend_from_slice(&frame.body);
    }
    body.extend(std::iter::repeat_n(0u8, o.padding));

    let flags = o.header_flags | if o.with_footer { 0x10 } else { 0 };
    let declared = o.declared_size.unwrap_or(body.len() as i32);
    let mut out = b"ID3".to_vec();
    out.push(major);
    out.push(0);
    out.push(flags);
    out.extend_from_slice(&syncsafe(declared));
    out.extend_from_slice(&body);
    if o.with_footer {
        out.extend_from_slice(b"3DI");
        out.push(major);
        out.push(0);
        out.push(flags);
        out.extend_from_slice(&syncsafe(declared));
    }
    out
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
    value.to_be_bytes()
}

/// The raw frames of the tag at the head of `data`, for assertions.
pub fn frames_of(data: &[u8]) -> Vec<Id3RawFrame> {
    match id3_codec::parse(data) {
        Id3Parse::Parsed(tag) => tag.frames,
        other => panic!("not parsed: {other:?}"),
    }
}

pub fn frame_body(data: &[u8], id: &str) -> Option<Vec<u8>> {
    frames_of(data)
        .into_iter()
        .find(|f| f.id == id)
        .map(|f| f.body)
}

/// Kotlin `a + b` for byte arrays.
pub fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

/// A forward-only stream over `file`, as the Kotlin test's anonymous `GenreTags.ByteSource`.
pub struct StreamOver<'a> {
    pub file: &'a [u8],
    pub position: usize,
}

impl ByteSource for StreamOver<'_> {
    fn read(&mut self, count: i64) -> Option<Vec<u8>> {
        if count > (self.file.len() - self.position) as i64 {
            None
        } else {
            Some(self.read_up_to(count))
        }
    }

    fn read_up_to(&mut self, count: i64) -> Vec<u8> {
        let end = self.file.len().min(self.position + count as usize);
        let out = self.file[self.position..end].to_vec();
        self.position = end;
        out
    }

    fn skip(&mut self, count: i64) -> bool {
        if count > (self.file.len() - self.position) as i64 {
            return false;
        }
        self.position += count as usize;
        true
    }
}
