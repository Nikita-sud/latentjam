// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Mp4TagCodec.kt
//
// Kotlin's `Mp4Box.write` throws (`require`) for a box past 32 bits, which `planSafely` turns into
// `PLAN_INCONSISTENT`; here `serialize` answers `None` and the plan is that refusal. Kotlin finds
// boxes by identity (`indexOf`, `===`); here the tree is addressed by child indices.

//! M4A: tags in `moov/udta/meta/ilst`, audio in `mdat`, chunk offsets (absolute file positions) in
//! `stco`/`co64`. Edits stay inside `moov` whenever free space allows; otherwise `moov` changes
//! size and exactly the chunk offsets that point past it move with the audio.

use crate::checksums::Crc32;
use crate::genre_tags;
use crate::id3_text::decode_latin1;
use crate::kt;
use crate::mp4_boxes::{self, ByteSink, Mp4Atom, Mp4Box};
use crate::pictures::ImageProbe;
use crate::tag_facts;
use crate::tag_io::Source;
use crate::tag_model::{
    CoverEdit, CoverInfo, CoverPicture, CreditedArtists, OriginalDate, OriginalDates, TagEdits,
    TagFormat, TagNumbers, TagRefusal, TagSnapshot,
};
use crate::tag_values::JoinedValues;
use crate::tag_verification::ORIGINAL_ENTRY;
use crate::write_plan::{self, OutputSegment, WritePlan, COPY_CHUNK, SPARE_BYTES};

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
const AART: &[u8; 4] = b"aART";
const GNRE: &[u8; 4] = b"gnre";
const TRKN: &[u8; 4] = b"trkn";
const DISK: &[u8; 4] = b"disk";
const COVR: &[u8; 4] = b"covr";
const DATA: &[u8; 4] = b"data";

const MANAGED: [&[u8; 4]; 11] = [NAM, ART, ALB, AART, GEN, GNRE, DAY, TRKN, DISK, LYR, COVR];
const FREE: [&[u8; 4]; 2] = [b"free", b"skip"];

/// Top-level atoms known to hold no offset into the rest of the file. Moving the audio (case C)
/// is refused when any other atom is present: it might address the bytes that move.
const MOVABLE_TOP_LEVEL: [&[u8; 4]; 8] = [
    b"ftyp", b"moov", b"mdat", b"free", b"skip", b"wide", b"uuid", b"pdin",
];

/// `hdlr` payload iTunes writes for a metadata `meta` box.
fn mdir_handler() -> Vec<u8> {
    let mut out = vec![0u8; 8];
    out.extend_from_slice(b"mdirappl");
    out.extend_from_slice(&[0u8; 9]);
    out
}

fn is_free(kind: &[u8; 4]) -> bool {
    FREE.contains(&kind)
}

/// A box type as Kotlin spells it: one char per byte.
fn type_name(kind: &[u8; 4]) -> String {
    decode_latin1(kind)
}

/// Picard's freeform original-release items: true for the year-only one.
fn original_name(upper: &str) -> Option<bool> {
    match upper {
        "ORIGINALYEAR" => Some(true),
        "ORIGINALDATE" => Some(false),
        _ => None,
    }
}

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

/// The file's `moov` as a tree. For anything but `for_reading` it must reproduce its own bytes, and
/// the file must be one whose sound can be found again after an edit.
fn parse(source: &dyn Source, for_reading: bool) -> Result<Layout, TagRefusal> {
    let atoms = mp4_boxes::top_level(source).ok_or(TagRefusal::Mp4MalformedAtoms)?;
    let holds = |kind: &[u8; 4]| !for_reading && atoms.iter().any(|a| &a.kind == kind);
    if holds(b"moof") || holds(b"mfra") || holds(b"sidx") {
        return Err(TagRefusal::Mp4Fragmented);
    }
    // A top-level ISO meta may carry an iloc that addresses items anywhere in the file.
    if holds(b"meta") {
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
        refuse_unmovable(&tree)?;
    }
    Ok(Layout {
        atoms,
        moov_atom: atom,
        moov_bytes: bytes,
        moov: tree,
    })
}

/// Refuses a protected file, and one with a table of offsets no edit knows how to move.
fn refuse_unmovable(tree: &Mp4Box) -> Result<(), TagRefusal> {
    let boxes = mp4_boxes::walk(tree);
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
    Ok(())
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

/// Every text value of every item of `kind`, in order. A list is stored as one item with a `data`
/// box for each value, or by some tools as an item for each.
fn texts(items: &[Mp4Box], kind: &[u8; 4]) -> Vec<String> {
    items
        .iter()
        .filter(|i| &i.kind == kind)
        .flat_map(data_boxes)
        .filter(|d| code(d) == TEXT)
        .filter_map(value)
        .map(kt::decode_utf8)
        .filter(|s| !s.is_empty())
        .collect()
}

/// [`texts`] as the editor shows several values: joined with "; ", as in the other formats.
fn joined(items: &[Mp4Box], kind: &[u8; 4]) -> Option<String> {
    let values = texts(items, kind);
    (!values.is_empty()).then(|| values.join("; "))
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

/// The tags as the editor shows and keeps them: a list of values whole.
pub fn read(source: &dyn Source) -> TagSnapshot {
    read_with(source, joined)
}

/// The tags as the library takes them: the first value of a list, and of a file the editor leaves
/// alone what can be read, still refused.
pub fn read_first_values(source: &dyn Source) -> TagSnapshot {
    let tags = read_with(source, text);
    if tags.editable() {
        return tags;
    }
    match parse(source, true) {
        Err(_) => tags,
        Ok(layout) => TagSnapshot {
            refusal: tags.refusal,
            ..snapshot(&layout, text)
        },
    }
}

fn read_with(source: &dyn Source, list: fn(&[Mp4Box], &[u8; 4]) -> Option<String>) -> TagSnapshot {
    match parse(source, false) {
        Err(reason) => TagSnapshot::refused(TagFormat::Mp4, "MP4", reason),
        Ok(layout) => snapshot(&layout, list),
    }
}

fn snapshot(layout: &Layout, list: fn(&[Mp4Box], &[u8; 4]) -> Option<String>) -> TagSnapshot {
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
        artist: list(items, ART),
        album: text(items, ALB),
        album_artist: list(items, AART),
        genre: list(items, GEN).or_else(|| numeric_genre(items)),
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
    cover_in(&parse(source, false).ok()?)
}

/// The cover of a file [`read`] refuses, for a reader that changes nothing.
pub fn read_refused_cover(source: &dyn Source) -> Option<CoverPicture> {
    cover_in(&parse(source, true).ok()?)
}

fn cover_in(layout: &Layout) -> Option<CoverPicture> {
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

/// Where the tags `meta` sits under `moov`, as child indices; the same box [`tags_meta`] finds.
fn tags_meta_path(moov: &Mp4Box) -> Option<Vec<usize>> {
    let target = tags_meta(moov)? as *const Mp4Box;
    let children = moov.children();
    if let Some(u) = children.iter().position(|c| &c.kind == b"udta") {
        if let Some(m) = children[u]
            .children()
            .iter()
            .position(|c| &c.kind == b"meta")
        {
            if std::ptr::eq(&children[u].children()[m], target) {
                return Some(vec![u, m]);
            }
        }
    }
    let m = children.iter().position(|c| &c.kind == b"meta")?;
    std::ptr::eq(&children[m], target).then(|| vec![m])
}

fn node_mut<'a>(root: &'a mut Mp4Box, path: &[usize]) -> Option<&'a mut Mp4Box> {
    let mut node = root;
    for &i in path {
        node = node.children.as_mut()?.get_mut(i)?;
    }
    Some(node)
}

/// The path of the tags `meta` and the index of its `ilst`: Kotlin's `findTags`.
fn find_tags(moov: &Mp4Box) -> Option<(Vec<usize>, usize)> {
    let path = tags_meta_path(moov)?;
    let meta = tags_meta(moov)?;
    let ilst = meta.children().iter().position(|c| &c.kind == b"ilst")?;
    Some((path, ilst))
}

/// `None` when `udta` already holds some other kind of `meta`, next to which no tags `meta` can go.
fn create_tags(moov: &mut Mp4Box) -> Option<(Vec<usize>, usize)> {
    let path = match tags_meta_path(moov) {
        Some(path) => path,
        None => {
            let children = moov.children.as_mut()?;
            let u = match children.iter().position(|c| &c.kind == b"udta") {
                Some(u) => u,
                None => {
                    children.push(Mp4Box::container(*b"udta", Vec::new(), Vec::new()));
                    children.len() - 1
                }
            };
            let udta = children[u].children.as_mut()?;
            if udta.iter().any(|c| &c.kind == b"meta") {
                return None;
            }
            udta.push(Mp4Box::container(
                *b"meta",
                vec![Mp4Box::leaf(*b"hdlr", mdir_handler())],
                vec![0u8; 4],
            ));
            vec![u, udta.len() - 1]
        }
    };
    let meta = node_mut(moov, &path)?.children.as_mut()?;
    meta.push(Mp4Box::container(*b"ilst", Vec::new(), Vec::new()));
    let ilst = meta.len() - 1;
    Some((path, ilst))
}

fn data_box(code: i32, value: &[u8]) -> Mp4Box {
    let mut payload = vec![
        0,
        (code >> 16) as u8,
        (code >> 8) as u8,
        code as u8,
        0,
        0,
        0,
        0,
    ];
    payload.extend_from_slice(value);
    Mp4Box::leaf(*DATA, payload)
}

pub fn plan(source: &dyn Source, edits: &TagEdits) -> WritePlan {
    plan_or_refusal(source, edits).unwrap_or_else(WritePlan::Refused)
}

fn plan_or_refusal(source: &dyn Source, edits: &TagEdits) -> Result<WritePlan, TagRefusal> {
    let normalized = edits.normalized();
    if normalized.is_empty() {
        return Ok(WritePlan::NoChange);
    }
    if let Some(refusal) = write_plan::edit_refusal(&normalized) {
        return Err(refusal);
    }
    let mut layout = parse(source, false)?;
    let existing = find_tags(&layout.moov);
    let (meta_path, ilst_at) = match &existing {
        Some(found) => found.clone(),
        None => create_tags(&mut layout.moov).ok_or(TagRefusal::Mp4MalformedAtoms)?,
    };
    let inconsistent = TagRefusal::PlanInconsistent;
    fn siblings<'a>(
        moov: &'a mut Mp4Box,
        path: &[usize],
    ) -> Result<&'a mut Vec<Mp4Box>, TagRefusal> {
        node_mut(moov, path)
            .and_then(|m| m.children.as_mut())
            .ok_or(TagRefusal::PlanInconsistent)
    }
    let (old_items, old_ilst_size) = {
        let list = siblings(&mut layout.moov, &meta_path)?;
        let ilst = list.get(ilst_at).ok_or(inconsistent)?;
        (ilst.children().to_vec(), ilst.size())
    };
    let new_items = apply_edits(&old_items, &normalized);
    if old_items.len() == new_items.len()
        && old_items
            .iter()
            .zip(&new_items)
            .all(|(a, b)| a.serialize() == b.serialize())
    {
        return Ok(WritePlan::NoChange);
    }
    let (inner_free, free_end, new_ilst_size) = {
        let list = siblings(&mut layout.moov, &meta_path)?;
        list[ilst_at].children = Some(new_items);
        let mut free_end = ilst_at + 1;
        while free_end < list.len() && &list[free_end].kind == b"free" {
            free_end += 1;
        }
        let inner_free: i64 = list[ilst_at + 1..free_end].iter().map(Mp4Box::size).sum();
        (inner_free, free_end, list[ilst_at].size())
    };
    let atom = layout.moov_atom.clone();
    let length = source.length();

    // A: the new ilst fits where the old one and its free space were.
    if existing.is_some() {
        let left = old_ilst_size + inner_free - new_ilst_size;
        if left == 0 || left >= 8 {
            let with = if left > 0 {
                vec![free_box(left)]
            } else {
                Vec::new()
            };
            replace_range(
                siblings(&mut layout.moov, &meta_path)?,
                ilst_at + 1,
                free_end,
                with,
            );
            let moov = layout.moov.serialize().ok_or(inconsistent)?;
            return Ok(write_plan::patch_or_no_change(
                atom.offset,
                &layout.moov_bytes,
                &moov,
                length,
                length,
            ));
        }
    }

    // The tags are laid out anew: fold the old free space in and leave spare room after ilst.
    replace_range(
        siblings(&mut layout.moov, &meta_path)?,
        ilst_at + 1,
        free_end,
        vec![free_box(i64::from(SPARE_BYTES))],
    );
    let with_spare = layout.moov.serialize().ok_or(inconsistent)?;
    replace_range(
        siblings(&mut layout.moov, &meta_path)?,
        ilst_at + 1,
        ilst_at + 2,
        Vec::new(),
    );
    let without_spare = layout.moov.serialize().ok_or(inconsistent)?;

    // B1 / B2: moov keeps its offset and grows into, or shrinks away from, the free space after it.
    let atoms = &layout.atoms;
    let index = atoms.iter().position(|a| a == &atom).ok_or(inconsistent)?;
    let mut top_free_end = index + 1;
    while top_free_end < atoms.len() && is_free(&atoms[top_free_end].kind) {
        top_free_end += 1;
    }
    // Free space too big to hold in memory (or to count in an Int) is left alone, and passed over.
    if atoms[top_free_end - 1].end() - atom.offset > MAX_MOOV {
        top_free_end = index + 1;
    }
    let available = atoms[top_free_end - 1].end() - atom.offset;
    // moov and the free space after it are overwritten: no chunk may live there.
    if let Some(refusal) = offsets_inside(&layout.moov, atom.offset, atom.offset + available) {
        return Err(refusal);
    }
    let region = source
        .read(atom.offset, available)
        .ok_or(TagRefusal::Truncated)?;
    for candidate in [&with_spare, &without_spare] {
        let left = available - candidate.len() as i64;
        if left == 0 || left >= 8 {
            let mut filled = candidate.clone();
            if left > 0 {
                filled.extend(free_box(left).serialize().ok_or(inconsistent)?);
            }
            return Ok(write_plan::patch_or_no_change(
                atom.offset,
                &region,
                &filled,
                length,
                length,
            ));
        }
    }
    let targets = OffsetTargets::new(atoms);
    if top_free_end == atoms.len() {
        // Extending the final moov could turn a dangling pointer beyond EOF into a pointer to
        // newly written metadata, even though its numeric value never moves.
        let offsets = chunk_offsets(&layout.moov).ok_or(TagRefusal::Mp4MalformedAtoms)?;
        if offsets.iter().flatten().any(|&o| !targets.can_move(o)) {
            return Err(TagRefusal::Mp4MalformedAtoms);
        }
        return Ok(write_plan::patch_or_no_change(
            atom.offset,
            &region,
            &with_spare,
            atom.offset + with_spare.len() as i64,
            length,
        ));
    }

    // C: moov changes size where it is; everything after it moves, and so must its chunk offsets.
    if atoms.iter().any(|a| !MOVABLE_TOP_LEVEL.contains(&&a.kind)) {
        return Err(TagRefusal::Mp4UnknownOffsetBox);
    }
    if has_unexpected_chunk_table(&layout.moov, "") {
        return Err(TagRefusal::Mp4UnknownOffsetBox);
    }
    if !every_sample_table_has_one_chunk_table(&layout.moov, "") {
        return Err(TagRefusal::Mp4UnknownOffsetBox);
    }
    let mut shifted = mp4_boxes::parse(&with_spare, false).ok_or(TagRefusal::Mp4MalformedAtoms)?;
    if let Some(refusal) = shift_offsets(
        &mut shifted,
        atom.offset,
        atom.end(),
        with_spare.len() as i64 - atom.size,
    ) {
        return Err(refusal);
    }
    // A malformed table can point beyond EOF or into padding. Shifting such a pointer invents a
    // new target: refuse before allocating/copying a replacement file instead.
    let original_offsets = chunk_offsets(&layout.moov).ok_or(TagRefusal::Mp4MalformedAtoms)?;
    if original_offsets
        .iter()
        .flatten()
        .any(|&o| o >= atom.end() && !targets.can_move(o))
    {
        return Err(TagRefusal::Mp4MalformedAtoms);
    }
    Ok(WritePlan::StreamingRewrite(vec![
        OutputSegment::Copy {
            source_offset: 0,
            length: atom.offset,
        },
        OutputSegment::Bytes(shifted.serialize().ok_or(inconsistent)?),
        OutputSegment::Copy {
            source_offset: atom.end(),
            length: length - atom.end(),
        },
    ]))
}

fn free_box(size: i64) -> Mp4Box {
    Mp4Box::leaf(*b"free", vec![0u8; (size - 8).max(0) as usize])
}

fn replace_range(list: &mut Vec<Mp4Box>, from: usize, to: usize, with: Vec<Mp4Box>) {
    list.splice(from..to, with);
}

/// Only track sample tables have a defined relocation contract. Unknown user data stays opaque.
fn has_unexpected_chunk_table(b: &Mp4Box, parent: &str) -> bool {
    if &b.kind == b"stco" || &b.kind == b"co64" {
        return parent != "moov/trak/mdia/minf/stbl";
    }
    let path = if parent.is_empty() {
        type_name(&b.kind)
    } else {
        format!("{parent}/{}", type_name(&b.kind))
    };
    b.children()
        .iter()
        .any(|c| has_unexpected_chunk_table(c, &path))
}

/// Moving the audio is only safe when every track's sample table says where its chunks are:
/// exactly one `stco` or `co64` in each `moov/trak/mdia/minf/stbl`. A table without one (or with
/// an unknown kind) would be moved with nothing to shift.
fn every_sample_table_has_one_chunk_table(b: &Mp4Box, parent: &str) -> bool {
    let path = if parent.is_empty() {
        type_name(&b.kind)
    } else {
        format!("{parent}/{}", type_name(&b.kind))
    };
    let Some(children) = b.children.as_deref() else {
        return true;
    };
    if path == "moov/trak/mdia/minf/stbl"
        && children
            .iter()
            .filter(|c| &c.kind == b"stco" || &c.kind == b"co64")
            .count()
            != 1
    {
        return false;
    }
    children
        .iter()
        .all(|c| every_sample_table_has_one_chunk_table(c, &path))
}

/// Whether a `stco`/`co64` table is wide, `None` for any other box.
fn table_width(b: &Mp4Box) -> Option<bool> {
    match &b.kind {
        b"stco" => Some(false),
        b"co64" => Some(true),
        _ => None,
    }
}

/// The entry count of a chunk offset table, `None` unless exactly its entries fill it.
fn table_count(p: &[u8], wide: bool) -> Option<i64> {
    if p.len() < 8 {
        return None;
    }
    let count = mp4_boxes::be32(p, 4)?;
    let width = if wide { 8 } else { 4 };
    (8 + count * width == p.len() as i64).then_some(count)
}

fn table_entry(p: &[u8], wide: bool, i: usize) -> i64 {
    let value = if wide {
        mp4_boxes::be64(p, 8 + i * 8)
    } else {
        mp4_boxes::be32(p, 8 + i * 4)
    };
    value.unwrap_or(0)
}

/// Every chunk offset of every `stco`/`co64` in `moov`; `None` when a table does not add up.
fn chunk_offsets(moov: &Mp4Box) -> Option<Vec<Vec<i64>>> {
    let mut tables = Vec::new();
    for b in mp4_boxes::walk(moov) {
        let Some(wide) = table_width(b) else {
            continue;
        };
        let count = table_count(&b.payload, wide)?;
        tables.push(
            (0..count as usize)
                .map(|i| table_entry(&b.payload, wide, i))
                .collect(),
        );
    }
    Some(tables)
}

/// A refusal when any chunk offset points into `[start, end)`, a region about to be overwritten.
fn offsets_inside(moov: &Mp4Box, start: i64, end: i64) -> Option<TagRefusal> {
    let Some(tables) = chunk_offsets(moov) else {
        return Some(TagRefusal::Mp4MalformedAtoms);
    };
    tables
        .iter()
        .flatten()
        .any(|o| (start..end).contains(o))
        .then_some(TagRefusal::Mp4OffsetInsideRewrite)
}

/// Moves every chunk offset at or past `end` by `delta`; `None` when all of them could be moved.
/// Boxes are visited root first, depth first, as Kotlin's `walk`.
fn shift_offsets(b: &mut Mp4Box, start: i64, end: i64, delta: i64) -> Option<TagRefusal> {
    if let Some(wide) = table_width(b) {
        let Some(count) = table_count(&b.payload, wide) else {
            return Some(TagRefusal::Mp4MalformedAtoms);
        };
        let width = if wide { 8 } else { 4 };
        for i in 0..count as usize {
            let at = 8 + i * width;
            let offset = table_entry(&b.payload, wide, i);
            if (start..end).contains(&offset) {
                return Some(TagRefusal::Mp4OffsetInsideRewrite);
            }
            if offset >= end {
                let moved = offset.wrapping_add(delta);
                if !wide && moved > 0xFFFF_FFFF {
                    return Some(TagRefusal::Mp4OffsetOverflow);
                }
                let p = &mut b.payload;
                if wide {
                    p[at..at + 8].copy_from_slice(&moved.to_be_bytes());
                } else {
                    // Kotlin's putBe32: the low 32 bits.
                    p[at..at + 4].copy_from_slice(&(moved as u32).to_be_bytes());
                }
            }
        }
    }
    if let Some(children) = b.children.as_mut() {
        for child in children {
            if let Some(refusal) = shift_offsets(child, start, end, delta) {
                return Some(refusal);
            }
        }
    }
    None
}

fn apply_edits(items: &[Mp4Box], edits: &TagEdits) -> Vec<Mp4Box> {
    let mut out = items.to_vec();
    set_text(&mut out, NAM, edits.title.as_deref(), false);
    set_joined(&mut out, ART, edits.artist.as_deref(), false);
    if let Some(artist) = &edits.artist {
        set_artists(&mut out, artist);
    }
    set_text(&mut out, ALB, edits.album.as_deref(), false);
    set_joined(&mut out, AART, edits.album_artist.as_deref(), false);
    if let Some(genre) = &edits.genre {
        set_joined(&mut out, GEN, Some(genre), true);
        out.retain(|i| &i.kind != GNRE);
    }
    let old_year = text(&out, DAY);
    set_text(&mut out, DAY, edits.year.as_deref(), false);
    if edits.original_follows_year {
        move_original_dates(&mut out, old_year.as_deref(), edits.year.as_deref());
    }
    set_pair(
        &mut out,
        TRKN,
        edits.track_number.as_deref(),
        edits.track_total.as_deref(),
        8,
    );
    set_pair(
        &mut out,
        DISK,
        edits.disc_number.as_deref(),
        edits.disc_total.as_deref(),
        6,
    );
    set_text(&mut out, LYR, edits.lyrics.as_deref(), true);
    set_cover(&mut out, &edits.cover);
    out
}

/// Rewrites every original-release text value that said the same year as `old_year`, keeping each
/// item's other boxes and each data box's header. A changed item is a new box.
fn move_original_dates(items: &mut [Mp4Box], old_year: Option<&str>, new_year: Option<&str>) {
    for item in items.iter_mut() {
        let Some(year_only) = original_kind(item) else {
            continue;
        };
        let mut changed = false;
        let children: Vec<Mp4Box> = item
            .children()
            .iter()
            .map(|child| {
                let text = (&child.kind == DATA && code(child) == TEXT)
                    .then(|| value(child))
                    .flatten()
                    .map(kt::decode_utf8);
                let moved = text.and_then(|t| {
                    OriginalDates::moved(
                        &OriginalDate {
                            value: t,
                            year_only,
                        },
                        old_year,
                        new_year,
                    )
                });
                match moved {
                    None => child.clone(),
                    Some(m) => {
                        changed = true;
                        let mut payload = child.payload[..8].to_vec();
                        payload.extend_from_slice(m.as_bytes());
                        Mp4Box::leaf(*DATA, payload)
                    }
                }
            })
            .collect();
        if changed {
            *item = Mp4Box::container(*FREEFORM, children, Vec::new());
        }
    }
}

/// `None` keeps; "" removes every item of `kind`; a value replaces the first and drops duplicates.
fn set_text(items: &mut Vec<Mp4Box>, kind: &[u8; 4], value: Option<&str>, trimmed: bool) {
    let Some(value) = value else {
        return;
    };
    // An item that already says exactly this is kept byte for byte (lyrics: as they read, trimmed).
    let current = text(items, kind).map(|t| if trimmed { kt::trim(&t).to_string() } else { t });
    if !value.is_empty()
        && items.iter().filter(|i| &i.kind == kind).count() == 1
        && current.as_deref() == Some(value)
    {
        return;
    }
    let replacement = (!value.is_empty())
        .then(|| Mp4Box::container(*kind, vec![data_box(TEXT, value.as_bytes())], Vec::new()));
    replace_item(items, kind, replacement);
}

/// [`set_text`] for a field read as its values joined with "; ": saying the same again keeps every
/// item as it is. With `separate` a list goes back as one `data` box a value (the genre); an
/// artist goes back as the text typed, as in the other formats.
fn set_joined(items: &mut Vec<Mp4Box>, kind: &[u8; 4], value: Option<&str>, separate: bool) {
    let stored = texts(items, kind);
    let Some(v) = value.filter(|v| !v.is_empty() && stored.len() > 1) else {
        return set_text(items, kind, value, false);
    };
    if stored.join("; ") == v {
        return;
    }
    // Not by way of set_text, which keeps an item whose first value is this one, and the others.
    let values = separate
        .then_some(v)
        .and_then(JoinedValues::of)
        .unwrap_or_else(|| vec![v.to_string()]);
    let boxes = values
        .iter()
        .map(|v| data_box(TEXT, v.as_bytes()))
        .collect();
    replace_item(
        items,
        kind,
        Some(Mp4Box::container(*kind, boxes, Vec::new())),
    );
}

fn replace_item(items: &mut Vec<Mp4Box>, kind: &[u8; 4], replacement: Option<Mp4Box>) {
    let Some(first) = items.iter().position(|i| &i.kind == kind) else {
        if let Some(r) = replacement {
            items.push(r);
        }
        return;
    };
    let keep = replacement.is_some();
    if let Some(r) = replacement {
        items[first] = r;
    }
    let mut index = 0usize;
    items.retain(|item| {
        let drop = &item.kind == kind && !(keep && index == first);
        index += 1;
        !drop
    });
}

fn set_pair(
    items: &mut Vec<Mp4Box>,
    kind: &[u8; 4],
    number: Option<&str>,
    total: Option<&str>,
    default_length: usize,
) {
    if number.is_none() && total.is_none() {
        return;
    }
    let (current_number, current_total) = pair(items, kind);
    let n = match number {
        None => current_number,
        Some(v) => TagNumbers::strict(v),
    };
    let t = match total {
        None => current_total,
        Some(v) => TagNumbers::strict(v),
    };
    if n == current_number
        && t == current_total
        && items.iter().filter(|i| &i.kind == kind).count() == 1
    {
        return;
    }
    if n.is_none() && t.is_none() {
        replace_item(items, kind, None);
        return;
    }
    let existing_length = items
        .iter()
        .find(|i| &i.kind == kind)
        .and_then(|i| data_boxes(i).next())
        .and_then(value)
        .map(<[u8]>::len);
    let mut v = vec![0u8; existing_length.unwrap_or(default_length).max(6)];
    let (n, t) = (n.unwrap_or(0), t.unwrap_or(0));
    v[2] = (n >> 8) as u8;
    v[3] = n as u8;
    v[4] = (t >> 8) as u8;
    v[5] = t as u8;
    replace_item(
        items,
        kind,
        Some(Mp4Box::container(*kind, vec![data_box(0, &v)], Vec::new())),
    );
}

/// Rewrites the ARTISTS freeform item from a new display credit, only when the file has one that
/// credits a name.
fn set_artists(items: &mut Vec<Mp4Box>, artist: &str) {
    if credited_artists(items).is_empty() {
        return;
    }
    let Some(first) = items.iter().position(is_artists) else {
        return;
    };
    let names = CreditedArtists::from_display(artist);
    let rebuilt = (!names.is_empty()).then(|| {
        let mut children: Vec<Mp4Box> = items[first]
            .children()
            .iter()
            .filter(|c| &c.kind != DATA)
            .cloned()
            .collect();
        children.extend(names.iter().map(|n| data_box(TEXT, n.as_bytes())));
        Mp4Box::container(*FREEFORM, children, Vec::new())
    });
    let old = std::mem::take(items);
    for (index, item) in old.into_iter().enumerate() {
        if is_artists(&item) {
            if index == first {
                if let Some(r) = &rebuilt {
                    items.push(r.clone());
                }
            }
        } else {
            items.push(item);
        }
    }
}

fn set_cover(items: &mut Vec<Mp4Box>, edit: &CoverEdit) {
    if *edit == CoverEdit::Keep {
        return;
    }
    // The cover is the first image of the first covr item that holds one (see read()).
    let with_image = items
        .iter()
        .position(|i| &i.kind == COVR && data_boxes(i).any(holds_image));
    let covr_index = with_image.or_else(|| items.iter().position(|i| &i.kind == COVR));
    // A new covr box, never the old one changed in place: plan() compares the new items with the old.
    let mut children: Vec<Mp4Box> = covr_index
        .map(|i| items[i].children().to_vec())
        .unwrap_or_default();
    // The same data box read() shows as the cover, so an edit lands on what the user saw.
    let first = children
        .iter()
        .position(|c| &c.kind == DATA && holds_image(c));
    match edit {
        CoverEdit::Keep => {}
        CoverEdit::Remove => {
            let (Some(ci), Some(first)) = (covr_index, first) else {
                return;
            };
            children.remove(first);
            if children.iter().all(|c| &c.kind != DATA) {
                items.remove(ci);
            } else {
                items[ci] = Mp4Box::container(*COVR, children, Vec::new());
            }
        }
        CoverEdit::Replace { bytes, mime } => {
            let data = data_box(if mime == ImageProbe::PNG { PNG } else { JPEG }, bytes);
            match first.or_else(|| children.iter().position(|c| &c.kind == DATA)) {
                Some(target) => children[target] = data,
                None => children.insert(0, data),
            }
            let rebuilt = Mp4Box::container(*COVR, children, Vec::new());
            match covr_index {
                None => items.push(rebuilt),
                Some(ci) => items[ci] = rebuilt,
            }
        }
    }
}

/// CRC-32 over the payload of every `mdat`; `None` when unreadable.
pub fn audio_digest(source: &dyn Source) -> Option<i64> {
    let atoms = mp4_boxes::top_level(source)?;
    let mut crc = Crc32::new();
    for atom in atoms.iter().filter(|a| &a.kind == b"mdat") {
        let mut position = atom.offset + i64::from(atom.header_size);
        while position < atom.end() {
            let count = i64::from(COPY_CHUNK).min(atom.end() - position);
            crc.update(&source.read(position, count)?);
            position += count;
        }
    }
    Some(crc.value())
}

/// An identity for everything the editor does not own, in file order.
pub fn inventory(source: &dyn Source) -> Vec<String> {
    let Ok(layout) = parse(source, false) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for atom in &layout.atoms {
        if &atom.kind == b"moov" || &atom.kind == b"mdat" || is_free(&atom.kind) {
            continue;
        }
        let bytes = if atom.size <= 1 << 20 {
            source.read(atom.offset, atom.size)
        } else {
            None
        };
        let crc = bytes.map_or_else(|| "-".to_string(), |b| Crc32::of(&b).to_string());
        out.push(format!("top:{}:{}:{crc}", type_name(&atom.kind), atom.size));
    }
    let meta = tags_meta(&layout.moov);
    let targets = OffsetTargets::new(&layout.atoms);
    let is_meta = |b: &Mp4Box| meta.is_some_and(|m| std::ptr::eq(m, b));
    fn visit(
        b: &Mp4Box,
        path: &str,
        out: &mut Vec<String>,
        is_meta: &dyn Fn(&Mp4Box) -> bool,
        targets: &OffsetTargets,
    ) {
        let name = type_name(&b.kind);
        // moov/udta is listed item by item below; a udta anywhere deeper is pinned like the rest.
        if (&b.kind == b"udta" && path == "moov") || is_meta(b) || is_free(&b.kind) {
            return;
        }
        match &b.children {
            None => {
                if &b.kind == b"stco" || &b.kind == b"co64" {
                    out.push(format!("{path}/{name}:{}", targets.identity(b)));
                } else {
                    out.push(format!("{path}/{name}:{}", Crc32::of(&b.payload)));
                }
            }
            Some(children) => {
                let inner = format!("{path}/{name}");
                for child in children {
                    visit(child, &inner, out, is_meta, targets);
                }
            }
        }
    }
    for child in layout.moov.children() {
        visit(child, "moov", &mut out, &is_meta, &targets);
    }
    let serialized_crc = |b: &Mp4Box| Crc32::of(&b.serialize().unwrap_or_default());
    if let Some(udta) = layout.moov.child(b"udta") {
        for b in udta.children() {
            if !is_meta(b) && !is_free(&b.kind) {
                out.push(format!("udta/{}:{}", type_name(&b.kind), serialized_crc(b)));
            }
        }
    }
    if let Some(m) = meta {
        for b in m.children() {
            if &b.kind != b"ilst" && &b.kind != b"hdlr" && !is_free(&b.kind) {
                out.push(format!("meta/{}:{}", type_name(&b.kind), serialized_crc(b)));
            }
        }
        // Pictures are pinned by TagSnapshot.pictures, which also knows which one an edit changes.
        if let Some(ilst) = m.child(b"ilst") {
            for b in ilst.children() {
                if MANAGED.contains(&&b.kind) || is_artists(b) {
                    continue;
                }
                let prefix = if original_kind(b).is_some() {
                    ORIGINAL_ENTRY
                } else {
                    ""
                };
                out.push(format!("{prefix}item:{}", serialized_crc(b)));
            }
        }
    }
    out
}

/// Where chunk offsets point, in terms a correct edit never changes: the containing top-level atom
/// (counted without `free`/`skip`, which edits may merge or drop) and the distance into it. An
/// offset into free space or past every atom keeps its absolute value, so moving it shows.
struct OffsetTargets<'a> {
    atoms: &'a [Mp4Atom],
    ordinals: Vec<Option<i64>>,
}

impl<'a> OffsetTargets<'a> {
    fn new(atoms: &'a [Mp4Atom]) -> OffsetTargets<'a> {
        let mut next = 0i64;
        let ordinals = atoms
            .iter()
            .map(|a| {
                if is_free(&a.kind) {
                    None
                } else {
                    next += 1;
                    Some(next - 1)
                }
            })
            .collect();
        OffsetTargets { atoms, ordinals }
    }

    fn can_move(&self, offset: i64) -> bool {
        self.containing(offset)
            .is_some_and(|i| !is_free(&self.atoms[i].kind))
    }

    fn identity(&self, table: &Mp4Box) -> String {
        let p = &table.payload;
        let wide = &table.kind == b"co64";
        let Some(count) = table_count(p, wide) else {
            return format!("raw:{}", Crc32::of(p));
        };
        let mut crc = Crc32::new();
        let mut pair = [0u8; 12];
        for i in 0..count as usize {
            let offset = table_entry(p, wide, i);
            let atom = self.containing(offset);
            let ordinal = atom.and_then(|a| self.ordinals[a]);
            pair[..4].copy_from_slice(&(ordinal.unwrap_or(-1) as u32).to_be_bytes());
            let relative = match (ordinal, atom) {
                (Some(_), Some(a)) => offset - self.atoms[a].offset,
                _ => offset,
            };
            pair[4..].copy_from_slice(&relative.to_be_bytes());
            crc.update(&pair);
        }
        format!("{count}:{}", crc.value())
    }

    fn containing(&self, offset: i64) -> Option<usize> {
        let mut low = 0i64;
        let mut high = self.atoms.len() as i64 - 1;
        while low <= high {
            let mid = ((low + high) as u64 >> 1) as usize;
            let atom = &self.atoms[mid];
            if offset < atom.offset {
                high = mid as i64 - 1;
            } else if offset >= atom.end() {
                low = mid as i64 + 1;
            } else {
                return Some(mid);
            }
        }
        None
    }
}
