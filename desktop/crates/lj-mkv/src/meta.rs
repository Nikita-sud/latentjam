// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What a library scan needs from a Matroska file without touching its audio: the Segment's
//! length, the audio track, the Tags and where the attachments are.
//!
//! Tags and Attachments usually sit before the first Cluster or are named by the SeekHead;
//! when a file has no SeekHead the walk hops over clusters of known size to find them (header
//! reads only, never cluster data). Attachment data is never read here: [`read_attachment`]
//! streams one, capped.

use std::io::{Read, Seek};

use crate::demux::{pick_audio, read_data, Layout};
use crate::ebml::{self, children, read_header};
use crate::io::Src;
use crate::{MkvError, Result, SegmentInfo, TrackInfo};

/// A Tags element larger than this is not read.
const MAX_TAGS: u64 = 16 << 20;
/// SimpleTags kept from one file, and the nesting followed.
const MAX_SIMPLE_TAGS: usize = 65_536;
const MAX_DEPTH: usize = 8;
/// Attachments listed from one file.
const MAX_ATTACHMENTS: usize = 4096;
/// Name, type and description fields longer than this are not read.
const MAX_FIELD: u64 = 64 * 1024;

/// One SimpleTag: a name with a string (or binary) value, and nested SimpleTags that qualify
/// it (a SORT_WITH under an ARTIST, say).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SimpleTag {
    /// The TagName as stored (Matroska names are upper case, `ARTIST`, `PART_NUMBER`).
    pub name: String,
    /// TagLanguage ("und" by default).
    pub language: String,
    pub default: bool,
    /// TagString; `None` for a binary value or none.
    pub value: Option<String>,
    pub children: Vec<SimpleTag>,
}

/// One Tag: what it describes (Targets) and its SimpleTags.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tag {
    /// TargetTypeValue: 50 (album, the default) or 30 (track/song), 60 (edition), 70
    /// (collection), 40 (part), 20 (movement), 10 (shot).
    pub target_type_value: u64,
    /// TagTrackUIDs; empty means every track.
    pub track_uids: Vec<u64>,
    /// The Tag names an edition, chapter or attachment: it is not about the audio as a whole.
    pub other_target: bool,
    pub simple: Vec<SimpleTag>,
}

/// One AttachedFile, its data left in the file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Attachment {
    pub name: String,
    /// FileMediaType (FileMimeType in older documents), e.g. "image/jpeg".
    pub mime: String,
    pub description: String,
    pub uid: u64,
    pub data_offset: u64,
    pub data_len: u64,
}

/// What [`read_meta`] found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meta {
    pub doc_type: String,
    pub info: SegmentInfo,
    /// The audio track a player would play.
    pub audio: Option<TrackInfo>,
    pub tags: Vec<Tag>,
    pub attachments: Vec<Attachment>,
}

impl Meta {
    /// The playing time in nanoseconds: the Segment's Duration less the audio track's
    /// CodecDelay (the delayed samples are not played).
    pub fn playing_duration_ns(&self) -> Option<u64> {
        let d = self.info.duration_ns()?;
        let delay = self.audio.as_ref().map_or(0, |a| a.codec_delay_ns);
        Some(d.saturating_sub(delay))
    }

    /// The attachment to show as the cover: a JPEG or PNG, preferring the name `cover.*`, then
    /// `cover_land.*`, then any name with "cover" or "front" in it, then any picture; small or
    /// thumbnail pictures last. The first in the file wins a tie.
    pub fn cover(&self) -> Option<&Attachment> {
        self.attachments
            .iter()
            .enumerate()
            .filter(|(_, a)| is_picture(a))
            .min_by_key(|(i, a)| (cover_rank(&a.name), *i))
            .map(|(_, a)| a)
    }
}

/// True for an attachment a cover can be: JPEG or PNG by its media type (or, with no usable
/// type, by its name).
fn is_picture(a: &Attachment) -> bool {
    let m = a.mime.to_ascii_lowercase();
    if matches!(
        m.as_str(),
        "image/jpeg" | "image/jpg" | "image/png" | "image/pjpeg"
    ) {
        return true;
    }
    if !m.is_empty() && m != "application/octet-stream" {
        return false;
    }
    let n = a.name.to_ascii_lowercase();
    n.ends_with(".jpg") || n.ends_with(".jpeg") || n.ends_with(".png")
}

fn cover_rank(name: &str) -> u8 {
    let n = name.to_ascii_lowercase();
    let stem = n.rsplit_once('.').map_or(n.as_str(), |(s, _)| s);
    let small = n.contains("small") || n.contains("thumb");
    if small {
        4
    } else if stem == "cover" {
        0
    } else if stem == "cover_land" {
        1
    } else if n.contains("cover") || n.contains("front") {
        2
    } else {
        3
    }
}

fn parse_simple(body: &[u8], depth: usize, budget: &mut usize) -> Option<SimpleTag> {
    if *budget == 0 {
        return None;
    }
    *budget -= 1;
    let mut t = SimpleTag {
        language: "und".into(),
        default: true,
        ..SimpleTag::default()
    };
    for (id, v) in children(body) {
        match id {
            ebml::TAG_NAME => t.name = ebml::string(v),
            ebml::TAG_LANGUAGE => t.language = ebml::string(v),
            ebml::TAG_DEFAULT => t.default = ebml::uint(v) != 0,
            ebml::TAG_STRING => t.value = Some(ebml::string(v)),
            ebml::SIMPLE_TAG if depth < MAX_DEPTH => {
                if let Some(c) = parse_simple(v, depth + 1, budget) {
                    t.children.push(c);
                }
            }
            _ => {}
        }
    }
    Some(t)
}

fn parse_tags(body: &[u8], out: &mut Vec<Tag>, budget: &mut usize) {
    for (id, tag) in children(body) {
        if id != ebml::TAG {
            continue;
        }
        let mut t = Tag {
            target_type_value: 50,
            ..Tag::default()
        };
        for (cid, v) in children(tag) {
            match cid {
                ebml::TARGETS => {
                    for (tid, tv) in children(v) {
                        match tid {
                            ebml::TARGET_TYPE_VALUE => t.target_type_value = ebml::uint(tv),
                            ebml::TAG_TRACK_UID => {
                                let uid = ebml::uint(tv);
                                // 0 is "every track", as if the element were absent.
                                if uid != 0 {
                                    t.track_uids.push(uid);
                                }
                            }
                            ebml::TAG_EDITION_UID
                            | ebml::TAG_CHAPTER_UID
                            | ebml::TAG_ATTACHMENT_UID
                                if ebml::uint(tv) != 0 =>
                            {
                                t.other_target = true;
                            }
                            _ => {}
                        }
                    }
                }
                ebml::SIMPLE_TAG => {
                    if let Some(s) = parse_simple(v, 0, budget) {
                        t.simple.push(s);
                    }
                }
                _ => {}
            }
        }
        out.push(t);
    }
}

fn read_small<R: Read + Seek>(src: &mut Src<R>, pos: u64, len: u64) -> Result<Option<Vec<u8>>> {
    if len > MAX_FIELD {
        return Ok(None);
    }
    let mut v = vec![0u8; len as usize];
    src.read_at(pos, &mut v)?;
    Ok(Some(v))
}

/// Lists the AttachedFiles of the Attachments element at `at`, reading their small fields
/// and noting where each one's data is.
fn list_attachments<R: Read + Seek>(
    src: &mut Src<R>,
    at: u64,
    seg_end: u64,
    out: &mut Vec<Attachment>,
) -> Result<()> {
    let Some(h) = read_header(src, at).ok().flatten() else {
        return Ok(());
    };
    if h.id != ebml::ATTACHMENTS || h.size.is_none() {
        return Ok(());
    }
    let end = h.end_within(seg_end);
    let mut pos = h.data;
    while pos < end && out.len() < MAX_ATTACHMENTS {
        let Ok(Some(f)) = read_header(src, pos) else {
            break;
        };
        let Some(size) = f.size.filter(|_| !f.overruns(end)) else {
            break;
        };
        pos = f.data + size;
        if f.id != ebml::ATTACHED_FILE {
            continue;
        }
        let mut a = Attachment::default();
        let fend = f.data + size;
        let mut p = f.data;
        while p < fend {
            let Ok(Some(c)) = read_header(src, p) else {
                break;
            };
            let Some(cs) = c.size.filter(|_| !c.overruns(fend)) else {
                break;
            };
            p = c.data + cs;
            match c.id {
                ebml::FILE_NAME => {
                    if let Some(v) = read_small(src, c.data, cs)? {
                        a.name = ebml::string(&v);
                    }
                }
                ebml::FILE_MEDIA_TYPE => {
                    if let Some(v) = read_small(src, c.data, cs)? {
                        a.mime = ebml::string(&v);
                    }
                }
                ebml::FILE_DESCRIPTION => {
                    if let Some(v) = read_small(src, c.data, cs)? {
                        a.description = ebml::string(&v);
                    }
                }
                ebml::FILE_UID if cs <= 8 => {
                    if let Some(v) = read_small(src, c.data, cs)? {
                        a.uid = ebml::uint(&v);
                    }
                }
                ebml::FILE_DATA => {
                    a.data_offset = c.data;
                    a.data_len = cs;
                }
                _ => {}
            }
        }
        if a.data_len > 0 {
            out.push(a);
        }
    }
    Ok(())
}

/// Reads the Segment's Info, the audio track, every Tag and the list of attachments.
pub fn read_meta<R: Read + Seek>(r: R) -> Result<Meta> {
    let mut src = Src::new(r)?;
    let mut layout = Layout::open(&mut src)?;
    layout.walk(&mut src, false)?;
    // No SeekHead to say what follows the clusters (or it names neither Tags nor
    // Attachments): hop over them.
    let unnamed = layout.tags.is_empty() && layout.attachments.is_empty();
    if layout.first_cluster.is_some() && (layout.seek_heads.is_empty() || unnamed) {
        layout.walk(&mut src, true)?;
    }
    let mut meta = Meta {
        doc_type: layout.doc_type.clone(),
        info: layout.info.clone().unwrap_or_default(),
        ..Meta::default()
    };
    if let Some(tracks) = &layout.tracks {
        meta.audio = pick_audio(tracks).map(|i| tracks[i].clone());
    }
    let mut budget = MAX_SIMPLE_TAGS;
    for &at in &layout.tags {
        let Some(h) = read_header(&mut src, at).ok().flatten() else {
            continue;
        };
        if h.id != ebml::TAGS {
            continue;
        }
        if let Some(body) = read_data(&mut src, &h, MAX_TAGS)? {
            parse_tags(&body, &mut meta.tags, &mut budget);
        }
    }
    for &at in &layout.attachments {
        list_attachments(&mut src, at, layout.seg_end, &mut meta.attachments)?;
    }
    // No Duration: the end of the audio track's last block, as the demuxer estimates it.
    if meta.info.duration_ns().is_none() && meta.audio.is_some() {
        if let Ok(d) = crate::MkvDemuxer::new(src.into_inner()) {
            meta.info.duration = d.info().duration;
            meta.info.duration_estimated = d.info().duration_estimated;
        }
    }
    Ok(meta)
}

/// The data of attachment `a` from the file it was listed from; `None` when it is larger than
/// `max_bytes` or lies past the end of the file.
pub fn read_attachment<R: Read + Seek>(
    r: R,
    a: &Attachment,
    max_bytes: u64,
) -> Result<Option<Vec<u8>>> {
    let mut src = Src::new(r)?;
    if a.data_len > max_bytes || a.data_offset.saturating_add(a.data_len) > src.len() {
        return Ok(None);
    }
    let mut v = vec![0u8; a.data_len as usize];
    match src.read_at(a.data_offset, &mut v) {
        Ok(()) => Ok(Some(v)),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
        Err(e) => Err(MkvError::Io(e)),
    }
}
