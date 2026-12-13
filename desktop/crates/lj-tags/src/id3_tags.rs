// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3Tags.kt (the read half; buildUpdate/updateTag/applyEdits and the setters are write path)

use crate::checksums::Crc32;
use crate::id3_codec;
use crate::id3_model::{Id3Parse, Id3RawFrame, Id3RawTag, Id3Refusal, Id3TagInfo, Id3Version};
use crate::id3_text;
use crate::id3v1;
use crate::kt;
use crate::pictures::CoverTarget;
use crate::tag_facts;
use crate::tag_model::{CoverInfo, CoverPicture, OriginalDate};

const FRAME_TITLE: &str = "TIT2";
const FRAME_ARTIST: &str = "TPE1";
const FRAME_ALBUM: &str = "TALB";
const FRAME_GENRE: &str = "TCON";
const FRAME_LYRICS: &str = "USLT";
const FRAME_COMMENT: &str = "COMM";
const FRAME_USER_TEXT: &str = "TXXX";
const FRAME_ORIGINAL_V24: &str = "TDOR";
const FRAME_ORIGINAL_V23: &str = "TORY";
const FRAME_YEAR_V23: &str = "TYER";
const FRAME_YEAR_V24: &str = "TDRC";
const FRAME_ALBUM_ARTIST: &str = "TPE2";
const FRAME_TRACK: &str = "TRCK";
const FRAME_DISC: &str = "TPOS";
const FRAME_PICTURE: &str = "APIC";
const ARTISTS_DESCRIPTION: &str = "ARTISTS";
const ARTIST_DESCRIPTION: &str = "ARTIST";

/// Bytes a caller must read before [`tag_length`] can answer.
pub const HEADER_SIZE: i32 = id3_codec::HEADER_SIZE;

/// Picard's `TXXX` original-release fields: true for the year-only one.
fn original_description(upper: &str) -> Option<bool> {
    match upper {
        "ORIGINALYEAR" => Some(true),
        "ORIGINALDATE" => Some(false),
        _ => None,
    }
}

fn is_original_frame(id: &str) -> bool {
    id == FRAME_ORIGINAL_V24 || id == FRAME_ORIGINAL_V23
}

/// Total byte length of the tag at the head of `prefix`, or 0 when there is none.
pub fn tag_length(prefix: &[u8]) -> Option<i32> {
    id3_codec::tag_length(prefix)
}

fn parsed(prefix: &[u8]) -> Option<Id3RawTag> {
    match id3_codec::parse(prefix) {
        Id3Parse::Parsed(tag) => Some(tag),
        _ => None,
    }
}

/// Reads the tag at the head of `prefix`, or `None` when there is none or it is refused.
pub fn read(prefix: &[u8]) -> Option<Id3TagInfo> {
    let tag = parsed(prefix)?;
    let year = match tag.version {
        Id3Version::V2_4 => text(&tag, FRAME_YEAR_V24).or_else(|| text(&tag, FRAME_YEAR_V23)),
        Id3Version::V2_3 => text(&tag, FRAME_YEAR_V23).or_else(|| text(&tag, FRAME_YEAR_V24)),
    };
    Some(Id3TagInfo {
        version: tag.version,
        total_length: tag.total_length,
        title: text(&tag, FRAME_TITLE),
        artist: text(&tag, FRAME_ARTIST),
        album: text(&tag, FRAME_ALBUM),
        genre: text(&tag, FRAME_GENRE),
        year,
        frame_ids: tag.frames.iter().map(|f| f.id.clone()).collect(),
    })
}

/// Every field the editor shows, from one parse. Kotlin's `unmanaged` list (verification only)
/// is not ported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Id3Fields {
    pub version: Id3Version,
    pub total_length: i32,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub year: Option<String>,
    /// Raw TRCK text, "3/12" style.
    pub track: Option<String>,
    /// Raw TPOS text.
    pub disc: Option<String>,
    pub lyrics: Option<String>,
    pub cover: Option<CoverInfo>,
    pub other_pictures: i32,
    pub next_cover: Option<CoverInfo>,
    pub pictures: Vec<i64>,
    pub artists: Vec<String>,
    pub original_dates: Vec<OriginalDate>,
}

/// The fields of the tag in `prefix`, with what only the ID3v1 trailer at the end of `tail` holds
/// filled in. `None` only for the tag itself: refused, or no tag in front of data that may not get one.
pub fn read_fields(prefix: &[u8], tail: &[u8]) -> Option<Id3Fields> {
    let tag = match id3_codec::parse(prefix) {
        Id3Parse::Refused(_) => return None,
        Id3Parse::Parsed(tag) => Some(tag),
        Id3Parse::Absent => None,
    };
    if tag.is_none() && !can_prepend_tag(prefix) {
        return None;
    }
    let version = tag.as_ref().map_or(Id3Version::V2_3, |t| t.version);
    let own: Vec<Id3RawFrame> = tag.as_ref().map(|t| t.frames.clone()).unwrap_or_default();
    let frames = with_legacy(tail, version, own);
    let cover = cover_target(version, &frames);
    let lyrics_frames: Vec<&Id3RawFrame> = frames.iter().filter(|f| f.id == FRAME_LYRICS).collect();
    let lyrics_target = lyrics_frames
        .iter()
        .find(|f| lyrics_parts(version, f).is_some_and(|p| !kt::is_blank(&p.text)))
        .or(lyrics_frames.first())
        .copied();
    let picture_count = frames.iter().filter(|f| f.id == FRAME_PICTURE).count() as i32;
    let next_cover = cover.as_ref().and_then(|target| {
        let rest: Vec<Id3RawFrame> = frames
            .iter()
            .enumerate()
            .filter(|&(i, _)| i != target.index)
            .map(|(_, f)| f.clone())
            .collect();
        cover_target(version, &rest).map(|p| CoverInfo::of(&p.data, &p.mime))
    });
    let mut pictures: Vec<i64> = frames
        .iter()
        .enumerate()
        .filter(|(_, f)| f.id == FRAME_PICTURE)
        .map(|(i, f)| {
            parse_picture(version, i, f).map_or_else(|| Crc32::of(&f.body), |p| Crc32::of(&p.data))
        })
        .collect();
    pictures.sort_unstable();
    Some(Id3Fields {
        version,
        total_length: tag.as_ref().map_or(0, |t| t.total_length),
        title: text_in(version, &frames, FRAME_TITLE),
        artist: text_in(version, &frames, FRAME_ARTIST),
        album: text_in(version, &frames, FRAME_ALBUM),
        album_artist: text_in(version, &frames, FRAME_ALBUM_ARTIST),
        genre: text_in(version, &frames, FRAME_GENRE),
        year: year_in(version, &frames),
        track: text_in(version, &frames, FRAME_TRACK),
        disc: text_in(version, &frames, FRAME_DISC),
        lyrics: lyrics_target
            .and_then(|f| lyrics_parts(version, f))
            .map(|p| kt::trim(&p.text).to_string())
            .filter(|t| !t.is_empty()),
        cover: cover.as_ref().map(|c| CoverInfo::of(&c.data, &c.mime)),
        other_pictures: picture_count - i32::from(cover.is_some()),
        next_cover,
        pictures,
        artists: credited_names(version, &frames),
        original_dates: frames
            .iter()
            .filter_map(|f| original_date_in(version, f))
            .collect(),
    })
}

/// `frames` with the fields only the ID3v1 trailer in `tail` holds.
fn with_legacy(tail: &[u8], version: Id3Version, frames: Vec<Id3RawFrame>) -> Vec<Id3RawFrame> {
    id3v1::migrate(tail, version, &frames).unwrap_or(frames)
}

/// Embedded unsynchronised lyrics (the `USLT` frame): the first non-empty one, or `None`.
pub fn lyrics(prefix: &[u8]) -> Option<String> {
    let tag = parsed(prefix)?;
    for frame in &tag.frames {
        if frame.id != FRAME_LYRICS {
            continue;
        }
        let Some(body) = frame_text_body(frame, tag.version) else {
            continue;
        };
        if body.len() < 5 {
            continue;
        }
        let encoding = body[0];
        let mut offset = 4usize;
        // UTF-16 descriptors end on an aligned 00 00 pair; single-byte ones on 00.
        if encoding == 1 || encoding == 2 {
            while offset + 1 < body.len()
                && !(body.get(offset) == Some(&0) && body.get(offset + 1) == Some(&0))
            {
                offset += 2;
            }
            offset += 2;
        } else {
            while offset < body.len() && body.get(offset) != Some(&0) {
                offset += 1;
            }
            offset += 1;
        }
        if offset >= body.len() {
            continue;
        }
        let text = id3_text::decode_after(encoding, &body, 4, offset, body.len())
            .map(|t| kt::trim(t.trim_matches('\0')).to_string());
        if let Some(t) = text.filter(|t| !t.is_empty()) {
            return Some(t);
        }
    }
    None
}

/// Why `prefix` cannot be rewritten, or `None` when it can be (including when it has no tag yet).
pub fn refusal_of(prefix: &[u8]) -> Option<Id3Refusal> {
    match id3_codec::parse(prefix) {
        Id3Parse::Refused(reason) => Some(reason),
        _ => None,
    }
}

/// The year the editor shows: the version's own year frame, else the other version's.
fn year_in(version: Id3Version, frames: &[Id3RawFrame]) -> Option<String> {
    match version {
        Id3Version::V2_4 => text_in(version, frames, FRAME_YEAR_V24)
            .or_else(|| text_in(version, frames, FRAME_YEAR_V23)),
        Id3Version::V2_3 => text_in(version, frames, FRAME_YEAR_V23)
            .or_else(|| text_in(version, frames, FRAME_YEAR_V24)),
    }
}

/// The original-release date `frame` holds, or `None` when it is no readable original-date frame.
fn original_date_in(version: Id3Version, frame: &Id3RawFrame) -> Option<OriginalDate> {
    if is_original_frame(&frame.id) {
        return text_in(version, std::slice::from_ref(frame), &frame.id).map(|value| {
            OriginalDate {
                value,
                year_only: frame.id == FRAME_ORIGINAL_V23,
            }
        });
    }
    let year_only = original_user_text(version, frame)?;
    user_text_parts(version, frame).map(|(_, value)| OriginalDate { value, year_only })
}

/// For `TXXX:ORIGINALYEAR` (true) or `TXXX:ORIGINALDATE` (false), whether it is year-only.
fn original_user_text(version: Id3Version, frame: &Id3RawFrame) -> Option<bool> {
    if frame.id != FRAME_USER_TEXT {
        return None;
    }
    let (description, _) = user_text_parts(version, frame)?;
    original_description(&kt::uppercase(&description))
}

/// Every name the `TXXX:ARTISTS` / `TXXX:ARTIST` frames credit, in file order.
fn credited_names(version: Id3Version, frames: &[Id3RawFrame]) -> Vec<String> {
    frames
        .iter()
        .filter(|f| is_artists_frame(version, f))
        .flat_map(|f| {
            user_text_parts(version, f)
                .map(|(_, value)| tag_facts::split_artists(&value))
                .unwrap_or_default()
        })
        .collect()
}

/// `TXXX:ARTISTS`, or `TXXX:ARTIST`.
fn is_artists_frame(version: Id3Version, frame: &Id3RawFrame) -> bool {
    if frame.id != FRAME_USER_TEXT {
        return false;
    }
    match user_text_parts(version, frame) {
        Some((description, _)) => {
            let upper = kt::uppercase(&description);
            upper == ARTISTS_DESCRIPTION || upper == ARTIST_DESCRIPTION
        }
        None => false,
    }
}

/// (description, value) of a TXXX frame, or `None` when its body is unreadable.
fn user_text_parts(version: Id3Version, frame: &Id3RawFrame) -> Option<(String, String)> {
    let body = frame_text_body(frame, version)?;
    if body.len() < 2 {
        return None;
    }
    let encoding = body[0];
    let end = terminator_index(&body, 1, encoding);
    let description = id3_text::decode(encoding, &body, 1, end)?;
    let description = kt::trim(description.trim_matches('\0')).to_string();
    let value_start = body.len().min(end + terminator_length(encoding));
    let value = id3_text::decode_after(encoding, &body, 1, value_start, body.len())?;
    Some((description, value.trim_matches('\0').to_string()))
}

/// The text of every readable `COMM` frame in `frames`.
pub fn comment_texts(version: Id3Version, frames: &[Id3RawFrame]) -> Vec<String> {
    frames
        .iter()
        .filter(|f| f.id == FRAME_COMMENT)
        .filter_map(|f| lyrics_parts(version, f).map(|p| p.text))
        .collect()
}

/// A `COMM` frame holding `text`, encoded as [`choose_encoding`] picks.
pub fn comment_frame(
    version: Id3Version,
    language: &str,
    description: &str,
    text: &str,
) -> Id3RawFrame {
    let encoding = choose_encoding(version, &[description, text]);
    let mut body = vec![encoding];
    body.extend(language.chars().take(3).map(|c| c as u32 as u8));
    body.extend(encode_text(encoding, description));
    body.extend(terminator(encoding));
    body.extend(encode_text(encoding, text));
    Id3RawFrame::new(FRAME_COMMENT, body)
}

struct LyricsParts {
    #[allow(dead_code)] // kept for the write path, as in Kotlin
    language: String,
    #[allow(dead_code)]
    descriptor: String,
    text: String,
}

fn lyrics_parts(version: Id3Version, frame: &Id3RawFrame) -> Option<LyricsParts> {
    let body = frame_text_body(frame, version)?;
    if body.len() < 4 {
        return None;
    }
    let encoding = body[0];
    let language = id3_text::decode_latin1(body.get(1..4)?);
    let end = terminator_index(&body, 4, encoding);
    let descriptor = id3_text::decode(encoding, &body, 4, end)?
        .trim_matches('\0')
        .to_string();
    let text_start = body.len().min(end + terminator_length(encoding));
    let text = id3_text::decode_after(encoding, &body, 4, text_start, body.len())?
        .trim_matches('\0')
        .to_string();
    Some(LyricsParts {
        language,
        descriptor,
        text,
    })
}

/// The picture [`read_fields`] calls the cover, as stored; `None` when there is none or the tag is refused.
pub fn read_cover(prefix: &[u8]) -> Option<CoverPicture> {
    let tag = parsed(prefix)?;
    cover_target(tag.version, &tag.frames).map(|p| CoverPicture {
        bytes: p.data,
        mime: p.mime,
    })
}

struct PictureFrame {
    index: usize,
    kind: i32,
    mime: String,
    data: Vec<u8>,
}

fn pictures(version: Id3Version, frames: &[Id3RawFrame]) -> Vec<PictureFrame> {
    frames
        .iter()
        .enumerate()
        .filter(|(_, f)| f.id == FRAME_PICTURE)
        .filter_map(|(i, f)| parse_picture(version, i, f))
        .collect()
}

fn parse_picture(version: Id3Version, index: usize, frame: &Id3RawFrame) -> Option<PictureFrame> {
    let body = frame_text_body(frame, version)?;
    let &encoding = body.first()?;
    let mut p = 1usize;
    while p < body.len() && body.get(p) != Some(&0) {
        p += 1;
    }
    if p + 1 >= body.len() {
        return None;
    }
    let mime = id3_text::decode_latin1(body.get(1..p)?);
    p += 1;
    let kind = i32::from(*body.get(p)?);
    p += 1;
    let description_end = terminator_index(&body, p, encoding);
    let data_start = description_end + terminator_length(encoding);
    if data_start > body.len() {
        return None;
    }
    Some(PictureFrame {
        index,
        kind,
        mime,
        data: body.get(data_start..)?.to_vec(),
    })
}

fn cover_target(version: Id3Version, frames: &[Id3RawFrame]) -> Option<PictureFrame> {
    let mut pictures = pictures(version, frames);
    let types: Vec<i32> = pictures.iter().map(|p| p.kind).collect();
    let index = CoverTarget::index(&types)?;
    (index < pictures.len()).then(|| pictures.swap_remove(index))
}

/// Latin-1 when every text fits and reads back as itself; otherwise UTF-8 on 2.4, UTF-16 on 2.3.
fn choose_encoding(version: Id3Version, texts: &[&str]) -> u8 {
    if texts.iter().all(|t| id3_text::is_unambiguous_latin1(t)) {
        0
    } else if version == Id3Version::V2_4 {
        3
    } else {
        1
    }
}

fn encode_text(encoding: u8, text: &str) -> Vec<u8> {
    match encoding {
        0 => text.chars().map(|c| c as u32 as u8).collect(),
        3 => text.as_bytes().to_vec(),
        _ => {
            // Encoding 1 (the only other one chosen): BOM FF FE, then little-endian units.
            let mut out = vec![0xFF, 0xFE];
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            out
        }
    }
}

fn terminator(encoding: u8) -> &'static [u8] {
    if encoding == 1 || encoding == 2 {
        &[0, 0]
    } else {
        &[0]
    }
}

fn terminator_length(encoding: u8) -> usize {
    if encoding == 1 || encoding == 2 {
        2
    } else {
        1
    }
}

/// Index of the string terminator, searching from `from`; `body.len()` when there is none.
fn terminator_index(body: &[u8], from: usize, encoding: u8) -> usize {
    let mut i = from;
    if encoding == 1 || encoding == 2 {
        while i + 1 < body.len() && !(body.get(i) == Some(&0) && body.get(i + 1) == Some(&0)) {
            i += 2;
        }
        return i.min(body.len());
    }
    while i < body.len() && body.get(i) != Some(&0) {
        i += 1;
    }
    i
}

/// Decoded text of the first frame with `id`, NUL-separated values joined by "; ".
fn text_in(version: Id3Version, frames: &[Id3RawFrame], id: &str) -> Option<String> {
    let frame = frames.iter().find(|f| f.id == id)?;
    let joined = values_in(version, frame).join("; ");
    (!joined.is_empty()).then_some(joined)
}

/// The NUL-separated values of the text frame `frame`; none when it cannot be read.
fn values_in(version: Id3Version, frame: &Id3RawFrame) -> Vec<String> {
    let Some(body) = frame_text_body(frame, version) else {
        return Vec::new();
    };
    let Some(&encoding) = body.first() else {
        return Vec::new();
    };
    let Some(raw) = id3_text::decode(encoding, &body, 1, body.len()) else {
        return Vec::new();
    };
    raw.split('\0')
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .collect()
}

/// The individual values of the first `id` frame, trimmed.
pub fn text_values(prefix: &[u8], id: &str) -> Vec<String> {
    let Some(tag) = parsed(prefix) else {
        return Vec::new();
    };
    let Some(frame) = tag.frames.iter().find(|f| f.id == id) else {
        return Vec::new();
    };
    let Some(body) = frame_text_body(frame, tag.version) else {
        return Vec::new();
    };
    let Some(&encoding) = body.first() else {
        return Vec::new();
    };
    let Some(raw) = id3_text::decode(encoding, &body, 1, body.len()) else {
        return Vec::new();
    };
    raw.split('\0')
        .map(|v| kt::trim(v).to_string())
        .filter(|v| !v.is_empty())
        .collect()
}

/// Every `TXXX` user-text frame as (description, value).
pub fn user_texts(prefix: &[u8]) -> Vec<(String, String)> {
    let Some(tag) = parsed(prefix) else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for frame in &tag.frames {
        if frame.id != FRAME_USER_TEXT {
            continue;
        }
        let Some(body) = frame_text_body(frame, tag.version) else {
            continue;
        };
        if body.len() < 2 {
            continue;
        }
        let encoding = body[0];
        let mut offset = 1usize;
        let description_start = offset;
        if encoding == 1 || encoding == 2 {
            while offset + 1 < body.len()
                && !(body.get(offset) == Some(&0) && body.get(offset + 1) == Some(&0))
            {
                offset += 2;
            }
            let description = id3_text::decode(encoding, &body, description_start, offset);
            offset += 2;
            if offset > body.len() {
                continue;
            }
            let value =
                id3_text::decode_after(encoding, &body, description_start, offset, body.len());
            if let (Some(d), Some(v)) = (description, value) {
                result.push((
                    kt::trim(d.trim_matches('\0')).to_string(),
                    v.trim_matches('\0').to_string(),
                ));
            }
        } else {
            while offset < body.len() && body.get(offset) != Some(&0) {
                offset += 1;
            }
            let description = id3_text::decode(encoding, &body, description_start, offset);
            offset += 1;
            if offset > body.len() {
                continue;
            }
            let value = id3_text::decode(encoding, &body, offset, body.len());
            if let (Some(d), Some(v)) = (description, value) {
                result.push((kt::trim(&d).to_string(), v.trim_matches('\0').to_string()));
            }
        }
    }
    result
}

/// Picard stores the recording MBID in UFID, whose owner is an exact namespace.
pub fn music_brainz_recording_ids(prefix: &[u8]) -> Vec<String> {
    let Some(tag) = parsed(prefix) else {
        return Vec::new();
    };
    tag.frames
        .iter()
        .filter(|f| f.id == "UFID")
        .filter_map(|frame| {
            let body = frame_text_body(frame, tag.version)?;
            let separator = body.iter().position(|&b| b == 0)?;
            if kt::decode_utf8(body.get(..separator)?) != "http://musicbrainz.org" {
                return None;
            }
            Some(
                kt::decode_utf8(body.get(separator + 1..)?)
                    .trim_end_matches('\0')
                    .to_string(),
            )
        })
        .collect()
}

/// The original-release year frame's text, honouring the version's frame id.
pub fn original_year_text(prefix: &[u8]) -> Option<String> {
    let tag = parsed(prefix)?;
    text(&tag, FRAME_ORIGINAL_V24).or_else(|| text(&tag, FRAME_ORIGINAL_V23))
}

/// The artist frame's values, for the comment mapping.
pub fn artist_values(prefix: &[u8]) -> Vec<String> {
    text_values(prefix, FRAME_ARTIST)
}

fn text(tag: &Id3RawTag, id: &str) -> Option<String> {
    text_in(tag.version, &tag.frames, id)
}

/// Strips the optional per-frame prefixes and undoes frame-level unsynchronisation; `None` for
/// compressed or encrypted frames.
fn frame_text_body(frame: &Id3RawFrame, version: Id3Version) -> Option<Vec<u8>> {
    let format = frame.flags[1];
    let mut start = 0usize;
    let mut unsynchronised = false;
    match version {
        Id3Version::V2_3 => {
            if format & 0x80 != 0 || format & 0x40 != 0 {
                return None; // compressed/encrypted
            }
            if format & 0x20 != 0 {
                start += 1; // grouping identity
            }
        }
        Id3Version::V2_4 => {
            if format & 0x08 != 0 || format & 0x04 != 0 {
                return None; // compressed/encrypted
            }
            if format & 0x40 != 0 {
                start += 1; // grouping identity
            }
            if format & 0x01 != 0 {
                start += 4; // data length indicator
            }
            unsynchronised = format & 0x02 != 0;
        }
    }
    if start > frame.body.len() {
        return None;
    }
    if unsynchronised {
        Some(id3_text::deunsynchronise(
            &frame.body,
            start,
            frame.body.len(),
        ))
    } else {
        frame.body.get(start..).map(<[u8]>::to_vec)
    }
}

/// True only for raw stream formats for which a leading ID3v2 tag is defined.
pub fn can_prepend_tag(data: &[u8]) -> bool {
    looks_like_mpeg_audio_frame(data) || looks_like_adts_frame(data)
}

/// Validates the fixed fields of an MPEG-1/2/2.5 audio frame header.
fn looks_like_mpeg_audio_frame(data: &[u8]) -> bool {
    let Some(&[first, second, third, _]) = data.get(..4).and_then(|s| <&[u8; 4]>::try_from(s).ok())
    else {
        return false;
    };
    if first != 0xFF || second & 0xE0 != 0xE0 {
        return false;
    }
    let version = (second >> 3) & 0x03;
    let layer = (second >> 1) & 0x03;
    let bitrate = (third >> 4) & 0x0F;
    let sample_rate = (third >> 2) & 0x03;
    version != 0x01 && layer != 0x00 && bitrate != 0x00 && bitrate != 0x0F && sample_rate != 0x03
}

/// Validates enough of ADTS's seven-byte fixed header to reject accidental sync words.
fn looks_like_adts_frame(data: &[u8]) -> bool {
    let Some(&[first, second, third, fourth, fifth, sixth, _]) =
        data.get(..7).and_then(|s| <&[u8; 7]>::try_from(s).ok())
    else {
        return false;
    };
    if first != 0xFF || second & 0xF6 != 0xF0 {
        return false;
    }
    if (third >> 2) & 0x0F == 0x0F {
        return false; // reserved sampling-frequency index
    }
    let frame_length =
        ((u32::from(fourth) & 0x03) << 11) | (u32::from(fifth) << 3) | (u32::from(sixth) >> 5);
    frame_length >= 7
}
