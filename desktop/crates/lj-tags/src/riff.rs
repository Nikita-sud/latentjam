// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The tags and the cover inside WAV (RIFF, RF64, BW64) and AIFF files, read only.
//!
//! Both are a row of chunks: a name of four characters, a size (little-endian in RIFF, big-endian
//! in AIFF) and the content, padded to an even length. Taggers put a whole ID3v2 tag into a chunk
//! of its own, which the ID3 readers take as if it were a file. What that tag lacks comes from
//! the formats' own texts: the INFO list of a WAV file, the NAME and AUTH chunks of an AIFF file.
//!
//! The sound is stepped over, never read.

use std::io;

use crate::embedded_lyrics::{self, Lyrics};
use crate::id3_codec;
use crate::id3_reading;
use crate::id3_tag_codec;
use crate::kt;
use crate::tag_codec;
use crate::tag_facts::{self, EmbeddedTagFacts};
use crate::tag_io::{Bytes, RandomAccessSource, Reader, Source};
use crate::tag_model::{CoverPicture, TagFormat, TagRefusal, TagSnapshot};
use crate::text_repair::TextRepair;
use crate::vorbis_comments::{self, VorbisEntry};

/// "RIFF" or "FORM", a size, and what the file is.
const FILE_HEADER: i64 = 12;
const CHUNK_HEADER: i64 = 8;

/// Chunks looked at; a real file has a dozen, a damaged one must not hold up a scan.
const MAX_CHUNKS: usize = 512;

/// As much of a list of texts, or of one text, as is read; they are a few hundred bytes long.
const MAX_TEXTS: i64 = 256 * 1024;

/// A size that is told elsewhere: in RF64 the `ds64` chunk has the sound's.
const SIZE_ELSEWHERE: i64 = u32::MAX as i64;

/// The texts of an INFO list the library knows, by the names of Vorbis comments.
const INFO_NAMES: [(&[u8; 4], &str); 7] = [
    (b"INAM", "TITLE"),
    (b"IART", "ARTIST"),
    (b"IPRD", "ALBUM"),
    (b"IGNR", "GENRE"),
    (b"ICRD", "DATE"),
    (b"ITRK", "TRACKNUMBER"),
    (b"IPRT", "TRACKNUMBER"),
];

struct Chunk {
    id: [u8; 4],
    start: i64,
    /// Never past the end of the file.
    size: i64,
}

/// What a file holds of tags.
struct Found {
    version: &'static str,
    /// Where the ID3v2 tag begins, and its length.
    id3: Option<(i64, i64)>,
    /// The formats' own texts, each name once.
    texts: Vec<(String, String)>,
}

impl Found {
    fn id3<'a>(&self, source: &'a dyn Source) -> Option<Part<'a>> {
        self.id3.map(|(start, length)| Part {
            source,
            start,
            length,
        })
    }
}

/// `length` bytes of a file from `start` on, all of them inside it.
struct Part<'a> {
    source: &'a dyn Source,
    start: i64,
    length: i64,
}

impl Source for Part<'_> {
    fn length(&self) -> i64 {
        self.length
    }

    fn read(&self, offset: i64, count: i64) -> Option<Vec<u8>> {
        if offset < 0 || offset > self.length || count < 0 || count > self.length - offset {
            return None;
        }
        self.source.read(self.start + offset, count)
    }
}

/// The tags, refused as [`TagRefusal::UnsupportedFormat`] since no tag codec writes these files;
/// `None` when the file is neither WAV nor AIFF.
pub fn read_snapshot(source: &dyn RandomAccessSource) -> io::Result<Option<TagSnapshot>> {
    let reader = Reader::new(source);
    let tags = snapshot(&reader);
    reader.finish(tags)
}

fn snapshot(source: &dyn Source) -> Option<TagSnapshot> {
    let found = find(source)?;
    let entries: Vec<VorbisEntry> = (found.texts.iter())
        .map(|(key, value)| VorbisEntry::of(key, value))
        .collect();
    let texts = vorbis_comments::read_first_values(&entries).to_snapshot(
        TagFormat::Riff,
        found.version,
        None,
        0,
        None,
        Vec::new(),
    );
    let tags = match found.id3(source) {
        Some(tag) => {
            let own = id3_tag_codec::read_first_values(&tag);
            id3_reading::filled(without_blanks(own), texts)
        }
        None => texts,
    };
    Some(TagSnapshot {
        format: TagFormat::Riff,
        version: found.version.to_string(),
        refusal: Some(TagRefusal::UnsupportedFormat),
        ..tags
    })
}

/// A field of spaces says nothing, and does not stand in the way of a text that does.
fn without_blanks(tags: TagSnapshot) -> TagSnapshot {
    let named = |text: Option<String>| text.filter(|t| !kt::is_blank(t));
    TagSnapshot {
        title: named(tags.title),
        artist: named(tags.artist),
        album: named(tags.album),
        album_artist: named(tags.album_artist),
        genre: named(tags.genre),
        year: named(tags.year),
        ..tags
    }
}

/// The facts of the tags; `None` when the file is neither WAV nor AIFF, or holds no tags.
pub(crate) fn read_facts(source: &dyn Source) -> Option<EmbeddedTagFacts> {
    let found = find(source)?;
    let own = found.id3(source).map(|tag| tag_facts::embedded(&tag));
    let texts = (!found.texts.is_empty()).then(|| tag_facts::from_comments(&found.texts));
    let (own, texts) = match (own, texts) {
        (Some(own), Some(texts)) => (own, texts),
        (own, texts) => return own.or(texts),
    };
    Some(EmbeddedTagFacts {
        album_known: own.album_known || texts.album.is_some(),
        genres: if own.genres.is_empty() {
            texts.genres
        } else {
            own.genres
        },
        year: own.year.or(texts.year),
        album: own.album.or(texts.album),
        ..own
    })
}

/// The cover in the ID3v2 tag, at most `max_bytes` long.
pub(crate) fn read_cover(source: &dyn Source, max_bytes: i32) -> Option<CoverPicture> {
    let tag = find(source)?.id3(source)?;
    tag_codec::read_cover_inner(&tag, max_bytes)
        .or_else(|| id3_reading::read_cover(&tag, max_bytes))
}

/// The lyrics in the ID3v2 tag.
pub(crate) fn read_lyrics(source: &dyn Source) -> Option<Lyrics> {
    let tag = find(source)?.id3(source)?;
    embedded_lyrics::read_inner(&tag).or_else(|| id3_reading::read_lyrics(&tag))
}

fn find(source: &dyn Source) -> Option<Found> {
    let head = source.read(0, FILE_HEADER)?;
    let (version, big_endian) = match (head.get(..4)?, head.get(8..12)?) {
        (b"RIFF" | b"RF64" | b"BW64", b"WAVE") => ("WAV", false),
        (b"FORM", b"AIFF" | b"AIFC") => ("AIFF", true),
        _ => return None,
    };
    let mut found = Found {
        version,
        id3: None,
        texts: Vec::new(),
    };
    for chunk in chunks(source, FILE_HEADER, big_endian) {
        match &chunk.id {
            b"ID3 " | b"id3 " if found.id3.is_none() => {
                let head = source.read(chunk.start, chunk.size.min(3));
                if head.is_some_and(|h| id3_codec::looks_like_tag(&h)) {
                    found.id3 = Some((chunk.start, chunk.size));
                }
            }
            b"LIST" if !big_endian => info(source, &chunk, &mut found.texts),
            b"NAME" if big_endian => add(&mut found.texts, "TITLE", source, &chunk),
            b"AUTH" if big_endian => add(&mut found.texts, "ARTIST", source, &chunk),
            _ => {}
        }
    }
    Some(found)
}

/// The chunks from `first` on, up to what is no chunk or the end of the file.
fn chunks(source: &dyn Source, first: i64, big_endian: bool) -> Vec<Chunk> {
    let mut out = Vec::new();
    let mut sound: Option<i64> = None;
    let mut at = first;
    while out.len() < MAX_CHUNKS {
        let Some((id, stated)) = header(source, at, big_endian) else {
            break;
        };
        let start = at + CHUNK_HEADER;
        let size = match (&id, sound) {
            (b"data", Some(sound)) if stated == SIZE_ELSEWHERE => sound,
            _ => stated,
        }
        .min(source.length() - start);
        if id == *b"ds64" {
            // The size of the whole file, then the sound's.
            sound = (source.read(start + 8, 8))
                .and_then(|b| <[u8; 8]>::try_from(b).ok())
                .and_then(|b| i64::try_from(u64::from_le_bytes(b)).ok());
        }
        out.push(Chunk { id, start, size });
        at = following(source, start + size, size % 2 != 0, big_endian);
    }
    out
}

/// The name and the size at `at`; `None` where no chunk begins.
fn header(source: &dyn Source, at: i64, big_endian: bool) -> Option<([u8; 4], i64)> {
    let head: [u8; 8] = source.read(at, CHUNK_HEADER)?.try_into().ok()?;
    let [a, b, c, d, size @ ..] = head;
    let id = [a, b, c, d];
    if !id.iter().all(|c| (0x20..=0x7E).contains(c)) {
        return None;
    }
    let size = if big_endian {
        u32::from_be_bytes(size)
    } else {
        u32::from_le_bytes(size)
    };
    Some((id, i64::from(size)))
}

/// Where the chunk after one that ends at `end` begins. Some writers forget the byte that pads an
/// odd one, so of the two places the one is taken where a chunk begins that fits in the file.
fn following(source: &dyn Source, end: i64, odd: bool, big_endian: bool) -> i64 {
    if !odd {
        return end;
    }
    let begins = |at: i64| header(source, at, big_endian);
    let (unpadded, padded) = (begins(end), begins(end + 1));
    let fits = |chunk: &Option<([u8; 4], i64)>, at: i64| {
        chunk.is_some_and(|(_, size)| size <= source.length() - at - CHUNK_HEADER)
    };
    if fits(&padded, end + 1) {
        end + 1
    } else if fits(&unpadded, end) || (unpadded.is_some() && padded.is_none()) {
        end
    } else {
        end + 1
    }
}

/// The texts of a LIST chunk, when it is an INFO list.
fn info(source: &dyn Source, list: &Chunk, texts: &mut Vec<(String, String)>) {
    if source.read(list.start, 4).as_deref() != Some(&b"INFO"[..]) {
        return;
    }
    let Some(body) = source.read(list.start, list.size.min(MAX_TEXTS)) else {
        return;
    };
    let body = Bytes(&body);
    for chunk in chunks(&body, 4, false) {
        if let Some((_, key)) = INFO_NAMES.iter().find(|(id, _)| **id == chunk.id) {
            add(texts, key, &body, &chunk);
        }
    }
}

/// Adds the text of `chunk` as `key`, unless it is blank or `key` is there already.
fn add(texts: &mut Vec<(String, String)>, key: &str, source: &dyn Source, chunk: &Chunk) {
    if texts.iter().any(|(k, _)| k == key) {
        return;
    }
    let Some(bytes) = source.read(chunk.start, chunk.size.min(MAX_TEXTS)) else {
        return;
    };
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let bytes = &bytes[..end];
    let text = TextRepair::decode_utf8_strict(bytes)
        .unwrap_or_else(|| TextRepair::decode_windows_1252(bytes));
    let text = kt::trim(&text);
    if !text.is_empty() {
        texts.push((key.to_string(), text.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::tag_io::ByteArraySource;

    const JPEG: [u8; 40] = {
        let mut bytes = [3; 40];
        bytes[0] = 0xFF;
        bytes[1] = 0xD8;
        bytes[2] = 0xFF;
        bytes[3] = 0xE0;
        bytes
    };

    fn chunk(id: &[u8; 4], body: &[u8], big_endian: bool) -> Vec<u8> {
        let size = body.len() as u32;
        let mut out = id.to_vec();
        out.extend(if big_endian {
            size.to_be_bytes()
        } else {
            size.to_le_bytes()
        });
        out.extend_from_slice(body);
        if !body.len().is_multiple_of(2) {
            out.push(0);
        }
        out
    }

    fn file(magic: &[u8; 4], kind: &[u8; 4], chunks: &[Vec<u8>]) -> Vec<u8> {
        let body = chunks.concat();
        let mut out = magic.to_vec();
        let size = body.len() as u32 + 4;
        out.extend(if magic == b"FORM" {
            size.to_be_bytes()
        } else {
            size.to_le_bytes()
        });
        out.extend_from_slice(kind);
        out.extend(body);
        out
    }

    fn wave(chunks: &[Vec<u8>]) -> Vec<u8> {
        let fmt = chunk(b"fmt ", &[1; 16], false);
        file(b"RIFF", b"WAVE", &[&[fmt][..], chunks].concat())
    }

    fn list(texts: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut body = b"INFO".to_vec();
        for (id, text) in texts {
            body.extend(chunk(id, text, false));
        }
        chunk(b"LIST", &body, false)
    }

    fn frame(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = id.to_vec();
        out.extend((body.len() as u32).to_be_bytes());
        out.extend([0, 0]);
        out.extend_from_slice(body);
        out
    }

    fn text(id: &[u8; 4], value: &str) -> Vec<u8> {
        frame(id, &[&[0u8][..], value.as_bytes()].concat())
    }

    /// An ID3v2.3 tag.
    fn id3(frames: &[Vec<u8>]) -> Vec<u8> {
        let body = frames.concat();
        let mut out = b"ID3\x03\0\0\0\0\0\0".to_vec();
        id3_codec::write_syncsafe(body.len() as i32, &mut out, 6);
        out.extend(body);
        out
    }

    fn full_tag() -> Vec<u8> {
        id3(&[
            text(b"TIT2", "Song"),
            text(b"TPE1", "Artist"),
            text(b"TALB", "Album"),
            text(b"TPE2", "Band"),
            text(b"TCON", "Rock"),
            text(b"TYER", "1999"),
            text(b"TORY", "1971"),
            text(b"TRCK", "4/9"),
            text(b"TPOS", "2"),
            frame(b"USLT", b"\0engx\0One line"),
            frame(b"APIC", &[&b"\0image/jpeg\0\x03\0"[..], &JPEG].concat()),
        ])
    }

    fn tags(file: &[u8]) -> TagSnapshot {
        let shown = crate::read_tags_to_show(&ByteArraySource::new(file));
        shown.unwrap().expect("a snapshot")
    }

    fn cover(file: &[u8]) -> Option<CoverPicture> {
        crate::read_cover(&ByteArraySource::new(file), crate::MAX_COVER_BYTES).unwrap()
    }

    fn assert_full(file: &[u8], version: &str) {
        let t = tags(file);
        assert_eq!((t.format, t.version.as_str()), (TagFormat::Riff, version));
        assert_eq!(t.refusal, Some(TagRefusal::UnsupportedFormat));
        assert_eq!(t.title.as_deref(), Some("Song"));
        assert_eq!(t.artist.as_deref(), Some("Artist"));
        assert_eq!(t.album.as_deref(), Some("Album"));
        assert_eq!(t.album_artist.as_deref(), Some("Band"));
        assert_eq!(t.genre.as_deref(), Some("Rock"));
        assert_eq!(t.year.as_deref(), Some("1999"));
        assert_eq!((t.track_number, t.track_total), (Some(4), Some(9)));
        assert_eq!(t.disc_number, Some(2));
        assert_eq!(t.lyrics.as_deref(), Some("One line"));
        assert_eq!(cover(file).unwrap().bytes, JPEG);
        let source = ByteArraySource::new(file);
        let facts = crate::read_facts(&source).unwrap();
        assert_eq!(facts.original_year, Some(1971));
        assert_eq!(facts.album.as_deref(), Some("Album"));
        let lyrics = crate::read_lyrics(&source).unwrap().unwrap();
        assert_eq!(lyrics.text(), "One line");
        // The codecs still do not take the file: nothing can be saved into it.
        assert!(crate::read_tags(&source).unwrap().is_none());
    }

    #[test]
    fn an_id3_tag_behind_the_sound_is_read_in_full() {
        for id in [b"id3 ", b"ID3 "] {
            // An odd length of sound, padded.
            let sound = chunk(b"data", &[0; 1001], false);
            assert_full(&wave(&[sound, chunk(id, &full_tag(), false)]), "WAV");
        }
        for kind in [b"AIFF", b"AIFC"] {
            let sound = chunk(b"SSND", &[0; 1001], true);
            let tag = chunk(b"ID3 ", &full_tag(), true);
            assert_full(&file(b"FORM", kind, &[sound, tag]), "AIFF");
        }
    }

    #[test]
    fn an_rf64_file_has_the_length_of_its_sound_elsewhere() {
        for magic in [b"RF64", b"BW64"] {
            let sizes = [5000u64, 1000, 250].map(u64::to_le_bytes).concat();
            let mut sound = chunk(b"data", &[0; 1000], false);
            sound[4..8].fill(0xFF);
            let tag = chunk(b"id3 ", &full_tag(), false);
            let ds64 = chunk(b"ds64", &sizes, false);
            assert_full(&file(magic, b"WAVE", &[ds64, sound, tag]), "WAV");
        }
    }

    #[test]
    fn an_info_list_alone_names_the_song() {
        let file = wave(&[
            list(&[
                (b"INAM", b"Caf\xE9 \x93one\x94\0"),
                (b"IART", "Кино".as_bytes()),
                (b"IPRD", b"Album\0\0"),
                (b"IGNR", b"Rock"),
                (b"ICRD", b"1999-05-01"),
                (b"IPRT", b"3/12"),
                (b"ISFT", b"Some program"),
            ]),
            chunk(b"data", &[0; 100], false),
        ]);
        let t = tags(&file);
        assert_eq!(t.title.as_deref(), Some("Café \u{201C}one\u{201D}"));
        assert_eq!(t.artist.as_deref(), Some("Кино"));
        assert_eq!(t.album.as_deref(), Some("Album"));
        assert_eq!(t.genre.as_deref(), Some("Rock"));
        assert_eq!(t.year.as_deref(), Some("1999-05-01"));
        assert_eq!((t.track_number, t.track_total), (Some(3), Some(12)));
        assert!(!t.editable());
        assert_eq!(cover(&file), None);
        let facts = crate::read_facts(&ByteArraySource::new(&file)).unwrap();
        assert_eq!((facts.year, facts.genres.len()), (Some(1999), 1));
    }

    #[test]
    fn aiff_texts_name_the_song() {
        let file = file(
            b"FORM",
            b"AIFF",
            &[
                chunk(b"NAME", b"Title", true),
                chunk(b"AUTH", b"Bj\xF6rk", true),
                chunk(b"SSND", &[0; 64], true),
            ],
        );
        let t = tags(&file);
        assert_eq!(t.title.as_deref(), Some("Title"));
        assert_eq!(t.artist.as_deref(), Some("Björk"));
    }

    #[test]
    fn what_the_id3_tag_lacks_comes_from_the_texts() {
        let tag = id3(&[text(b"TIT2", "Tag"), text(b"TPE1", "  ")]);
        let file = wave(&[
            list(&[(b"INAM", b"List"), (b"IART", b"Artist"), (b"IPRD", b"Al")]),
            chunk(b"id3 ", &tag, false),
        ]);
        let t = tags(&file);
        assert_eq!(t.title.as_deref(), Some("Tag"));
        assert_eq!(t.artist.as_deref(), Some("Artist"));
        assert_eq!(t.album.as_deref(), Some("Al"));
        let facts = crate::read_facts(&ByteArraySource::new(&file)).unwrap();
        assert_eq!(facts.album.as_deref(), Some("Al"));
    }

    #[test]
    fn a_forgotten_pad_byte_hides_no_chunk() {
        let mut sound = chunk(b"data", &[0; 1001], false);
        sound.pop();
        assert_full(
            &wave(&[sound.clone(), chunk(b"id3 ", &full_tag(), false)]),
            "WAV",
        );
        // A list 48 bytes long: read one byte late, its name and size look like a name too.
        let mut body = b"INFO".to_vec();
        for (id, text) in [(b"INAM", &b"Title"[..]), (b"IART", &b"Artist one"[..])] {
            let mut one = chunk(id, text, false);
            one.truncate(8 + text.len());
            body.extend(one);
        }
        body.extend(chunk(b"ISFT", &[b'x'; 48 - 4 - 13 - 18 - 8], false));
        body.truncate(48);
        let t = tags(&wave(&[sound, chunk(b"LIST", &body, false)]));
        assert_eq!(t.title.as_deref(), Some("Title"));
        assert_eq!(t.artist.as_deref(), Some("Artist one"));
    }

    #[test]
    fn a_tag_cut_short_or_longer_than_the_file_is_read_as_far_as_it_goes() {
        let whole = wave(&[
            chunk(b"data", &[0; 9], false),
            chunk(b"id3 ", &full_tag(), false),
        ]);
        // In the middle of the picture.
        let cut = &whole[..whole.len() - 20];
        let t = tags(cut);
        assert_eq!(t.title.as_deref(), Some("Song"));
        assert_eq!(t.album.as_deref(), Some("Album"));
        assert_eq!(cover(cut), None);
        // The chunk says it is longer than the file; the tag in it is whole.
        let mut longer = whole.clone();
        let size = longer.windows(4).position(|w| w == b"id3 ").unwrap() + 4;
        longer[size..size + 4].fill(0xFF);
        assert_full(&longer, "WAV");
        // Wherever the file ends, and whatever a size says, there is an answer.
        for end in 0..whole.len() {
            let source = ByteArraySource::new(&whole[..end]);
            let _ = read_snapshot(&source).unwrap();
            let _ = crate::read_facts(&source);
            let _ = crate::read_cover(&source, 1 << 20).unwrap();
            let _ = crate::read_lyrics(&source).unwrap();
        }
        for at in 0..whole.len() - 4 {
            for value in [0, 1, i32::MAX as u32, u32::MAX] {
                let mut damaged = whole.clone();
                damaged[at..at + 4].copy_from_slice(&value.to_le_bytes());
                let _ = read_snapshot(&ByteArraySource::new(&damaged)).unwrap();
            }
        }
    }

    #[test]
    fn a_file_without_tags_has_none() {
        let bare = wave(&[chunk(b"data", &[0; 100], false)]);
        let empty = TagSnapshot::refused(TagFormat::Riff, "WAV", TagRefusal::UnsupportedFormat);
        assert_eq!(tags(&bare), empty);
        assert_eq!(cover(&bare), None);
        let source = ByteArraySource::new(&bare);
        assert_eq!(crate::read_lyrics(&source).unwrap(), None);
        assert!(crate::read_facts(&source).unwrap().is_empty());
        // A chunk of that name with something else in it, and an empty one.
        for body in [&b"no tag"[..], b""] {
            let file = wave(&[chunk(b"id3 ", body, false)]);
            assert_eq!(tags(&file), empty);
        }
        for other in [&b""[..], b"RIFF", b"RIFF\0\0\0\0AVI LIST", b"OggS"] {
            let other = ByteArraySource::new(other);
            assert!(read_snapshot(&other).unwrap().is_none());
        }
    }

    struct Counted<'a>(&'a [u8], Cell<usize>);

    impl RandomAccessSource for Counted<'_> {
        fn len(&self) -> u64 {
            self.0.len() as u64
        }

        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
            self.1.set(self.1.get() + buf.len());
            ByteArraySource::new(self.0).read_at(offset, buf)
        }
    }

    #[test]
    fn the_sound_is_not_read_and_endless_chunks_come_to_an_end() {
        let sound = chunk(b"data", &vec![0; 2_000_000], false);
        let endless = wave(&vec![chunk(b"junk", b"", false); 100_000]);
        for file in [wave(&[sound, chunk(b"id3 ", &full_tag(), false)]), endless] {
            let counted = Counted(&file, Cell::new(0));
            assert!(read_snapshot(&counted).unwrap().is_some());
            assert!(counted.1.get() < 8 * 1024, "{} bytes", counted.1.get());
        }
    }
}
