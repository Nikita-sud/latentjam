// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Readers of the golden's files: the JSON-lines outputs (streamed), and every input of a library
//! folder (`inputs/<lib>/`): `library.jsonl`, the LJIX vector files, `full/listen_events.jsonl`,
//! `full/smart_history_events.jsonl`, `full/listening_history.log`, `full/favorites.txt`,
//! `full/playlists.txt`, `text/strings.txt` + `ids.txt` + `vectors.f32`, the stand's
//! `seeds*.tsv` and `library.tsv`, and `out/SHA256SUMS`.

use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::marker::PhantomData;

use lj_analysis::store::{FileStore, IndexStore, StoredRow};
use lj_history::kotlin::{decode_hex, jvm_lines};
use lj_history::types::ListenEvent;

use super::json::{self, Json, JsonError};
use super::model::{
    read_listen_event, Call, Queue, Scenario, SmartHistoryEvent, Trace, TrackDescriptor,
};
use super::sha256;
use super::{Golden, GoldenError, Result};

/// A record type of a JSON-lines file.
pub trait Record: Sized {
    /// Reads one line's value.
    fn read(v: Json) -> std::result::Result<Self, JsonError>;
}

impl Record for Scenario {
    fn read(v: Json) -> std::result::Result<Self, JsonError> {
        Scenario::read(v)
    }
}

impl Record for Call {
    fn read(v: Json) -> std::result::Result<Self, JsonError> {
        Call::read(v)
    }
}

impl Record for Queue {
    fn read(v: Json) -> std::result::Result<Self, JsonError> {
        Queue::read(v)
    }
}

impl Record for Trace {
    fn read(v: Json) -> std::result::Result<Self, JsonError> {
        Trace::read(v)
    }
}

impl Record for TrackDescriptor {
    fn read(v: Json) -> std::result::Result<Self, JsonError> {
        TrackDescriptor::read(v)
    }
}

impl Record for SmartHistoryEvent {
    fn read(v: Json) -> std::result::Result<Self, JsonError> {
        SmartHistoryEvent::read(v)
    }
}

/// `ListenEvent` lines (`listen_events.jsonl`).
pub struct Listen(pub ListenEvent);

impl Record for Listen {
    fn read(v: Json) -> std::result::Result<Self, JsonError> {
        read_listen_event(v).map(Listen)
    }
}

/// A JSON-lines file read one line at a time: every line one record, no blank lines.
pub struct Jsonl<T> {
    file: String,
    lines: std::io::Lines<BufReader<File>>,
    line: usize,
    _record: PhantomData<T>,
}

impl<T: Record> Jsonl<T> {
    /// Opens `relative` in `golden`.
    pub fn open(golden: &Golden, relative: &str) -> Result<Jsonl<T>> {
        let path = golden.path(relative)?;
        let f = File::open(&path).map_err(|e| GoldenError::new(relative, e.to_string()))?;
        Ok(Jsonl {
            file: relative.to_string(),
            lines: BufReader::with_capacity(1 << 16, f).lines(),
            line: 0,
            _record: PhantomData,
        })
    }

    /// The file's name, relative to the golden folder.
    pub fn file(&self) -> &str {
        &self.file
    }
}

impl<T: Record> Iterator for Jsonl<T> {
    type Item = Result<T>;

    fn next(&mut self) -> Option<Result<T>> {
        let text = self.lines.next()?;
        self.line += 1;
        let line = self.line;
        let file = &self.file;
        Some(
            text.map_err(|e| GoldenError::at(file, line, e.to_string()))
                .and_then(|t| {
                    if t.is_empty() {
                        return Err(GoldenError::at(file, line, "blank line"));
                    }
                    json::parse(&t)
                        .and_then(T::read)
                        .map_err(|e| GoldenError::at(file, line, e.to_string()))
                }),
        )
    }
}

/// Every record of a JSON-lines file.
pub fn read_all<T: Record>(golden: &Golden, relative: &str) -> Result<Vec<T>> {
    Jsonl::<T>::open(golden, relative)?.collect()
}

fn read_bytes(golden: &Golden, relative: &str) -> Result<Vec<u8>> {
    let path = golden.path(relative)?;
    std::fs::read(&path).map_err(|e| GoldenError::new(relative, e.to_string()))
}

fn read_text(golden: &Golden, relative: &str) -> Result<String> {
    String::from_utf8(read_bytes(golden, relative)?)
        .map_err(|_| GoldenError::new(relative, "not UTF-8"))
}

/// The lines of a text file that ends each line with `\n` (an empty file has none); `\r` and a
/// missing final newline are errors.
fn strict_lines<'a>(relative: &str, text: &'a str) -> Result<Vec<&'a str>> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    if text.contains('\r') {
        return Err(GoldenError::new(relative, "carriage return in a line file"));
    }
    let Some(body) = text.strip_suffix('\n') else {
        return Err(GoldenError::new(relative, "the last line has no newline"));
    };
    Ok(body.split('\n').collect())
}

/// The SHA-256 of a file (lowercase hex) and its size.
pub fn digest(golden: &Golden, relative: &str) -> Result<(String, u64)> {
    let path = golden.path(relative)?;
    let f = File::open(&path).map_err(|e| GoldenError::new(relative, e.to_string()))?;
    sha256::hex_digest_of(BufReader::new(f)).map_err(|e| GoldenError::new(relative, e.to_string()))
}

/// `out/SHA256SUMS`: (digest, path) per line, `sha256sum` format (two spaces).
pub fn read_sha256sums(golden: &Golden) -> Result<Vec<(String, String)>> {
    let file = "out/SHA256SUMS";
    let text = read_text(golden, file)?;
    strict_lines(file, &text)?
        .into_iter()
        .enumerate()
        .map(|(i, line)| {
            let (sum, path) = line
                .split_once("  ")
                .ok_or_else(|| GoldenError::at(file, i + 1, "expected `digest  path`"))?;
            if sum.len() != 64 || !sum.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
                return Err(GoldenError::at(file, i + 1, "bad digest"));
            }
            Ok((sum.to_string(), path.to_string()))
        })
        .collect()
}

/// `out/run.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSummary {
    /// `engines`.
    pub engines: i64,
    /// `calls`.
    pub calls: i64,
    /// `encoderMisses`: strings the text encoder had no vector for (by kind).
    pub encoder_misses: Vec<(String, i64)>,
    /// `embedCalls`: the audio backend's embed attempts.
    pub embed_calls: i64,
    /// `classifyCalls`.
    pub classify_calls: i64,
    /// `traceMode`.
    pub trace_mode: String,
}

/// Reads `out/run.json`.
pub fn read_run(golden: &Golden) -> Result<RunSummary> {
    let file = "out/run.json";
    let text = read_text(golden, file)?;
    let wrap = |e: JsonError| GoldenError::new(file, e.to_string());
    let mut o = json::Obj::new(
        json::parse(text.trim_end_matches('\n')).map_err(wrap)?,
        "run",
    )
    .map_err(wrap)?;
    let engines = o.int("engines").map_err(wrap)?;
    let calls = o.int("calls").map_err(wrap)?;
    let misses = o.obj("encoderMisses").map_err(wrap)?;
    let encoder_misses = misses
        .rest()
        .into_iter()
        .map(|(k, v)| {
            json::value::int(v, &format!("run.encoderMisses.{k}"))
                .map(|n| (k, n))
                .map_err(wrap)
        })
        .collect::<Result<Vec<_>>>()?;
    let r = RunSummary {
        engines,
        calls,
        encoder_misses,
        embed_calls: o.int("embedCalls").map_err(wrap)?,
        classify_calls: o.int("classifyCalls").map_err(wrap)?,
        trace_mode: o.string("traceMode").map_err(wrap)?,
    };
    o.finish().map_err(wrap)?;
    Ok(r)
}

/// An LJIX vector file as stored (LJIX v3, big-endian, with identities), read by
/// `lj_analysis`'s `FileStore` (the port of the phone's `FileIndexStore.kt`).
#[derive(Debug, Clone, PartialEq)]
pub struct VectorFile {
    /// The model version the file is keyed by.
    pub version: String,
    /// Row width.
    pub dim: usize,
    /// The rows in file order, float32 as stored (the engine rounds audio and Engine B text rows
    /// to halves when it loads them).
    pub rows: Vec<StoredRow>,
    /// Remembered failures (id, identity).
    pub failed: Vec<(String, String)>,
}

impl VectorFile {
    /// The row of `id`.
    pub fn row(&self, id: &str) -> Option<&StoredRow> {
        self.rows.iter().find(|r| r.id == id)
    }
}

/// Reads an LJIX file keyed by `version`; a damaged file, a wrong version or a non-finite row
/// (which the store would drop silently) is an error.
pub fn read_vectors(golden: &Golden, relative: &str, version: &str) -> Result<VectorFile> {
    let path = golden.path(relative)?;
    let (dir, name) = match (path.parent(), path.file_name().and_then(|n| n.to_str())) {
        (Some(d), Some(n)) => (d.to_path_buf(), n.to_string()),
        _ => return Err(GoldenError::new(relative, "not a file path")),
    };
    // A float store (`half = false`) only reads: no migration writes into the folder.
    let mut store = FileStore::with_limit(&dir, &name, i64::MAX - 1, false);
    let snapshot = store
        .load_snapshot(version)
        .map_err(|e| GoldenError::new(relative, e.to_string()))?
        .ok_or_else(|| {
            GoldenError::new(
                relative,
                format!("not a readable LJIX file for version {version}"),
            )
        })?;
    // The header's row count, to notice rows the store dropped.
    let bytes = read_bytes(golden, relative)?;
    let header_count =
        header_row_count(&bytes).ok_or_else(|| GoldenError::new(relative, "short LJIX header"))?;
    if header_count != snapshot.rows.len() {
        return Err(GoldenError::new(
            relative,
            format!(
                "{} rows declared, {} read (non-finite rows?)",
                header_count,
                snapshot.rows.len()
            ),
        ));
    }
    let dim = header_dim(&bytes).unwrap_or(0);
    if snapshot.rows.iter().any(|r| r.vector.len() != dim) {
        return Err(GoldenError::new(relative, "a row of another width"));
    }
    Ok(VectorFile {
        version: version.to_string(),
        dim,
        rows: snapshot.rows,
        failed: snapshot.failed,
    })
}

/// The LJIX header's (format ≥ 2) dimension and count, after magic, format and the sized version.
fn header_fields(bytes: &[u8]) -> Option<(usize, usize)> {
    let be = |at: usize| -> Option<i32> {
        Some(i32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    let version_len = usize::try_from(be(8)?).ok()?;
    let at = 12 + version_len;
    let dim = usize::try_from(be(at)?).ok()?;
    let count = usize::try_from(be(at + 4)?).ok()?;
    Some((dim, count))
}

fn header_row_count(bytes: &[u8]) -> Option<usize> {
    header_fields(bytes).map(|h| h.1)
}

fn header_dim(bytes: &[u8]) -> Option<usize> {
    header_fields(bytes).map(|h| h.0)
}

/// `full/listening_history.log` parsed line by line with `lj_history`'s `ListenEvent.parse` (the
/// port of `ListenEvent.parse`); a line it rejects is an error.
pub fn read_history_log(golden: &Golden, relative: &str) -> Result<Vec<ListenEvent>> {
    let bytes = read_bytes(golden, relative)?;
    let mut out = Vec::new();
    let mut bad: Option<usize> = None;
    let mut n = 0usize;
    jvm_lines(&bytes, |line| {
        n += 1;
        match ListenEvent::parse(line) {
            Some(e) => out.push(e),
            None => {
                bad.get_or_insert(n);
            }
        }
    });
    match bad {
        Some(line) => Err(GoldenError::at(
            relative,
            line,
            "not a listening history line",
        )),
        None => Ok(out),
    }
}

/// `full/favorites.txt`: one id per line, newest first.
pub fn read_favourites(golden: &Golden, relative: &str) -> Result<Vec<String>> {
    let text = read_text(golden, relative)?;
    strict_lines(relative, &text)?
        .into_iter()
        .enumerate()
        .map(|(i, l)| {
            if l.trim().is_empty() || l.trim() != l {
                Err(GoldenError::at(relative, i + 1, "not a bare id"))
            } else {
                Ok(l.to_string())
            }
        })
        .collect()
}

/// One line of `full/playlists.txt` in the app's v5 format (`PlaylistSerializer`): fields split
/// by U+001F, text and ids hex-encoded UTF-8.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawPlaylist {
    /// The playlist's id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// `createdAtMs`.
    pub created_at_ms: i64,
    /// The tracks, in playlist order.
    pub track_ids: Vec<String>,
    /// "Keep together in SMART".
    pub include_in_smart: bool,
    /// The custom cover, `None` for automatic.
    pub custom_artwork_ref: Option<String>,
    /// Oldest addition first.
    pub added_track_ids: Vec<String>,
}

/// `full/playlists.txt`, v5 lines only (eight fields, every one well formed).
pub fn read_playlists(golden: &Golden, relative: &str) -> Result<Vec<RawPlaylist>> {
    let text = read_text(golden, relative)?;
    let lines = strict_lines(relative, &text)?;
    let mut out = Vec::with_capacity(lines.len());
    for (i, line) in lines.into_iter().enumerate() {
        let fail = |m: &str| GoldenError::at(relative, i + 1, m);
        let parts: Vec<&str> = line.split('\u{1F}').collect();
        if parts.len() != 8 || parts[0] != "v5" {
            return Err(fail("not a v5 playlist line of eight fields"));
        }
        let hex = |s: &str| decode_hex(s).ok_or_else(|| fail("bad hex text"));
        let ids = |s: &str| -> Result<Vec<String>> {
            s.split(',')
                .filter(|e| !e.is_empty())
                .map(|e| decode_hex(e).ok_or_else(|| fail("bad hex id")))
                .collect()
        };
        let include_in_smart = match parts[5] {
            "1" => true,
            "0" => false,
            _ => return Err(fail("bad SMART flag")),
        };
        let artwork = hex(parts[6])?;
        out.push(RawPlaylist {
            id: hex(parts[1])?,
            name: hex(parts[2])?,
            created_at_ms: parts[3].parse().map_err(|_| fail("bad creation time"))?,
            track_ids: ids(parts[4])?,
            include_in_smart,
            custom_artwork_ref: if artwork.trim().is_empty() {
                None
            } else {
                Some(artwork)
            },
            added_track_ids: ids(parts[7])?,
        });
    }
    Ok(out)
}

/// `text/`: the strings the engine asked its encoder for, their WordPiece ids and the vectors.
#[derive(Debug, Clone, PartialEq)]
pub struct TextEncoderData {
    /// `strings.txt`, one per line.
    pub strings: Vec<String>,
    /// `ids.txt`: the token ids of each string.
    pub token_ids: Vec<Vec<i32>>,
    /// `vectors.f32`: [`Self::DIM`] little-endian floats per string, flat.
    pub vectors: Vec<f32>,
}

impl TextEncoderData {
    /// The encoder's output width.
    pub const DIM: usize = 384;

    /// The vector of string `i`; `None` past the end.
    pub fn vector(&self, i: usize) -> Option<&[f32]> {
        self.vectors.get(i * Self::DIM..(i + 1) * Self::DIM)
    }
}

/// Reads `<dir>/strings.txt`, `ids.txt` and `vectors.f32`; the three must agree in count.
pub fn read_text_encoder(golden: &Golden, dir: &str) -> Result<TextEncoderData> {
    let strings_file = format!("{dir}/strings.txt");
    let ids_file = format!("{dir}/ids.txt");
    let vectors_file = format!("{dir}/vectors.f32");
    let strings_text = read_text(golden, &strings_file)?;
    let strings: Vec<String> = strict_lines(&strings_file, &strings_text)?
        .into_iter()
        .map(str::to_string)
        .collect();
    let ids_text = read_text(golden, &ids_file)?;
    let token_ids: Vec<Vec<i32>> = strict_lines(&ids_file, &ids_text)?
        .into_iter()
        .enumerate()
        .map(|(i, l)| {
            l.split(',')
                .map(|t| {
                    t.parse::<i32>()
                        .map_err(|_| GoldenError::at(&ids_file, i + 1, "bad token id"))
                })
                .collect()
        })
        .collect::<Result<_>>()?;
    let bytes = read_bytes(golden, &vectors_file)?;
    if bytes.len() % 4 != 0 {
        return Err(GoldenError::new(&vectors_file, "not whole floats"));
    }
    let vectors: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect();
    if token_ids.len() != strings.len() || vectors.len() != strings.len() * TextEncoderData::DIM {
        return Err(GoldenError::new(
            dir,
            format!(
                "{} strings, {} id lines, {} floats",
                strings.len(),
                token_ids.len(),
                vectors.len()
            ),
        ));
    }
    Ok(TextEncoderData {
        strings,
        token_ids,
        vectors,
    })
}

/// `seeds.tsv` / `seeds_full.tsv`: one track id per line.
pub fn read_seeds(golden: &Golden, relative: &str) -> Result<Vec<String>> {
    read_favourites(golden, relative)
}

/// One row of the stand's `library.tsv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandRow {
    /// The 13 tab-separated fields: id, title, artist, album, album artist, genre, duration ms,
    /// year, size bytes, folder, file name, storage volume, source revision (empty = none).
    pub fields: [String; 13],
}

/// The stand's `library.tsv`: 13 tab-separated fields per line.
pub fn read_library_tsv(golden: &Golden, relative: &str) -> Result<Vec<StandRow>> {
    let text = read_text(golden, relative)?;
    strict_lines(relative, &text)?
        .into_iter()
        .enumerate()
        .map(|(i, l)| {
            let fields: Vec<String> = l.split('\t').map(str::to_string).collect();
            let fields: [String; 13] = fields
                .try_into()
                .map_err(|_| GoldenError::at(relative, i + 1, "expected 13 fields"))?;
            Ok(StandRow { fields })
        })
        .collect()
}

/// The whole of a file as bytes (for callers that check more than these readers do).
pub fn read_file(golden: &Golden, relative: &str) -> Result<Vec<u8>> {
    let mut f = File::open(golden.path(relative)?)
        .map_err(|e| GoldenError::new(relative, e.to_string()))?;
    let mut v = Vec::new();
    f.read_to_end(&mut v)
        .map_err(|e| GoldenError::new(relative, e.to_string()))?;
    Ok(v)
}
