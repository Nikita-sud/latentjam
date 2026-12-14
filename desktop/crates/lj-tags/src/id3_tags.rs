// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3Tags.kt

//! Reads and rewrites the ID3v2 tag at the head of a file. Frames this codec does not manage are
//! copied to the output byte for byte, in their original order; a tag that cannot be fully
//! accounted for is refused rather than partially rewritten.

use crate::checksums::Crc32;
use crate::id3_codec;
use crate::id3_model::{
    Id3Parse, Id3RawFrame, Id3RawTag, Id3Refusal, Id3TagInfo, Id3TagUpdate, Id3Version,
};
use crate::id3_text;
use crate::id3v1;
use crate::kt;
use crate::pictures::{CoverTarget, FlacPicture};
use crate::tag_facts;
use crate::tag_model::{
    CoverEdit, CoverInfo, CoverPicture, CreditedArtists, OriginalDate, OriginalDates, TagEdits,
    TagNumbers, TagRefusal,
};
use crate::tag_values::JoinedValues;
use crate::tag_verification::{GENRE_ENTRY, LYRICS_ENTRY, ORIGINAL_ENTRY};
use crate::track_numbers;
use crate::write_plan::SPARE_BYTES;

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
const GENRE_DESCRIPTION: &str = "GENRE";

/// Slack left at the end of a tag this codec creates or grows.
const PADDING: i64 = SPARE_BYTES as i64;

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

/// Every field the editor shows, plus what verification needs, from one parse.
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
    /// "ID:crc32(body)" of every frame the editor does not own, in file order (pictures excluded).
    pub unmanaged: Vec<String>,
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
    let lyrics_index = lyrics_target_index(version, &frames);
    let lyrics_target = lyrics_index.map(|i| &frames[i]);
    let managed_ids = [
        FRAME_TITLE,
        FRAME_ARTIST,
        FRAME_ALBUM,
        FRAME_ALBUM_ARTIST,
        FRAME_GENRE,
        FRAME_YEAR_V23,
        FRAME_YEAR_V24,
        FRAME_TRACK,
        FRAME_DISC,
    ];
    // Lyrics frames besides the one the editor shows go when the lyrics are removed, and
    // TXXX:GENRE copies when the genre is edited; both stay visible to verification.
    let unmanaged: Vec<String> = frames
        .iter()
        .enumerate()
        .filter(|&(index, frame)| {
            !(managed_ids.contains(&frame.id.as_str())
                || frame.id == FRAME_PICTURE
                || Some(index) == lyrics_index
                || is_artists_frame(version, frame))
        })
        .map(|(_, frame)| {
            let entry = format!("{}:{}", frame.id, Crc32::of(&frame.body));
            if frame.id == FRAME_LYRICS {
                format!("{LYRICS_ENTRY}{entry}")
            } else if is_genre_frame(version, frame) {
                format!("{GENRE_ENTRY}{entry}")
            } else if is_original_frame(&frame.id) || original_user_text(version, frame).is_some() {
                format!("{ORIGINAL_ENTRY}{entry}")
            } else {
                entry
            }
        })
        .collect();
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
        unmanaged,
    })
}

/// The lyrics frame the editor shows: the first non-blank USLT, else the first USLT.
fn lyrics_target_index(version: Id3Version, frames: &[Id3RawFrame]) -> Option<usize> {
    let candidates: Vec<usize> = frames
        .iter()
        .enumerate()
        .filter(|(_, f)| f.id == FRAME_LYRICS)
        .map(|(i, _)| i)
        .collect();
    candidates
        .iter()
        .copied()
        .find(|&i| lyrics_parts(version, &frames[i]).is_some_and(|p| !kt::is_blank(&p.text)))
        .or(candidates.first().copied())
}

/// How many trailing bytes of ID3v1 a rewrite with `edits` would drop from a file whose tail is
/// `tail`. Always zero for an empty `edits`.
pub fn dropped_trailer_length(tail: &[u8], edits: &TagEdits) -> usize {
    if edits.is_empty() {
        0
    } else {
        id3v1::trailer_length(tail)
    }
}

/// False when `edits` would leave every frame exactly as it is (a "same values" save), the fields
/// only the ID3v1 trailer in `tail` holds included.
pub fn would_change(prefix: &[u8], edits: &TagEdits, tail: &[u8]) -> bool {
    let tag = match id3_codec::parse(prefix) {
        Id3Parse::Refused(_) => return true,
        Id3Parse::Parsed(tag) => Some(tag),
        Id3Parse::Absent => None,
    };
    let version = tag.as_ref().map_or(Id3Version::V2_3, |t| t.version);
    let before = with_legacy(tail, version, tag.map(|t| t.frames).unwrap_or_default());
    let after = apply_edits(version, &before, edits);
    before != after
}

/// Builds a replacement tag from the leading bytes of a file. `prefix` must contain at least the
/// whole existing tag. `None` when the tag cannot be rewritten safely; [`refusal_of`] says why.
/// When there is no tag yet, one is created at `new_tag_version` only in front of MPEG audio or ADTS.
pub fn build_update(
    prefix: &[u8],
    edits: &TagEdits,
    new_tag_version: Id3Version,
    tail: &[u8],
) -> Option<Id3TagUpdate> {
    // Legacy fields must be migrated before the caller removes the trailer.
    if !edits.is_empty() && !id3v1::can_migrate(tail) {
        return None;
    }
    match id3_codec::parse(prefix) {
        Id3Parse::Refused(_) => None,
        Id3Parse::Parsed(tag) => {
            if edits.is_empty() {
                // Preserves extended headers, footers, non-canonical sizes and every padding byte.
                Some(Id3TagUpdate {
                    tag: prefix.get(..tag.total_length as usize)?.to_vec(),
                    replaced_length: tag.total_length,
                })
            } else if erases_unreadable_number_in(tag.version, &tag.frames, edits) {
                None
            } else {
                let migrated = id3v1::migrate(tail, tag.version, &tag.frames)?;
                let frames = apply_edits(tag.version, &migrated, edits);
                let needed =
                    i64::from(id3_codec::HEADER_SIZE) + id3_codec::frame_bytes_length(&frames);
                // Keep the original footprint whenever the new frames still fit.
                let total = if needed <= i64::from(tag.total_length) {
                    i64::from(tag.total_length)
                } else {
                    needed + PADDING
                };
                let experimental = tag.header_flags & id3_codec::FLAG_EXPERIMENTAL != 0;
                id3_codec::serialize(tag.version, experimental, &frames, total).map(|bytes| {
                    Id3TagUpdate {
                        tag: bytes,
                        replaced_length: tag.total_length,
                    }
                })
            }
        }
        Id3Parse::Absent => {
            if !can_prepend_tag(prefix) {
                None
            } else if edits.is_empty() {
                Some(Id3TagUpdate {
                    tag: prefix.to_vec(),
                    replaced_length: prefix.len() as i32,
                })
            } else {
                let migrated = id3v1::migrate(tail, new_tag_version, &[])?;
                let frames = apply_edits(new_tag_version, &migrated, edits);
                let total = i64::from(id3_codec::HEADER_SIZE)
                    + id3_codec::frame_bytes_length(&frames)
                    + PADDING;
                id3_codec::serialize(new_tag_version, false, &frames, total).map(|bytes| {
                    Id3TagUpdate {
                        tag: bytes,
                        replaced_length: 0,
                    }
                })
            }
        }
    }
}

/// Whole file in, whole file out; `None` when the tag cannot be rewritten safely. An edit that
/// changes anything also drops the ID3v1 trailer.
pub fn update_tag(
    original: &[u8],
    edits: &TagEdits,
    new_tag_version: Id3Version,
) -> Option<Vec<u8>> {
    let old_length = tag_length(original)?;
    let size = original.len();
    let from = (old_length.max(0) as usize)
        .min(size)
        .max(size.saturating_sub(id3v1::MAX_TRAILER_SIZE));
    let tail = original.get(from..)?;
    let update = build_update(original, edits, new_tag_version, tail)?;
    // A trailer that would reach back into the tag just rebuilt is a false positive.
    let replaced = update.replaced_length as usize;
    let keep_until = size
        .checked_sub(dropped_trailer_length(original, edits))
        .filter(|&k| k >= replaced)
        .unwrap_or(size);
    let mut out = update.tag;
    out.extend_from_slice(original.get(replaced..keep_until)?);
    Some(out)
}

/// Applies `edits` to `frames`, preserving everything else in place.
fn apply_edits(version: Id3Version, frames: &[Id3RawFrame], edits: &TagEdits) -> Vec<Id3RawFrame> {
    let mut result = frames.to_vec();
    result = set_text(
        version,
        &result,
        FRAME_TITLE,
        edits.title.as_deref(),
        &[],
        false,
    );
    result = set_text(
        version,
        &result,
        FRAME_ARTIST,
        edits.artist.as_deref(),
        &[],
        false,
    );
    if let Some(artist) = &edits.artist {
        result = set_credited_artists(version, &result, artist);
    }
    result = set_text(
        version,
        &result,
        FRAME_ALBUM,
        edits.album.as_deref(),
        &[],
        false,
    );
    result = set_text(
        version,
        &result,
        FRAME_ALBUM_ARTIST,
        edits.album_artist.as_deref(),
        &[],
        false,
    );
    result = set_text(
        version,
        &result,
        FRAME_GENRE,
        edits.genre.as_deref(),
        &[],
        true,
    );
    if edits.genre.is_some() {
        result.retain(|f| !is_genre_frame(version, f));
    }

    let (year_frame, stale_year) = if version == Id3Version::V2_4 {
        (FRAME_YEAR_V24, FRAME_YEAR_V23)
    } else {
        (FRAME_YEAR_V23, FRAME_YEAR_V24)
    };
    let old_year = year_in(version, &result);
    let new_year = edits.year.as_deref().map(|y| normalise_year(y, version));
    // Drop the other version's year frame so the file cannot carry two years that disagree.
    result = set_text(
        version,
        &result,
        year_frame,
        new_year.as_deref(),
        &[stale_year],
        false,
    );
    if edits.original_follows_year {
        result = move_original_dates(version, &result, old_year.as_deref(), new_year.as_deref());
    }
    let track = compose_number(
        text_in(version, &result, FRAME_TRACK).as_deref(),
        edits.track_number.as_deref(),
        edits.track_total.as_deref(),
    );
    result = set_text(version, &result, FRAME_TRACK, track.as_deref(), &[], false);
    let disc = compose_number(
        text_in(version, &result, FRAME_DISC).as_deref(),
        edits.disc_number.as_deref(),
        edits.disc_total.as_deref(),
    );
    result = set_text(version, &result, FRAME_DISC, disc.as_deref(), &[], false);
    if let Some(lyrics) = &edits.lyrics {
        result = set_lyrics(version, &result, kt::trim(lyrics));
    }
    set_cover(version, &result, &edits.cover)
}

/// Rewrites, in place, every original-date frame that said the same year as `old_year`.
fn move_original_dates(
    version: Id3Version,
    frames: &[Id3RawFrame],
    old_year: Option<&str>,
    new_year: Option<&str>,
) -> Vec<Id3RawFrame> {
    frames
        .iter()
        .map(|frame| {
            let Some(date) = original_date_in(version, frame) else {
                return frame.clone();
            };
            let Some(moved) = OriginalDates::moved(&date, old_year, new_year) else {
                return frame.clone();
            };
            if frame.id == FRAME_USER_TEXT {
                match user_text_parts(version, frame) {
                    Some((description, _)) => user_text_frame(version, &description, &moved),
                    None => frame.clone(),
                }
            } else {
                new_text_frame(version, &frame.id, &moved)
            }
        })
        .collect()
}

/// The "n/total" text for TRCK/TPOS: `None` leaves the frame alone, "" removes it.
pub fn compose_number(
    current: Option<&str>,
    number: Option<&str>,
    total: Option<&str>,
) -> Option<String> {
    if number.is_none() && total.is_none() {
        return None;
    }
    let current_number = track_numbers::parse(current);
    let current_total = current.and_then(|c| {
        let after = kt::substring_after(c, '/', "");
        if after.is_empty() {
            None
        } else {
            track_numbers::parse(Some(&after))
        }
    });
    let n = match number {
        None => current_number,
        Some(v) => TagNumbers::strict(v),
    };
    let t = match total {
        None => current_total,
        Some(v) => TagNumbers::strict(v),
    };
    Some(match (n, t) {
        _ if current.is_some()
            && (n.is_some() || t.is_some())
            && n == current_number
            && t == current_total =>
        {
            current.unwrap_or_default().to_string()
        }
        (None, None) => String::new(),
        (None, Some(t)) => format!("0/{t}"),
        (Some(n), None) => format!("{n}"),
        (Some(n), Some(t)) => format!("{n}/{t}"),
    })
}

/// True when `edits` change a total but not its number, and the number beside it is text no
/// reader takes as one: [`compose_number`] would erase it.
fn erases_unreadable_number_in(
    version: Id3Version,
    frames: &[Id3RawFrame],
    edits: &TagEdits,
) -> bool {
    erases_unreadable_number(
        text_in(version, frames, FRAME_TRACK).as_deref(),
        edits.track_number.as_deref(),
        edits.track_total.as_deref(),
    ) || erases_unreadable_number(
        text_in(version, frames, FRAME_DISC).as_deref(),
        edits.disc_number.as_deref(),
        edits.disc_total.as_deref(),
    )
}

fn erases_unreadable_number(
    current: Option<&str>,
    number: Option<&str>,
    total: Option<&str>,
) -> bool {
    let Some(current) = current else {
        return false;
    };
    if number.is_some() || total.is_none() {
        return false;
    }
    let written = kt::trim(kt::substring_before(current, '/'));
    // Blank and zero are no number at all; there is nothing to lose.
    written.chars().any(|c| c != '0') && track_numbers::parse(Some(current)).is_none()
}

/// Why `edits` cannot be applied to the tag in `prefix` although the tag itself is fine.
pub fn edit_refusal(prefix: &[u8], edits: &TagEdits) -> Option<TagRefusal> {
    let tag = parsed(prefix)?;
    erases_unreadable_number_in(tag.version, &tag.frames, edits)
        .then_some(TagRefusal::UnreadableNumber)
}

/// Rewrites `TXXX:ARTISTS` from a new display credit, only when the file already credits names.
fn set_credited_artists(
    version: Id3Version,
    frames: &[Id3RawFrame],
    artist: &str,
) -> Vec<Id3RawFrame> {
    if credited_names(version, frames).is_empty() {
        return frames.to_vec();
    }
    let first = frames.iter().position(|f| is_artists_frame(version, f));
    let names = CreditedArtists::from_display(artist);
    let mut out = Vec::with_capacity(frames.len());
    for (index, frame) in frames.iter().enumerate() {
        if Some(index) == first && !names.is_empty() {
            let separator = if version == Id3Version::V2_4 {
                "\0"
            } else {
                "; "
            };
            out.push(user_text_frame(
                version,
                ARTISTS_DESCRIPTION,
                &names.join(separator),
            ));
        } else if is_artists_frame(version, frame) {
            // dropped
        } else {
            out.push(frame.clone());
        }
    }
    out
}

/// `TXXX:GENRE`, which the library reads alongside `TCON`; a genre edit removes it.
fn is_genre_frame(version: Id3Version, frame: &Id3RawFrame) -> bool {
    frame.id == FRAME_USER_TEXT
        && user_text_parts(version, frame)
            .is_some_and(|(description, _)| kt::equals_ignore_case(&description, GENRE_DESCRIPTION))
}

fn user_text_frame(version: Id3Version, description: &str, value: &str) -> Id3RawFrame {
    // A NUL in the description would be read back as its own terminator. The value is left alone:
    // TXXX:ARTISTS deliberately NUL-joins its names on ID3v2.4.
    let clean_description = description.replace('\0', "");
    let encoding = choose_encoding(version, &[&clean_description, value]);
    let mut body = vec![encoding];
    body.extend(encode_text(encoding, &clean_description));
    body.extend_from_slice(terminator(encoding));
    body.extend(encode_text(encoding, value));
    Id3RawFrame::new(FRAME_USER_TEXT, body)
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
    language: String,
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

/// Replaces the lyrics frame the editor shows, keeping its language and descriptor. "" removes
/// every USLT. A target that already holds exactly `lyrics` is left byte for byte as it is.
fn set_lyrics(version: Id3Version, frames: &[Id3RawFrame], lyrics: &str) -> Vec<Id3RawFrame> {
    let target = lyrics_target_index(version, frames);
    if lyrics.is_empty() {
        return frames
            .iter()
            .filter(|f| f.id != FRAME_LYRICS)
            .cloned()
            .collect();
    }
    let parts = target.and_then(|i| lyrics_parts(version, &frames[i]));
    if let Some(p) = &parts {
        if kt::trim(&p.text) == lyrics {
            return frames.to_vec();
        }
    }
    let language = parts
        .as_ref()
        .map_or_else(|| "XXX".to_string(), |p| p.language.clone());
    // An embedded NUL in either string would be read back as its own terminator.
    let descriptor = parts
        .as_ref()
        .map_or_else(String::new, |p| p.descriptor.clone())
        .replace('\0', "");
    let clean_lyrics = lyrics.replace('\0', "");
    let encoding = choose_encoding(version, &[&descriptor, &clean_lyrics]);
    let mut body = vec![encoding];
    body.extend(language_bytes(&language));
    body.extend(encode_text(encoding, &descriptor));
    body.extend_from_slice(terminator(encoding));
    body.extend(encode_text(encoding, &clean_lyrics));
    let frame = Id3RawFrame::new(FRAME_LYRICS, body);
    let mut out = frames.to_vec();
    match target {
        None => out.push(frame),
        Some(i) => out[i] = frame,
    }
    out
}

/// Kotlin's `ByteArray(3) { language[it].code.toByte() }`: the low byte of each of three units.
fn language_bytes(language: &str) -> Vec<u8> {
    language.encode_utf16().take(3).map(|u| u as u8).collect()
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
    /// Encoding byte, description and its terminator, exactly as stored.
    description_bytes: Vec<u8>,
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
    let mut description_bytes = vec![encoding];
    description_bytes.extend_from_slice(body.get(p..data_start)?);
    Some(PictureFrame {
        index,
        kind,
        mime,
        description_bytes,
        data: body.get(data_start..)?.to_vec(),
    })
}

fn cover_target(version: Id3Version, frames: &[Id3RawFrame]) -> Option<PictureFrame> {
    let mut pictures = pictures(version, frames);
    let types: Vec<i32> = pictures.iter().map(|p| p.kind).collect();
    let index = CoverTarget::index(&types)?;
    (index < pictures.len()).then(|| pictures.swap_remove(index))
}

fn set_cover(version: Id3Version, frames: &[Id3RawFrame], edit: &CoverEdit) -> Vec<Id3RawFrame> {
    if *edit == CoverEdit::Keep {
        return frames.to_vec();
    }
    let target = cover_target(version, frames);
    match edit {
        CoverEdit::Keep => frames.to_vec(),
        CoverEdit::Remove => match target {
            None => frames.to_vec(),
            Some(t) => frames
                .iter()
                .enumerate()
                .filter(|&(i, _)| i != t.index)
                .map(|(_, f)| f.clone())
                .collect(),
        },
        CoverEdit::Replace { bytes, mime } => {
            let description = target
                .as_ref()
                .map_or_else(|| vec![0, 0], |t| t.description_bytes.clone());
            let mut body = vec![description[0]];
            body.extend(mime.encode_utf16().map(|u| u as u8));
            body.extend_from_slice(&[0, FlacPicture::FRONT_COVER as u8]);
            body.extend_from_slice(&description[1..]);
            body.extend_from_slice(bytes);
            let frame = Id3RawFrame::new(FRAME_PICTURE, body);
            let mut out = frames.to_vec();
            match target {
                None => out.push(frame),
                Some(t) => out[t.index] = frame,
            }
            out
        }
    }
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

/// A text frame holding `values` as ID3v2.4 separates them, with a NUL.
fn values_frame(id: &str, values: &[String]) -> Id3RawFrame {
    let text = values.join("\0");
    let encoding = choose_encoding(Id3Version::V2_4, &[&text]);
    let mut body = vec![encoding];
    body.extend(encode_text(encoding, &text));
    Id3RawFrame::new(id, body)
}

/// Sets, replaces or removes a text frame. `None` leaves the frame alone, "" removes it, duplicate
/// frames with the same ID collapse into the single new one, and every ID in `also_remove` goes.
fn set_text(
    version: Id3Version,
    frames: &[Id3RawFrame],
    id: &str,
    value: Option<&str>,
    also_remove: &[&str],
    several_values: bool,
) -> Vec<Id3RawFrame> {
    let Some(value) = value else {
        return frames.to_vec();
    };
    let is_doomed = |f: &Id3RawFrame| f.id == id || also_remove.contains(&f.id.as_str());
    let existing = frames.iter().find(|f| f.id == id);
    let values = existing
        .filter(|f| {
            several_values && version == Id3Version::V2_4 && values_in(version, f).len() > 1
        })
        .and_then(|_| JoinedValues::of(value));
    let written = || match &values {
        Some(v) => values_frame(id, v),
        None => new_text_frame(version, id, value),
    };
    // A frame that already says exactly this stays as it is.
    let same = existing.filter(|f| {
        !value.is_empty()
            && text_in(version, std::slice::from_ref(*f), id).as_deref() == Some(value)
    });
    let mut out = Vec::with_capacity(frames.len() + 1);
    let mut placed = false;
    for frame in frames {
        if !is_doomed(frame) {
            out.push(frame.clone());
            continue;
        }
        if frame.id == id && !placed && !value.is_empty() {
            out.push(same.cloned().unwrap_or_else(written));
            placed = true;
        }
        // Every other match is dropped.
    }
    if !placed && !value.is_empty() {
        out.push(written());
    }
    out
}

/// New frames get clean flags: no grouping, compression or encryption.
fn new_text_frame(version: Id3Version, id: &str, value: &str) -> Id3RawFrame {
    Id3RawFrame::new(id, id3_text::encode_text_frame_body(value, version))
}

/// TYER is defined as exactly four characters, so on ID3v2.3 a fuller timestamp is narrowed to
/// its leading year. TDRC on 2.4 takes it whole.
fn normalise_year(value: &str, version: Id3Version) -> String {
    if version == Id3Version::V2_4 || kt::len16(value) <= 4 {
        return value.to_string();
    }
    let head = kt::take16(value, 4);
    if head.chars().all(|c| c.is_ascii_digit()) {
        head
    } else {
        value.to_string()
    }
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
