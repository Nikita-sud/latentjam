// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: library/ImportScanCache.kt (the iOS import scan's stored form; byte-compatible).

use lj_tags::checksums::Crc32;

/// What a scan read out of one imported file. The rest of the file's descriptor follows from
/// where the file is.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ImportedFileTags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub duration_ms: Option<i64>,
    pub year: Option<i32>,
    pub track_number: Option<i32>,
    pub disc_number: Option<i32>,
    pub album_artist: Option<String>,
    /// The cover's file NAME in the cache folder, never its path.
    pub cover_file: Option<String>,
}

/// One imported file as a scan left it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportScanEntry {
    pub relative_path: String,
    pub size_bytes: i64,
    pub modified_at_ms: i64,
    pub added_at_ms: Option<i64>,
    pub tags: ImportedFileTags,
}

/// The file name the iOS app stores the cache under.
pub const FILE_NAME: &str = "ios_import_scan_v1";

const MAGIC: i32 = 0x4C4A_4953; // "LJIS"
const LAYOUT: i32 = 1;

/// The smallest entry: an empty path, two longs, and a flag or length for each optional field.
const MIN_ENTRY_BYTES: i64 = 4 + 8 + 8 + 1 + 4 * 4 + 1 + 3 + 4 + 4;

/// Big-endian, strings as an `i32` byte length (-1 = none) and UTF-8, optionals as a 0/1 flag
/// byte and the value, the whole followed by its CRC-32.
pub fn encode(build: &str, entries: &[ImportScanEntry]) -> Vec<u8> {
    let mut out = Writer(Vec::with_capacity(4096));
    out.int(MAGIC);
    out.int(LAYOUT);
    out.string(Some(build));
    // Kotlin's `Collection.size` is an Int.
    out.int(i32::try_from(entries.len()).unwrap_or(i32::MAX));
    for entry in entries {
        out.string(Some(&entry.relative_path));
        out.long(entry.size_bytes);
        out.long(entry.modified_at_ms);
        out.optional_long(entry.added_at_ms);
        let tags = &entry.tags;
        out.string(tags.title.as_deref());
        out.string(tags.artist.as_deref());
        out.string(tags.album.as_deref());
        out.string(tags.genre.as_deref());
        out.optional_long(tags.duration_ms);
        out.optional_int(tags.year);
        out.optional_int(tags.track_number);
        out.optional_int(tags.disc_number);
        out.string(tags.album_artist.as_deref());
        out.string(tags.cover_file.as_deref());
    }
    let mut body = out.0;
    let crc = Crc32::of(&body) as i32;
    body.extend_from_slice(&crc.to_be_bytes());
    body
}

/// `None` for anything that is not a whole file written by the same `build` (cut short,
/// damaged, another build, another layout). Strings decode leniently, as Kotlin's
/// `decodeToString` does: malformed UTF-8 becomes U+FFFD.
pub fn decode(build: &str, bytes: &[u8]) -> Option<Vec<ImportScanEntry>> {
    if bytes.len() < 4 {
        return None;
    }
    let body_size = bytes.len() - 4;
    let stored = Reader::new(&bytes[body_size..]).int()?;
    if stored != Crc32::of(&bytes[..body_size]) as i32 {
        return None;
    }
    let mut input = Reader::new(&bytes[..body_size]);
    if input.int()? != MAGIC || input.int()? != LAYOUT {
        return None;
    }
    if input.string()?.as_deref() != Some(build) {
        return None;
    }
    let count = input.int()?;
    if count < 0 || i64::from(count) * MIN_ENTRY_BYTES > input.remaining() as i64 {
        return None;
    }
    let mut entries = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let relative_path = input.string()??;
        let size_bytes = input.long()?;
        let modified_at_ms = input.long()?;
        let added_at_ms = input.optional_long()?;
        let tags = ImportedFileTags {
            title: input.string()?,
            artist: input.string()?,
            album: input.string()?,
            genre: input.string()?,
            duration_ms: input.optional_long()?,
            year: input.optional_int()?,
            track_number: input.optional_int()?,
            disc_number: input.optional_int()?,
            album_artist: input.string()?,
            cover_file: input.string()?,
        };
        entries.push(ImportScanEntry {
            relative_path,
            size_bytes,
            modified_at_ms,
            added_at_ms,
            tags,
        });
    }
    (input.remaining() == 0).then_some(entries)
}

struct Writer(Vec<u8>);

impl Writer {
    fn byte(&mut self, value: u8) {
        self.0.push(value);
    }

    fn int(&mut self, value: i32) {
        self.0.extend_from_slice(&value.to_be_bytes());
    }

    fn long(&mut self, value: i64) {
        self.0.extend_from_slice(&value.to_be_bytes());
    }

    /// A length of -1 is none: an empty string and a missing one are different tags.
    fn string(&mut self, value: Option<&str>) {
        match value {
            None => self.int(-1),
            Some(v) => {
                self.int(i32::try_from(v.len()).unwrap_or(i32::MAX));
                self.0.extend_from_slice(v.as_bytes());
            }
        }
    }

    fn optional_long(&mut self, value: Option<i64>) {
        self.byte(u8::from(value.is_some()));
        if let Some(v) = value {
            self.long(v);
        }
    }

    fn optional_int(&mut self, value: Option<i32>) {
        self.byte(u8::from(value.is_some()));
        if let Some(v) = value {
            self.int(v);
        }
    }
}

/// Every read answers `None` where Kotlin's reader throws `Truncated`.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Reader { bytes, at: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.at
    }

    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        if count > self.remaining() {
            return None;
        }
        let out = &self.bytes[self.at..self.at + count];
        self.at += count;
        Some(out)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn int(&mut self) -> Option<i32> {
        self.take(4)
            .map(|b| i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn long(&mut self) -> Option<i64> {
        self.take(8).map(|b| {
            let mut a = [0u8; 8];
            a.copy_from_slice(b);
            i64::from_be_bytes(a)
        })
    }

    /// Outer `None` = truncated; inner `None` = a stored null.
    fn string(&mut self) -> Option<Option<String>> {
        let length = self.int()?;
        if length == -1 {
            return Some(None);
        }
        let length = usize::try_from(length).ok()?;
        let bytes = self.take(length)?;
        Some(Some(String::from_utf8_lossy(bytes).into_owned()))
    }

    fn optional_long(&mut self) -> Option<Option<i64>> {
        match self.byte()? {
            0 => Some(None),
            1 => self.long().map(Some),
            _ => None,
        }
    }

    fn optional_int(&mut self) -> Option<Option<i32>> {
        match self.byte()? {
            0 => Some(None),
            1 => self.int().map(Some),
            _ => None,
        }
    }
}
