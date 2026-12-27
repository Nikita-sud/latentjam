// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/LastFmCsv.kt (LastFmCsvReader).

//! Streams the scrobbles of a Last.fm history saved as CSV, as tools such as "last.fm to csv"
//! write it, into the rows the import matches ([`crate::reader`] hands such a file here when it is
//! neither a ZIP nor JSON).
//!
//! The layouts are told apart by the first record:
//! - without a header, as "last.fm to csv" writes it: `artist,album,name,date`, or
//!   `artist,name,date` in its first weeks, newest first. The date is Last.fm's own UTC text:
//!   `03 Nov 2026, 15:29`, or without the comma in older files;
//! - with a header naming its columns, as other exporters write it (`uts,utc_time,artist,
//!   artist_mbid,album,album_mbid,track,track_mbid`, or `artist,album,name,date,mbid…`), in any
//!   order: only an artist, a track and one of `uts` / `utc_time` / `date` are needed.
//!
//! Fields follow RFC 4180: quoted fields may hold commas, line breaks and doubled quotes. A UTF-8
//! byte order mark and CRLF line ends are accepted. The first row, when it has no date, is the
//! track playing when the file was saved (the files are newest first): no listen, and skipped. Any
//! other row without a date, a row whose date cannot be read or lies before scrobbling began
//! (2002), and one that is longer than the record limit or wider than [`MAX_FIELDS`], is counted as
//! unreadable. Memory stays bounded by the reader's buffer and one record.

use std::io::Read;

use crate::bytes::{ByteReader, Fail};
use crate::reader::{is_mbid, listened_at_text, ListenRow};

const SNIFF_BYTES: usize = 16 * 1024;

/// Fields one record may hold; the widest layout has eight. More is no scrobble, and is not kept.
pub(crate) const MAX_FIELDS: usize = 64;

/// 2002-01-01 UTC: Last.fm began scrobbling in 2002, so an earlier date is no scrobble.
const SCROBBLING_BEGAN_SECONDS: i64 = 1_009_843_200;

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// Whether the input reads as one of the layouts: its first record is a header, or its first
/// dated record (after a now-playing row) is `artist,[album,]track,date` with a Last.fm date. Looks
/// ahead at most [`SNIFF_BYTES`] (more when the buffer already holds more); nothing is consumed.
pub(crate) fn looks_like_csv<R: Read>(
    bytes: &mut ByteReader<R>,
    max_record_bytes: usize,
) -> Result<bool, Fail> {
    let window = SNIFF_BYTES.min(bytes.buffer.len());
    bytes.ensure(window)?;
    let available = bytes.available();
    let start = if has_bom(bytes)? { 3 } else { 0 };
    for at in start..available {
        let c = bytes.at(at);
        if c < 0x20 && c != u32::from(b'\t') && c != u32::from(b'\r') && c != u32::from(b'\n') {
            return Ok(false);
        }
    }
    // More may follow the window: a record the window cuts cannot be judged.
    let cut = available >= window;
    let from = bytes.position + start.min(available);
    let to = bytes.position + available;
    let mut view = ByteReader::new(&bytes.buffer[from..to], window);
    let mut records = Records::new(max_record_bytes);
    let mut first = true;
    loop {
        let Some(fields) = records.next(&mut view)? else {
            return Ok(!first);
        };
        if cut && !records.ended_at_line {
            return Ok(false);
        }
        let Record::Fields(fields) = fields else {
            return Ok(false);
        };
        if fields.len() == 1 && fields[0].is_empty() {
            continue;
        }
        if first && layout_of(&fields).is_some() {
            return Ok(true);
        }
        let Some(row) = headerless(&fields) else {
            return Ok(false);
        };
        // The track playing when the file was saved comes first and has no date: judge by the
        // next record.
        if row.date.is_empty() && first {
            first = false;
            continue;
        }
        return Ok(last_fm_date_seconds(&row.date).is_some());
    }
}

/// Reads every record after [`looks_like_csv`] said yes. `on_row` gets each scrobble, and whether
/// its time is a whole minute (Last.fm's date text) rather than seconds; `on_unreadable` each
/// record that names one but cannot be read.
pub(crate) fn read<R: Read>(
    bytes: &mut ByteReader<R>,
    max_record_bytes: usize,
    on_row: &mut dyn FnMut(ListenRow, bool) -> Result<(), Fail>,
    on_unreadable: &mut dyn FnMut(),
) -> Result<(), Fail> {
    if has_bom(bytes)? {
        bytes.skip(3)?;
    }
    let mut records = Records::new(max_record_bytes);
    let mut layout: Option<Layout> = None;
    let mut first = true;
    // Whether a row (not the header) came before: the first one may be the playing track. Last.fm
    // names it at the top of every page of the history, and an exporter that reads page by page
    // writes it as often.
    let mut rows_before = false;
    let mut playing: Option<(Option<String>, Option<String>)> = None;
    while let Some(record) = records.next(bytes)? {
        let Record::Fields(fields) = record else {
            rows_before = true;
            on_unreadable();
            continue;
        };
        if fields.len() == 1 && fields[0].is_empty() {
            continue;
        }
        if first {
            first = false;
            layout = layout_of(&fields);
            if layout.is_some() {
                continue;
            }
        }
        let row = match &layout {
            Some(layout) => row_of(&fields, layout),
            None => headerless(&fields),
        };
        let first_row = !rows_before;
        rows_before = true;
        let Some(row) = row else {
            on_unreadable();
            continue;
        };
        if row.date.is_empty() && row.seconds.is_none() {
            // The track playing when the file was saved comes first: no listen yet. Further down,
            // a row without its date is a listen that cannot be read.
            let named = (row.artist, row.title);
            if first_row {
                playing = Some(named);
            } else if playing.as_ref() != Some(&named) {
                on_unreadable();
            }
            continue;
        }
        let seconds = row.seconds.or_else(|| date_seconds(&row.date));
        match seconds {
            Some(seconds) if seconds >= SCROBBLING_BEGAN_SECONDS => {
                let whole_minutes = row.seconds.is_none() && is_whole_minute(&row.date);
                on_row(
                    ListenRow {
                        listened_at_seconds: seconds,
                        artist: row.artist,
                        title: row.title,
                        release: row.album,
                        recording_mbid: row.mbid,
                        ..ListenRow::default()
                    },
                    whole_minutes,
                )?;
            }
            _ => on_unreadable(),
        }
    }
    Ok(())
}

/// One record's scrobble before its date is read.
struct Scrobble {
    artist: Option<String>,
    album: Option<String>,
    title: Option<String>,
    date: String,
    seconds: Option<i64>,
    mbid: Option<String>,
}

/// Where a header puts the columns the import reads; `None` for one it lacks.
struct Layout {
    uts: Option<usize>,
    time: Option<usize>,
    artist: usize,
    album: Option<usize>,
    track: usize,
    track_mbid: Option<usize>,
}

/// The layout a header record names, or `None` when the record is not a header.
fn layout_of(fields: &[String]) -> Option<Layout> {
    let names: Vec<String> = fields
        .iter()
        .map(|f| lj_library::kt::lowercase(lj_library::kt::trim(f)))
        .collect();
    let column = |wanted: &[&str]| {
        wanted
            .iter()
            .find_map(|name| names.iter().position(|n| n == name))
    };
    let artist = column(&["artist", "artist_name"])?;
    let track = column(&["track", "track_name", "title", "name"])?;
    let uts = column(&["uts", "timestamp"]);
    let time = column(&["utc_time", "date", "time"]);
    if uts.is_none() && time.is_none() {
        return None;
    }
    Some(Layout {
        uts,
        time,
        artist,
        album: column(&["album", "album_name"]),
        track,
        track_mbid: column(&["track_mbid", "mbid", "recording_mbid"]),
    })
}

fn row_of(fields: &[String], layout: &Layout) -> Option<Scrobble> {
    if fields.len() <= layout.artist.max(layout.track) {
        return None;
    }
    let at = |index: Option<usize>| -> Option<String> {
        let field = lj_library::kt::trim(fields.get(index?)?);
        (!field.is_empty()).then(|| field.to_string())
    };
    let seconds = match at(layout.uts) {
        Some(uts) => Some(listened_at_text(&uts)?),
        None => None,
    };
    Some(Scrobble {
        artist: at(Some(layout.artist)),
        album: at(layout.album),
        title: at(Some(layout.track)),
        date: at(layout.time).unwrap_or_default(),
        seconds,
        mbid: at(layout.track_mbid)
            .map(|m| lj_library::kt::lowercase(&m))
            .filter(|m| is_mbid(m)),
    })
}

/// The layouts without a header: `artist,album,track,date`, and `artist,track,date` from the
/// tool's first weeks. Last.fm leaves the album, and at times the artist, empty; such a listen
/// still counts (and finds no song without an artist).
fn headerless(fields: &[String]) -> Option<Scrobble> {
    let non_empty = |s: &str| {
        let t = lj_library::kt::trim(s);
        (!t.is_empty()).then(|| t.to_string())
    };
    let album = match fields.len() {
        4 => non_empty(&fields[1]),
        3 => None,
        _ => return None,
    };
    let title = non_empty(&fields[fields.len() - 2])?;
    Some(Scrobble {
        artist: non_empty(&fields[0]),
        album,
        title: Some(title),
        date: lj_library::kt::trim(&fields[fields.len() - 1]).to_string(),
        seconds: None,
        mbid: None,
    })
}

/// Epoch seconds of a date column: Last.fm's text (`03 Nov 2026 15:29`, `03 Nov 2026, 15:29`;
/// UTC) or ISO 8601. Never a bare number: in a column of text dates it is a year or a length (a
/// track list), not a time.
pub fn date_seconds(text: &str) -> Option<i64> {
    let trimmed = lj_library::kt::trim(text);
    if let Some(seconds) = last_fm_date_seconds(trimmed) {
        return Some(seconds);
    }
    // Kotlin's `all(Char::isDigit)`, true for an empty text too.
    if trimmed.chars().all(lj_library::kt::is_digit) {
        return None;
    }
    listened_at_text(trimmed)
}

/// Last.fm's date text, `(\d{1,2})\s+([A-Za-z]{3})\s+(\d{4}),?\s+(\d{1,2}):(\d{2})(?::(\d{2}))?`
/// matched against the whole text (`\d` and `\s` ASCII): day, month, year, hour, minute, seconds.
fn last_fm_date(text: &str) -> Option<(u32, String, String, u32, u32, Option<String>)> {
    let b = lj_library::kt::trim(text).as_bytes();
    let mut at = 0;
    let digits = |at: &mut usize, min: usize, max: usize| -> Option<String> {
        let start = *at;
        while *at < b.len() && *at - start < max && b[*at].is_ascii_digit() {
            *at += 1;
        }
        (*at - start >= min).then(|| String::from_utf8_lossy(&b[start..*at]).into_owned())
    };
    let spaces = |at: &mut usize| -> Option<()> {
        let start = *at;
        while *at < b.len() && crate::reader::is_java_space(b[*at]) {
            *at += 1;
        }
        (*at > start).then_some(())
    };
    let day = digits(&mut at, 1, 2)?;
    spaces(&mut at)?;
    let month = b.get(at..at + 3)?;
    if !month.iter().all(u8::is_ascii_alphabetic) {
        return None;
    }
    let month = String::from_utf8_lossy(month).into_owned();
    at += 3;
    spaces(&mut at)?;
    let year = digits(&mut at, 4, 4)?;
    if b.get(at) == Some(&b',') {
        at += 1;
    }
    spaces(&mut at)?;
    let hour = digits(&mut at, 1, 2)?;
    if b.get(at) != Some(&b':') {
        return None;
    }
    at += 1;
    let minute = digits(&mut at, 2, 2)?;
    let mut seconds = None;
    if b.get(at) == Some(&b':') {
        let mut probe = at + 1;
        if let Some(s) = digits(&mut probe, 2, 2) {
            seconds = Some(s);
            at = probe;
        }
    }
    if at != b.len() {
        return None;
    }
    Some((
        day.parse().ok()?,
        month,
        year,
        hour.parse().ok()?,
        minute.parse().ok()?,
        seconds,
    ))
}

/// Whether `text` is Last.fm's date text without seconds: a time cut to the minute.
fn is_whole_minute(text: &str) -> bool {
    last_fm_date(text).is_some_and(|date| date.5.is_none())
}

fn last_fm_date_seconds(text: &str) -> Option<i64> {
    let (day, month, year, hour, minute, seconds) = last_fm_date(text)?;
    let month = MONTHS
        .iter()
        .position(|m| *m == lj_library::kt::lowercase(&month))?
        + 1;
    if !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    let seconds: u32 = seconds.as_deref().unwrap_or("0").parse().ok()?;
    let iso = format!("{year}-{month:02}-{day:02}T{hour:02}:{minute:02}:{seconds:02}Z");
    listened_at_text(&iso)
}

fn has_bom<R: Read>(bytes: &mut ByteReader<R>) -> Result<bool, Fail> {
    Ok(bytes.ensure(3)? && bytes.at(0) == 0xEF && bytes.at(1) == 0xBB && bytes.at(2) == 0xBF)
}

/// One CSV record: its fields, or a record over the limits (`TOO_LONG`).
enum Record {
    Fields(Vec<String>),
    TooLong,
}

/// RFC 4180 records over the reader. A record over the byte limit or wider than [`MAX_FIELDS`] is
/// skipped to its end and reported as [`Record::TooLong`]; a quoted field that never closes ends
/// with the input.
struct Records {
    field: Vec<u8>,
    max_record_bytes: usize,
    /// Whether the record [`Records::next`] returned last ended at a line end rather than at the
    /// input's end.
    ended_at_line: bool,
}

impl Records {
    fn new(max_record_bytes: usize) -> Self {
        Records {
            field: Vec::with_capacity(256),
            max_record_bytes,
            ended_at_line: false,
        }
    }

    fn take(&mut self) -> String {
        let s = String::from_utf8_lossy(&self.field).into_owned();
        self.field.clear();
        s
    }

    fn next<R: Read>(&mut self, bytes: &mut ByteReader<R>) -> Result<Option<Record>, Fail> {
        if bytes.peek()? < 0 {
            return Ok(None);
        }
        let mut fields: Vec<String> = Vec::with_capacity(8);
        self.field.clear();
        let mut record_bytes = 0usize;
        self.ended_at_line = false;
        let mut quoted = false;
        // Whether the current field has begun: a quote opens a quoted field only at its start
        // (even when an over-long record collects nothing).
        let mut started = false;
        let mut too_long = false;
        loop {
            let c = bytes.next()?;
            if c < 0 {
                break;
            }
            let c = c as u8;
            record_bytes += 1;
            if !too_long && (record_bytes > self.max_record_bytes || fields.len() > MAX_FIELDS) {
                too_long = true;
                self.field.clear();
                fields.clear();
            }
            if quoted {
                if c == b'"' {
                    if bytes.peek()? == i32::from(b'"') {
                        bytes.next()?;
                        if !too_long {
                            self.field.push(c);
                        }
                    } else {
                        quoted = false;
                    }
                } else if !too_long {
                    self.field.push(c);
                }
                continue;
            }
            match c {
                b'"' => {
                    if !started {
                        quoted = true;
                    } else if !too_long {
                        self.field.push(c);
                    }
                    started = true;
                }
                b',' => {
                    if !too_long {
                        let field = self.take();
                        fields.push(field);
                    }
                    started = false;
                }
                b'\n' => {
                    self.ended_at_line = true;
                    break;
                }
                b'\r' => {
                    if bytes.peek()? == i32::from(b'\n') {
                        bytes.next()?;
                    }
                    self.ended_at_line = true;
                    break;
                }
                _ => {
                    if !too_long {
                        self.field.push(c);
                    }
                    started = true;
                }
            }
        }
        if too_long {
            self.field.clear();
            return Ok(Some(Record::TooLong));
        }
        let last = self.take();
        fields.push(last);
        Ok(Some(Record::Fields(fields)))
    }
}
