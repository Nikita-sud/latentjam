// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `MapRefreshState.kt` (`core/smart/.../smart/cluster`) and the file store of
//! `FileMapRefreshStateStore.kt` (`core/smart/src/androidMain/.../cluster`): what a full Map build
//! leaves behind so a later small change can be refreshed instead of rebuilt (the centring mean
//! and PCA basis, every track's reduced row, its 60 nearest neighbours by row index and a hash of
//! its raw fused row), and its stored form.
//!
//! The stored form is the app's "LJMR" format 1, byte for byte (little-endian): magic, format,
//! header strings and numbers, mean, basis, ids, then the per-track blocks at 8-byte aligned
//! offsets (reduced rows, neighbour ids, hashes), then an FNV-1a 64 checksum of every preceding
//! byte. A file the app wrote reads here and the reverse.
//!
//! The Kotlin reads a stored state through a memory-mapped view; this crate forbids `unsafe`, so
//! [`MapRefreshState`] owns the file's bytes (about 9 MB at 20,000 tracks) and reads the
//! per-track blocks from them on demand, as the mapped view does.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::library_vector_fusion::LibraryVectorSource;

/// `MapRefreshSnapshot`: a refresh state as built, all in layout order, fp32.
#[derive(Clone, Debug, PartialEq)]
pub struct MapRefreshSnapshot {
    /// Caller-defined identity of the inputs (layout version, encoders, fusion).
    pub input_version: String,
    pub source: LibraryVectorSource,
    /// The coverage fingerprint the layout was filed under.
    pub layout_fingerprint: i64,
    pub ids: Vec<String>,
    pub dim: usize,
    pub components: usize,
    pub neighbours: usize,
    /// RMS radius of the raw t-SNE output before alignment and normalization.
    pub raw_spread: f32,
    pub mean: Vec<f32>,
    pub basis: Vec<f32>,
    pub reduced: Vec<f32>,
    pub neighbour_ids: Vec<i32>,
    pub hashes: Vec<i64>,
    /// Tracks added, changed or removed since the last full build (cumulative).
    pub changed_since_full: usize,
    /// Whether the map is waiting for a deferred full rebuild.
    pub stale: bool,
}

impl MapRefreshSnapshot {
    /// The Kotlin constructor with its `init` checks (`Err` carries the `require` message).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        input_version: String,
        source: LibraryVectorSource,
        layout_fingerprint: i64,
        ids: Vec<String>,
        dim: usize,
        components: usize,
        neighbours: usize,
        raw_spread: f32,
        mean: Vec<f32>,
        basis: Vec<f32>,
        reduced: Vec<f32>,
        neighbour_ids: Vec<i32>,
        hashes: Vec<i64>,
        changed_since_full: usize,
        stale: bool,
    ) -> Result<MapRefreshSnapshot, String> {
        let snapshot = MapRefreshSnapshot {
            input_version,
            source,
            layout_fingerprint,
            ids,
            dim,
            components,
            neighbours,
            raw_spread,
            mean,
            basis,
            reduced,
            neighbour_ids,
            hashes,
            changed_since_full,
            stale,
        };
        snapshot.validate()?;
        Ok(snapshot)
    }

    /// The `init` block's `require`s.
    pub fn validate(&self) -> Result<(), String> {
        let n = self.ids.len();
        if !(self.dim > 0 && self.components > 0 && self.neighbours < n.max(1)) {
            return Err("Bad refresh state shape".to_string());
        }
        if self.mean.len() != self.dim || self.basis.len() != self.dim * self.components {
            return Err("Mean or basis size mismatch".to_string());
        }
        if self.reduced.len() != n * self.components
            || self.neighbour_ids.len() != n * self.neighbours
            || self.hashes.len() != n
        {
            return Err(format!("Per-track arrays do not match {n} tracks"));
        }
        if !(self.raw_spread.is_finite() && self.raw_spread > 0.0) {
            return Err("Raw spread must be positive".to_string());
        }
        Ok(())
    }
}

/// `MapRefreshState`: a stored [`MapRefreshSnapshot`]. The mean, the basis and the ids are copied
/// out; the per-track blocks are read from the stored bytes on demand.
#[derive(Clone, Debug)]
pub struct MapRefreshState {
    bytes: Vec<u8>,
    pub input_version: String,
    pub source: LibraryVectorSource,
    pub layout_fingerprint: i64,
    pub ids: Vec<String>,
    pub dim: usize,
    pub components: usize,
    pub neighbours: usize,
    pub raw_spread: f32,
    pub mean: Vec<f32>,
    pub basis: Vec<f32>,
    pub changed_since_full: usize,
    pub stale: bool,
    reduced_at: usize,
    neighbours_at: usize,
    hashes_at: usize,
}

impl MapRefreshState {
    /// `size`.
    pub fn size(&self) -> usize {
        self.ids.len()
    }

    /// `reducedRow`: copies track `row`'s reduced row into `out[offset..offset + components]`.
    pub fn reduced_row(&self, row: usize, out: &mut [f32], offset: usize) {
        let base = self.reduced_at + 4 * row * self.components;
        for c in 0..self.components {
            out[offset + c] = f32::from_bits(le_u32(&self.bytes, base + 4 * c));
        }
    }

    /// `neighbour`: row index of track `row`'s `slot`-th nearest neighbour.
    pub fn neighbour(&self, row: usize, slot: usize) -> i32 {
        le_u32(
            &self.bytes,
            self.neighbours_at + 4 * (row * self.neighbours + slot),
        ) as i32
    }

    /// `hash`: hash of the raw fused row track `row` was built from.
    pub fn hash(&self, row: usize) -> i64 {
        le_u64(&self.bytes, self.hashes_at + 8 * row) as i64
    }

    /// The stored bytes this state reads from.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

fn le_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

fn le_u64(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().expect("eight bytes"))
}

/// `MapRefreshStateStore`: where a snapshot is kept. Implementations write atomically and reject
/// anything malformed.
pub trait MapRefreshStateStore {
    /// The stored state, or `None` when absent, truncated, corrupt or of another format.
    fn load(&self) -> Option<MapRefreshState>;
    /// Replaces the stored state.
    fn save(&self, snapshot: &MapRefreshSnapshot) -> io::Result<()>;
    /// Removes the stored state.
    fn clear(&self) -> io::Result<()>;
}

/// `NoMapRefreshStateStore`: no persistence (every change rebuilds).
pub struct NoMapRefreshStateStore;

impl MapRefreshStateStore for NoMapRefreshStateStore {
    fn load(&self) -> Option<MapRefreshState> {
        None
    }

    fn save(&self, _snapshot: &MapRefreshSnapshot) -> io::Result<()> {
        Ok(())
    }

    fn clear(&self) -> io::Result<()> {
        Ok(())
    }
}

/// `MapRefreshStateCodec`.
pub mod map_refresh_state_codec {
    use super::*;

    /// `MAGIC`: "LJMR".
    pub const MAGIC: i32 = 0x524D_4A4C;
    /// `FORMAT`.
    pub const FORMAT: i32 = 1;
    const FNV_OFFSET: i64 = -0x340d_631b_7bdd_dcdb;
    const FNV_PRIME: i64 = 0x0000_0100_0000_01b3;
    /// Refuses absurd shapes before allocating anything.
    const MAX_TRACKS: i32 = 200_000;
    const MAX_DIM: i32 = 8_192;
    const MAX_STRING: i32 = 4_096;

    struct ChecksummedSink<'a> {
        out: &'a mut Vec<u8>,
        checksum: i64,
        written: u64,
    }

    impl ChecksummedSink<'_> {
        fn byte(&mut self, value: u8) {
            self.checksum = (self.checksum ^ i64::from(value)).wrapping_mul(FNV_PRIME);
            self.written += 1;
            self.out.push(value);
        }
        fn int(&mut self, value: i32) {
            for b in value.to_le_bytes() {
                self.byte(b);
            }
        }
        fn long(&mut self, value: i64) {
            for b in value.to_le_bytes() {
                self.byte(b);
            }
        }
        fn float(&mut self, value: f32) {
            self.int(value.to_bits() as i32);
        }
        fn string(&mut self, value: &str) {
            let utf8 = value.as_bytes();
            self.int(utf8.len() as i32);
            for &b in utf8 {
                self.byte(b);
            }
        }
        fn align(&mut self) {
            while !self.written.is_multiple_of(8) {
                self.byte(0);
            }
        }
    }

    /// `write`: the stored bytes of `snapshot`, appended to `out`.
    ///
    /// # Errors
    /// `InvalidInput`, with nothing written, when a string is longer than 4,096 UTF-8 bytes (the
    /// Kotlin `require`): a track's id is its path, and that has no such limit.
    pub fn write(snapshot: &MapRefreshSnapshot, out: &mut Vec<u8>) -> io::Result<()> {
        let mut strings = std::iter::once(&snapshot.input_version).chain(&snapshot.ids);
        if let Some(long) = strings.find(|s| s.len() > MAX_STRING as usize) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("a string of {} bytes is too long for it", long.len()),
            ));
        }
        let mut sink = ChecksummedSink {
            out,
            checksum: FNV_OFFSET,
            written: 0,
        };
        sink.int(MAGIC);
        sink.int(FORMAT);
        sink.string(&snapshot.input_version);
        sink.string(snapshot.source.name());
        sink.long(snapshot.layout_fingerprint);
        sink.int(snapshot.ids.len() as i32);
        sink.int(snapshot.dim as i32);
        sink.int(snapshot.components as i32);
        sink.int(snapshot.neighbours as i32);
        sink.float(snapshot.raw_spread);
        sink.int(snapshot.changed_since_full as i32);
        sink.int(i32::from(snapshot.stale));
        for &v in &snapshot.mean {
            sink.float(v);
        }
        for &v in &snapshot.basis {
            sink.float(v);
        }
        for id in &snapshot.ids {
            sink.string(id);
        }
        sink.align();
        for &v in &snapshot.reduced {
            sink.float(v);
        }
        sink.align();
        for &v in &snapshot.neighbour_ids {
            sink.int(v);
        }
        sink.align();
        for &v in &snapshot.hashes {
            sink.long(v);
        }
        let checksum = sink.checksum;
        out.extend_from_slice(&checksum.to_le_bytes());
        Ok(())
    }

    /// [`write`] into a new vector.
    pub fn encode(snapshot: &MapRefreshSnapshot) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        write(snapshot, &mut out)?;
        Ok(out)
    }

    /// `read`: `None` for anything but an intact state of this format.
    pub fn read(bytes: Vec<u8>) -> Option<MapRefreshState> {
        parse(bytes)
    }

    struct Reader<'a> {
        bytes: &'a [u8],
        end: usize,
        at: usize,
    }

    impl Reader<'_> {
        fn need(&self, count: usize) -> Option<()> {
            (self.at.checked_add(count)? <= self.end).then_some(())
        }
        fn int(&mut self) -> Option<i32> {
            self.need(4)?;
            let value = le_u32(self.bytes, self.at) as i32;
            self.at += 4;
            Some(value)
        }
        fn long(&mut self) -> Option<i64> {
            self.need(8)?;
            let value = le_u64(self.bytes, self.at) as i64;
            self.at += 8;
            Some(value)
        }
        fn float(&mut self) -> Option<f32> {
            Some(f32::from_bits(self.int()? as u32))
        }
        /// `Ok(None)`: a length outside `0..=MAX_STRING` (the Kotlin `null`); `Err`: out of bytes.
        fn string(&mut self) -> Option<Option<String>> {
            let length = self.int()?;
            if !(0..=MAX_STRING).contains(&length) {
                return Some(None);
            }
            let length = length as usize;
            self.need(length)?;
            let utf8 = &self.bytes[self.at..self.at + length];
            self.at += length;
            Some(Some(String::from_utf8_lossy(utf8).into_owned()))
        }
        fn skip(&mut self, count: usize) -> Option<()> {
            self.need(count)?;
            self.at += count;
            Some(())
        }
        fn align(&mut self) -> Option<()> {
            while !self.at.is_multiple_of(8) {
                self.need(1)?;
                self.at += 1;
            }
            Some(())
        }
    }

    fn parse(bytes: Vec<u8>) -> Option<MapRefreshState> {
        if bytes.len() < 16 {
            return None;
        }
        let body = bytes.len() - 8;
        // Checksum first: everything below may then trust the bytes.
        let mut hash = FNV_OFFSET;
        for &b in &bytes[..body] {
            hash = (hash ^ i64::from(b)).wrapping_mul(FNV_PRIME);
        }
        if hash != le_u64(&bytes, body) as i64 {
            return None;
        }
        let mut reader = Reader {
            bytes: &bytes,
            end: body,
            at: 0,
        };
        if reader.int()? != MAGIC || reader.int()? != FORMAT {
            return None;
        }
        let input_version = reader.string()??;
        let source = LibraryVectorSource::from_name(&reader.string()??)?;
        let fingerprint = reader.long()?;
        let n = reader.int()?;
        let dim = reader.int()?;
        let components = reader.int()?;
        let neighbours = reader.int()?;
        if !(1..=MAX_TRACKS).contains(&n)
            || !(1..=MAX_DIM).contains(&dim)
            || !(1..=dim).contains(&components)
            || !(0..n).contains(&neighbours)
        {
            return None;
        }
        let (n, dim, components, neighbours) = (
            n as usize,
            dim as usize,
            components as usize,
            neighbours as usize,
        );
        let raw_spread = reader.float()?;
        if !raw_spread.is_finite() || raw_spread <= 0.0 {
            return None;
        }
        let changed_since_full = reader.int()?;
        let stale_code = reader.int()?;
        if changed_since_full < 0 || !(0..=1).contains(&stale_code) {
            return None;
        }
        let mean = (0..dim)
            .map(|_| reader.float())
            .collect::<Option<Vec<f32>>>()?;
        let basis = (0..dim * components)
            .map(|_| reader.float())
            .collect::<Option<Vec<f32>>>()?;
        let mut ids = Vec::with_capacity(n);
        for _ in 0..n {
            ids.push(reader.string()??);
        }
        reader.align()?;
        let reduced_at = reader.at;
        reader.skip(4 * n * components)?;
        reader.align()?;
        let neighbours_at = reader.at;
        reader.skip(4 * n * neighbours)?;
        reader.align()?;
        let hashes_at = reader.at;
        reader.skip(8 * n)?;
        if reader.at != body {
            return None;
        }
        let state = MapRefreshState {
            bytes,
            input_version,
            source,
            layout_fingerprint: fingerprint,
            ids,
            dim,
            components,
            neighbours,
            raw_spread,
            mean,
            basis,
            changed_since_full: changed_since_full as usize,
            stale: stale_code == 1,
            reduced_at,
            neighbours_at,
            hashes_at,
        };
        let valid = (0..n).all(|row| {
            (0..neighbours).all(|slot| (0..n as i32).contains(&state.neighbour(row, slot)))
        });
        valid.then_some(state)
    }
}

/// `FileMapRefreshStateStore`: a [`MapRefreshStateStore`] in a private directory. Writes go to a
/// temp file that is synced and renamed over the old one, so a crash mid-write leaves the
/// previous state intact; a corrupt or foreign file loads as `None`.
pub struct FileMapRefreshStateStore {
    directory: PathBuf,
    file_name: String,
}

impl FileMapRefreshStateStore {
    /// `FILE_NAME`.
    pub const FILE_NAME: &'static str = "map_refresh_state.bin";
    /// `MAX_BYTES`: far above a 20,000-track state (~9 MB); anything bigger is not ours.
    const MAX_BYTES: u64 = 256 * 1024 * 1024;

    /// A store of [`FILE_NAME`](Self::FILE_NAME) in `directory`.
    pub fn new(directory: impl Into<PathBuf>) -> FileMapRefreshStateStore {
        Self::with_file_name(directory, Self::FILE_NAME)
    }

    /// A store of `file_name` in `directory`.
    pub fn with_file_name(
        directory: impl Into<PathBuf>,
        file_name: impl Into<String>,
    ) -> FileMapRefreshStateStore {
        FileMapRefreshStateStore {
            directory: directory.into(),
            file_name: file_name.into(),
        }
    }

    /// The stored file.
    pub fn file(&self) -> PathBuf {
        self.directory.join(&self.file_name)
    }

    fn temp(&self) -> PathBuf {
        self.directory.join(format!("{}.tmp", self.file_name))
    }

    fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
        let mut file = fs::File::create(path)?;
        file.write_all(bytes)?;
        file.flush()?;
        lj_core::atomic_file::sync(&file)
    }
}

impl MapRefreshStateStore for FileMapRefreshStateStore {
    fn load(&self) -> Option<MapRefreshState> {
        let target = self.file();
        let metadata = fs::metadata(&target).ok()?;
        if !metadata.is_file() || metadata.len() < 16 || metadata.len() > Self::MAX_BYTES {
            return None;
        }
        let bytes = fs::read(&target).ok()?;
        map_refresh_state_codec::read(bytes)
    }

    fn save(&self, snapshot: &MapRefreshSnapshot) -> io::Result<()> {
        fs::create_dir_all(&self.directory)?;
        let staging = self.temp();
        let bytes = map_refresh_state_codec::encode(snapshot)?;
        Self::write_synced(&staging, &bytes)?;
        if let Err(error) = fs::rename(&staging, self.file()) {
            let _ = fs::remove_file(&staging);
            return Err(io::Error::new(
                error.kind(),
                format!("Could not replace {}: {error}", self.file_name),
            ));
        }
        Ok(())
    }

    fn clear(&self) -> io::Result<()> {
        for path in [self.file(), self.temp()] {
            match fs::remove_file(path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "map_refresh_state_tests.rs"]
mod tests;
