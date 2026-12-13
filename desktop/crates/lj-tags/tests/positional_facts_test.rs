// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: PositionalFactsTest.kt

// The positional facts reader against the stream reader it replaces: the same facts, or the same
// refusal, for every corpus file, generated tags with the awkward parts of ID3 and thousands of
// byte-level mutations of them. And it never loads a picture. The Kotlin test also feeds the write
// fixtures (WriteFixtures) in; the writer is not ported, so they are left out here.

#[path = "facts_support/mod.rs"]
mod support;

use std::cell::Cell;
use std::io;
use std::path::Path;

use lj_tags::genre_tags::ByteSource;
use lj_tags::tag_facts::{self, EmbeddedTagFacts};
use lj_tags::tag_io::Bytes;
use lj_tags::{id3_codec, mp4_album_probe, ByteArraySource, RandomAccessSource};
use support::{plain, syncsafe, KtRandom};

/// The one-pass stream the facts were read through before, over the same bytes.
struct StreamSource<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl ByteSource for StreamSource<'_> {
    fn read(&mut self, count: i64) -> Option<Vec<u8>> {
        if count < 0 || count > (self.bytes.len() - self.position) as i64 {
            return None;
        }
        let end = self.position + count as usize;
        let out = self.bytes[self.position..end].to_vec();
        self.position = end;
        Some(out)
    }

    fn read_up_to(&mut self, count: i64) -> Vec<u8> {
        let n = count.clamp(0, (self.bytes.len() - self.position) as i64) as usize;
        let out = self.bytes[self.position..self.position + n].to_vec();
        self.position += n;
        out
    }

    fn skip(&mut self, count: i64) -> bool {
        if count > (self.bytes.len() - self.position) as i64 {
            self.position = self.bytes.len();
            return false;
        }
        self.position += count as usize;
        true
    }
}

/// Counts what is read, and remembers the largest single read.
struct CountingSource<'a> {
    inner: ByteArraySource<'a>,
    total: Cell<u64>,
    largest: Cell<usize>,
}

impl RandomAccessSource for CountingSource<'_> {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.total.set(self.total.get() + buf.len() as u64);
        self.largest.set(self.largest.get().max(buf.len()));
        self.inner.read_at(offset, buf)
    }
}

fn assert_same(bytes: &[u8], label: &str) {
    // The stream reader has no MP4 path; where it reads nothing, the positional reader adds only
    // whether an MP4 file names an album (issue #12).
    let expected = tag_facts::embedded_stream(&mut StreamSource { bytes, position: 0 })
        .or_else(|| mp4_album_probe::read(&Bytes(bytes)));
    let actual = lj_tags::read_facts(&ByteArraySource::new(bytes));
    if let Some(expected) = expected {
        assert_eq!(Some(expected), actual, "{label}");
        return;
    }
    // Where neither reads anything the positional reader still answers, and only for the album
    // (issue #39).
    let without_album = actual.map(|f| EmbeddedTagFacts {
        album: None,
        album_known: true,
        ..f
    });
    assert_eq!(Some(EmbeddedTagFacts::default()), without_album, "{label}");
}

/// The fuzz corpus (a copy of tools/fuzz/corpus), by name.
fn corpus() -> Vec<(String, Vec<u8>)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/facts_support/corpus");
    let mut files = Vec::new();
    for name in ["id3", "flac", "mp4", "ogg"] {
        let mut entries: Vec<_> = std::fs::read_dir(root.join(name))
            .expect("corpus folder")
            .map(|e| e.expect("entry").path())
            .filter(|p| p.is_file())
            .collect();
        entries.sort();
        for path in entries {
            let file = path.file_name().unwrap().to_string_lossy().into_owned();
            files.push((
                format!("{name}/{file}"),
                std::fs::read(&path).expect("corpus file"),
            ));
        }
    }
    files
}

fn frame(id: &str, body: &[u8], plain_size: bool) -> Vec<u8> {
    let size = if plain_size {
        plain(body.len())
    } else {
        syncsafe(body.len())
    };
    [id.as_bytes(), &size, &[0, 0], body].concat()
}

fn frame_per_spec(id: &str, body: &[u8], major: u8) -> Vec<u8> {
    frame(id, body, major == 3)
}

fn text(value: &str) -> Vec<u8> {
    [&[3u8][..], value.as_bytes()].concat()
}

fn tag(major: u8, frames: &[Vec<u8>], padding: usize, extended: bool, footer: bool) -> Vec<u8> {
    let audio = 64;
    let ext: Vec<u8> = if !extended {
        Vec::new()
    } else if major == 3 {
        [&plain(6)[..], &[0u8; 6]].concat()
    } else {
        [&syncsafe(6)[..], &[1, 0]].concat()
    };
    let body = [ext, frames.concat(), vec![0u8; padding]].concat();
    let mut flags = 0u8;
    if extended {
        flags |= 0x40;
    }
    if footer {
        flags |= 0x10;
    }
    let header = [&b"ID3"[..], &[major, 0, flags], &syncsafe(body.len())].concat();
    let foot = if footer {
        [&b"3DI"[..], &header[3..10]].concat()
    } else {
        Vec::new()
    };
    [header, body, foot, vec![0xFFu8; audio]].concat()
}

fn generated(random: &mut KtRandom) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for major in [3u8, 4] {
        let mut picture_body = vec![0u8];
        picture_body.extend_from_slice(b"image/jpeg");
        picture_body.extend_from_slice(&[0, 3, 0]);
        picture_body.extend((0..3_000).map(|_| random.next_int() as u8));
        let picture = frame_per_spec("APIC", &picture_body, major);
        let txxx = |key: &str, value: &[u8]| [&[3u8][..], key.as_bytes(), &[0], value].concat();
        let text_frames = vec![
            frame_per_spec("TCON", &text("Rock\u{0}Pop"), major),
            frame_per_spec("TPE1", &text("First\u{0}Second"), major),
            frame_per_spec("TPE2", &text("Various Artists"), major),
            frame_per_spec(
                if major == 4 { "TDRC" } else { "TYER" },
                &text("1999"),
                major,
            ),
            frame_per_spec(
                if major == 4 { "TDOR" } else { "TORY" },
                &text("1987"),
                major,
            ),
            frame_per_spec("TLAN", &text("eng"), major),
            frame_per_spec("TXXX", &txxx("ARTISTS", b"A; B"), major),
            frame_per_spec("TXXX", &txxx("ORIGINALDATE", b"1970"), major),
            // A long text frame in the other size encoding (the taggers' bug the parser tolerates).
            frame("TXXX", &txxx("NOTE", &[b'x'; 300]), major == 4),
        ];
        for picture_first in [true, false] {
            for extended in [false, true] {
                for padding in [0, 5, 2_000] {
                    let frames: Vec<Vec<u8>> = if picture_first {
                        [vec![picture.clone()], text_frames.clone()].concat()
                    } else {
                        [text_frames.clone(), vec![picture.clone()]].concat()
                    };
                    out.push(tag(major, &frames, padding, extended, false));
                    if major == 4 {
                        out.push(tag(major, &frames, padding, extended, true));
                    }
                }
            }
        }
    }
    out
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

#[test]
fn positional_reads_give_the_stream_readers_facts_everywhere() {
    for (name, bytes) in corpus() {
        assert_same(&bytes, &name);
    }
    let mut random = KtRandom::new(48);
    for (index, bytes) in generated(&mut random).iter().enumerate() {
        assert_same(bytes, &format!("generated {index}"));
        let facts = lj_tags::read_facts(&ByteArraySource::new(bytes));
        assert_eq!(
            Some(strings(&["Rock", "Pop"])),
            facts.as_ref().map(|f| f.genres.clone()),
            "generated {index} is read, not refused"
        );
        assert_eq!(
            Some(Some(1987)),
            facts.map(|f| f.original_year),
            "generated {index}"
        );
    }
}

#[test]
fn mutated_tags_are_refused_or_read_exactly_alike() {
    let mut random = KtRandom::new(10_021);
    let mut seeds = generated(&mut random);
    seeds.extend(
        corpus()
            .into_iter()
            .map(|(_, bytes)| bytes)
            .filter(|b| b.len() >= 10 && id3_codec::looks_like_tag(b)),
    );
    for iteration in 0..20_000 {
        let mut bytes = seeds[random.next_int_until(seeds.len() as i32) as usize].clone();
        let changes = 1 + random.next_int_until(3);
        for _ in 0..changes {
            // Mostly in the header and frame headers, where the walk decides things.
            let size = bytes.len() as i32;
            let at = if random.next_int_until(4) == 0 {
                random.next_int_until(size)
            } else {
                random.next_int_until(size.min(64))
            } as usize;
            bytes[at] = match random.next_int_until(4) {
                0 => 0,
                1 => 0xFF,
                2 => bytes[at].wrapping_add(1),
                _ => random.next_int() as u8,
            };
        }
        assert_same(&bytes, &format!("mutation {iteration}"));
    }
}

#[test]
fn an_id3_picture_is_never_loaded() {
    let cover = 3 * 1024 * 1024;
    let mut picture_body = vec![0u8];
    picture_body.extend_from_slice(b"image/png");
    picture_body.extend_from_slice(&[0, 3, 0]);
    picture_body.extend(vec![0u8; cover]);
    let picture = frame_per_spec("APIC", &picture_body, 4);
    let bytes = tag(
        4,
        &[
            frame_per_spec("TCON", &text("Jazz"), 4),
            picture,
            frame_per_spec("TPE1", &text("A\u{0}B"), 4),
        ],
        4096,
        false,
        false,
    );
    let source = CountingSource {
        inner: ByteArraySource::new(&bytes),
        total: Cell::new(0),
        largest: Cell::new(0),
    };
    let facts = lj_tags::read_facts(&source);
    assert_eq!(
        Some(strings(&["Jazz"])),
        facts.as_ref().map(|f| f.genres.clone())
    );
    assert_eq!(Some(strings(&["A", "B"])), facts.map(|f| f.artists));
    assert!(
        source.total.get() < 64 * 1024,
        "read {} bytes of a {}-byte file",
        source.total.get(),
        bytes.len()
    );
    assert!(source.largest.get() <= 64 * 1024);
}
