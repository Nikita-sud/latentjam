// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: GenreTags.kt

use crate::id3_codec;
use crate::id3_facts_prefix;
use crate::id3_tags;
use crate::kt;
use crate::tag_io::Source;

/// Canonical list separator inside a joined genre string.
pub const SEPARATOR: &str = "; ";

/// More values than this is tag spam, not curation.
const MAX_GENRES: usize = 8;

/// A single value longer than this (in UTF-16 units) is prose, not a genre.
const MAX_GENRE_LENGTH: usize = 64;

/// As many characters as a "(17)" reference is read for.
const MAX_REFERENCE_DIGITS: usize = 10;

/// The entry that marks a comment list cut short; its key cannot occur in a real tag.
pub const INCOMPLETE: &str = "\u{0}INCOMPLETE";

const FLAC_MAGIC: &[u8; 4] = b"fLaC";
const FLAC_VORBIS_COMMENT: u8 = 4;
const FLAC_STREAMINFO: u8 = 0;
const FLAC_INVALID: u8 = 127;
const FLAC_STREAMINFO_LENGTH: i64 = 34;
/// Metadata blocks walked before a chain is taken for damaged; the tag codec's own bound.
const FLAC_MAX_BLOCKS: usize = 10_000;
const OGG_MAGIC: &[u8; 4] = b"OggS";
const OPUS_TAGS: &[u8] = b"OpusTags";
const VORBIS_COMMENT_HEADER: &[u8] = b"\x03vorbis";
const MAX_COMMENT_BLOCK: i64 = 1 << 20;
const OGG_PREFIX_BYTES: i64 = 64 * 1024;
pub const MAX_ID3_PREFIX: i32 = 8 * 1024 * 1024;
const MAX_COMMENT_COUNT: i64 = 512;
const MAX_SANE_U32: i64 = i32::MAX as i64 - 8;

/// The ID3v1 genre table (0–79) plus the Winamp extensions (80–125).
const ID3V1_GENRES: [&str; 126] = [
    "Blues",
    "Classic Rock",
    "Country",
    "Dance",
    "Disco",
    "Funk",
    "Grunge",
    "Hip-Hop",
    "Jazz",
    "Metal",
    "New Age",
    "Oldies",
    "Other",
    "Pop",
    "R&B",
    "Rap",
    "Reggae",
    "Rock",
    "Techno",
    "Industrial",
    "Alternative",
    "Ska",
    "Death Metal",
    "Pranks",
    "Soundtrack",
    "Euro-Techno",
    "Ambient",
    "Trip-Hop",
    "Vocal",
    "Jazz+Funk",
    "Fusion",
    "Trance",
    "Classical",
    "Instrumental",
    "Acid",
    "House",
    "Game",
    "Sound Clip",
    "Gospel",
    "Noise",
    "Alternative Rock",
    "Bass",
    "Soul",
    "Punk",
    "Space",
    "Meditative",
    "Instrumental Pop",
    "Instrumental Rock",
    "Ethnic",
    "Gothic",
    "Darkwave",
    "Techno-Industrial",
    "Electronic",
    "Pop-Folk",
    "Eurodance",
    "Dream",
    "Southern Rock",
    "Comedy",
    "Cult",
    "Gangsta",
    "Top 40",
    "Christian Rap",
    "Pop/Funk",
    "Jungle",
    "Native American",
    "Cabaret",
    "New Wave",
    "Psychedelic",
    "Rave",
    "Showtunes",
    "Trailer",
    "Lo-Fi",
    "Tribal",
    "Acid Punk",
    "Acid Jazz",
    "Polka",
    "Retro",
    "Musical",
    "Rock & Roll",
    "Hard Rock",
    "Folk",
    "Folk-Rock",
    "National Folk",
    "Swing",
    "Fast Fusion",
    "Bebop",
    "Latin",
    "Revival",
    "Celtic",
    "Bluegrass",
    "Avantgarde",
    "Gothic Rock",
    "Progressive Rock",
    "Psychedelic Rock",
    "Symphonic Rock",
    "Slow Rock",
    "Big Band",
    "Chorus",
    "Easy Listening",
    "Acoustic",
    "Humour",
    "Speech",
    "Chanson",
    "Opera",
    "Chamber Music",
    "Sonata",
    "Symphony",
    "Booty Bass",
    "Primus",
    "Porn Groove",
    "Satire",
    "Slow Jam",
    "Club",
    "Tango",
    "Samba",
    "Folklore",
    "Ballad",
    "Power Ballad",
    "Rhythmic Soul",
    "Freestyle",
    "Duet",
    "Punk Rock",
    "Drum Solo",
    "A cappella",
    "Euro-House",
    "Dance Hall",
];

fn id3v1_genre(index: i32) -> Option<&'static str> {
    usize::try_from(index)
        .ok()
        .and_then(|i| ID3V1_GENRES.get(i).copied())
}

/// Splits a raw genre string into its individual genres: separators first, then ID3v1 numeric
/// references mapped to names. Empty for blank or unknown-only input.
pub fn split(raw: Option<&str>) -> Vec<String> {
    let Some(raw) = raw.filter(|r| !kt::is_blank(r)) else {
        return Vec::new();
    };
    // Expand ID3v2.3 "(17)(4)Custom" runs into NUL-separated names before the general split.
    let chars: Vec<char> = raw.chars().collect();
    let mut expanded = String::with_capacity(raw.len());
    let mut index = 0usize;
    while let Some(&c) = chars.get(index) {
        if c == '(' {
            // Only digits (and a sign) are read on from here, and no further than a number is long.
            let mut close = index + 1;
            if matches!(chars.get(close), Some('+') | Some('-')) {
                close += 1;
            }
            while close - index <= MAX_REFERENCE_DIGITS
                && chars.get(close).is_some_and(|&d| kt::is_digit(d))
            {
                close += 1;
            }
            let number = if chars.get(close) == Some(&')') {
                let inner: String = chars.get(index + 1..close).unwrap_or(&[]).iter().collect();
                kt::to_int_or_null(&inner)
            } else {
                None
            };
            if let Some(n) = number {
                expanded.push('\0');
                expanded.push_str(id3v1_genre(n).unwrap_or(""));
                expanded.push('\0');
                index = close + 1;
                continue;
            }
        }
        expanded.push(c);
        index += 1;
    }
    let values: Vec<String> = expanded
        .split([';', '/', ',', '|', '\0'])
        .map(|v| kt::trim(v).to_string())
        .filter(|v| !v.is_empty())
        .map(|v| match kt::to_int_or_null(&v).and_then(id3v1_genre) {
            Some(name) => name.to_string(),
            None => v,
        })
        .filter(|v| !v.is_empty() && kt::len16(v) <= MAX_GENRE_LENGTH && !is_unknown(v))
        .collect();
    let mut out = kt::distinct_by_lowercase(values);
    out.truncate(MAX_GENRES);
    out
}

/// Joins split genres back into the canonical single-string form, or `None` when empty.
pub fn canonical(genres: &[String]) -> Option<String> {
    (!genres.is_empty()).then(|| genres.join(SEPARATOR))
}

/// Streaming byte access, so a FLAC walk can skip cover-art blocks unread.
pub trait ByteSource {
    /// Exactly `count` bytes, or `None` at a short read.
    fn read(&mut self, count: i64) -> Option<Vec<u8>>;
    /// Up to `count` bytes; shorter (possibly empty) at the end of the stream.
    fn read_up_to(&mut self, count: i64) -> Vec<u8>;
    /// Advances past `count` bytes; false when the stream ends first.
    fn skip(&mut self, count: i64) -> bool;
}

/// Reads a source front to back, as the stream readers expect.
struct SequentialSource<'a> {
    source: &'a dyn Source,
    position: i64,
}

impl ByteSource for SequentialSource<'_> {
    fn read(&mut self, count: i64) -> Option<Vec<u8>> {
        let bytes = self.source.read(self.position, count)?;
        self.position += count;
        Some(bytes)
    }

    fn read_up_to(&mut self, count: i64) -> Vec<u8> {
        let available = (self.source.length() - self.position).clamp(0, count);
        let bytes = self
            .source
            .read(self.position, available)
            .unwrap_or_default();
        self.position += bytes.len() as i64;
        bytes
    }

    fn skip(&mut self, count: i64) -> bool {
        if count < 0 || self.position + count > self.source.length() {
            return false;
        }
        self.position += count;
        true
    }
}

fn genre_values(comments: Option<Vec<(String, String)>>) -> Option<Vec<String>> {
    let values: Vec<String> = comments?
        .into_iter()
        .filter(|(k, _)| kt::equals_ignore_case(k, "GENRE"))
        .map(|(_, v)| v)
        .collect();
    finish(values)
}

/// All `GENRE` fields of a FLAC file's Vorbis comment block, split and deduplicated.
pub fn flac_genres(source: &mut dyn ByteSource) -> Option<Vec<String>> {
    let magic = source.read(4)?;
    if magic != FLAC_MAGIC {
        return None;
    }
    genre_values(flac_comments_after_magic(source))
}

/// The genres of a file, read in one pass.
pub fn embedded_genres_stream(source: &mut dyn ByteSource) -> Option<Vec<String>> {
    genre_values(embedded_comments_stream(source))
}

/// Every embedded tag fact as uniform `(KEY, value)` entries, read front to back: Vorbis comments
/// verbatim, ID3 frames mapped onto the same vocabulary.
pub fn embedded_comments_stream(source: &mut dyn ByteSource) -> Option<Vec<(String, String)>> {
    let magic = source.read(4)?;
    if magic == FLAC_MAGIC {
        return flac_comments_after_magic(source);
    }
    if magic == OGG_MAGIC {
        let mut prefix = magic;
        prefix.extend(source.read_up_to(OGG_PREFIX_BYTES));
        return ogg_comments(&prefix);
    }
    if magic.len() == 4 && magic.get(..3) == Some(b"ID3") {
        let header_rest = source.read(i64::from(id3_tags::HEADER_SIZE) - 4)?;
        let mut header = magic;
        header.extend(header_rest);
        let tag_length = id3_tags::tag_length(&header)?;
        if tag_length as usize <= header.len() || tag_length > MAX_ID3_PREFIX {
            return None;
        }
        let body = source.read(i64::from(tag_length) - header.len() as i64)?;
        let mut whole = header;
        whole.extend(body);
        let mut comments = id3_comments(&whole)?;
        // An ID3 tag in front of FLAC or Ogg leaves its stream's own comments unread.
        let after = source.read_up_to(4);
        if after == FLAC_MAGIC || after == OGG_MAGIC {
            comments.push((INCOMPLETE.to_string(), String::new()));
        }
        return Some(comments);
    }
    None
}

/// [`embedded_comments_stream`] over positional reads: an ID3 tag is read frame by frame and only
/// its text frames are loaded.
pub fn embedded_comments(source: &dyn Source) -> Option<Vec<(String, String)>> {
    let magic = source.read(0, 3)?;
    if id3_codec::looks_like_tag(&magic) {
        let prefix = id3_facts_prefix::read(source, MAX_ID3_PREFIX)?;
        let mut comments = id3_comments(&prefix)?;
        // An ID3 tag in front of FLAC or Ogg: the stream's own comments are not read here.
        let tag_length = source
            .read(0, i64::from(id3_tags::HEADER_SIZE))
            .and_then(|h| id3_tags::tag_length(&h));
        let after = tag_length.and_then(|t| source.read(i64::from(t), 4));
        if after.is_some_and(|a| a == FLAC_MAGIC || a == OGG_MAGIC) {
            comments.push((INCOMPLETE.to_string(), String::new()));
        }
        return Some(comments);
    }
    embedded_comments_stream(&mut SequentialSource {
        source,
        position: 0,
    })
}

fn id3_comments(prefix: &[u8]) -> Option<Vec<(String, String)>> {
    let info = id3_tags::read(prefix)?;
    let mut comments = Vec::new();
    if let Some(g) = info.genre {
        comments.push(("GENRE".to_string(), g));
    }
    if let Some(a) = info.album {
        comments.push(("TALB".to_string(), a));
    }
    for v in id3_tags::artist_values(prefix) {
        comments.push(("ARTIST".to_string(), v));
    }
    if let Some(o) = id3_tags::original_year_text(prefix) {
        comments.push(("TDOR".to_string(), o));
    }
    if let Some(y) = info.year {
        comments.push(("TDRC".to_string(), y));
    }
    for v in id3_tags::text_values(prefix, "TLAN") {
        comments.push(("LANGUAGE".to_string(), v));
    }
    for v in id3_tags::text_values(prefix, "TPE2") {
        comments.push(("ALBUMARTIST".to_string(), v));
    }
    for (description, value) in id3_tags::user_texts(prefix) {
        comments.push((kt::uppercase(&description), value));
    }
    Some(comments)
}

pub fn flac_comments_after_magic(source: &mut dyn ByteSource) -> Option<Vec<(String, String)>> {
    // The rules of the tag codec's own walk: one 34-byte STREAMINFO first, type 127 invalid, and
    // a chain has an end.
    for index in 0..FLAC_MAX_BLOCKS {
        let header = source.read(4)?;
        let h = header.get(..4)?;
        let last = h[0] & 0x80 != 0;
        let kind = h[0] & 0x7F;
        let length = (i64::from(h[1]) << 16) | (i64::from(h[2]) << 8) | i64::from(h[3]);
        if kind == FLAC_INVALID
            || (index == 0) != (kind == FLAC_STREAMINFO)
            || (index == 0 && length != FLAC_STREAMINFO_LENGTH)
        {
            return None;
        }
        if kind == FLAC_VORBIS_COMMENT {
            if length > MAX_COMMENT_BLOCK {
                return None;
            }
            let body = source.read(length)?;
            return vorbis_comments(&body, 0);
        }
        if last {
            return None;
        }
        if !source.skip(length) {
            return None;
        }
    }
    None
}

/// Genres from an Ogg prefix.
pub fn ogg_genres(prefix: &[u8]) -> Option<Vec<String>> {
    genre_values(ogg_comments(prefix))
}

/// The comments of an Ogg (Vorbis/Opus) prefix: the comment header found in the reassembled page
/// payloads, else in the flat bytes.
pub fn ogg_comments(prefix: &[u8]) -> Option<Vec<(String, String)>> {
    if prefix.len() < 8 || !prefix.starts_with(OGG_MAGIC) {
        return None;
    }
    let reassembled = ogg_payload(prefix);
    let candidates: Vec<&[u8]> = if reassembled.is_empty() {
        vec![prefix]
    } else {
        vec![&reassembled, prefix]
    };
    for bytes in candidates {
        if let Some(opus) = index_of_sequence(bytes, OPUS_TAGS) {
            return vorbis_comments(bytes, opus + OPUS_TAGS.len());
        }
        if let Some(vorbis) = index_of_sequence(bytes, VORBIS_COMMENT_HEADER) {
            return vorbis_comments(bytes, vorbis + VORBIS_COMMENT_HEADER.len());
        }
    }
    None
}

/// Concatenated page payloads of an Ogg prefix; a trailing page cut by the prefix gives what it holds.
fn ogg_payload(prefix: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at + 27 <= prefix.len() {
        if prefix.get(at..at + 4) != Some(OGG_MAGIC.as_slice()) {
            break;
        }
        let segments = usize::from(prefix.get(at + 26).copied().unwrap_or(0));
        let header_end = at + 27 + segments;
        if header_end > prefix.len() {
            break;
        }
        let payload: usize = prefix
            .get(at + 27..header_end)
            .unwrap_or(&[])
            .iter()
            .map(|&b| usize::from(b))
            .sum();
        let end = prefix.len().min(header_end + payload);
        out.extend_from_slice(prefix.get(header_end..end).unwrap_or(&[]));
        at = header_end + payload;
    }
    out
}

/// Genres from an ID3v2 tag prefix, split from the flattened `TCON` text.
pub fn id3_genres(prefix: &[u8]) -> Option<Vec<String>> {
    let genre = id3_tags::read(prefix)?.genre?;
    let split = split(Some(&genre));
    (!split.is_empty()).then_some(split)
}

fn incomplete(mut entries: Vec<(String, String)>) -> Option<Vec<(String, String)>> {
    entries.push((INCOMPLETE.to_string(), String::new()));
    Some(entries)
}

fn vorbis_comments(body: &[u8], start: usize) -> Option<Vec<(String, String)>> {
    let mut offset = start as i64;
    let vendor_length = read_le_u32(body, offset)?;
    offset += 4 + vendor_length;
    let count = read_le_u32(body, offset)?;
    offset += 4;
    if count > MAX_COMMENT_COUNT {
        return None;
    }
    let mut entries = Vec::new();
    for _ in 0..count {
        let Some(length) = read_le_u32(body, offset) else {
            return incomplete(entries);
        };
        offset += 4;
        if length > MAX_COMMENT_BLOCK || offset + length > body.len() as i64 {
            return incomplete(entries);
        }
        let entry = kt::decode_utf8(
            body.get(offset as usize..(offset + length) as usize)
                .unwrap_or(&[]),
        );
        offset += length;
        if let Some(equals) = entry.find('=').filter(|&e| e > 0) {
            entries.push((entry[..equals].to_string(), entry[equals + 1..].to_string()));
        }
    }
    Some(entries)
}

fn finish(values: Vec<String>) -> Option<Vec<String>> {
    let all: Vec<String> = values.iter().flat_map(|v| split(Some(v))).collect();
    let mut out = kt::distinct_by_lowercase(all);
    out.truncate(MAX_GENRES);
    (!out.is_empty()).then_some(out)
}

/// A little-endian u32 in `0..=MAX_SANE_U32`; `None` otherwise or past the end.
fn read_le_u32(bytes: &[u8], offset: i64) -> Option<i64> {
    if offset < 0 || offset + 4 > bytes.len() as i64 {
        return None;
    }
    let at = offset as usize;
    let x = bytes.get(at..at + 4)?;
    // Kotlin assembles an Int: a value with the top bit set is negative and fails the range.
    let value = i64::from(i32::from_le_bytes([x[0], x[1], x[2], x[3]]));
    (0..=MAX_SANE_U32).contains(&value).then_some(value)
}

fn index_of_sequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn is_unknown(value: &str) -> bool {
    ["<unknown>", "unknown", "undefined", "genre"]
        .iter()
        .any(|u| kt::equals_ignore_case(value, u))
}
