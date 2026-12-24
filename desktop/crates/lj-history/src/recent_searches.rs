// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The queries this device searched for, newest first (port of `RecentSearches.kt` and
//! `RecentSearchFileCodec.kt`).
//!
//! File `recent_searches.txt`: the header `LATENTJAM-RECENT-SEARCHES\t1`, then one record a line,
//! `s` followed by the lower-case hex of the query's UTF-8 bytes, every line ended by `\n` (a `\r`
//! before it is accepted on read). A file without the header is the older layout, one raw query
//! per line. A header with another version is refused (an error, not an empty list). Limits, in
//! UTF-16 units as on the phone: the file at most 4 Mi characters, a query at most 16 KiB, at most
//! 100 records.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use crate::files::{changed_meanwhile, LinesStore, SinceRead, TrackedFile, CHANGE_ATTEMPTS};
use crate::kotlin;

const HEADER: &str = "LATENTJAM-RECENT-SEARCHES\t1";
const VERSIONED_HEADER_PREFIX: &str = "LATENTJAM-RECENT-SEARCHES\t";
const MAX_FILE_CHARS: usize = 4 * 1024 * 1024;
const MAX_QUERY_BYTES: usize = 16 * 1024;
const MAX_QUERIES: usize = 100;

/// Up to this many queries are shown by default.
pub const DEFAULT_LIMIT: usize = 8;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

/// `RecentSearchFileCodec.encode`.
pub fn encode(queries: &[String]) -> io::Result<String> {
    if queries.len() > MAX_QUERIES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Too many recent searches",
        ));
    }
    let mut out = String::new();
    out.push_str(HEADER);
    out.push('\n');
    for query in queries {
        if kotlin::utf16_len(query) > MAX_QUERY_BYTES || query.len() > MAX_QUERY_BYTES {
            return Err(invalid("Recent search is too large"));
        }
        out.push('s');
        out.push_str(&kotlin::encode_hex(query));
        out.push('\n');
    }
    if kotlin::utf16_len(&out) > MAX_FILE_CHARS {
        return Err(invalid("Recent-search data is too large"));
    }
    Ok(out)
}

fn index_of(units: &[u16], unit: u16, from: usize) -> Option<usize> {
    units[from..]
        .iter()
        .position(|u| *u == unit)
        .map(|p| p + from)
}

const NL: u16 = b'\n' as u16;
const CR: u16 = b'\r' as u16;

/// `RecentSearchFileCodec.decode`: an error for a damaged versioned file.
pub fn decode(contents: &str) -> io::Result<Vec<String>> {
    if contents.is_empty() {
        return Ok(Vec::new());
    }
    let units: Vec<u16> = contents.encode_utf16().collect();
    if units.len() > MAX_FILE_CHARS {
        return Err(invalid("Recent-search data is too large"));
    }
    let header: Vec<u16> = HEADER.encode_utf16().collect();
    let first_end = index_of(&units, NL, 0).unwrap_or(units.len());
    let normalized_first_end = if first_end > 0 && units[first_end - 1] == CR {
        first_end - 1
    } else {
        first_end
    };
    if !units.starts_with(&header) || normalized_first_end != header.len() {
        if contents.starts_with(VERSIONED_HEADER_PREFIX) {
            return Err(invalid("Unsupported recent-search data version"));
        }
        return decode_legacy(&units);
    }
    let mut result = Vec::new();
    let mut offset = if first_end < units.len() {
        first_end + 1
    } else {
        units.len()
    };
    while offset < units.len() {
        let newline = index_of(&units, NL, offset);
        let raw_end = newline.unwrap_or(units.len());
        let end = if raw_end > offset && units[raw_end - 1] == CR {
            raw_end - 1
        } else {
            raw_end
        };
        if end <= offset {
            return Err(invalid("Invalid recent-search record"));
        }
        if result.len() >= MAX_QUERIES {
            return Err(invalid("Too many recent searches"));
        }
        let encoded_length = end - offset;
        if encoded_length > 1 + MAX_QUERY_BYTES * 2 {
            return Err(invalid("Recent search is too large"));
        }
        if units[offset] != u16::from(b's') || encoded_length % 2 != 1 {
            return Err(invalid("Invalid recent-search record"));
        }
        let byte_count = (encoded_length - 1) / 2;
        let mut bytes = Vec::with_capacity(byte_count);
        for index in 0..byte_count {
            let high = kotlin::digit_of(units[offset + 1 + index * 2], 16);
            let low = kotlin::digit_of(units[offset + 2 + index * 2], 16);
            match (high, low) {
                (Some(high), Some(low)) => bytes.push(((high << 4) | low) as u8),
                _ => return Err(invalid("Invalid recent-search record")),
            }
        }
        match String::from_utf8(bytes) {
            Ok(query) => result.push(query),
            Err(_) => return Err(invalid("Invalid UTF-8 in recent-search data")),
        }
        offset = match newline {
            Some(newline) => newline + 1,
            None => units.len(),
        };
    }
    Ok(result)
}

/// [`decode`] for the file as it is stored: a damaged record (or one too large) is left out and the
/// others stay, so one of them never takes the searches, or a backup of everything, with it. An
/// error only for a later version's file, which is not guessed at.
pub fn decode_stored(contents: &str) -> io::Result<Vec<String>> {
    let strict = decode(contents);
    if strict.is_ok() {
        return strict;
    }
    let mut lines = contents.lines().peekable();
    let versioned = lines.next_if(|first| *first == HEADER).is_some();
    if !versioned && contents.starts_with(VERSIONED_HEADER_PREFIX) {
        return strict;
    }
    let read = |line: &str| {
        let one = if versioned {
            decode(&format!("{HEADER}\n{line}\n"))
        } else {
            decode(line)
        };
        one.unwrap_or_default()
    };
    Ok(lines.flat_map(read).take(MAX_QUERIES).collect())
}

fn decode_legacy(units: &[u16]) -> io::Result<Vec<String>> {
    let mut result = Vec::new();
    let mut offset = 0;
    while offset < units.len() {
        if result.len() >= MAX_QUERIES {
            return Err(invalid("Too many recent searches"));
        }
        let newline = index_of(units, NL, offset);
        let raw_end = newline.unwrap_or(units.len());
        let end = if raw_end > offset && units[raw_end - 1] == CR {
            raw_end - 1
        } else {
            raw_end
        };
        if end - offset > MAX_QUERY_BYTES {
            return Err(invalid("Recent search is too large"));
        }
        result.push(String::from_utf16_lossy(&units[offset..end]));
        offset = match newline {
            Some(newline) => newline + 1,
            None => units.len(),
        };
    }
    Ok(result)
}

/// `recent_searches.txt` (`FileRecentSearchStore`): read whole, rewritten whole. It knows the
/// file as it last read or wrote it, as [LinesFile](crate::files::LinesFile) does.
#[derive(Clone, Debug)]
pub struct RecentSearchFile {
    file: TrackedFile,
}

impl RecentSearchFile {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        RecentSearchFile {
            file: TrackedFile::new(path),
        }
    }

    pub fn path(&self) -> &Path {
        self.file.path()
    }

    fn rewrite(&mut self, queries: &[String], checked: bool) -> io::Result<bool> {
        let text = encode(queries)?;
        self.file
            .rewrite(checked, |writer| writer.write_all(text.as_bytes()))
    }
}

impl LinesStore for RecentSearchFile {
    fn read(&mut self) -> io::Result<Vec<String>> {
        match self.file.read_all()? {
            Some(bytes) => decode_stored(&String::from_utf8_lossy(&bytes)),
            None => Ok(Vec::new()),
        }
    }

    fn write(&mut self, queries: &[String]) -> io::Result<()> {
        self.rewrite(queries, false).map(|_| ())
    }

    fn since_read(&mut self) -> io::Result<SinceRead> {
        Ok(if self.file.unchanged()? {
            SinceRead::Unchanged
        } else {
            SinceRead::Changed
        })
    }

    fn write_if_unchanged(&mut self, queries: &[String]) -> io::Result<bool> {
        self.rewrite(queries, true)
    }
}

struct Inner<S> {
    store: S,
    loaded: bool,
    queries: Vec<String>,
}

/// `DefaultRecentSearches`: case-insensitively de-duplicated, most recent first, capped.
pub struct RecentSearches<S: LinesStore> {
    inner: Mutex<Inner<S>>,
    cap: usize,
}

impl<S: LinesStore> RecentSearches<S> {
    pub fn new(store: S) -> Self {
        Self::with_cap(store, 12)
    }

    pub fn with_cap(store: S, cap: usize) -> Self {
        RecentSearches {
            inner: Mutex::new(Inner {
                store,
                loaded: false,
                queries: Vec::new(),
            }),
            cap,
        }
    }

    fn loaded(&self) -> io::Result<std::sync::MutexGuard<'_, Inner<S>>> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if !inner.loaded {
            Self::reread(&mut inner)?;
            inner.loaded = true;
        }
        Ok(inner)
    }

    /// The queries as the store holds them now; a failed read keeps those held.
    fn reread(inner: &mut Inner<S>) -> io::Result<()> {
        let stored = inner.store.read()?;
        inner.queries = stored
            .into_iter()
            .filter(|q| !kotlin::is_blank(q))
            .collect();
        Ok(())
    }

    /// Makes [change] on the queries as the store holds them now (read again when another writer
    /// changed them since), writes its result, and then holds it; `None` from [change] writes
    /// nothing. A failed write or read changes nothing here.
    fn change(&self, change: impl Fn(&[String]) -> Option<Vec<String>>) -> io::Result<()> {
        let mut inner = self.loaded()?;
        for _ in 0..CHANGE_ATTEMPTS {
            if inner.store.since_read()? == SinceRead::Changed {
                Self::reread(&mut inner)?;
            }
            let Some(replacement) = change(&inner.queries) else {
                return Ok(());
            };
            if inner.store.write_if_unchanged(&replacement)? {
                inner.queries = replacement;
                return Ok(());
            }
        }
        Err(changed_meanwhile())
    }

    fn normalize(&self, values: &[String]) -> Vec<String> {
        let mut result: Vec<String> = Vec::new();
        for value in values {
            let trimmed = kotlin::trim(value);
            if !trimmed.is_empty()
                && !result
                    .iter()
                    .any(|it| kotlin::equals_ignore_case(it, trimmed))
            {
                result.push(trimmed.to_owned());
            }
        }
        result.truncate(self.cap);
        result
    }

    /// Up to [limit] most recent queries, newest first.
    pub fn recent(&self, limit: usize) -> io::Result<Vec<String>> {
        let inner = self.loaded()?;
        Ok(inner.queries.iter().take(limit).cloned().collect())
    }

    /// Records a query, moving it to the front if already present (in any case).
    pub fn record(&self, query: &str) -> io::Result<()> {
        let trimmed = kotlin::trim(query);
        if trimmed.is_empty() {
            return Ok(());
        }
        self.change(|queries| {
            let mut replacement = vec![trimmed.to_owned()];
            replacement.extend(
                queries
                    .iter()
                    .filter(|it| !kotlin::equals_ignore_case(it, trimmed))
                    .cloned(),
            );
            replacement.truncate(self.cap);
            Some(replacement)
        })
    }

    /// Forgets one query (in any case).
    pub fn remove(&self, query: &str) -> io::Result<()> {
        self.change(|queries| {
            let replacement: Vec<String> = queries
                .iter()
                .filter(|it| !kotlin::equals_ignore_case(it, query))
                .cloned()
                .collect();
            (replacement.len() != queries.len()).then_some(replacement)
        })
    }

    /// Forgets every query, also those of a file this build cannot make out.
    pub fn clear(&self) -> io::Result<()> {
        match self.change(|_| Some(Vec::new())) {
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
                inner.store.write(&[])?;
                inner.queries.clear();
                inner.loaded = true;
                Ok(())
            }
            done => done,
        }
    }

    /// Replaces the local list with [queries], newest first.
    pub fn replace(&self, queries: &[String]) -> io::Result<()> {
        let replacement = self.normalize(queries);
        self.change(|_| Some(replacement.clone()))
    }

    /// Adds [imported] (newest first) after the local list, in one locked step.
    pub fn merge(&self, imported: &[String]) -> io::Result<()> {
        self.change(|queries| {
            let mut all = queries.to_vec();
            all.extend_from_slice(imported);
            Some(self.normalize(&all))
        })
    }
}
