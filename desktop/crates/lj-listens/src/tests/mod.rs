// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: ListenBrainzExportReaderTest.kt (ListenBrainzTestExports), the shared helpers.

//! The phone's tests of the import, ported with the same expectations, and the desktop's own
//! (hostile input, removal, export). Synthetic data only.

use std::collections::HashSet;
use std::io::{self, Read};

use lj_history::{ListeningHistory, MemoryHistoryStore};
use lj_smart::TrackDescriptor;

use crate::reader::{self, ListenRow, ReadError, ReadSummary};

mod export;
mod fixes;
mod hostile;
mod import;
mod lastfm;
mod matcher;
mod reader_tests;

/// One listen as a ListenBrainz export line (`ListenBrainzTestExports.listen`).
pub(crate) fn listen(
    at: i64,
    artist: &str,
    title: &str,
    release: Option<&str>,
    duration_ms: Option<i64>,
) -> String {
    let mut s = format!(
        "{{\"listened_at\": {at}, \"recording_msid\": \"x\", \"track_metadata\": {{\"artist_name\": \"{artist}\", \"track_name\": \"{title}\""
    );
    if let Some(release) = release {
        s.push_str(&format!(", \"release_name\": \"{release}\""));
    }
    if let Some(duration) = duration_ms {
        s.push_str(&format!(
            ", \"additional_info\": {{\"duration_ms\": {duration}}}"
        ));
    }
    s.push_str("}}");
    s
}

/// [`listen`] with only the fields every row has.
pub(crate) fn plain(at: i64, artist: &str, title: &str) -> String {
    listen(at, artist, title, None, None)
}

/// Serves bytes at most `chunk` at a time, as a slow stream would (`ListenBrainzTestExports.input`).
pub(crate) struct Chunked {
    bytes: Vec<u8>,
    at: usize,
    chunk: usize,
}

pub(crate) fn input(bytes: impl Into<Vec<u8>>, chunk: usize) -> Chunked {
    Chunked {
        bytes: bytes.into(),
        at: 0,
        chunk,
    }
}

impl Read for Chunked {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = buffer.len().min(self.chunk).min(self.bytes.len() - self.at);
        buffer[..count].copy_from_slice(&self.bytes[self.at..self.at + count]);
        self.at += count;
        Ok(count)
    }
}

/// A ZIP of uncompressed entries with sizes in the local headers (CRCs are not checked)
/// (`ListenBrainzTestExports.storedZip`).
pub(crate) fn stored_zip(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut out = Vec::new();
    let le16 = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&(v as u16).to_le_bytes());
    let le32 = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
    for (name, text) in entries {
        le32(&mut out, 0x0403_4b50);
        le16(&mut out, 20);
        le16(&mut out, 0);
        le16(&mut out, 0);
        le16(&mut out, 0);
        le16(&mut out, 0);
        le32(&mut out, 0);
        le32(&mut out, text.len() as u32);
        le32(&mut out, text.len() as u32);
        le16(&mut out, name.len() as u32);
        le16(&mut out, 0);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(text.as_bytes());
    }
    // The central directory is never read; its signature ends the walk.
    le32(&mut out, 0x0201_4b50);
    out.extend_from_slice(&[0; 42]);
    out
}

/// Every row of `input`, and the summary.
pub(crate) fn read_all(input: impl Read) -> Result<(Vec<ListenRow>, ReadSummary), ReadError> {
    let mut rows = Vec::new();
    let summary = reader::read(input, |row| {
        rows.push(row);
        Ok(())
    })?;
    Ok((rows, summary))
}

pub(crate) fn track(
    id: &str,
    artist: &str,
    title: &str,
    duration_ms: Option<i64>,
) -> TrackDescriptor {
    TrackDescriptor {
        id: id.to_string(),
        artist: Some(artist.to_string()),
        title: Some(title.to_string()),
        duration_ms,
        ..TrackDescriptor::default()
    }
}

pub(crate) fn row(
    artist: Option<&str>,
    title: Option<&str>,
    release: Option<&str>,
    duration_ms: Option<i64>,
) -> ListenRow {
    ListenRow {
        duration_ms,
        ..ListenRow::new(1_700_000_000, artist, title, release)
    }
}

pub(crate) fn history() -> ListeningHistory<MemoryHistoryStore> {
    ListeningHistory::new(MemoryHistoryStore::new(Vec::new()))
}

pub(crate) fn ids(ids: &[&str]) -> HashSet<String> {
    ids.iter().map(|s| s.to_string()).collect()
}
