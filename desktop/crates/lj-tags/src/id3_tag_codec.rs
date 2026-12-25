// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3TagCodec.kt

//! MP3 (and ADTS AAC): an ID3v2 tag at the head of a raw audio stream.

use crate::id3_codec;
use crate::id3_model::Id3Version;
use crate::id3_reading;
use crate::id3_tags::{self, Id3Fields};
use crate::id3v1;
use crate::kt;
use crate::tag_io::Source;
use crate::tag_model::{CoverPicture, TagEdits, TagFormat, TagRefusal, TagSnapshot};
use crate::track_numbers;
use crate::write_plan::{self, OutputSegment, WritePlan};

/// Bytes read past the tag, enough to see which container it fronts.
const AFTER_TAG: i64 = 16;

/// How far past the tag the first audio frame may start; zero padding past a tag's end is common.
const AUDIO_WINDOW: i64 = 4096;

/// An ADTS header's fixed part, the longest header `can_prepend_tag` looks at.
const FRAME_HEADER: i64 = 7;

struct Head {
    prefix: Vec<u8>,
    tag_length: i32,
}

pub fn recognizes(head: &[u8]) -> bool {
    id3_codec::looks_like_tag(head) || id3_tags::can_prepend_tag(head)
}

pub fn identity_comments(source: &dyn Source) -> Option<Vec<(String, String)>> {
    let head = head(source)?;
    if refusal(&head).is_some() {
        return None;
    }
    if head.tag_length == 0 {
        return Some(Vec::new());
    }
    let mut out = id3_tags::user_texts(&head.prefix);
    out.extend(
        id3_tags::music_brainz_recording_ids(&head.prefix)
            .into_iter()
            .map(|id| ("MUSICBRAINZ_TRACKID".to_string(), id)),
    );
    // ID3 keeps the ISRC in its own text frame, not in a user text.
    out.extend(
        id3_tags::text_values(&head.prefix, "TSRC")
            .into_iter()
            .map(|v| ("ISRC".to_string(), v)),
    );
    Some(out)
}

fn head(source: &dyn Source) -> Option<Head> {
    let header = source.read(0, source.length().min(i64::from(id3_tags::HEADER_SIZE)))?;
    let Some(tag_length) = id3_tags::tag_length(&header) else {
        return Some(Head {
            prefix: header,
            tag_length: -1,
        });
    };
    // A tag that claims more bytes than the file holds is damaged; the header alone answers it.
    if i64::from(tag_length) > source.length() {
        return Some(Head {
            prefix: header,
            tag_length: -1,
        });
    }
    let wanted = source.length().min(i64::from(tag_length) + AFTER_TAG);
    Some(Head {
        prefix: source.read(0, wanted)?,
        tag_length,
    })
}

fn starts_with(data: &[u8], at: i32, text: &[u8]) -> bool {
    let Ok(at) = usize::try_from(at) else {
        return false;
    };
    data.get(at..at + text.len()) == Some(text)
}

fn refusal(head: &Head) -> Option<TagRefusal> {
    if head.tag_length < 0 {
        return Some(
            id3_tags::refusal_of(&head.prefix).map_or(TagRefusal::Truncated, TagRefusal::of),
        );
    }
    let t = head.tag_length;
    if t > 0
        && (starts_with(&head.prefix, t, b"fLaC")
            || starts_with(&head.prefix, t, b"OggS")
            || starts_with(&head.prefix, t + 4, b"ftyp"))
    {
        return Some(TagRefusal::Id3BeforeOtherContainer);
    }
    if let Some(reason) = id3_tags::refusal_of(&head.prefix) {
        return Some(TagRefusal::of(reason));
    }
    if t == 0 && !id3_tags::can_prepend_tag(&head.prefix) {
        return Some(TagRefusal::Id3NotTaggable);
    }
    None
}

/// The tags as the library takes them: of a tag the editor leaves alone, what can be read
/// ([`id3_reading`]), still refused.
pub fn read_first_values(source: &dyn Source) -> TagSnapshot {
    let tags = read(source);
    if tags.editable() {
        return tags;
    }
    id3_reading::read(source, tags)
}

pub fn read(source: &dyn Source) -> TagSnapshot {
    let Some(head) = head(source) else {
        return TagSnapshot::refused(TagFormat::Mp3, "none", TagRefusal::Truncated);
    };
    if let Some(reason) = refusal(&head) {
        return TagSnapshot::refused(TagFormat::Mp3, "ID3", reason);
    }
    let Some(tail) = tail(source, &head) else {
        return TagSnapshot::refused(TagFormat::Mp3, "ID3", TagRefusal::Truncated);
    };
    // Only once the tag itself is known good: a bad tag keeps its own refusal whatever the trailer.
    if !id3v1::can_migrate(&tail) {
        return TagSnapshot::refused(TagFormat::Mp3, "ID3", TagRefusal::Id3UnsupportedLegacyTag);
    }
    let Some(fields) = id3_tags::read_fields(&head.prefix, &tail) else {
        return if head.tag_length == 0 {
            TagSnapshot::new(TagFormat::Mp3, "none")
        } else {
            TagSnapshot::refused(TagFormat::Mp3, "ID3", TagRefusal::Id3MalformedFrames)
        };
    };
    let version = if head.tag_length == 0 {
        "none"
    } else if fields.version == Id3Version::V2_4 {
        "ID3v2.4"
    } else {
        "ID3v2.3"
    };
    snapshot(fields, version)
}

/// `fields` as the other formats give them.
pub(crate) fn snapshot(fields: Id3Fields, version: &str) -> TagSnapshot {
    TagSnapshot {
        title: fields.title,
        artist: fields.artist,
        album: fields.album,
        album_artist: fields.album_artist,
        genre: fields.genre,
        year: fields.year,
        track_number: track_numbers::parse(fields.track.as_deref()),
        track_total: total(fields.track.as_deref()),
        disc_number: track_numbers::parse(fields.disc.as_deref()),
        disc_total: total(fields.disc.as_deref()),
        lyrics: fields.lyrics,
        cover: fields.cover,
        other_pictures: fields.other_pictures,
        next_cover: fields.next_cover,
        pictures: fields.pictures,
        artists: fields.artists,
        original_dates: fields.original_dates,
        ..TagSnapshot::new(TagFormat::Mp3, version)
    }
}

pub fn read_cover(source: &dyn Source) -> Option<CoverPicture> {
    let head = head(source)?;
    if head.tag_length <= 0 || refusal(&head).is_some() {
        return None;
    }
    id3_tags::read_cover(&head.prefix)
}

/// Never mistake bytes inside the v2 tag for a legacy trailer.
fn tail(source: &dyn Source, head: &Head) -> Option<Vec<u8>> {
    let count = (source.length() - i64::from(head.tag_length.max(0)))
        .max(0)
        .min(id3v1::MAX_TRAILER_SIZE as i64);
    source.read(source.length() - count, count)
}

fn total(pair: Option<&str>) -> Option<i32> {
    let after = kt::substring_after(pair?, '/', "");
    if after.is_empty() {
        return None;
    }
    track_numbers::parse(Some(&after))
}

pub fn plan(source: &dyn Source, edits: &TagEdits) -> WritePlan {
    let normalized = edits.normalized();
    if normalized.is_empty() {
        return WritePlan::NoChange;
    }
    if let Some(refusal) = write_plan::edit_refusal(&normalized) {
        return WritePlan::Refused(refusal);
    }
    let Some(head) = head(source) else {
        return WritePlan::Refused(TagRefusal::Truncated);
    };
    if let Some(reason) = refusal(&head) {
        return WritePlan::Refused(reason);
    }
    let prefix: &[u8] = if head.tag_length > 0 {
        head.prefix
            .get(..head.tag_length as usize)
            .unwrap_or(&head.prefix)
    } else {
        &head.prefix
    };
    let Some(tail) = tail(source, &head) else {
        return WritePlan::Refused(TagRefusal::Truncated);
    };
    if !id3_tags::would_change(prefix, &normalized, &tail) {
        return WritePlan::NoChange;
    }
    // A write drops the trailer, so one whose fields cannot all be carried over first is refused.
    if !id3v1::can_migrate(&tail) {
        return WritePlan::Refused(TagRefusal::Id3UnsupportedLegacyTag);
    }
    if let Some(reason) = id3_tags::edit_refusal(prefix, &normalized) {
        return WritePlan::Refused(reason);
    }
    let Some(update) = id3_tags::build_update(prefix, &normalized, Id3Version::V2_3, &tail) else {
        return WritePlan::Refused(
            id3_tags::refusal_of(prefix).map_or(TagRefusal::Id3TagTooLarge, TagRefusal::of),
        );
    };

    let length = source.length();
    let replaced = i64::from(update.replaced_length);
    let mut trailer = id3_tags::dropped_trailer_length(&tail, &normalized) as i64;
    // "TAG" 128 bytes from the end of a file that is almost all tag is a coincidence, not a trailer.
    if length - trailer < replaced {
        trailer = 0;
    }
    let audio_length = length - trailer - replaced;
    if update.is_same_length() {
        let Some(old) = source.read(0, replaced) else {
            return WritePlan::Refused(TagRefusal::Truncated);
        };
        write_plan::patch_or_no_change(
            0,
            &old,
            &update.tag,
            update.tag.len() as i64 + audio_length,
            length,
        )
    } else {
        // Moving what follows the tag is only safe for a raw MPEG or ADTS stream.
        if !audio_follows(source, replaced) {
            return WritePlan::Refused(TagRefusal::Id3UnknownAudio);
        }
        WritePlan::StreamingRewrite(vec![
            OutputSegment::Bytes(update.tag),
            OutputSegment::Copy {
                source_offset: replaced,
                length: audio_length,
            },
        ])
    }
}

/// An MPEG audio or ADTS frame header at the first non-zero byte within `AUDIO_WINDOW` of `offset`.
fn audio_follows(source: &dyn Source, offset: i64) -> bool {
    let count = (source.length() - offset).min(AUDIO_WINDOW + FRAME_HEADER);
    if count <= 0 {
        return false;
    }
    let Some(window) = source.read(offset, count) else {
        return false;
    };
    match window.iter().position(|&b| b != 0) {
        Some(first) if (first as i64) < AUDIO_WINDOW => id3_tags::can_prepend_tag(&window[first..]),
        _ => false,
    }
}

/// CRC-32 over exactly the bytes no edit may change (the audio); `None` when unreadable.
pub fn audio_digest(source: &dyn Source) -> Option<i64> {
    let head = head(source)?;
    let start = i64::from(head.tag_length.max(0));
    let length = source.length();
    let tail_size = length.min(id3v1::MAX_TRAILER_SIZE as i64);
    let tail = source.read(length - tail_size, tail_size)?;
    let end = Some(length - id3v1::trailer_length(&tail) as i64)
        .filter(|&e| e >= start)
        .unwrap_or(length);
    write_plan::crc32_range(source, start, end - start)
}

/// An identity for everything the editor does not own, in file order.
pub fn inventory(source: &dyn Source) -> Vec<String> {
    let Some(head) = head(source) else {
        return Vec::new();
    };
    let Some(tail) = tail(source, &head) else {
        return Vec::new();
    };
    id3_tags::read_fields(&head.prefix, &tail)
        .map(|f| f.unmanaged)
        .unwrap_or_default()
}
