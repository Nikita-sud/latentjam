// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/ListenBrainzExport.kt (ListenBrainzExportReader, ListenBrainzRow,
// ListenBrainzReadSummary).

//! Streams the listens of a ListenBrainz export without holding it: the ZIP the site exports today
//! (`listens/<year>/<month>.jsonl`, next to `user.json`, `feedback.jsonl` and pinned recordings,
//! which are skipped), a plain JSON Lines file, or the older single JSON array; and a Last.fm
//! history saved as CSV ([`crate::lastfm`]). The format is told from the first bytes, not from the
//! file name.
//!
//! Memory stays bounded by one buffer (64 KiB), one inflater window and one record
//! ([`Limits::max_record_bytes`]): exports run to hundreds of megabytes and millions of rows. The
//! ZIP is read front to back from its local headers, so a stream that cannot seek is enough (one
//! that stops before the central directory was cut, and is refused as one cut mid-entry is);
//! entries written with a trailing data descriptor are supported for DEFLATE, the only method a
//! streaming writer uses with one. Against decompression bombs every entry's output counts toward
//! [`Limits::max_uncompressed_bytes`].

use std::cell::Cell;
use std::collections::HashMap;
use std::fmt;
use std::io::{self, Read};

use miniz_oxide::inflate::stream::{inflate, InflateState};
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};

use crate::bytes::{invalid, invalid_io, ByteReader, Fail, BUFFER_BYTES};
use crate::json::{get, Json, JsonParser};

/// One listen as an export states it. Every text field is exactly as exported.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListenRow {
    /// `listened_at`, epoch seconds.
    pub listened_at_seconds: i64,
    pub artist: Option<String>,
    pub title: Option<String>,
    pub release: Option<String>,
    /// `additional_info.duration_ms`, or `additional_info.duration` in seconds.
    pub duration_ms: Option<i64>,
    /// `additional_info.recording_mbid` or `mbid_mapping.recording_mbid`, lower case.
    pub recording_mbid: Option<String>,
    /// MusicBrainz's own names for the recording (`mbid_mapping`), when ListenBrainz mapped it.
    pub mapped_artist: Option<String>,
    pub mapped_title: Option<String>,
}

impl ListenRow {
    /// A row with the fields every format has.
    pub fn new(
        listened_at_seconds: i64,
        artist: Option<&str>,
        title: Option<&str>,
        release: Option<&str>,
    ) -> Self {
        ListenRow {
            listened_at_seconds,
            artist: artist.map(str::to_string),
            title: title.map(str::to_string),
            release: release.map(str::to_string),
            ..ListenRow::default()
        }
    }
}

/// What a read found besides the rows it handed over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadSummary {
    /// Rows handed over.
    pub rows: u64,
    /// Lines or records that could not be read as a listen and were skipped.
    pub unreadable: u64,
    /// True when the read stopped at [`Limits::max_rows`].
    pub truncated: bool,
    /// True when the rows' times are whole minutes (a Last.fm CSV's date text), not seconds.
    pub minute_precision: bool,
}

/// Why a read failed.
#[derive(Debug)]
pub enum ReadError {
    /// Not a ZIP, JSON or Last.fm CSV file, or one that breaks off or is corrupt.
    Invalid(String),
    /// The file could not be read.
    Io(io::Error),
    /// The row callback asked to stop.
    Cancelled,
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadError::Invalid(why) => write!(f, "not a listening history export: {why}"),
            ReadError::Io(e) => write!(f, "the export could not be read: {e}"),
            ReadError::Cancelled => f.write_str("the read was cancelled"),
        }
    }
}

impl std::error::Error for ReadError {}

/// The row callback's way to stop a read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stop;

/// The bounds a read keeps (the phone's constants by default).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Rows read at most; a heavy listener's lifetime export is well under a million.
    pub max_rows: u64,
    /// Bytes one JSON or CSV record may take. A listen is about half a kilobyte.
    pub max_record_bytes: usize,
    /// Uncompressed bytes read at most across every ZIP entry, against decompression bombs.
    pub max_uncompressed_bytes: i64,
    /// ZIP entries read at most.
    pub max_zip_entries: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_rows: MAX_ROWS,
            max_record_bytes: MAX_RECORD_BYTES,
            max_uncompressed_bytes: MAX_UNCOMPRESSED_BYTES,
            max_zip_entries: MAX_ZIP_ENTRIES,
        }
    }
}

pub const MAX_ROWS: u64 = 5_000_000;
pub const MAX_RECORD_BYTES: usize = 1 << 20;
pub const MAX_UNCOMPRESSED_BYTES: i64 = 8 << 30;
pub const MAX_ZIP_ENTRIES: u32 = 100_000;

/// Reads every listen of `input` (any of the formats), handing each row to `on_row`.
pub fn read(
    input: impl Read,
    on_row: impl FnMut(ListenRow) -> Result<(), Stop>,
) -> Result<ReadSummary, ReadError> {
    read_with_limits(input, Limits::default(), on_row)
}

/// [`read`] with other bounds (tests, and callers that want tighter ones).
pub fn read_with_limits(
    input: impl Read,
    limits: Limits,
    mut on_row: impl FnMut(ListenRow) -> Result<(), Stop>,
) -> Result<ReadSummary, ReadError> {
    let mut state = ReadState {
        on_row: &mut on_row,
        rows: 0,
        unreadable: 0,
        max_rows: limits.max_rows,
    };
    let mut bytes = ByteReader::new(input, BUFFER_BYTES);
    let mut minute_precision = false;
    let outcome = (|| -> Result<(), Fail> {
        if bytes.ensure(4)? && bytes.le32(0) == ZIP_LOCAL {
            read_zip(&mut bytes, &mut state, &limits)
        } else if starts_like_json(&mut bytes)? {
            read_records(&mut bytes, &mut state, limits.max_record_bytes)
        } else if crate::lastfm::looks_like_csv(&mut bytes, limits.max_record_bytes)? {
            let unreadable = Cell::new(0u64);
            let result = crate::lastfm::read(
                &mut bytes,
                limits.max_record_bytes,
                &mut |row, whole_minutes| {
                    if whole_minutes {
                        minute_precision = true;
                    }
                    state.emit(row)
                },
                &mut || unreadable.set(unreadable.get() + 1),
            );
            state.unreadable += unreadable.get();
            result
        } else {
            Err(invalid("Not a ZIP, JSON or Last.fm CSV file"))
        }
    })();
    let truncated = match outcome {
        Ok(()) => false,
        Err(Fail::RowLimit) => true,
        Err(Fail::Invalid(why)) => return Err(ReadError::Invalid(why)),
        // A JSON array that breaks cannot be read on (Kotlin's JsonSyntaxError escapes the read).
        Err(Fail::Syntax(why)) => return Err(ReadError::Invalid(why.to_string())),
        Err(Fail::Io(e)) => return Err(ReadError::Io(e)),
        Err(Fail::Cancelled) => return Err(ReadError::Cancelled),
    };
    Ok(ReadSummary {
        rows: state.rows,
        unreadable: state.unreadable,
        truncated,
        minute_precision,
    })
}

const JSON_SNIFF_BYTES: usize = 4096;

/// Whether the first significant byte opens a JSON object or array. A wrongly picked file (a video,
/// an audio file) would otherwise be scanned to its end. Empty input passes: it holds no listens.
fn starts_like_json<R: Read>(bytes: &mut ByteReader<R>) -> Result<bool, Fail> {
    let mut at = 0;
    // The opening byte, then what must follow it: a Last.fm CSV may start with an artist named
    // "[dunkelbunt]".
    let mut opened = 0u32;
    while at < JSON_SNIFF_BYTES && bytes.ensure(at + 1)? {
        let c = bytes.at(at);
        if c == 0x20
            || c == 0x09
            || c == 0x0A
            || c == 0x0D
            || (opened == 0 && (c == 0xEF || c == 0xBB || c == 0xBF))
        {
            at += 1;
        } else if opened == u32::from(b'[') {
            return Ok(c == u32::from(b'{') || c == u32::from(b'[') || c == u32::from(b']'));
        } else if opened == u32::from(b'{') {
            return Ok(c == u32::from(b'"') || c == u32::from(b'}'));
        } else if c == u32::from(b'{') || c == u32::from(b'[') {
            opened = c;
            at += 1;
        } else {
            return Ok(false);
        }
    }
    Ok(true)
}

// ------------------------------------------------------------------------------------------ ZIP

const ZIP_LOCAL: u32 = 0x0403_4b50;
const ZIP_CENTRAL: u32 = 0x0201_4b50;
const ZIP_END: u32 = 0x0605_4b50;
const ZIP64_END: u32 = 0x0606_4b50;
const ZIP_DESCRIPTOR: u32 = 0x0807_4b50;

fn read_zip<R: Read>(
    bytes: &mut ByteReader<R>,
    state: &mut ReadState<'_>,
    limits: &Limits,
) -> Result<(), Fail> {
    let uncompressed = Cell::new(0i64);
    let mut entries = 0u32;
    while bytes.ensure(4)? {
        match bytes.le32(0) {
            ZIP_LOCAL => {}
            ZIP_CENTRAL | ZIP_END | ZIP64_END => return Ok(()),
            _ => return Err(invalid("Unexpected data inside the ZIP")),
        }
        entries += 1;
        if entries > limits.max_zip_entries {
            return Err(invalid("The ZIP holds too many files"));
        }
        if !bytes.ensure(30)? {
            return Err(invalid("Truncated ZIP header"));
        }
        let flags = bytes.le16(6);
        let method = bytes.le16(8);
        let mut compressed_size = i64::from(bytes.le32(18));
        let mut size = i64::from(bytes.le32(22));
        let name_length = bytes.le16(26) as usize;
        let extra_length = bytes.le16(28) as usize;
        bytes.skip(30)?;
        if !bytes.ensure(name_length)? {
            return Err(invalid("Truncated ZIP header"));
        }
        let name =
            String::from_utf8_lossy(&bytes.buffer[bytes.position..bytes.position + name_length])
                .into_owned();
        bytes.skip(name_length as i64)?;
        // The ZIP64 extra field carries the real sizes when the header says 0xFFFFFFFF.
        let mut zip64 = false;
        if !bytes.ensure(extra_length)? {
            return Err(invalid("Truncated ZIP header"));
        }
        let mut at = 0;
        while at + 4 <= extra_length {
            let id = bytes.le16(at);
            let length = bytes.le16(at + 2) as usize;
            // A field that says it runs past the extra data is not read: what lies there is the
            // next header's.
            if at + 4 + length > extra_length {
                break;
            }
            if id == 0x0001 {
                zip64 = true;
                let mut field = at + 4;
                if size == 0xFFFF_FFFF && field + 8 <= at + 4 + length {
                    size = bytes.le64(field);
                    field += 8;
                }
                if compressed_size == 0xFFFF_FFFF && field + 8 <= at + 4 + length {
                    compressed_size = bytes.le64(field);
                }
            }
            at += 4 + length;
        }
        let _ = size;
        bytes.skip(extra_length as i64)?;
        if flags & 0x1 != 0 {
            return Err(invalid("The ZIP is encrypted"));
        }
        let descriptor = flags & 0x8 != 0;
        let wanted = is_listen_entry(&name);
        match method {
            0 => {
                if descriptor {
                    return Err(invalid("Unsupported ZIP layout"));
                }
                if wanted {
                    let entry = StoredEntry {
                        bytes: &mut *bytes,
                        left: compressed_size,
                    };
                    let counting = Counting {
                        inner: entry,
                        counted: &uncompressed,
                        max: limits.max_uncompressed_bytes,
                    };
                    let mut inner = ByteReader::new(counting, BUFFER_BYTES);
                    read_records(&mut inner, state, limits.max_record_bytes)?;
                    inner.into_inner().inner.drain()?;
                } else {
                    bytes.skip(compressed_size)?;
                }
            }
            8 => {
                if !wanted && !descriptor {
                    bytes.skip(compressed_size)?;
                } else {
                    let mut entry = DeflatedEntry {
                        bytes: &mut *bytes,
                        compressed_size: (!descriptor).then_some(compressed_size),
                        consumed: 0,
                        inflater: InflateState::new_boxed(DataFormat::Raw),
                        finished: false,
                    };
                    if wanted {
                        let counting = Counting {
                            inner: entry,
                            counted: &uncompressed,
                            max: limits.max_uncompressed_bytes,
                        };
                        let mut inner = ByteReader::new(counting, BUFFER_BYTES);
                        read_records(&mut inner, state, limits.max_record_bytes)?;
                        entry = inner.into_inner().inner;
                    }
                    entry.drain(&uncompressed, limits.max_uncompressed_bytes)?;
                }
            }
            _ => {
                if descriptor {
                    return Err(invalid("Unsupported ZIP compression"));
                }
                // Another method on a file we would skip anyway costs nothing; on a listen file it
                // cannot be read.
                if wanted {
                    return Err(invalid("Unsupported ZIP compression"));
                }
                bytes.skip(compressed_size)?;
            }
        }
        if descriptor {
            skip_descriptor(bytes, zip64)?;
        }
    }
    // Every ZIP ends in its central directory and end record. A file that stops before them was
    // cut (a download or a copy that broke off) right after an entry: what it lacks cannot be
    // told, so it fails as one cut inside an entry does, rather than importing in part as if whole.
    Err(invalid("The ZIP breaks off before its end"))
}

/// The data descriptor after an entry: optional signature, CRC, then 32- or 64-bit sizes.
fn skip_descriptor<R: Read>(bytes: &mut ByteReader<R>, zip64: bool) -> Result<(), Fail> {
    if bytes.ensure(4)? && bytes.le32(0) == ZIP_DESCRIPTOR {
        bytes.skip(4)?;
    }
    bytes.skip(4)?;
    // A writer that did not know the size up front may still have used 64-bit sizes; the next
    // signature tells which.
    let small = if zip64 { 16 } else { 8 };
    let large = if zip64 { 8 } else { 16 };
    let mut signature_at = |offset: usize| -> Result<bool, Fail> {
        Ok(bytes.ensure(offset + 4)?
            && matches!(
                bytes.le32(offset),
                ZIP_LOCAL | ZIP_CENTRAL | ZIP_END | ZIP64_END
            ))
    };
    let skip = if !signature_at(small)? && signature_at(large)? {
        large
    } else {
        small
    };
    bytes.skip(skip as i64)
}

/// Listen files: any JSON document except the account, feedback and pin files beside them.
pub fn is_listen_entry(name: &str) -> bool {
    let lower = lj_library::kt::lowercase(name);
    if lower.ends_with('/') {
        return false;
    }
    if !lower.ends_with(".jsonl") && !lower.ends_with(".json") {
        return false;
    }
    let file = lj_library::kt::substring_after_last(&lower, '/');
    if file.starts_with("._") || lower.starts_with("__macosx/") {
        return false;
    }
    !["user", "feedback", "pinned"]
        .iter()
        .any(|prefix| file.starts_with(prefix))
}

/// A stored entry's bytes, read straight from the shared buffer.
struct StoredEntry<'a, R> {
    bytes: &'a mut ByteReader<R>,
    left: i64,
}

impl<R: Read> Read for StoredEntry<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.left <= 0 || buffer.is_empty() {
            return Ok(0);
        }
        if self.bytes.available() == 0 && !self.bytes.fill()? {
            return Err(invalid_io("Truncated ZIP entry"));
        }
        let count = (buffer.len() as i64)
            .min(self.left)
            .min(self.bytes.available() as i64) as usize;
        let from = self.bytes.position;
        buffer[..count].copy_from_slice(&self.bytes.buffer[from..from + count]);
        self.bytes.position += count;
        self.left -= count as i64;
        Ok(count)
    }
}

impl<R: Read> StoredEntry<'_, R> {
    fn drain(self) -> Result<(), Fail> {
        if self.left > 0 {
            self.bytes.skip(self.left)?;
        }
        Ok(())
    }
}

/// A DEFLATE entry read straight from the shared buffer. Only the bytes the inflater consumed
/// advance the buffer, so the next local header is exactly where the stream ended, which is how an
/// entry without a known size finds its end.
struct DeflatedEntry<'a, R> {
    bytes: &'a mut ByteReader<R>,
    compressed_size: Option<i64>,
    consumed: i64,
    inflater: Box<InflateState>,
    finished: bool,
}

impl<R: Read> Read for DeflatedEntry<'_, R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            if self.finished {
                return Ok(0);
            }
            let left = self.compressed_size.map(|size| size - self.consumed);
            let available = self.bytes.available();
            let given = match left {
                Some(left) => (left.max(0) as u64).min(available as u64) as usize,
                None => available,
            };
            let from = self.bytes.position;
            let result = inflate(
                &mut self.inflater,
                &self.bytes.buffer[from..from + given],
                out,
                MZFlush::None,
            );
            self.bytes.position += result.bytes_consumed;
            self.consumed += result.bytes_consumed as i64;
            match result.status {
                Ok(MZStatus::StreamEnd) => {
                    self.finished = true;
                    return Ok(result.bytes_written);
                }
                Ok(_) if result.bytes_written > 0 => return Ok(result.bytes_written),
                Ok(_) if result.bytes_consumed > 0 => continue,
                Ok(_) | Err(MZError::Buf) => {}
                Err(_) => return Err(invalid_io("Corrupt ZIP entry")),
            }
            // The inflater needs more input.
            if self
                .compressed_size
                .is_some_and(|size| size - self.consumed <= 0)
            {
                return Err(invalid_io("Corrupt ZIP entry"));
            }
            if self.bytes.available() > 0 {
                // It was given input and took none: nothing more would help.
                return Err(invalid_io("Corrupt ZIP entry"));
            }
            if !self.bytes.fill()? {
                return Err(invalid_io("Truncated ZIP entry"));
            }
        }
    }
}

impl<R: Read> DeflatedEntry<'_, R> {
    fn drain(&mut self, counted: &Cell<i64>, max: i64) -> Result<(), Fail> {
        let mut scratch = vec![0u8; 16 * 1024];
        loop {
            let count = self.read(&mut scratch)?;
            if count == 0 {
                break;
            }
            count_uncompressed(counted, max, count)?;
        }
        // A header that states the size is the authority on where the next entry starts.
        if let Some(size) = self.compressed_size {
            if size > self.consumed {
                self.bytes.skip(size - self.consumed)?;
            }
        }
        Ok(())
    }
}

fn count_uncompressed(counted: &Cell<i64>, max: i64, count: usize) -> io::Result<()> {
    counted.set(counted.get().saturating_add(count as i64));
    if counted.get() > max {
        return Err(invalid_io("The export is too large"));
    }
    Ok(())
}

/// Counts what an entry decodes against [`Limits::max_uncompressed_bytes`].
struct Counting<'c, E> {
    inner: E,
    counted: &'c Cell<i64>,
    max: i64,
}

impl<E: Read> Read for Counting<'_, E> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buffer)?;
        if count > 0 {
            count_uncompressed(self.counted, self.max, count)?;
        }
        Ok(count)
    }
}

// ----------------------------------------------------------------------------------------- JSON

pub(crate) struct ReadState<'f> {
    on_row: &'f mut dyn FnMut(ListenRow) -> Result<(), Stop>,
    pub rows: u64,
    pub unreadable: u64,
    max_rows: u64,
}

impl ReadState<'_> {
    fn value(&mut self, value: &Json) -> Result<(), Fail> {
        match value {
            Json::Map(map) => {
                if let Some(row) = row_of(map) {
                    self.emit(row)
                } else if let Some(listens) = get(map, "payload")
                    .and_then(Json::as_map)
                    .and_then(|payload| get(payload, "listens"))
                    .and_then(Json::as_list)
                {
                    // The API's own envelope: {"payload": {"listens": [...]}}.
                    for listen in listens {
                        self.value(listen)?;
                    }
                    Ok(())
                } else {
                    // Not a listen (an account or feedback record): ignored, not unreadable.
                    if map.contains_key("listened_at") {
                        self.unreadable += 1;
                    }
                    Ok(())
                }
            }
            Json::List(list) => {
                for item in list {
                    self.value(item)?;
                }
                Ok(())
            }
            _ => {
                self.unreadable += 1;
                Ok(())
            }
        }
    }

    pub fn emit(&mut self, row: ListenRow) -> Result<(), Fail> {
        if self.rows >= self.max_rows {
            return Err(Fail::RowLimit);
        }
        self.rows += 1;
        (self.on_row)(row).map_err(|Stop| Fail::Cancelled)
    }
}

/// The records of one JSON document: the elements of a top-level array, or every top-level value
/// of a JSON Lines file. A JSON Lines line that cannot be parsed is counted and skipped; an array
/// that breaks cannot be resynchronised and fails the read.
fn read_records<R: Read>(
    bytes: &mut ByteReader<R>,
    state: &mut ReadState<'_>,
    max_record_bytes: usize,
) -> Result<(), Fail> {
    let mut parser = JsonParser::new(max_record_bytes);
    // A UTF-8 byte order mark.
    if bytes.ensure(3)? && bytes.at(0) == 0xEF && bytes.at(1) == 0xBB && bytes.at(2) == 0xBF {
        bytes.skip(3)?;
    }
    parser.skip_whitespace(bytes)?;
    if bytes.peek()? == i32::from(b'[') {
        bytes.next()?;
        parser.skip_whitespace(bytes)?;
        if bytes.peek()? == i32::from(b']') {
            return Ok(());
        }
        loop {
            parser.start_record(bytes);
            let value = parser.value(bytes, 0)?;
            state.value(&value)?;
            parser.skip_whitespace(bytes)?;
            match u8::try_from(bytes.next()?) {
                Ok(b',') => parser.skip_whitespace(bytes)?,
                Ok(b']') => return Ok(()),
                _ => return Err(invalid("Malformed JSON array")),
            }
        }
    }
    loop {
        parser.skip_whitespace(bytes)?;
        if bytes.peek()? < 0 {
            return Ok(());
        }
        let line = bytes.newlines;
        parser.start_record(bytes);
        match parser.value(bytes, 0) {
            Ok(value) => state.value(&value)?,
            Err(Fail::Syntax(_)) => {
                state.unreadable += 1;
                // A record broken by a raw line feed (inside a string, say) has already ended its
                // line: the next line is the next record.
                if bytes.newlines == line {
                    parser.skip_line(bytes)?;
                }
            }
            Err(other) => return Err(other),
        }
    }
}

// ----------------------------------------------------------------------------------------- rows

/// Whether `s` is a lower-case MusicBrainz id: `[0-9a-f]{8}-[0-9a-f]{4}-…-[0-9a-f]{12}`.
pub(crate) fn is_mbid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, &c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_digit() || (b'a'..=b'f').contains(&c)
            }
        })
}

/// Kotlin's `isNotBlank()`.
fn not_blank(s: &str) -> bool {
    !lj_library::kt::is_blank(s)
}

/// The listen a record describes, or `None` when it is not one.
pub(crate) fn row_of(record: &HashMap<String, Json>) -> Option<ListenRow> {
    let at = listened_at_seconds(get(record, "listened_at"))?;
    let metadata = get(record, "track_metadata")?.as_map()?;
    let info = get(metadata, "additional_info").and_then(Json::as_map);
    let mapping = get(metadata, "mbid_mapping")
        .or_else(|| get(record, "mbid_mapping"))
        .and_then(Json::as_map);
    let duration_ms = info
        .and_then(|i| get(i, "duration_ms"))
        .and_then(Json::to_long)
        .filter(|&d| d > 0)
        .or_else(|| {
            info.and_then(|i| get(i, "duration"))
                .and_then(Json::to_double)
                .filter(|&d| d > 0.0)
                .map(|d| (d * 1000.0) as i64)
        });
    let mbid = [
        info.and_then(|i| get(i, "recording_mbid")),
        mapping.and_then(|m| get(m, "recording_mbid")),
        get(record, "recording_mbid"),
    ]
    .into_iter()
    .flatten()
    .filter_map(Json::as_str)
    .map(|s| lj_library::kt::lowercase(lj_library::kt::trim(s)))
    .find(|s| is_mbid(s));
    let mapped_artist = mapping.and_then(|m| {
        if let Some(name) = get(m, "artist_credit_name").and_then(Json::as_str) {
            return Some(name.to_string());
        }
        let artists: Vec<&HashMap<String, Json>> = get(m, "artists")
            .and_then(Json::as_list)?
            .iter()
            .filter_map(Json::as_map)
            .collect();
        if artists.is_empty() {
            return None;
        }
        Some(
            artists
                .iter()
                .map(|a| {
                    let name = get(a, "artist_credit_name")
                        .and_then(Json::as_str)
                        .unwrap_or("");
                    let join = get(a, "join_phrase").and_then(Json::as_str).unwrap_or("");
                    format!("{name}{join}")
                })
                .collect(),
        )
    });
    let text = |key: &str| {
        get(metadata, key)
            .and_then(Json::as_str)
            .map(str::to_string)
    };
    Some(ListenRow {
        listened_at_seconds: at,
        artist: text("artist_name"),
        title: text("track_name"),
        release: text("release_name"),
        duration_ms,
        recording_mbid: mbid,
        mapped_artist: mapped_artist.filter(|s| not_blank(s)),
        mapped_title: mapping
            .and_then(|m| get(m, "recording_name"))
            .and_then(Json::as_str)
            .filter(|s| not_blank(s))
            .map(str::to_string),
    })
}

/// Epoch seconds from a JSON value: a number (seconds, or milliseconds when that large), digits or
/// ISO 8601.
pub(crate) fn listened_at_seconds(value: Option<&Json>) -> Option<i64> {
    let seconds = match value? {
        Json::Long(v) => *v,
        Json::Double(v) => *v as i64,
        Json::Str(s) => return listened_at_text(s),
        _ => return None,
    };
    normalized_seconds(seconds)
}

/// [`listened_at_seconds`] of a text: digits or ISO 8601.
pub fn listened_at_text(text: &str) -> Option<i64> {
    let trimmed = lj_library::kt::trim(text);
    let seconds = lj_history::kotlin::to_long(trimmed).or_else(|| iso_seconds(trimmed))?;
    normalized_seconds(seconds)
}

/// [`listened_at_seconds`] of a whole number.
pub fn listened_at_number(seconds: i64) -> Option<i64> {
    normalized_seconds(seconds)
}

fn normalized_seconds(seconds: i64) -> Option<i64> {
    let normalized = if seconds > 100_000_000_000 {
        seconds / 1000
    } else {
        seconds
    };
    (normalized > 0).then_some(normalized)
}

/// `\s` of `java.util.regex`: `[ \t\n\x0B\f\r]`.
pub(crate) fn is_java_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r')
}

/// `(\d{4})-(\d{2})-(\d{2})[T ](\d{2}):(\d{2})(?::(\d{2})(?:[.,]\d+)?)?\s*(Z|[+-]\d{2}(?::?\d{2})?)?`
/// matched against the whole text, case-insensitively; `\d` is ASCII.
fn iso_seconds(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    let mut at = 0;
    let digits = |at: &mut usize, n: usize| -> Option<i64> {
        let part = b.get(*at..*at + n)?;
        if !part.iter().all(u8::is_ascii_digit) {
            return None;
        }
        *at += n;
        Some(part.iter().fold(0i64, |v, d| v * 10 + i64::from(d - b'0')))
    };
    let expect = |at: &mut usize, wanted: &[u8]| -> Option<()> {
        let c = *b.get(*at)?;
        wanted.contains(&c).then(|| *at += 1)
    };
    let year = digits(&mut at, 4)?;
    expect(&mut at, b"-")?;
    let month = digits(&mut at, 2)?;
    expect(&mut at, b"-")?;
    let day = digits(&mut at, 2)?;
    expect(&mut at, b"Tt ")?;
    let hour = digits(&mut at, 2)?;
    expect(&mut at, b":")?;
    let minute = digits(&mut at, 2)?;
    let mut second = 0;
    if b.get(at) == Some(&b':') {
        let mut probe = at + 1;
        if let Some(s) = digits(&mut probe, 2) {
            second = s;
            at = probe;
            if matches!(b.get(at), Some(b'.' | b','))
                && b.get(at + 1).is_some_and(u8::is_ascii_digit)
            {
                at += 1;
                while b.get(at).is_some_and(u8::is_ascii_digit) {
                    at += 1;
                }
            }
        }
    }
    while b.get(at).is_some_and(|&c| is_java_space(c)) {
        at += 1;
    }
    let mut offset = 0i64;
    match b.get(at) {
        Some(b'Z' | b'z') => at += 1,
        Some(&sign @ (b'+' | b'-')) => {
            let mut probe = at + 1;
            if let Some(hours) = digits(&mut probe, 2) {
                at = probe;
                let mut minutes = 0;
                let mut after = at;
                if b.get(after) == Some(&b':') {
                    after += 1;
                }
                if let Some(m) = digits(&mut after, 2) {
                    minutes = m;
                    at = after;
                }
                offset = (hours * 3600 + minutes * 60) * if sign == b'-' { -1 } else { 1 };
            }
        }
        _ => {}
    }
    if at != b.len() {
        return None;
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's algorithm).
pub(crate) fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}
