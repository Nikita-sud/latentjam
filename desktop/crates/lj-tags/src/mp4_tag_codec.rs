// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Mp4TagCodec.kt (recognizes, parse, the item readers, read, readLyrics, readCover,
// identityComments; plan, the setters, chunk offsets, audioDigest and inventory are
// write/verification path)

use crate::genre_tags;
use crate::kt;
use crate::mp4_boxes::{self, ByteSink, Mp4Atom, Mp4Box};
use crate::pictures::ImageProbe;
use crate::tag_facts;
use crate::tag_io::Source;
use crate::tag_model::{CoverInfo, CoverPicture, OriginalDate, TagFormat, TagRefusal, TagSnapshot};

const MAX_MOOV: i64 = 64 << 20;
const TEXT: i32 = 1;
const JPEG: i32 = 13;
const PNG: i32 = 14;
const BMP: i32 = 27;
const ARTISTS: &str = "ARTISTS";
const ITUNES_MEAN: &str = "com.apple.iTunes";
const DRM_ENTRIES: [&[u8; 4]; 6] = [b"drms", b"drmi", b"enca", b"encv", b"encs", b"enct"];
/// Boxes that hold absolute file offsets the codec cannot see or move.
const OFFSET_BOXES: [&[u8; 4]; 3] = [b"saio", b"iloc", b"cmov"];
const MAX_SAMPLE_ENTRIES: i64 = 64;

const NAM: &[u8; 4] = b"\xA9nam";
const ART: &[u8; 4] = b"\xA9ART";
const ALB: &[u8; 4] = b"\xA9alb";
const DAY: &[u8; 4] = b"\xA9day";
const GEN: &[u8; 4] = b"\xA9gen";
const LYR: &[u8; 4] = b"\xA9lyr";
const FREEFORM: &[u8; 4] = b"----";

/// Picard's freeform original-release items: true for the year-only one.
fn original_name(upper: &str) -> Option<bool> {
    match upper {
        "ORIGINALYEAR" => Some(true),
        "ORIGINALDATE" => Some(false),
        _ => None,
    }
}

#[allow(dead_code)] // the atoms and moov bytes serve the write path
struct Layout {
    atoms: Vec<Mp4Atom>,
    moov_atom: Mp4Atom,
    moov_bytes: Vec<u8>,
    moov: Mp4Box,
}

/// A sink that keeps nothing: it only says whether what was written is exactly `expected`.
struct SameBytes<'a> {
    expected: &'a [u8],
    position: usize,
    same: bool,
}

impl ByteSink for SameBytes<'_> {
    fn write(&mut self, bytes: &[u8]) {
        if !self.same {
            return;
        }
        let end = self.position + bytes.len();
        if self.expected.get(self.position..end) != Some(bytes) {
            self.same = false;
            return;
        }
        self.position = end;
    }
}

pub fn recognizes(head: &[u8]) -> bool {
    head.len() >= 8 && head.get(4..8) == Some(b"ftyp")
}

/// The file's `moov` as a tree. For anything but `for_reading` it must reproduce its own bytes.
fn parse(source: &dyn Source, for_reading: bool) -> Result<Layout, TagRefusal> {
    let atoms = mp4_boxes::top_level(source).ok_or(TagRefusal::Mp4MalformedAtoms)?;
    if atoms
        .iter()
        .any(|a| &a.kind == b"moof" || &a.kind == b"mfra" || &a.kind == b"sidx")
    {
        return Err(TagRefusal::Mp4Fragmented);
    }
    // A top-level ISO meta may carry an iloc that addresses items anywhere in the file.
    if atoms.iter().any(|a| &a.kind == b"meta") {
        return Err(TagRefusal::Mp4UnknownOffsetBox);
    }
    let moovs: Vec<&Mp4Atom> = atoms.iter().filter(|a| &a.kind == b"moov").collect();
    if moovs.len() != 1 {
        return Err(TagRefusal::Mp4MalformedAtoms);
    }
    let atom = moovs[0].clone();
    if atom.size > MAX_MOOV {
        return Err(TagRefusal::Mp4TagsTooLarge);
    }
    let bytes = source
        .read(atom.offset, atom.size)
        .ok_or(TagRefusal::Truncated)?;
    let tree = mp4_boxes::parse(&bytes, for_reading).ok_or(TagRefusal::Mp4MalformedAtoms)?;
    if !for_reading {
        let mut same = SameBytes {
            expected: &bytes,
            position: 0,
            same: true,
        };
        let written = tree.write(&mut same);
        if !(written && same.same && same.position == bytes.len()) {
            return Err(TagRefusal::Mp4MalformedAtoms);
        }
    }
    let boxes = mp4_boxes::walk(&tree);
    for stsd in boxes.iter().filter(|b| &b.kind == b"stsd") {
        // Entries that do not add up could hide the one that marks the file protected.
        let types = sample_entry_types(stsd).ok_or(TagRefusal::Mp4MalformedAtoms)?;
        if types.iter().any(|t| DRM_ENTRIES.contains(&t)) {
            return Err(TagRefusal::Mp4DrmProtected);
        }
    }
    if boxes.iter().any(|b| OFFSET_BOXES.contains(&&b.kind)) {
        return Err(TagRefusal::Mp4UnknownOffsetBox);
    }
    Ok(Layout {
        atoms,
        moov_atom: atom,
        moov_bytes: bytes,
        moov: tree,
    })
}

/// The sample entry types, or `None` unless exactly the declared entries tile the box.
fn sample_entry_types(stsd: &Mp4Box) -> Option<Vec<[u8; 4]>> {
    let p = &stsd.payload;
    if p.len() < 8 {
        return None;
    }
    let count = mp4_boxes::be32(p, 4)?;
    if count > MAX_SAMPLE_ENTRIES {
        return None;
    }
    let mut types = Vec::new();
    let mut offset = 8usize;
    for _ in 0..count {
        if offset + 8 > p.len() {
            return None;
        }
        let size = mp4_boxes::be32(p, offset)?;
        if size < 8 || size > (p.len() - offset) as i64 {
            return None;
        }
        types.push(mp4_boxes::type_of(p, offset + 4)?);
        offset += size as usize;
    }
    (offset == p.len()).then_some(types)
}

/// The iTunes-style `meta` (handler `mdir`), preferring one that holds an `ilst`.
fn tags_meta(moov: &Mp4Box) -> Option<&Mp4Box> {
    let candidates: Vec<&Mp4Box> = [
        moov.child(b"udta").and_then(|u| u.child(b"meta")),
        moov.child(b"meta"),
    ]
    .into_iter()
    .flatten()
    .filter(|meta| {
        meta.child(b"hdlr")
            .is_some_and(|h| h.payload.len() >= 12 && h.payload.get(8..12) == Some(b"mdir"))
    })
    .collect();
    candidates
        .iter()
        .find(|m| m.child(b"ilst").is_some())
        .or(candidates.first())
        .copied()
}

/// The `ilst` items, none when the file has no tags `meta` or no `ilst`.
fn items(moov: &Mp4Box) -> &[Mp4Box] {
    tags_meta(moov)
        .and_then(|m| m.child(b"ilst"))
        .map_or(&[], Mp4Box::children)
}

fn data_boxes(item: &Mp4Box) -> impl Iterator<Item = &Mp4Box> {
    item.children().iter().filter(|c| &c.kind == b"data")
}

/// True when a `data` box carries image bytes: a payload shorter than its 8-byte header holds none.
fn holds_image(data: &Mp4Box) -> bool {
    data.payload.len() >= 8
}

/// Every readable image of every `covr` item, in file order.
fn cover_images(items: &[Mp4Box]) -> Vec<&Mp4Box> {
    items
        .iter()
        .filter(|i| &i.kind == b"covr")
        .flat_map(data_boxes)
        .filter(|d| holds_image(d))
        .collect()
}

fn value(data: &Mp4Box) -> Option<&[u8]> {
    data.payload.get(8..).filter(|_| data.payload.len() >= 8)
}

fn code(data: &Mp4Box) -> i32 {
    if data.payload.len() >= 4 {
        mp4_boxes::be24(&data.payload, 1).unwrap_or(-1)
    } else {
        -1
    }
}

fn text(items: &[Mp4Box], kind: &[u8; 4]) -> Option<String> {
    let item = items.iter().find(|i| &i.kind == kind)?;
    let data = data_boxes(item).find(|d| code(d) == TEXT)?;
    let s = kt::decode_utf8(value(data)?);
    (!s.is_empty()).then_some(s)
}

fn pair(items: &[Mp4Box], kind: &[u8; 4]) -> (Option<i32>, Option<i32>) {
    let bytes = items
        .iter()
        .find(|i| &i.kind == kind)
        .and_then(|i| data_boxes(i).next())
        .and_then(value);
    let Some(bytes) = bytes.filter(|b| b.len() >= 6) else {
        return (None, None);
    };
    (
        mp4_boxes::be16(bytes, 2).filter(|&n| n > 0),
        mp4_boxes::be16(bytes, 4).filter(|&n| n > 0),
    )
}

fn atom_text(item: &Mp4Box, kind: &[u8; 4]) -> Option<String> {
    let payload = &item.child(kind)?.payload;
    (payload.len() >= 4).then(|| kt::decode_utf8(payload.get(4..).unwrap_or(&[])))
}

fn freeform_name(item: &Mp4Box) -> Option<String> {
    atom_text(item, b"name")
}

/// Read-only evidence; never changes the writable fields or the verification snapshot.
pub fn identity_comments(source: &dyn Source) -> Option<Vec<(String, String)>> {
    let layout = parse(source, true).ok()?;
    let mut out = Vec::new();
    for item in items(&layout.moov) {
        let mean = atom_text(item, b"mean");
        if &item.kind != FREEFORM || mean.as_deref() != Some(ITUNES_MEAN) {
            continue;
        }
        let Some(name) = freeform_name(item) else {
            continue;
        };
        for data in data_boxes(item).filter(|d| code(d) == TEXT) {
            if let Some(v) = value(data) {
                out.push((name.clone(), kt::decode_utf8(v)));
            }
        }
    }
    Some(out)
}

fn is_artists(item: &Mp4Box) -> bool {
    &item.kind == FREEFORM
        && freeform_name(item).is_some_and(|n| kt::equals_ignore_case(&n, ARTISTS))
}

/// Every name the ARTISTS freeform items credit, in order.
fn credited_artists(items: &[Mp4Box]) -> Vec<String> {
    items
        .iter()
        .filter(|i| is_artists(i))
        .flat_map(data_boxes)
        .filter_map(|d| value(d).map(kt::decode_utf8))
        .flat_map(|v| tag_facts::split_artists(&v))
        .collect()
}

/// For `----:com.apple.iTunes:ORIGINALYEAR` (true) or `ORIGINALDATE` (false), whether it is year-only.
fn original_kind(item: &Mp4Box) -> Option<bool> {
    if &item.kind != FREEFORM {
        return None;
    }
    if atom_text(item, b"mean").as_deref() != Some(ITUNES_MEAN) {
        return None;
    }
    original_name(&kt::uppercase(&freeform_name(item)?))
}

/// Every text value of every original-release item, in order.
fn original_dates(items: &[Mp4Box]) -> Vec<OriginalDate> {
    items
        .iter()
        .flat_map(|item| {
            let year_only = original_kind(item);
            data_boxes(item)
                .filter(move |d| year_only.is_some() && code(d) == TEXT)
                .filter_map(value)
                .map(move |v| OriginalDate {
                    value: kt::decode_utf8(v),
                    year_only: year_only.unwrap_or(false),
                })
        })
        .collect()
}

fn cover_picture(data: &Mp4Box) -> Option<CoverPicture> {
    let bytes = value(data)?;
    let mime = match code(data) {
        JPEG => ImageProbe::JPEG.to_string(),
        PNG => ImageProbe::PNG.to_string(),
        BMP => "image/bmp".to_string(),
        _ => ImageProbe::probe(bytes)
            .map_or_else(|| "application/octet-stream".to_string(), |i| i.mime),
    };
    Some(CoverPicture {
        bytes: bytes.to_vec(),
        mime,
    })
}

fn cover_info(data: &Mp4Box) -> Option<CoverInfo> {
    let bytes = value(data)?;
    let mime = match code(data) {
        JPEG => ImageProbe::JPEG.to_string(),
        PNG => ImageProbe::PNG.to_string(),
        BMP => "image/bmp".to_string(),
        _ => ImageProbe::probe(bytes)
            .map_or_else(|| "application/octet-stream".to_string(), |i| i.mime),
    };
    Some(CoverInfo::of(bytes, &mime))
}

pub fn read(source: &dyn Source) -> TagSnapshot {
    let layout = match parse(source, false) {
        Err(reason) => return TagSnapshot::refused(TagFormat::Mp4, "MP4", reason),
        Ok(layout) => layout,
    };
    let items = items(&layout.moov);
    // Every image of every covr item, in order: the first is the cover, the rest are kept.
    let covers: Vec<CoverInfo> = cover_images(items)
        .into_iter()
        .filter_map(cover_info)
        .collect();
    let (track_number, track_total) = pair(items, b"trkn");
    let (disc_number, disc_total) = pair(items, b"disk");
    let mut pictures: Vec<i64> = covers.iter().map(|c| c.crc32).collect();
    pictures.sort_unstable();
    TagSnapshot {
        title: text(items, NAM),
        artist: text(items, ART),
        album: text(items, ALB),
        album_artist: text(items, b"aART"),
        genre: text(items, GEN).or_else(|| numeric_genre(items)),
        year: text(items, DAY),
        track_number,
        track_total,
        disc_number,
        disc_total,
        lyrics: text(items, LYR)
            .map(|l| kt::trim(&l).to_string())
            .filter(|l| !l.is_empty()),
        cover: covers.first().cloned(),
        other_pictures: (covers.len() as i32 - 1).max(0),
        next_cover: covers.get(1).cloned(),
        pictures,
        artists: credited_artists(items),
        original_dates: original_dates(items),
        ..TagSnapshot::new(TagFormat::Mp4, "MP4")
    }
}

/// The lyrics alone, for a reader that changes nothing; `None` when the file has none or cannot be read.
pub fn read_lyrics(source: &dyn Source) -> Option<String> {
    let layout = parse(source, true).ok()?;
    text(items(&layout.moov), LYR)
        .map(|l| kt::trim(&l).to_string())
        .filter(|l| !l.is_empty())
}

/// Parsed as `read` parses, so both name the same picture.
pub fn read_cover(source: &dyn Source) -> Option<CoverPicture> {
    let layout = parse(source, false).ok()?;
    cover_images(items(&layout.moov))
        .first()
        .and_then(|d| cover_picture(d))
}

/// iTunes' old `gnre`: an ID3v1 genre index plus one.
fn numeric_genre(items: &[Mp4Box]) -> Option<String> {
    let bytes = items
        .iter()
        .find(|i| &i.kind == b"gnre")
        .and_then(|i| data_boxes(i).next())
        .and_then(value)?;
    if bytes.len() < 2 {
        return None;
    }
    let index = mp4_boxes::be16(bytes, 0)? - 1;
    genre_tags::split(Some(&format!("({index})")))
        .into_iter()
        .next()
}
