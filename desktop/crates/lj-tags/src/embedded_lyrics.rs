// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: EmbeddedLyrics.kt
//
// The Kotlin regexes are matched by hand here. JVM `\d` is ASCII 0-9, so these are too.

use crate::genre_tags::{self, ByteSource};
use crate::id3_tags;
use crate::kt;
use crate::mp4_tag_codec;
use crate::ogg_comment_reader;
use crate::tag_io::{RandomAccessSource, Reader, Source};

/// One line of lyrics; `time_ms` is where it starts when the file carries LRC timing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LyricLine {
    pub time_ms: Option<i64>,
    pub text: String,
}

/// Lyrics as lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lyrics {
    pub lines: Vec<LyricLine>,
}

impl Lyrics {
    /// True when at least one line knows when it is sung.
    pub fn synced(&self) -> bool {
        self.lines.iter().any(|l| l.time_ms.is_some())
    }

    /// The plain text, one line per row, blank rows kept as stanza breaks.
    pub fn text(&self) -> String {
        self.lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

const FLAC_MAGIC: &[u8; 4] = b"fLaC";
const OGG_MAGIC: &[u8; 4] = b"OggS";
const MAX_ID3_PREFIX: i32 = 8 * 1024 * 1024;

/// A line every four seconds for 22 hours; a song has a few hundred.
const MAX_LINES: usize = 20_000;
/// The characters of all lines together: as many as the largest lyrics file can hold.
const MAX_TEXT: usize = crate::sidecar_lyrics::MAX_BYTES;

/// The ID tags of LRC files and their common extensions.
const LRC_ID_TAGS: [&str; 15] = [
    "ar", "ti", "al", "au", "lr", "by", "re", "tool", "ve", "la", "length", "offset", "id", "key",
    "#",
];

/// The lyrics, or `None` when the container is unknown or carries none; an I/O error is an error.
pub fn read(source: &dyn RandomAccessSource) -> std::io::Result<Option<Lyrics>> {
    let reader = Reader::new(source);
    let lyrics = read_inner(&reader);
    reader.finish(lyrics)
}

pub fn read_inner(source: &dyn Source) -> Option<Lyrics> {
    let head = source.read(0, 8);
    if head.as_deref().is_some_and(mp4_tag_codec::recognizes) {
        return mp4_tag_codec::read_lyrics(source).and_then(|l| parse(&l));
    }
    read_sequential(&mut SequentialSource {
        source,
        position: 0,
    })
}

/// FLAC, Ogg/Opus and ID3 (MP3) all read this way, one pass over the stream.
fn read_sequential(source: &mut dyn ByteSource) -> Option<Lyrics> {
    let magic = source.read(4)?;
    if magic == FLAC_MAGIC {
        return from_comments(genre_tags::flac_comments_after_magic(source).as_deref());
    }
    if magic == OGG_MAGIC {
        return from_comments(ogg_comment_reader::read_after_magic(source).as_deref());
    }
    if magic.len() == 4 && magic.get(..3) == Some(b"ID3") {
        let header_rest = source.read(i64::from(id3_tags::HEADER_SIZE) - 4)?;
        let mut header = magic;
        header.extend(header_rest);
        let tag_length = id3_tags::tag_length(&header)?;
        if tag_length as i64 <= header.len() as i64 || tag_length > MAX_ID3_PREFIX {
            return None;
        }
        let body = source.read(i64::from(tag_length) - header.len() as i64)?;
        header.extend(body);
        return id3_tags::lyrics(&header).and_then(|l| parse(&l));
    }
    None
}

/// Random access seen as the one-pass stream the sequential parsers expect.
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
        // Kotlin checks only the end; a negative count cannot come from a 24-bit block length.
        if self.position + count > self.source.length() {
            return false;
        }
        self.position += count;
        true
    }
}

fn trimmed(value: &str) -> Option<String> {
    let t = kt::trim(value);
    (!t.is_empty()).then(|| t.to_string())
}

/// Timed text wins whichever field holds it; otherwise the plain field, then the synced field.
pub fn from_comments(comments: Option<&[(String, String)]>) -> Option<Lyrics> {
    let comments = comments?;
    let mut plain: Option<String> = None;
    let mut synced: Option<String> = None;
    for (key, value) in comments {
        match kt::uppercase(key).as_str() {
            "LYRICS" | "UNSYNCEDLYRICS" | "UNSYNCED LYRICS" => {
                if plain.is_none() {
                    plain = trimmed(value);
                }
            }
            "SYNCEDLYRICS" | "SYNCED LYRICS" => {
                if synced.is_none() {
                    synced = trimmed(value);
                }
            }
            _ => {}
        }
    }
    let parsed_synced = synced.as_deref().and_then(parse);
    let parsed_plain = plain.as_deref().and_then(parse);
    if parsed_synced.as_ref().is_some_and(Lyrics::synced) {
        return parsed_synced;
    }
    if parsed_plain.as_ref().is_some_and(Lyrics::synced) {
        return parsed_plain;
    }
    parsed_plain.or(parsed_synced)
}

struct Raw {
    times: Vec<i64>,
    text: String,
}

struct Keyed {
    line: LyricLine,
    key: i64,
    order: usize,
}

/// LRC or plain text into lines; `None` when nothing but ID tags and blanks remains. No more than
/// [`MAX_LINES`] lines and [`MAX_TEXT`] characters come of any text, a line counted once for each
/// of its stamps: a file of line breaks, or one long line under a thousand stamps, otherwise grows
/// to many times its size. What is past the limit is left out.
pub fn parse(value: &str) -> Option<Lyrics> {
    let mut offset_ms: i64 = 0;
    let mut raws: Vec<Raw> = Vec::new();
    let mut lines_left = MAX_LINES;
    let mut text_left = MAX_TEXT;
    // Blank rows show as one at most (below); a run of them is not collected to be dropped there.
    let after_blank = |raws: &[Raw]| {
        raws.last()
            .is_none_or(|r| r.times.is_empty() && r.text.is_empty())
    };
    let value = value.strip_prefix('\u{FEFF}').unwrap_or(value);
    for raw_line in kt::lines(value) {
        let trimmed = kt::trim(raw_line);
        if trimmed.is_empty() && after_blank(&raws) {
            continue;
        }
        let line: Vec<char> = trimmed.chars().collect();
        if let Some((name, body)) = id_tag(&line) {
            if LRC_ID_TAGS.contains(&kt::lowercase(&name).as_str()) {
                if kt::equals_ignore_case(&name, "offset") {
                    offset_ms = kt::to_long_or_null(kt::trim(&body)).unwrap_or(0);
                }
                continue;
            }
        }
        let mut times = Vec::new();
        let mut cursor = 0usize;
        loop {
            let found = match hour_stamp(&line, cursor) {
                Some(hit) => Some(hit),
                None => timestamp(&line, cursor),
            };
            let Some((ms, end)) = found else { break };
            if times.len() < lines_left {
                times.push(ms);
            }
            cursor = end;
            while line.get(cursor).is_some_and(|&c| kt::is_whitespace(c)) {
                cursor += 1;
            }
        }
        let rest = remove_inline_stamps(line.get(cursor..).unwrap_or(&[]));
        let text = kt::trim(&rest);
        if times.is_empty() && text.is_empty() && after_blank(&raws) {
            continue;
        }
        let room = text_left.checked_div(text.chars().count());
        let count = (times.len().max(1))
            .min(lines_left)
            .min(room.unwrap_or(lines_left));
        if count == 0 {
            break;
        }
        times.truncate(count);
        lines_left -= count;
        text_left -= count * text.chars().count();
        raws.push(Raw {
            times,
            text: text.to_string(),
        });
        if lines_left == 0 {
            break;
        }
    }

    // Expand chorus stamps, keep unstamped lines beside the stamped line they follow, sort by time.
    let mut keyed: Vec<Keyed> = Vec::new();
    let mut last_key: i64 = 0;
    for raw in raws {
        if raw.times.is_empty() {
            let order = keyed.len();
            keyed.push(Keyed {
                line: LyricLine {
                    time_ms: None,
                    text: raw.text,
                },
                key: last_key,
                order,
            });
        } else {
            for &time in &raw.times {
                let shifted = if offset_ms >= time {
                    0
                } else if offset_ms < 0 && time > i64::MAX + offset_ms {
                    i64::MAX
                } else {
                    time - offset_ms
                };
                let order = keyed.len();
                keyed.push(Keyed {
                    line: LyricLine {
                        time_ms: Some(shifted),
                        text: raw.text.clone(),
                    },
                    key: shifted,
                    order,
                });
                // An out-of-order verse still owns the unstamped translation below it.
                last_key = shifted;
            }
        }
    }
    let synced = keyed.iter().any(|k| k.line.time_ms.is_some());
    if synced {
        keyed.sort_by_key(|k| (k.key, k.order));
    }
    let mut lines: Vec<LyricLine> = Vec::new();
    for item in keyed {
        let line = item.line;
        // Blank unstamped rows are stanza breaks: at most one in a row, none at the edges.
        if line.time_ms.is_none() && line.text.is_empty() {
            if lines.last().is_some_and(|l| !l.text.is_empty()) {
                lines.push(line);
            }
            continue;
        }
        lines.push(line);
    }
    while lines
        .last()
        .is_some_and(|l| l.text.is_empty() && l.time_ms.is_none())
    {
        lines.pop();
    }
    if lines.iter().all(|l| kt::is_blank(&l.text)) {
        return None;
    }
    Some(Lyrics { lines })
}

/// An ASCII digit run at `at`, 1 to `max` long and ending there; its value and end.
fn digits(line: &[char], at: usize, max: usize) -> Option<(i64, usize, usize)> {
    let mut end = at;
    while line.get(end).is_some_and(char::is_ascii_digit) {
        end += 1;
    }
    let length = end - at;
    if length == 0 || length > max {
        return None;
    }
    let value = line
        .get(at..end)?
        .iter()
        .fold(0i64, |v, c| v * 10 + i64::from(c.to_digit(10).unwrap_or(0)));
    Some((value, end, length))
}

fn fraction_ms(value: i64, length: usize) -> i64 {
    match length {
        0 => 0,
        1 => value * 100,
        2 => value * 10,
        _ => value,
    }
}

/// `[hh:mm:ss.xx]`: only with a decimal point or comma before the fraction.
fn hour_stamp(line: &[char], at: usize) -> Option<(i64, usize)> {
    if line.get(at) != Some(&'[') {
        return None;
    }
    let (hours, p, _) = digits(line, at + 1, 2)?;
    if line.get(p) != Some(&':') {
        return None;
    }
    let (minutes, p, _) = digits(line, p + 1, 2)?;
    if line.get(p) != Some(&':') {
        return None;
    }
    let (seconds, p, _) = digits(line, p + 1, 2)?;
    if !matches!(line.get(p), Some('.') | Some(',')) {
        return None;
    }
    let (fraction, p, length) = digits(line, p + 1, 3)?;
    if line.get(p) != Some(&']') {
        return None;
    }
    Some((
        hours * 3_600_000 + minutes * 60_000 + seconds * 1_000 + fraction_ms(fraction, length),
        p + 1,
    ))
}

/// `[mm:ss.xx]`, `[mm:ss]`, `[mm:ss:xx]` and `[mm:ss,xx]`; minutes may run to three digits.
fn timestamp(line: &[char], at: usize) -> Option<(i64, usize)> {
    if line.get(at) != Some(&'[') {
        return None;
    }
    let (minutes, p, _) = digits(line, at + 1, 3)?;
    if line.get(p) != Some(&':') {
        return None;
    }
    let (seconds, p, _) = digits(line, p + 1, 2)?;
    let base = minutes * 60_000 + seconds * 1_000;
    if matches!(line.get(p), Some('.') | Some(':') | Some(',')) {
        if let Some((fraction, q, length)) = digits(line, p + 1, 3) {
            if line.get(q) == Some(&']') {
                return Some((base + fraction_ms(fraction, length), q + 1));
            }
        }
    }
    (line.get(p) == Some(&']')).then_some((base, p + 1))
}

/// End of an enhanced-LRC word stamp `<m:ss[.xx[.yy]]>` at `at`, if one starts there.
fn inline_stamp(line: &[char], at: usize) -> Option<usize> {
    if line.get(at) != Some(&'<') {
        return None;
    }
    let (_, p, _) = digits(line, at + 1, 3)?;
    if line.get(p) != Some(&':') {
        return None;
    }
    let (_, mut p, _) = digits(line, p + 1, 2)?;
    for _ in 0..2 {
        if !matches!(line.get(p), Some('.') | Some(':') | Some(',')) {
            break;
        }
        let (_, q, _) = digits(line, p + 1, 3)?;
        p = q;
    }
    (line.get(p) == Some(&'>')).then_some(p + 1)
}

fn remove_inline_stamps(line: &[char]) -> String {
    let mut out = String::with_capacity(line.len());
    let mut i = 0usize;
    while let Some(&c) = line.get(i) {
        if let Some(end) = inline_stamp(line, i) {
            i = end;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// A whole-line ID tag `[name:value]`: name `[A-Za-z#][A-Za-z0-9_#]*`, value without `]`.
fn id_tag(line: &[char]) -> Option<(String, String)> {
    if line.first() != Some(&'[') || line.last() != Some(&']') || line.len() < 2 {
        return None;
    }
    let first = *line.get(1)?;
    if !(first.is_ascii_alphabetic() || first == '#') {
        return None;
    }
    let mut p = 2usize;
    while line
        .get(p)
        .is_some_and(|&c| c.is_ascii_alphanumeric() || c == '_' || c == '#')
    {
        p += 1;
    }
    if line.get(p) != Some(&':') {
        return None;
    }
    let body = line.get(p + 1..line.len() - 1)?;
    if body.contains(&']') {
        return None;
    }
    Some((line.get(1..p)?.iter().collect(), body.iter().collect()))
}
