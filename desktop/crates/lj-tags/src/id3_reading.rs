// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The tag of an MP3 file the editor leaves alone ([`crate::id3_tag_codec`] refuses it), for
//! readers that change nothing: ID3v2.2, a tag unsynchronised as a whole, one with damaged frames
//! or cut short, one in front of a FLAC, Ogg or MP4 file, and one beside an ID3v1 trailer that no
//! edit could carry over.
//!
//! What can be read is written out anew as a plain ID3v2.3 or ID3v2.4 tag in memory, which the
//! usual readers then take. Nothing here is ever written to a file.

use crate::embedded_lyrics::{self, Lyrics};
use crate::id3_codec::{self, FLAG_EXTENDED_HEADER, FLAG_FOOTER, FLAG_UNSYNCHRONISED, FOOTER_SIZE};
use crate::id3_model::{Id3RawFrame, Id3Version};
use crate::id3_tag_codec;
use crate::id3_tags;
use crate::id3_text;
use crate::id3v1;
use crate::tag_codec::{self, Codec};
use crate::tag_io::Source;
use crate::tag_model::{CoverPicture, TagSnapshot};

const HEADER: i64 = id3_codec::HEADER_SIZE as i64;

/// ID3v2.2's header bit for a compression nobody defined.
const FLAG_COMPRESSED_V22: u8 = 0x40;

/// Frames looked at; a real tag has a few dozen, a corrupt one must not loop.
const MAX_FRAMES: usize = 4_096;

/// The frames of ID3v2.2 the library knows, by their later names. A picture is written otherwise
/// too ([`picture`]).
const LATER_NAMES: [(&[u8; 3], &str); 11] = [
    (b"TT2", "TIT2"),
    (b"TP1", "TPE1"),
    (b"TP2", "TPE2"),
    (b"TAL", "TALB"),
    (b"TCO", "TCON"),
    (b"TRK", "TRCK"),
    (b"TPA", "TPOS"),
    (b"TYE", "TYER"),
    (b"TOR", "TORY"),
    (b"TXX", "TXXX"),
    (b"ULT", "USLT"),
];

/// The tag at the head of a file, written out anew, and where in the file it ends.
struct Tag {
    prefix: Vec<u8>,
    end: i64,
}

/// `refused`, what the codec said of the file, with the fields that can be read all the same. It
/// stays refused.
pub fn read(source: &dyn Source, refused: TagSnapshot) -> TagSnapshot {
    let (prefix, end) = match tag(source) {
        Some(tag) => (tag.prefix, tag.end),
        None => {
            let head = source.read(0, source.length().min(HEADER));
            (head.unwrap_or_default(), 0)
        }
    };
    // The last trailer alone: what stands before it is why the file was refused, or sound.
    let trailer = id3v1::TRAILER_SIZE as i64;
    let tail = if source.length() - end >= trailer {
        source.read(source.length() - trailer, trailer)
    } else {
        None
    };
    let own = id3_tags::read_fields(&prefix, &tail.unwrap_or_default())
        .map(|fields| id3_tag_codec::snapshot(fields, &refused.version));
    let own = match (own, behind(source, end)) {
        (Some(own), Some((codec, inner))) => filled(own, codec.read_first_values(&inner)),
        (Some(own), None) => own,
        (None, _) => return refused,
    };
    TagSnapshot {
        refusal: refused.refusal,
        ..own
    }
}

/// The cover of such a file, at most `max_bytes` long.
pub fn read_cover(source: &dyn Source, max_bytes: i32) -> Option<CoverPicture> {
    let tag = tag(source)?;
    match id3_tags::read_cover(&tag.prefix) {
        Some(cover) => tag_codec::offered(cover, max_bytes),
        None => tag_codec::read_cover_inner(&behind(source, tag.end)?.1, max_bytes),
    }
}

/// The lyrics of such a file.
pub fn read_lyrics(source: &dyn Source) -> Option<Lyrics> {
    let tag = tag(source)?;
    id3_tags::lyrics(&tag.prefix)
        .and_then(|l| embedded_lyrics::parse(&l))
        .or_else(|| embedded_lyrics::read_inner(&behind(source, tag.end)?.1))
}

/// `None` when there is no ID3v2 tag, or its header says nothing of where it ends.
fn tag(source: &dyn Source) -> Option<Tag> {
    let header = source.read(0, HEADER)?;
    if !id3_codec::looks_like_tag(&header) || *header.get(4)? == 0xFF {
        return None;
    }
    let (major, flags) = (*header.get(3)?, *header.get(5)?);
    let version = match major {
        2 if flags & FLAG_COMPRESSED_V22 == 0 => Id3Version::V2_3,
        _ => Id3Version::of(major)?,
    };
    // A tag cut short is read as far as it goes.
    let size = i64::from(id3_codec::read_syncsafe(&header, 6)?).min(source.length() - HEADER);
    let mut body = source.read(HEADER, size)?;
    // From ID3v2.4 on each frame tells for itself whether it is unsynchronised.
    if version == Id3Version::V2_3 && flags & FLAG_UNSYNCHRONISED != 0 {
        body = id3_text::deunsynchronise(&body, 0, body.len());
    }
    let start = if major > 2 && flags & FLAG_EXTENDED_HEADER != 0 {
        after_extended_header(&body, version)
    } else {
        0
    };
    let mut frames = frames(body.get(start..)?, major, version);
    if version == Id3Version::V2_4 && flags & FLAG_UNSYNCHRONISED != 0 {
        // Or only the tag says it, of all its frames; true of those that can be.
        for frame in frames.iter_mut().filter(|f| may_be_unsynchronised(&f.body)) {
            frame.flags[1] |= FRAME_UNSYNCHRONISED;
        }
    }
    let length = HEADER + id3_codec::frame_bytes_length(&frames);
    let footer = if major == 4 && flags & FLAG_FOOTER != 0 {
        i64::from(FOOTER_SIZE)
    } else {
        0
    };
    Some(Tag {
        prefix: id3_codec::serialize(version, false, &frames, length)?,
        end: HEADER + size + footer,
    })
}

/// ID3v2.4's flag of a single frame.
const FRAME_UNSYNCHRONISED: u8 = 0x02;

/// Whether unsynchronisation could have left `body`: no 0xFF at its end or before three set bits.
fn may_be_unsynchronised(body: &[u8]) -> bool {
    body.last() != Some(&0xFF) && !body.windows(2).any(|w| w[0] == 0xFF && w[1] >= 0xE0)
}

/// Where the frames begin in `body`: at its start when the extended header makes no sense.
fn after_extended_header(body: &[u8], version: Id3Version) -> usize {
    let size = match version {
        // The size of ID3v2.3 leaves out its own four bytes.
        Id3Version::V2_3 => id3_codec::read_u32_be(body, 0).map(|size| size + 4),
        Id3Version::V2_4 => id3_codec::read_syncsafe(body, 0).map(i64::from),
    };
    size.and_then(|size| usize::try_from(size).ok())
        .filter(|&size| size <= body.len())
        .unwrap_or(0)
}

/// The frames of `body` up to the first that is damaged, those of ID3v2.2 under their later names.
fn frames(body: &[u8], major: u8, version: Id3Version) -> Vec<Id3RawFrame> {
    let (id_length, header) = if major == 2 { (3, 6) } else { (4, 10) };
    let mut out = Vec::new();
    let mut rest = body;
    for _ in 0..MAX_FRAMES {
        if rest.len() < header || !begins_frame(rest, id_length) {
            break;
        }
        let Some((size, certain)) = frame_size(rest, id_length, header, major) else {
            break;
        };
        let content = &rest[header..header + size];
        let frame = if major == 2 {
            later_frame(&rest[..id_length], content)
        } else {
            Some(Id3RawFrame {
                id: rest[..id_length].iter().map(|&b| char::from(b)).collect(),
                flags: [rest[8], rest[9]],
                body: content.to_vec(),
            })
        };
        out.extend(frame.filter(|f| certain || is_one_text(f, version)));
        if !certain {
            break;
        }
        rest = &rest[header + size..];
    }
    out
}

/// The size of the frame `rest` begins with, and whether something that may follow a frame stands
/// behind it. Some tools write the size of one version into a tag of the other, so of the two
/// readings the one that leads to such a place is taken; `None` when neither fits in the tag.
fn frame_size(rest: &[u8], id_length: usize, header: usize, major: u8) -> Option<(usize, bool)> {
    let plain = match major {
        2 => {
            let b = rest.get(3..6)?;
            Some(i64::from(u32::from_be_bytes([0, b[0], b[1], b[2]])))
        }
        _ => id3_codec::read_u32_be(rest, 4),
    };
    let syncsafe = id3_codec::read_syncsafe(rest, 4).map(i64::from);
    let readings = match major {
        2 => [plain, None],
        3 => [plain, syncsafe],
        _ => [syncsafe, plain],
    };
    let sizes: Vec<usize> = (readings.into_iter().flatten())
        .filter_map(|size| usize::try_from(size).ok())
        .filter(|&size| size <= rest.len() - header)
        .collect();
    let after = |size: usize| &rest[header + size..];
    let ends_well =
        |&size: &usize| begins_frame(after(size), id_length) || after(size).iter().all(|&b| b == 0);
    // Padding that is not all zero.
    let ends = |&size: &usize| after(size).first() == Some(&0);
    let found = sizes.iter().copied().find(ends_well);
    match found.or_else(|| sizes.iter().copied().find(ends)) {
        Some(size) => Some((size, true)),
        None => sizes.first().map(|&size| (size, false)),
    }
}

fn begins_frame(at: &[u8], id_length: usize) -> bool {
    at.get(..id_length).is_some_and(|id| {
        id.iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    })
}

/// Whether `frame` is a text of one value. A size that is too large takes the next frames into the
/// text, and these are never without a zero.
fn is_one_text(frame: &Id3RawFrame, version: Id3Version) -> bool {
    if !frame.id.starts_with('T') || frame.flags != [0, 0] {
        return false;
    }
    let Some(&encoding) = frame.body.first() else {
        return false;
    };
    let known = encoding <= id3_text::UTF_16_WITH_BOM || version == Id3Version::V2_4;
    let text = id3_text::decode(encoding, &frame.body, 1, frame.body.len());
    known && text.is_some_and(|t| !t.trim_end_matches('\0').contains('\0'))
}

/// A frame of ID3v2.2 as ID3v2.3 has it; `None` for one the library has no use for.
fn later_frame(id: &[u8], body: &[u8]) -> Option<Id3RawFrame> {
    if id == b"PIC" {
        return picture(body);
    }
    let (_, later) = LATER_NAMES.iter().find(|(old, _)| old.as_slice() == id)?;
    Some(Id3RawFrame::new(later, body.to_vec()))
}

/// ID3v2.2 names the kind of a picture with three letters, where later versions have a MIME type.
fn picture(body: &[u8]) -> Option<Id3RawFrame> {
    let (&encoding, rest) = body.split_first()?;
    let kind = rest.get(..3)?;
    let mime: &[u8] = match kind.to_ascii_uppercase().as_slice() {
        b"PNG" => b"image/png",
        b"JPG" => b"image/jpeg",
        // A link to a picture elsewhere.
        b"-->" => return None,
        _ => b"image/",
    };
    let mut later = vec![encoding];
    later.extend_from_slice(mime);
    later.push(0);
    later.extend_from_slice(rest.get(3..)?);
    Some(Id3RawFrame::new("APIC", later))
}

/// The FLAC, Ogg or MP4 file behind a tag that ends at `end`.
fn behind(source: &dyn Source, end: i64) -> Option<(Codec, Behind<'_>)> {
    let inner = Behind { source, start: end };
    let codec = tag_codec::for_source_inner(&inner).filter(|&c| end > 0 && c != Codec::Id3)?;
    Some((codec, inner))
}

/// A file from `start` on.
struct Behind<'a> {
    source: &'a dyn Source,
    start: i64,
}

impl Source for Behind<'_> {
    fn length(&self) -> i64 {
        (self.source.length() - self.start).max(0)
    }

    fn read(&self, offset: i64, count: i64) -> Option<Vec<u8>> {
        if offset < 0 {
            return None;
        }
        self.source.read(self.start.checked_add(offset)?, count)
    }
}

/// `own` with what only `inner` says: the file behind the tag, or the texts beside it.
pub(crate) fn filled(own: TagSnapshot, inner: TagSnapshot) -> TagSnapshot {
    let (artist, artists) = if own.artist.is_none() && own.artists.is_empty() {
        (inner.artist, inner.artists)
    } else {
        (own.artist, own.artists)
    };
    let original_dates = if own.original_dates.is_empty() {
        inner.original_dates
    } else {
        own.original_dates
    };
    TagSnapshot {
        title: own.title.or(inner.title),
        artist,
        artists,
        album: own.album.or(inner.album),
        album_artist: own.album_artist.or(inner.album_artist),
        genre: own.genre.or(inner.genre),
        year: own.year.or(inner.year),
        track_number: own.track_number.or(inner.track_number),
        disc_number: own.disc_number.or(inner.disc_number),
        original_dates,
        ..own
    }
}
