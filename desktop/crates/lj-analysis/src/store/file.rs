// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! One `LJIX` snapshot file: a port of the phone's `FileIndexStore.kt` (androidMain).
//!
//! Layout, big endian (Java `DataOutputStream`):
//! `i32 magic 0x4C4A4958 ("LJIX")`, `i32 format` (1 legacy, 2 identities, 3 failures, 4 = 3 with
//! halves), the model version (v1: Java modified UTF-8 with a u16 length; else `i32 length` + UTF-8),
//! `i32 dim`, `i32 count`, then per row: id, `dim` components (`f32`, or `u16` halves in v4), and
//! (v2+) the identity (`i32 -1` for none); then (v3+) `i32 failedCount` and (id, identity) pairs.
//! The file must end there exactly.

use std::collections::HashSet;
use std::fs;
use std::io::{BufWriter, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use super::{
    check_unique_and_disjoint, sync_directory, IndexStore, LoadResult, RestoreFailure, RowSink,
    RowSource, SaveError, Snapshot,
};
use crate::half;

/// "LJIX".
pub const FILE_MAGIC: i32 = 0x4C4A_4958;
const LEGACY_FORMAT_VERSION: i32 = 1;
const IDENTITY_FORMAT_VERSION: i32 = 2;
const FORMAT_VERSION: i32 = 3;
const HALF_FORMAT_VERSION: i32 = 4;
/// The widest vector a file may hold.
pub const MAX_DIMENSION: i32 = 4096;
/// The most rows (and rows plus failures) a file may hold.
pub const MAX_ENTRIES: i32 = 1_000_000;
/// The longest string, in UTF-8 bytes.
pub const MAX_STRING_BYTES: i32 = 1_048_576;
const HEADER_BYTES: i64 = 20;
/// The size envelope of one file, for reads and writes alike (64 MiB, as on the phone).
pub const MAX_SNAPSHOT_BYTES: i64 = 64 * 1024 * 1024;

/// One snapshot file in a directory.
#[derive(Debug)]
pub struct FileStore {
    file: PathBuf,
    temp_file: PathBuf,
    maximum_snapshot_bytes: i64,
    half: bool,
    /// The next loads read one open file ([`IndexStore::hold_open`]), kept in `held`.
    hold: bool,
    held: Option<fs::File>,
}

/// Why a file's rows stopped coming.
#[derive(Debug)]
enum Stop {
    /// The file's own damage: no usable snapshot.
    Damage,
    /// It could not be read now.
    Unread(std::io::Error),
}

type Parse<T> = Result<T, Stop>;

/// Bytes of a file held at once while its rows are read (a longer string gets its own length).
const READ_BUFFER: usize = 256 * 1024;

/// The file's `length` bytes, read through a buffer: a 64 MiB table is never in memory whole.
struct Input<'a> {
    file: &'a mut dyn Read,
    /// Bytes of `length` not read from the file yet.
    left: usize,
    buffer: Vec<u8>,
    at: usize,
    end: usize,
}

impl<'a> Input<'a> {
    fn new(file: &'a mut dyn Read, length: usize) -> Input<'a> {
        Input {
            file,
            left: length,
            buffer: vec![0; READ_BUFFER.min(length)],
            at: 0,
            end: 0,
        }
    }

    fn take(&mut self, n: usize) -> Parse<&[u8]> {
        if self.end - self.at < n {
            if self.end - self.at + self.left < n {
                return Err(Stop::Damage);
            }
            self.buffer.copy_within(self.at..self.end, 0);
            self.end -= self.at;
            self.at = 0;
            if self.buffer.len() < n {
                self.buffer.resize(n, 0);
            }
            while self.end < n {
                let room = (self.buffer.len() - self.end).min(self.left);
                match self.file.read(&mut self.buffer[self.end..self.end + room]) {
                    Ok(0) => return Err(Stop::Damage), // shorter than when it was opened
                    Ok(got) => {
                        self.end += got;
                        self.left -= got;
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(e) => return Err(Stop::Unread(e)),
                }
            }
        }
        let s = &self.buffer[self.at..self.at + n];
        self.at += n;
        Ok(s)
    }

    /// The rows ended: the file must too, at the length it was opened with.
    fn finish(self) -> Parse<()> {
        if self.at != self.end || self.left != 0 {
            return Err(Stop::Damage);
        }
        match self.file.take(1).read_to_end(&mut Vec::new()) {
            Ok(0) => Ok(()),
            Ok(_) => Err(Stop::Damage), // longer than when it was opened
            Err(e) => Err(Stop::Unread(e)),
        }
    }

    fn i32(&mut self) -> Parse<i32> {
        Ok(i32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn u16(&mut self) -> Parse<u16> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }

    /// `dim` components, halves widened.
    fn components(&mut self, dim: usize, halves: bool) -> Parse<Vec<f32>> {
        Ok(if halves {
            let bytes = self.take(dim * 2)?.as_chunks::<2>().0;
            bytes
                .iter()
                .map(|b| half::to_float(u16::from_be_bytes(*b)))
                .collect()
        } else {
            let bytes = self.take(dim * 4)?.as_chunks::<4>().0;
            bytes
                .iter()
                .map(|b| f32::from_bits(u32::from_be_bytes(*b)))
                .collect()
        })
    }

    /// `readSizedUtf8`: a size in `0..=MAX_STRING_BYTES`, then bytes decoded with replacement.
    fn sized_utf8(&mut self) -> Parse<String> {
        let size = self.i32()?;
        if !(0..=MAX_STRING_BYTES).contains(&size) {
            return Err(Stop::Damage);
        }
        Ok(String::from_utf8_lossy(self.take(size as usize)?).into_owned())
    }

    fn nullable_sized_utf8(&mut self) -> Parse<Option<String>> {
        let size = self.i32()?;
        if size == -1 {
            return Ok(None);
        }
        if !(0..=MAX_STRING_BYTES).contains(&size) {
            return Err(Stop::Damage);
        }
        Ok(Some(
            String::from_utf8_lossy(self.take(size as usize)?).into_owned(),
        ))
    }

    /// Java's `DataInputStream.readUTF`: a u16 length and modified UTF-8.
    fn java_utf(&mut self) -> Parse<String> {
        let length = self.u16()? as usize;
        decode_modified_utf8(self.take(length)?)
    }
}

/// Java's modified UTF-8 (U+0000 as two bytes, supplementary characters as surrogate pairs).
/// Malformed input is damage, as `readUTF`'s `UTFDataFormatException` is; a lone surrogate, which a
/// Java string may hold and a Rust one cannot, becomes U+FFFD.
fn decode_modified_utf8(bytes: &[u8]) -> Parse<String> {
    let mut units: Vec<u16> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let c = u16::from(bytes[i]);
        match c >> 4 {
            0..=7 => {
                units.push(c);
                i += 1;
            }
            12 | 13 => {
                let c2 = u16::from(*bytes.get(i + 1).ok_or(Stop::Damage)?);
                if c2 & 0xC0 != 0x80 {
                    return Err(Stop::Damage);
                }
                units.push(((c & 0x1F) << 6) | (c2 & 0x3F));
                i += 2;
            }
            14 => {
                let c2 = u16::from(*bytes.get(i + 1).ok_or(Stop::Damage)?);
                let c3 = u16::from(*bytes.get(i + 2).ok_or(Stop::Damage)?);
                if c2 & 0xC0 != 0x80 || c3 & 0xC0 != 0x80 {
                    return Err(Stop::Damage);
                }
                units.push(((c & 0x0F) << 12) | ((c2 & 0x3F) << 6) | (c3 & 0x3F));
                i += 3;
            }
            _ => return Err(Stop::Damage),
        }
    }
    Ok(String::from_utf16_lossy(&units))
}

fn is_loadable_size(size: i64, maximum: i64) -> bool {
    (0..=maximum).contains(&size)
}

/// What a file's head says of its rows.
struct Head {
    format: i32,
    halves: bool,
    dim: i32,
    count: i32,
}

/// The head of a file of `length` bytes: up to its first row.
fn decode_head(
    input: &mut Input<'_>,
    length: i64,
    expected_model_version: &str,
    maximum: i64,
) -> Parse<Head> {
    if !is_loadable_size(length, maximum) || input.i32()? != FILE_MAGIC {
        return Err(Stop::Damage);
    }
    let format = input.i32()?;
    if !(LEGACY_FORMAT_VERSION..=HALF_FORMAT_VERSION).contains(&format) {
        return Err(Stop::Damage);
    }
    let halves = format == HALF_FORMAT_VERSION;
    let model_version = if format == LEGACY_FORMAT_VERSION {
        input.java_utf()?
    } else {
        input.sized_utf8()?
    };
    if model_version != expected_model_version {
        return Err(Stop::Damage);
    }
    let dim = input.i32()?;
    let count = input.i32()?;
    if (!(1..=MAX_DIMENSION).contains(&dim) && !(dim == 0 && count == 0))
        || !(0..=MAX_ENTRIES).contains(&count)
    {
        return Err(Stop::Damage);
    }
    let string_overhead: i64 = if format == LEGACY_FORMAT_VERSION {
        2
    } else {
        8
    };
    let minimum_row_bytes = i64::from(dim) * if halves { 2 } else { 4 } + string_overhead;
    if i64::from(count) * minimum_row_bytes > length {
        return Err(Stop::Damage);
    }
    Ok(Head {
        format,
        halves,
        dim,
        count,
    })
}

/// The streaming decoder (`decodeStoredIndexRows`) of a file of `length` bytes: each finite row
/// goes to `row` as it is read.
fn decode_rows(
    file: &mut dyn Read,
    length: i64,
    expected_model_version: &str,
    maximum: i64,
    row: &mut RowSink<'_>,
) -> Parse<Vec<(String, String)>> {
    if !is_loadable_size(length, maximum) {
        return Err(Stop::Damage);
    }
    let mut input = Input::new(file, length as usize);
    let Head {
        format,
        halves,
        dim,
        count,
    } = decode_head(&mut input, length, expected_model_version, maximum)?;
    let mut seen: HashSet<String> = HashSet::with_capacity((count as usize).min(1024));
    for _ in 0..count {
        let id = if format == LEGACY_FORMAT_VERSION {
            input.java_utf()?
        } else {
            input.sized_utf8()?
        };
        let vector = input.components(dim as usize, halves)?;
        let identity = if format >= IDENTITY_FORMAT_VERSION {
            input.nullable_sized_utf8()?
        } else {
            None
        };
        if !seen.insert(id.clone()) {
            return Err(Stop::Damage);
        }
        if vector.iter().all(|v| v.is_finite()) {
            row(id, vector, identity);
        }
    }
    let mut failed = Vec::new();
    if format >= FORMAT_VERSION {
        let failed_count = input.i32()?;
        if !(0..=MAX_ENTRIES).contains(&failed_count)
            || i64::from(count) + i64::from(failed_count) > i64::from(MAX_ENTRIES)
        {
            return Err(Stop::Damage);
        }
        for _ in 0..failed_count {
            let id = input.sized_utf8()?;
            let identity = input.sized_utf8()?;
            if !seen.insert(id.clone()) {
                return Err(Stop::Damage);
            }
            failed.push((id, identity));
        }
    }
    input.finish()?;
    Ok(failed)
}

fn put_sized_utf8(out: &mut impl Write, value: &str) -> std::io::Result<()> {
    // The sizes were checked by `encoded_size` before anything was written.
    out.write_all(&(value.len() as i32).to_be_bytes())?;
    out.write_all(value.as_bytes())
}

fn put_nullable_sized_utf8(out: &mut impl Write, value: Option<&str>) -> std::io::Result<()> {
    match value {
        None => out.write_all(&(-1i32).to_be_bytes()),
        Some(v) => put_sized_utf8(out, v),
    }
}

/// The file's bytes in format 3 (floats) or 4 (halves), row by row into `out`. The rows were
/// checked (`encoded_size`, dimensions, finite values) before.
fn write_encoded(
    out: &mut impl Write,
    model_version: &str,
    rows: &dyn RowSource,
    failed: &[(String, String)],
    halves: bool,
) -> std::io::Result<()> {
    let dim = if rows.is_empty() {
        0
    } else {
        rows.row(0).vector.len()
    };
    out.write_all(&FILE_MAGIC.to_be_bytes())?;
    out.write_all(
        &(if halves {
            HALF_FORMAT_VERSION
        } else {
            FORMAT_VERSION
        })
        .to_be_bytes(),
    )?;
    put_sized_utf8(out, model_version)?;
    out.write_all(&(dim as i32).to_be_bytes())?;
    out.write_all(&(rows.len() as i32).to_be_bytes())?;
    let mut components: Vec<u8> = Vec::with_capacity(dim * 4);
    for i in 0..rows.len() {
        let r = rows.row(i);
        put_sized_utf8(out, r.id)?;
        components.clear();
        for &c in r.vector.iter() {
            if halves {
                components.extend_from_slice(&half::to_half(c).to_be_bytes());
            } else {
                components.extend_from_slice(&c.to_bits().to_be_bytes());
            }
        }
        out.write_all(&components)?;
        put_nullable_sized_utf8(out, r.identity.as_deref())?;
    }
    out.write_all(&(failed.len() as i32).to_be_bytes())?;
    for (id, identity) in failed {
        put_sized_utf8(out, id)?;
        put_sized_utf8(out, identity)?;
    }
    Ok(())
}

/// The file's bytes in format 3 (floats) or 4 (halves).
pub(crate) fn encode(
    model_version: &str,
    snapshot: &Snapshot,
    halves: bool,
) -> Result<Vec<u8>, SaveError> {
    let dim = snapshot.rows.first().map_or(0, |r| r.vector.len());
    encoded_size(
        model_version,
        &snapshot.rows,
        &snapshot.failed,
        dim,
        if halves { 2 } else { 4 },
    )?;
    let mut out = Vec::new();
    write_encoded(
        &mut out,
        model_version,
        &snapshot.rows,
        &snapshot.failed,
        halves,
    )?;
    Ok(out)
}

/// Counts what passes through, so a save can check it wrote the size it announced.
struct Counted<W> {
    inner: W,
    written: i64,
}

impl<W: Write> Write for Counted<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.written += n as i64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// `encodedV3SnapshotSize`: the size the save will write, checked before anything is written.
pub(crate) fn encoded_size(
    model_version: &str,
    rows: &dyn RowSource,
    failed: &[(String, String)],
    dim: usize,
    component_bytes: i64,
) -> Result<i64, SaveError> {
    let too_large = |what: &str| SaveError::Invalid(format!("{what} is too large"));
    let max = MAX_STRING_BYTES as usize;
    if model_version.len() > max {
        return Err(too_large("Model version"));
    }
    let mut total = HEADER_BYTES + model_version.len() as i64 + 4;
    let vector_bytes = dim as i64 * component_bytes;
    for i in 0..rows.len() {
        let r = rows.row(i);
        if r.id.len() > max {
            return Err(too_large("Track id"));
        }
        let identity = r.identity.as_ref().map_or(0, |i| i.len());
        if identity > max {
            return Err(too_large("Vector identity"));
        }
        total += 4 + r.id.len() as i64 + vector_bytes + 4 + identity as i64;
    }
    for (id, identity) in failed {
        if id.len() > max {
            return Err(too_large("Track id"));
        }
        if identity.len() > max {
            return Err(too_large("Failure identity"));
        }
        total += 8 + id.len() as i64 + identity.len() as i64;
    }
    Ok(total)
}

/// The migration's read-back check: a hash of every (id, halves, identity) in order.
struct RowHash(i64);

impl RowHash {
    fn new() -> RowHash {
        RowHash(-0x340d_631b_7bdd_dcdb)
    }

    fn mix(&mut self, x: i64) {
        self.0 = (self.0 ^ x).wrapping_mul(0x100_0000_01b3);
    }

    fn add(&mut self, id: &str, vector: &[f32], identity: Option<&str>) {
        for c in id.encode_utf16() {
            self.mix(i64::from(c));
        }
        self.mix(-1);
        for &v in vector {
            self.mix(i64::from(half::to_half(v) as i16));
        }
        match identity {
            None => self.mix(-2),
            Some(s) => {
                for c in s.encode_utf16() {
                    self.mix(i64::from(c));
                }
            }
        }
        self.mix(-3);
    }
}

impl FileStore {
    /// `file_name` in `dir`, floats (format 3) or halves (format 4).
    pub fn new(dir: &Path, file_name: &str, half: bool) -> FileStore {
        Self::with_limit(dir, file_name, MAX_SNAPSHOT_BYTES, half)
    }

    /// With another size envelope (tests; host tools pass `i64::MAX - 1`).
    pub fn with_limit(
        dir: &Path,
        file_name: &str,
        maximum_snapshot_bytes: i64,
        half: bool,
    ) -> FileStore {
        assert!(
            (1..i64::MAX).contains(&maximum_snapshot_bytes),
            "Snapshot byte limit must be positive and leave room for a guard byte"
        );
        FileStore {
            file: dir.join(file_name),
            temp_file: dir.join(format!("{file_name}.tmp")),
            maximum_snapshot_bytes,
            half,
            hold: false,
            held: None,
        }
    }

    /// The file's path.
    pub fn path(&self) -> &Path {
        &self.file
    }

    /// The file open at its start and its length; `None` when it is absent or over the envelope.
    /// The one held open ([`IndexStore::hold_open`]) when there is one.
    fn opened(&mut self) -> Result<Option<(fs::File, i64)>, RestoreFailure> {
        let unread = |e: std::io::Error| RestoreFailure(e.to_string());
        let mut file = match self.held.take() {
            Some(file) => file,
            None => {
                match fs::metadata(&self.file) {
                    Ok(m) if m.is_file() => {}
                    Ok(_) => {
                        return Err(RestoreFailure(format!(
                            "{} is not a file",
                            self.file.display()
                        )))
                    }
                    Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
                    Err(e) => return Err(unread(e)),
                }
                match fs::File::open(&self.file) {
                    Ok(file) => file,
                    // Gone since it was looked at, as if it had been gone then.
                    Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
                    Err(e) => return Err(unread(e)),
                }
            }
        };
        file.seek(SeekFrom::Start(0)).map_err(unread)?;
        let length = file.metadata().map_err(unread)?.len() as i64;
        Ok(is_loadable_size(length, self.maximum_snapshot_bytes).then_some((file, length)))
    }

    /// The format of the open file, for one that starts as these files do.
    fn format_version(file: &mut fs::File) -> Option<i32> {
        let mut start = [0u8; 8];
        file.seek(SeekFrom::Start(0)).ok()?;
        file.read_exact(&mut start).ok()?;
        let word = |at: usize| i32::from_be_bytes(start[at..at + 4].try_into().unwrap());
        (word(0) == FILE_MAGIC).then(|| word(4))
    }

    /// A half store's float file (formats 1–3) rewritten as halves: staged beside the old file,
    /// read back and compared row by row (by hash), then renamed over it. Any failure leaves the
    /// float file as it was.
    fn migrate_to_halves(&self, model_version: &str, bytes: &[u8]) {
        let staged = self.staged_path();
        let max = self.maximum_snapshot_bytes;
        let result = (|| -> Option<()> {
            let mut rows = Vec::new();
            let mut written = RowHash::new();
            let failed = decode_rows(
                &mut &bytes[..],
                bytes.len() as i64,
                model_version,
                max,
                &mut |id, vector, identity| {
                    written.add(&id, &vector, identity.as_deref());
                    rows.push(super::StoredRow {
                        id,
                        vector,
                        identity,
                    });
                },
            )
            .ok()?;
            let snapshot = Snapshot {
                rows,
                failed: failed.clone(),
            };
            let encoded = encode(model_version, &snapshot, true).ok()?;
            {
                use std::io::Write;
                let mut f = fs::File::create(&staged).ok()?;
                f.write_all(&encoded).ok()?;
                lj_core::atomic_file::sync(&f).ok()?;
            }
            let back = fs::read(&staged).ok()?;
            let mut read = RowHash::new();
            let mut read_rows = 0;
            let read_failed = decode_rows(
                &mut &back[..],
                back.len() as i64,
                model_version,
                max,
                &mut |id, vector, identity| {
                    read.add(&id, &vector, identity.as_deref());
                    read_rows += 1;
                },
            )
            .ok()?;
            if read_failed == failed && read_rows == snapshot.rows.len() && read.0 == written.0 {
                fs::rename(&staged, &self.file).ok()?;
                sync_directory(self.file.parent());
            }
            Some(())
        })();
        let _ = result;
        // As Java's File.delete: a file, or an empty directory.
        if staged.exists() {
            let _ = fs::remove_file(&staged).or_else(|_| fs::remove_dir(&staged));
        }
    }

    fn staged_path(&self) -> PathBuf {
        let mut name = self.file.file_name().unwrap_or_default().to_os_string();
        name.push(".half");
        self.file.with_file_name(name)
    }
}

impl IndexStore for FileStore {
    fn load_rows(&mut self, version: &str, row: &mut RowSink<'_>) -> LoadResult {
        let Some((mut file, length)) = self.opened()? else {
            return Ok(None);
        };
        let max = self.maximum_snapshot_bytes;
        let failed = match decode_rows(&mut file, length, version, max, row) {
            Ok(failed) => Some(failed),
            Err(Stop::Damage) => None,
            Err(Stop::Unread(e)) => return Err(RestoreFailure(e.to_string())),
        };
        if failed.is_some()
            && self.half
            && Self::format_version(&mut file)
                .is_some_and(|v| (LEGACY_FORMAT_VERSION..=FORMAT_VERSION).contains(&v))
        {
            let mut bytes = Vec::with_capacity(length as usize);
            let read = file
                .seek(SeekFrom::Start(0))
                .and_then(|_| (&mut file).take(length as u64).read_to_end(&mut bytes));
            // Closed first: the next load reads the file of halves that replaces this one.
            drop(file);
            if read.is_ok_and(|n| n as i64 == length) {
                self.migrate_to_halves(version, &bytes);
            }
        } else if self.hold {
            self.held = Some(file);
        }
        Ok(failed)
    }

    fn hold_open(&mut self, hold: bool) {
        self.hold = hold;
        self.held = None;
    }

    fn stored_rows(&mut self, version: &str, dim: usize) -> usize {
        let Ok(Some((mut file, length))) = self.opened() else {
            return 0;
        };
        let mut input = Input::new(&mut file, length as usize);
        match decode_head(&mut input, length, version, self.maximum_snapshot_bytes) {
            Ok(head) if head.dim as usize == dim => head.count as usize,
            _ => 0,
        }
    }

    fn save_snapshot(&mut self, version: &str, snapshot: &Snapshot) -> Result<(), SaveError> {
        self.save_rows(version, &snapshot.rows, &snapshot.failed)
    }

    fn save_rows(
        &mut self,
        version: &str,
        rows: &dyn RowSource,
        failed: &[(String, String)],
    ) -> Result<(), SaveError> {
        let max = MAX_ENTRIES as usize;
        let dim = if rows.is_empty() {
            0
        } else {
            rows.row(0).vector.len()
        };
        if rows.len() > max {
            return Err(SaveError::Invalid(format!(
                "Index has too many entries: {}",
                rows.len()
            )));
        }
        if failed.len() > max {
            return Err(SaveError::Invalid(format!(
                "Index has too many failure entries: {}",
                failed.len()
            )));
        }
        if rows.len() + failed.len() > max {
            return Err(SaveError::Invalid(
                "Index has too many vector and failure entries".into(),
            ));
        }
        check_unique_and_disjoint(rows, failed)?;
        if !rows.is_empty() && !(1..=MAX_DIMENSION as usize).contains(&dim) {
            return Err(SaveError::Invalid(format!(
                "Index dimension must be in 1..{MAX_DIMENSION}, got {dim}"
            )));
        }
        if !(0..rows.len()).all(|i| {
            let v = rows.row(i).vector;
            v.len() == dim && v.iter().all(|c| c.is_finite())
        }) {
            return Err(SaveError::Invalid(
                "Index vectors must have one finite, consistent dimension".into(),
            ));
        }
        let size = encoded_size(version, rows, failed, dim, if self.half { 2 } else { 4 })?;
        if !is_loadable_size(size, self.maximum_snapshot_bytes) {
            return Err(SaveError::Invalid(format!(
                "Index snapshot is too large: {size} bytes (limit {})",
                self.maximum_snapshot_bytes
            )));
        }
        // A temp file of its own beside it (`lj_core::atomic_file`), written row by row (never
        // the whole file in memory), synced, renamed over the old one; then the directory synced,
        // so a power loss cannot bring the old file (or none) back after this save reported
        // success.
        let half = self.half;
        let result = lj_core::atomic_file::write_with(&self.file, |f| {
            let mut out = Counted {
                inner: BufWriter::with_capacity(1 << 20, f),
                written: 0,
            };
            write_encoded(&mut out, version, rows, failed, half)?;
            out.flush()?;
            if out.written != size {
                return Err(std::io::Error::other(format!(
                    "the rows changed while they were written: {} bytes, not {size}",
                    out.written
                )));
            }
            Ok(())
        });
        if self.temp_file.exists() {
            let _ = fs::remove_file(&self.temp_file);
        }
        result?;
        sync_directory(self.file.parent());
        Ok(())
    }

    fn clear(&mut self) -> std::io::Result<()> {
        for path in [&self.file, &self.temp_file] {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        sync_directory(self.file.parent());
        Ok(())
    }
}
