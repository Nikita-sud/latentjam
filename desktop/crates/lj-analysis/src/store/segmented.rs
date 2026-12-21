// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The audio index as consecutive segments of its row order, one file each, committed by a
//! manifest: a port of the phone's `SegmentedIndexStore.kt`.
//!
//! Files, for a store whose file name is `X.bin`:
//! * `X.s<n>.bin` (n zero-padded to six digits, never reused): one segment's rows, or (with no rows)
//!   the remembered failures;
//! * `X.manifest.bin`: the commit, written last: the failure entries of an empty `LJIX` file with
//!   the keys `manifest` = `1`, `migrated-from` (the single file's digest, `-` or `cleared`),
//!   `segment.<position>` = `number:rows:digest` and `failures` = `number:rows:digest`;
//! * `X.bin`: the single file of earlier builds, read while there is no manifest.
//!
//! [`SegmentedStore::floats`] is the desktop's own use of the layout, for the text tables (the
//! phone keeps them in one float file, `FileIndexStore`, which refuses more than 64 MiB: about
//! 41,000 tracks of the 384-wide text rows). It writes the phone's single float file while the
//! table fits in it, so a backup still moves to the phone, and segments of float files once it
//! does not; its digests mix the floats' own bits, since a float file keeps them whole.

use std::collections::{HashMap, HashSet};

use super::{
    check_unique_and_disjoint, file, IndexStore, LoadResult, Picked, RestoreFailure, RowSink,
    RowSource, SaveError, Snapshot, MAX_SNAPSHOT_BYTES,
};
use crate::half;

/// 4,096 rows a segment.
pub const SEGMENT_ROWS: usize = 4096;
/// A segment is closed at about this size, half of one file's envelope.
pub const SEGMENT_BYTES: i64 = 32 * 1024 * 1024;

const NONE: &str = "-";
const CLEARED: &str = "cleared";
const ANY_VERSION: &str = "*";
const MANIFEST_VERSION_KEY: &str = "manifest";
const MANIFEST_VERSION: &str = "1";
const MIGRATED_KEY: &str = "migrated-from";
const SEGMENT_KEY: &str = "segment.";
const FAILURES_KEY: &str = "failures";

const FNV_OFFSET: i64 = -0x340d_631b_7bdd_dcdb;
const FNV_PRIME: i64 = 0x100_0000_01b3;
const LANE_B_OFFSET: i64 = 0x6c62_272e_07bb_0142;
const LANE_B_MULTIPLIER: i64 = -0x61c8_8646_80b5_83eb;

/// 128 bits of a file's content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Digest {
    high: i64,
    low: i64,
}

impl Digest {
    fn hex(&self) -> String {
        format!("{:016x}{:016x}", self.high as u64, self.low as u64)
    }

    fn parse(text: &str) -> Option<Digest> {
        if text.len() != 32 || !text.is_ascii() {
            return None;
        }
        let high = parse_hex_u64(&text[..16])?;
        let low = parse_hex_u64(&text[16..])?;
        Some(Digest {
            high: high as i64,
            low: low as i64,
        })
    }
}

/// Kotlin's `toULongOrNull(16)`: an optional `+`, then hex digits.
pub(crate) fn parse_hex_u64(s: &str) -> Option<u64> {
    if s.starts_with('-') {
        return None;
    }
    u64::from_str_radix(s, 16).ok()
}

/// The digest of a file's content as the store keeps it: the model version, each row's id (UTF-16
/// units), identity (a marker for none), dimension and components as the halves written, the row
/// count, then the failures in order.
struct DigestBuilder {
    a: i64,
    b: i64,
    rows: i64,
    /// Components as their float bits (a float store's), not as halves.
    floats: bool,
}

impl DigestBuilder {
    fn new(model_version: &str, floats: bool) -> DigestBuilder {
        let mut d = DigestBuilder {
            a: FNV_OFFSET,
            b: LANE_B_OFFSET,
            rows: 0,
            floats,
        };
        d.mix_string(model_version);
        d
    }

    fn add(&mut self, id: &str, identity: Option<&str>, vector: &[f32]) {
        self.rows += 1;
        self.mix_string(id);
        match identity {
            None => self.mix(-1),
            Some(i) => self.mix_string(i),
        }
        self.mix(vector.len() as i64);
        for &c in vector {
            if self.floats {
                self.mix(i64::from(c.to_bits() as i32));
            } else {
                self.mix(i64::from(half::to_half(c) as i16));
            }
        }
    }

    /// [`Self::add`] of the row whose vector is `halves` widened, read from the halves: for a
    /// finite half `h`, `to_half(to_float(h)) == h` (a test checks every one), so the parts mixed
    /// are the same.
    fn add_halves(&mut self, id: &str, identity: Option<&str>, halves: &[u16]) {
        debug_assert!(!self.floats && halves.iter().all(|&h| widens_back(h)));
        self.rows += 1;
        self.mix_string(id);
        match identity {
            None => self.mix(-1),
            Some(i) => self.mix_string(i),
        }
        self.mix(halves.len() as i64);
        for &h in halves {
            self.mix(i64::from(h as i16));
        }
    }

    /// Row `index` of `rows` with this id and identity, as [`Self::add`] of its row would mix it,
    /// from the halves the source holds where they say the same; the row's width.
    fn add_row(
        &mut self,
        rows: &dyn RowSource,
        index: usize,
        id: &str,
        identity: Option<&str>,
    ) -> usize {
        if !self.floats {
            if let Some(halves) = rows
                .halves(index)
                .filter(|h| h.iter().all(|&h| widens_back(h)))
            {
                self.add_halves(id, identity, halves);
                return halves.len();
            }
        }
        let vector = rows.row(index).vector;
        self.add(id, identity, &vector);
        vector.len()
    }

    fn add_failures(&mut self, failed: &[(String, String)]) {
        self.mix(self.rows);
        self.mix(failed.len() as i64);
        for (id, identity) in failed {
            self.mix_string(id);
            self.mix_string(identity);
        }
    }

    fn build(&self) -> Digest {
        let mut z = self.b;
        z = (z ^ ((z as u64) >> 33) as i64).wrapping_mul(-0x00ae_5028_12aa_7333);
        z = (z ^ ((z as u64) >> 33) as i64).wrapping_mul(-0x3b31_4601_e57a_13ad);
        Digest {
            high: self.a,
            low: z ^ ((z as u64) >> 33) as i64,
        }
    }

    fn mix_string(&mut self, text: &str) {
        self.mix(text.encode_utf16().count() as i64);
        for unit in text.encode_utf16() {
            self.mix(i64::from(unit));
        }
    }

    fn mix(&mut self, part: i64) {
        self.a = (self.a ^ part).wrapping_mul(FNV_PRIME);
        self.b = self.b.wrapping_add(part).wrapping_mul(LANE_B_MULTIPLIER);
        self.b ^= ((self.b as u64) >> 29) as i64;
    }
}

/// Whether half `h` is finite: then `to_half(to_float(h))` is `h` again.
pub(super) fn widens_back(h: u16) -> bool {
    h & 0x7c00 != 0x7c00
}

fn id_hash(id: &str) -> i64 {
    let mut value = FNV_OFFSET;
    for unit in id.encode_utf16() {
        value = (value ^ i64::from(unit)).wrapping_mul(FNV_PRIME);
    }
    value
}

/// A row's bytes in an LJIX file, at most: UTF-8 at three bytes a UTF-16 unit, components of
/// `component_bytes` (2 for halves, 4 for floats).
fn row_bytes(id: &str, identity: Option<&str>, dim: usize, component_bytes: i64) -> i64 {
    8 + 3 * id.encode_utf16().count() as i64
        + component_bytes * dim as i64
        + 3 * identity.map_or(0, |i| i.encode_utf16().count()) as i64
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Segment {
    number: i32,
    rows: i32,
    digest: Digest,
}

impl Segment {
    fn encode(&self) -> String {
        format!("{}:{}:{}", self.number, self.rows, self.digest.hex())
    }
}

struct State {
    segments: Vec<Segment>,
    failures: Option<Segment>,
    migrated_from: String,
    lookup_hashes: Vec<i64>,
    lookup_positions: Vec<usize>,
}

impl State {
    fn new(
        segments: Vec<Segment>,
        failures: Option<Segment>,
        migrated_from: String,
        hashes: Vec<i64>,
        positions: Vec<usize>,
    ) -> State {
        let mut order: Vec<usize> = (0..hashes.len()).collect();
        order.sort_by_key(|&i| hashes[i]);
        State {
            lookup_hashes: order.iter().map(|&i| hashes[i]).collect(),
            lookup_positions: order.iter().map(|&i| positions[i]).collect(),
            segments,
            failures,
            migrated_from,
        }
    }

    /// The position (in `segments`) of the segment holding `id`, by its id hash.
    fn position_of(&self, id: &str) -> Option<usize> {
        let hash = id_hash(id);
        let (mut low, mut high) = (0i64, self.lookup_hashes.len() as i64 - 1);
        while low <= high {
            let mid = ((low + high) as u64 >> 1) as usize;
            let value = self.lookup_hashes[mid];
            if value < hash {
                low = mid as i64 + 1;
            } else if value > hash {
                high = mid as i64 - 1;
            } else {
                return Some(self.lookup_positions[mid]);
            }
        }
        None
    }

    fn numbers(&self) -> Vec<i32> {
        self.segments
            .iter()
            .map(|s| s.number)
            .chain(self.failures.map(|f| f.number))
            .collect()
    }
}

struct Manifest {
    segments: Vec<Segment>,
    failures: Option<Segment>,
    migrated_from: String,
}

/// Creates the store of one file name.
pub type SegmentFactory = Box<dyn FnMut(&str) -> Box<dyn IndexStore + Send> + Send>;
/// Lists the file names beside the store's file.
pub type NameLister = Box<dyn FnMut() -> std::io::Result<Vec<String>> + Send>;

/// The segmented store.
pub struct SegmentedStore {
    stem: String,
    file_name: String,
    segment: SegmentFactory,
    names: NameLister,
    segment_rows: usize,
    segment_bytes: i64,
    single: Option<Box<dyn IndexStore + Send>>,
    manifest_store: Option<Box<dyn IndexStore + Send>>,
    stores: HashMap<i32, Box<dyn IndexStore + Send>>,
    state: Option<State>,
    pending_migration: Option<String>,
    /// A float store ([`Self::floats`]).
    floats: bool,
    /// The single file's envelope while the table still fits in it ([`Self::floats`]).
    single_limit: Option<i64>,
    /// The segment reads of this store's loads, in place of the process-wide [`super::parallel_reads`].
    reads: Option<super::ParallelReads>,
}

struct Group {
    source: Option<usize>,
    previous: Option<Segment>,
    rows: Vec<usize>,
    digest: DigestBuilder,
    bytes: i64,
}

impl Group {
    fn new(
        source: Option<usize>,
        previous: Option<Segment>,
        model_version: &str,
        floats: bool,
    ) -> Group {
        Group {
            source,
            previous,
            rows: Vec::new(),
            digest: DigestBuilder::new(model_version, floats),
            bytes: 0,
        }
    }

    fn full(
        &self,
        id: &str,
        identity: Option<&str>,
        dim: usize,
        limits: (usize, i64, i64),
    ) -> bool {
        let (segment_rows, segment_bytes, component_bytes) = limits;
        self.rows.len() >= segment_rows
            || (!self.rows.is_empty()
                && self.bytes + row_bytes(id, identity, dim, component_bytes) > segment_bytes)
    }

    fn add(
        &mut self,
        index: usize,
        rows: &dyn RowSource,
        (id, identity): (&str, Option<&str>),
        component_bytes: i64,
    ) {
        self.rows.push(index);
        let width = self.digest.add_row(rows, index, id, identity);
        self.bytes += row_bytes(id, identity, width, component_bytes);
    }
}

struct Written {
    segments: Vec<Segment>,
    hashes: Vec<i64>,
    positions: Vec<usize>,
    next: i32,
}

impl SegmentedStore {
    /// `file_name` must end in `.bin`; `segment` opens the platform store of one file name, `names`
    /// lists the directory.
    pub fn new(file_name: &str, segment: SegmentFactory, names: NameLister) -> SegmentedStore {
        Self::with_limits(file_name, segment, names, SEGMENT_ROWS, SEGMENT_BYTES)
    }

    /// With other segment limits (tests).
    pub fn with_limits(
        file_name: &str,
        segment: SegmentFactory,
        names: NameLister,
        segment_rows: usize,
        segment_bytes: i64,
    ) -> SegmentedStore {
        assert!(
            file_name.ends_with(".bin"),
            "segmented store file must end in .bin: {file_name}"
        );
        assert!(segment_rows > 0);
        SegmentedStore {
            stem: file_name.trim_end_matches(".bin").to_string(),
            file_name: file_name.to_string(),
            segment,
            names,
            segment_rows,
            segment_bytes,
            single: None,
            manifest_store: None,
            stores: HashMap::new(),
            state: None,
            pending_migration: None,
            reads: None,
            floats: false,
            single_limit: None,
        }
    }

    /// A store of float files (the text tables): the single file `file_name` while the snapshot
    /// fits in one file's envelope (64 MiB, as the phone reads it) and no manifest is on disk, else
    /// segments. Once segmented, it stays so until cleared.
    pub fn floats(file_name: &str, segment: SegmentFactory, names: NameLister) -> SegmentedStore {
        Self::floats_with_limits(
            file_name,
            segment,
            names,
            SEGMENT_ROWS,
            SEGMENT_BYTES,
            MAX_SNAPSHOT_BYTES,
        )
    }

    /// [`Self::floats`] with other limits (tests).
    pub fn floats_with_limits(
        file_name: &str,
        segment: SegmentFactory,
        names: NameLister,
        segment_rows: usize,
        segment_bytes: i64,
        single_limit: i64,
    ) -> SegmentedStore {
        let mut store = Self::with_limits(file_name, segment, names, segment_rows, segment_bytes);
        store.floats = true;
        store.single_limit = Some(single_limit);
        store
    }

    fn component_bytes(&self) -> i64 {
        if self.floats {
            4
        } else {
            2
        }
    }

    fn limits(&self) -> (usize, i64, i64) {
        (
            self.segment_rows,
            self.segment_bytes,
            self.component_bytes(),
        )
    }

    fn manifest_name(&self) -> String {
        format!("{}.manifest.bin", self.stem)
    }

    /// Whether a manifest (a commit of segments, or of a clear in progress) is on disk.
    fn manifest_on_disk(&mut self) -> std::io::Result<bool> {
        let name = self.manifest_name();
        Ok((self.names)()?.contains(&name))
    }

    /// Loads read their segments as `reads` says, whatever the process-wide setting.
    #[cfg(test)]
    pub(crate) fn reading(mut self, reads: super::ParallelReads) -> SegmentedStore {
        self.reads = Some(reads);
        self
    }

    fn segment_name(&self, number: i32) -> String {
        format!("{}.s{:06}.bin", self.stem, number)
    }

    fn single(&mut self) -> &mut (dyn IndexStore + Send) {
        if self.single.is_none() {
            self.single = Some((self.segment)(&self.file_name));
        }
        self.single.as_deref_mut().unwrap()
    }

    fn manifest_store(&mut self) -> &mut (dyn IndexStore + Send) {
        if self.manifest_store.is_none() {
            let name = self.manifest_name();
            self.manifest_store = Some((self.segment)(&name));
        }
        self.manifest_store.as_deref_mut().unwrap()
    }

    fn store(&mut self, number: i32) -> &mut (dyn IndexStore + Send) {
        if !self.stores.contains_key(&number) {
            let name = self.segment_name(number);
            let store = (self.segment)(&name);
            self.stores.insert(number, store);
        }
        self.stores.get_mut(&number).unwrap().as_mut()
    }

    /// The numbers of the `X.s<n>.bin` files on disk, ascending; with `leftovers`, also of their
    /// stores' temp and staging files (`.bin.tmp`, `.bin.half`).
    fn numbers_on_disk(&mut self, leftovers: bool) -> std::io::Result<Vec<i32>> {
        let prefix = format!("{}.s", self.stem);
        let suffixes: &[&str] = if leftovers {
            &[".bin", ".bin.tmp", ".bin.half"]
        } else {
            &[".bin"]
        };
        let mut out: Vec<i32> = (self.names)()?
            .into_iter()
            .filter_map(|name| {
                let rest = name.strip_prefix(&prefix)?;
                let suffix = suffixes.iter().find(|s| rest.ends_with(**s))?;
                let digits = &rest[..rest.len() - suffix.len()];
                (!digits.is_empty()
                    && digits.len() <= 9
                    && digits.bytes().all(|b| b.is_ascii_digit()))
                .then(|| digits.parse().ok())
                .flatten()
            })
            .collect();
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }

    /// The store's file read without delivering its rows: its digest, or `None` when it does not
    /// read. The file stays open for [`Self::deliver_checked`], so a save that replaces or
    /// removes it between the two reads changes nothing.
    fn checked_digest(
        store: &mut (dyn IndexStore + Send),
        version: &str,
        floats: bool,
    ) -> Result<Option<Digest>, RestoreFailure> {
        store.hold_open(true);
        let mut digest = DigestBuilder::new(version, floats);
        let failed = store.load_rows(version, &mut |id, vector, identity| {
            digest.add(&id, identity.as_deref(), &vector)
        })?;
        Ok(failed.map(|failed| {
            digest.add_failures(&failed);
            digest.build()
        }))
    }

    /// The store's rows delivered, read a second time and checked against `expected`.
    fn deliver_checked(
        store: &mut (dyn IndexStore + Send),
        version: &str,
        floats: bool,
        expected: Digest,
        row: &mut RowSink<'_>,
    ) -> Result<Vec<(String, String)>, RestoreFailure> {
        let mut digest = DigestBuilder::new(version, floats);
        let failed = store
            .load_rows(version, &mut |id, vector, identity| {
                digest.add(&id, identity.as_deref(), &vector);
                row(id, vector, identity);
            })?
            .ok_or_else(|| RestoreFailure("a segment stopped reading between two reads".into()))?;
        digest.add_failures(&failed);
        if digest.build() != expected {
            return Err(RestoreFailure("a segment changed between two reads".into()));
        }
        Ok(failed)
    }

    fn write_manifest(
        &mut self,
        version: &str,
        segments: &[Segment],
        failures: Option<Segment>,
        migrated_from: &str,
    ) -> Result<(), SaveError> {
        let mut entries = vec![
            (
                MANIFEST_VERSION_KEY.to_string(),
                MANIFEST_VERSION.to_string(),
            ),
            (MIGRATED_KEY.to_string(), migrated_from.to_string()),
        ];
        for (position, s) in segments.iter().enumerate() {
            entries.push((format!("{SEGMENT_KEY}{position}"), s.encode()));
        }
        if let Some(f) = failures {
            entries.push((FAILURES_KEY.to_string(), f.encode()));
        }
        let snapshot = Snapshot {
            rows: Vec::new(),
            failed: entries,
        };
        self.manifest_store().save_snapshot(version, &snapshot)
    }

    fn read_manifest(&mut self, version: &str) -> Result<Option<Manifest>, RestoreFailure> {
        let store = self.manifest_store();
        let entries = match store.load_rows(version, &mut |_, _, _| {})? {
            Some(e) => e,
            None => match store.load_rows(ANY_VERSION, &mut |_, _, _| {})? {
                Some(e) if lookup(&e, MIGRATED_KEY) == Some(CLEARED) => e,
                _ => return Ok(None),
            },
        };
        if lookup(&entries, MANIFEST_VERSION_KEY) != Some(MANIFEST_VERSION) {
            return Ok(None);
        }
        fn parse(value: &str) -> Option<Segment> {
            let parts: Vec<&str> = value.split(':').collect();
            if parts.len() != 3 {
                return None;
            }
            Some(Segment {
                number: parts[0].parse().ok()?,
                rows: parts[1].parse().ok()?,
                digest: Digest::parse(parts[2])?,
            })
        }
        let mut segments = Vec::new();
        while let Some(raw) = lookup(&entries, &format!("{SEGMENT_KEY}{}", segments.len())) {
            match parse(raw) {
                Some(s) => segments.push(s),
                None => return Ok(None),
            }
        }
        let failures = match lookup(&entries, FAILURES_KEY) {
            Some(raw) => match parse(raw) {
                Some(s) => Some(s),
                None => return Ok(None),
            },
            None => None,
        };
        let Some(migrated_from) = lookup(&entries, MIGRATED_KEY) else {
            return Ok(None);
        };
        Ok(Some(Manifest {
            segments,
            failures,
            migrated_from: migrated_from.to_string(),
        }))
    }

    /// Rows kept in their segments; `None` when the order is not "old order, then new rows".
    fn write_keeping(
        &mut self,
        version: &str,
        rows: &dyn RowSource,
        dim: usize,
        old: &State,
        first: i32,
    ) -> Result<Option<Written>, SaveError> {
        let mut next = first;
        let mut segments = Vec::new();
        let mut hashes = Vec::with_capacity(rows.len());
        let mut positions = Vec::with_capacity(rows.len());
        let mut group: Option<Group> = None;
        let mut last_old: Option<usize> = None;
        let mut tail = false;
        let (floats, limits, component_bytes) =
            (self.floats, self.limits(), self.component_bytes());
        for index in 0..rows.len() {
            let id = rows.id(index);
            let identity = rows.identity(index);
            let identity = identity.as_deref();
            let source = old.position_of(id);
            match source {
                Some(s) => {
                    if tail || last_old.is_some_and(|l| s < l) {
                        return Ok(None);
                    }
                    last_old = Some(s);
                }
                None => tail = true,
            }
            let joins = match &group {
                Some(g) => match source {
                    Some(_) => g.source == source,
                    None => !g.full(id, identity, dim, limits),
                },
                None => false,
            };
            if !joins {
                if let Some(g) = group.take() {
                    segments.push(self.close(g, rows, version, &mut next)?);
                }
                group = Some(match source {
                    Some(s) => Group::new(Some(s), Some(old.segments[s]), version, floats),
                    None => Group::new(None, None, version, floats),
                });
            }
            group
                .as_mut()
                .unwrap()
                .add(index, rows, (id, identity), component_bytes);
            hashes.push(id_hash(id));
            positions.push(segments.len());
        }
        if let Some(g) = group.take() {
            segments.push(self.close(g, rows, version, &mut next)?);
        }
        Ok(Some(Written {
            segments,
            hashes,
            positions,
            next,
        }))
    }

    /// The whole snapshot in segments under new numbers, all written.
    fn write_afresh(
        &mut self,
        version: &str,
        rows: &dyn RowSource,
        dim: usize,
        first: i32,
    ) -> Result<Written, SaveError> {
        let mut next = first;
        let mut segments = Vec::new();
        let mut hashes = Vec::with_capacity(rows.len());
        let mut positions = Vec::with_capacity(rows.len());
        let mut group: Option<Group> = None;
        let (floats, limits, component_bytes) =
            (self.floats, self.limits(), self.component_bytes());
        for index in 0..rows.len() {
            let id = rows.id(index);
            let identity = rows.identity(index);
            let identity = identity.as_deref();
            let starts = match &group {
                None => true,
                Some(g) => g.full(id, identity, dim, limits),
            };
            if starts {
                if let Some(g) = group.take() {
                    segments.push(self.close(g, rows, version, &mut next)?);
                }
                group = Some(Group::new(None, None, version, floats));
            }
            group
                .as_mut()
                .unwrap()
                .add(index, rows, (id, identity), component_bytes);
            hashes.push(id_hash(id));
            positions.push(segments.len());
        }
        if let Some(g) = group.take() {
            segments.push(self.close(g, rows, version, &mut next)?);
        }
        Ok(Written {
            segments,
            hashes,
            positions,
            next,
        })
    }

    /// The segment on disk when its rows are unchanged, else these rows written under a new number.
    fn close(
        &mut self,
        mut group: Group,
        rows: &dyn RowSource,
        version: &str,
        next: &mut i32,
    ) -> Result<Segment, SaveError> {
        group.digest.add_failures(&[]);
        let value = group.digest.build();
        if let Some(previous) = group.previous {
            if previous.rows as usize == group.rows.len() && previous.digest == value {
                return Ok(previous);
            }
        }
        *next += 1;
        let segment = Segment {
            number: *next,
            rows: group.rows.len() as i32,
            digest: value,
        };
        let part = Picked {
            source: rows,
            indices: &group.rows,
        };
        self.store(segment.number).save_rows(version, &part, &[])?;
        Ok(segment)
    }

    fn save_inner(
        &mut self,
        version: &str,
        rows: &dyn RowSource,
        failed: &[(String, String)],
        previous: Option<&State>,
        first: i32,
    ) -> Result<(Written, Option<Segment>), SaveError> {
        let dim = dim_of(rows);
        let written = match previous {
            Some(old) => match self.write_keeping(version, rows, dim, old, first)? {
                Some(w) => w,
                None => self.write_afresh(version, rows, dim, first)?,
            },
            None => self.write_afresh(version, rows, dim, first)?,
        };
        let mut next = written.next;
        let mut failures_digest = DigestBuilder::new(version, self.floats);
        failures_digest.add_failures(failed);
        let failures_digest = failures_digest.build();
        let failures = if failed.is_empty() {
            None
        } else if let Some(f) = previous
            .and_then(|p| p.failures)
            .filter(|f| f.digest == failures_digest)
        {
            Some(f)
        } else {
            next += 1;
            let segment = Segment {
                number: next,
                rows: 0,
                digest: failures_digest,
            };
            self.store(segment.number)
                .save_rows(version, &Vec::new(), failed)?;
            Some(segment)
        };
        Ok((written, failures))
    }
}

fn dim_of(rows: &dyn RowSource) -> usize {
    if rows.is_empty() {
        0
    } else {
        rows.width(0)
    }
}

fn lookup<'a>(entries: &'a [(String, String)], key: &str) -> Option<&'a str> {
    // Ids in a file are unique (a duplicate is damage), so the first is the only one.
    entries
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

impl SegmentedStore {
    /// [`IndexStore::load_rows`]; after a failure some files may still be held open.
    fn load_held(&mut self, version: &str, row: &mut RowSink<'_>) -> LoadResult {
        self.state = None;
        self.pending_migration = None;
        let manifest = self.read_manifest(version)?;
        let floats = self.floats;
        let single_digest = Self::checked_digest(self.single(), version, floats)?;
        let downgraded = match (&manifest, &single_digest) {
            (Some(m), Some(d)) => m.migrated_from != CLEARED && d.hex() != m.migrated_from,
            _ => false,
        };
        let manifest = match manifest {
            Some(m) if !downgraded => m,
            _ => {
                // No commit yet, or a downgraded build wrote the single file since: the single file.
                let Some(digest) = single_digest else {
                    return Ok(None);
                };
                let failed = Self::deliver_checked(self.single(), version, floats, digest, row)?;
                self.single().hold_open(false);
                self.pending_migration = Some(digest.hex());
                return Ok(Some(failed));
            }
        };
        self.single().hold_open(false);
        let mut hashes = Vec::new();
        let mut positions = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut segments = Vec::with_capacity(manifest.segments.len());
        let reads = self.reads.unwrap_or_else(super::parallel_reads);
        if reads.threads <= 1 || manifest.segments.len() <= 1 {
            for listed in &manifest.segments {
                let store = self.store(listed.number);
                let digest = Self::checked_digest(store, version, floats)?;
                if digest != Some(listed.digest) {
                    self.store(listed.number).hold_open(false);
                    continue; // damaged: only its rows are analysed again
                }
                let position = segments.len();
                let store = self.store(listed.number);
                Self::deliver_checked(
                    store,
                    version,
                    floats,
                    listed.digest,
                    &mut |id, vector, identity| {
                        if !seen.contains(&id) {
                            seen.insert(id.clone());
                            hashes.push(id_hash(&id));
                            positions.push(position);
                        }
                        row(id, vector, identity);
                    },
                )?;
                self.store(listed.number).hold_open(false);
                segments.push(*listed);
            }
        }
        if reads.threads > 1 && manifest.segments.len() > 1 {
            // The first read of each segment (its digest checked) runs on helper threads, at most
            // `threads` segments ahead; the caller takes the segments in order exactly as the loop
            // above does and delivers each from its second read itself, so no rows wait in
            // memory and the rows, their order and every failure are the loop's. A segment after
            // one whose first read fails may have been read once for nothing.
            let all = &manifest.segments;
            let window = reads.threads;
            let on_start = reads.on_start;
            let mut opened: Vec<Option<Box<dyn IndexStore + Send>>> = all
                .iter()
                .map(|l| {
                    self.store(l.number);
                    self.stores.remove(&l.number)
                })
                .collect();
            let mut outcome = Ok(());
            std::thread::scope(|scope| {
                let mut pending = std::collections::VecDeque::new();
                let mut next = 0;
                for (at, listed) in all.iter().enumerate() {
                    while outcome.is_ok() && next < all.len() && next < at + window {
                        let mut store = opened[next].take().expect("opened above");
                        pending.push_back(scope.spawn(move || {
                            if let Some(f) = on_start {
                                f();
                            }
                            let digest =
                                SegmentedStore::checked_digest(store.as_mut(), version, floats);
                            (store, digest)
                        }));
                        next += 1;
                    }
                    let Some(handle) = pending.pop_front() else {
                        break; // nothing was started past a failure
                    };
                    let (mut store, digest) = match handle.join() {
                        Ok(read) => read,
                        Err(panic) => std::panic::resume_unwind(panic),
                    };
                    if outcome.is_ok() {
                        match digest {
                            Err(failure) => outcome = Err(failure),
                            Ok(digest) if digest != Some(listed.digest) => {} // damaged: skipped
                            Ok(_) => {
                                let position = segments.len();
                                let delivered = Self::deliver_checked(
                                    store.as_mut(),
                                    version,
                                    floats,
                                    listed.digest,
                                    &mut |id, vector, identity| {
                                        if !seen.contains(&id) {
                                            seen.insert(id.clone());
                                            hashes.push(id_hash(&id));
                                            positions.push(position);
                                        }
                                        row(id, vector, identity);
                                    },
                                );
                                match delivered {
                                    Ok(_) => segments.push(*listed),
                                    Err(failure) => outcome = Err(failure),
                                }
                            }
                        }
                    }
                    store.hold_open(false);
                    opened[at] = Some(store);
                }
            });
            for (l, store) in all.iter().zip(opened) {
                if let Some(store) = store {
                    self.stores.insert(l.number, store);
                }
            }
            outcome?;
        }
        let mut failed = Vec::new();
        let mut failures = None;
        if let Some(listed) = manifest.failures {
            let store = self.store(listed.number);
            if Self::checked_digest(store, version, floats)? == Some(listed.digest) {
                let store = self.store(listed.number);
                failed = Self::deliver_checked(
                    store,
                    version,
                    floats,
                    listed.digest,
                    &mut |_, _, _| {},
                )?;
                failures = Some(listed);
            }
            self.store(listed.number).hold_open(false);
        }
        self.state = Some(State::new(
            segments,
            failures,
            manifest.migrated_from,
            hashes,
            positions,
        ));
        Ok(Some(failed))
    }
}

impl IndexStore for SegmentedStore {
    fn load_rows(&mut self, version: &str, row: &mut RowSink<'_>) -> LoadResult {
        let loaded = self.load_held(version, row);
        if loaded.is_err() {
            self.single().hold_open(false);
            for store in self.stores.values_mut() {
                store.hold_open(false);
            }
        }
        loaded
    }

    fn stored_rows(&mut self, version: &str, dim: usize) -> usize {
        match self.read_manifest(version) {
            Ok(Some(manifest)) => {
                let numbers: HashSet<i32> = manifest.segments.iter().map(|s| s.number).collect();
                numbers
                    .into_iter()
                    .map(|n| self.store(n).stored_rows(version, dim))
                    .sum()
            }
            Ok(None) => self.single().stored_rows(version, dim),
            Err(_) => 0,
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
        check_unique_and_disjoint(rows, failed)?;
        let dim = dim_of(rows);
        if !(0..rows.len()).all(|i| rows.width(i) == dim) {
            return Err(SaveError::Invalid(
                "Index vectors must share one dimension".into(),
            ));
        }
        if let Some(limit) = self.single_limit {
            // The phone's single file while the table fits in it (and nothing was segmented yet).
            let fits = file::encoded_size(version, rows, failed, dim, self.component_bytes())
                .map_or(true, |size| size <= limit);
            if fits && !self.manifest_on_disk()? {
                self.single().save_rows(version, rows, failed)?;
                // The single file now on disk: a later commit of segments names it as migrated.
                let mut digest = DigestBuilder::new(version, self.floats);
                for i in 0..rows.len() {
                    let identity = rows.identity(i);
                    digest.add_row(rows, i, rows.id(i), identity.as_deref());
                }
                digest.add_failures(failed);
                self.pending_migration = Some(digest.build().hex());
                self.state = None;
                return Ok(());
            }
        }
        let on_disk = self.numbers_on_disk(false)?.last().copied().unwrap_or(-1);
        let previous = self.state.take();
        let committed = previous
            .as_ref()
            .and_then(|p| p.numbers().into_iter().max())
            .unwrap_or(-1);
        let first = on_disk.max(committed);
        let migrated_from = self
            .pending_migration
            .clone()
            .or_else(|| {
                previous
                    .as_ref()
                    .map(|p| p.migrated_from.clone())
                    .filter(|m| m != CLEARED)
            })
            .unwrap_or_else(|| NONE.to_string());
        let (written, failures) =
            match self.save_inner(version, rows, failed, previous.as_ref(), first) {
                Ok(w) => w,
                Err(failure) => {
                    // No manifest names them: the segments this attempt wrote are garbage.
                    let committed: HashSet<i32> = previous
                        .as_ref()
                        .map(|p| p.numbers().into_iter().collect())
                        .unwrap_or_default();
                    let created = self.numbers_on_disk(true).unwrap_or_default();
                    for number in created {
                        if number > first && !committed.contains(&number) {
                            let _ = self.store(number).clear();
                        }
                    }
                    self.state = previous;
                    return Err(failure);
                }
            };
        if let Err(failure) =
            self.write_manifest(version, &written.segments, failures, &migrated_from)
        {
            self.state = previous;
            return Err(failure);
        }
        let state = State::new(
            written.segments,
            failures,
            migrated_from,
            written.hashes,
            written.positions,
        );
        let keep: HashSet<i32> = state.numbers().into_iter().collect();
        self.state = Some(state);
        self.pending_migration = None;
        let leftovers = self.numbers_on_disk(true).unwrap_or_default();
        for number in leftovers {
            if !keep.contains(&number) {
                let _ = self.store(number).clear();
            }
        }
        self.stores.retain(|n, _| keep.contains(n));
        let _ = self.single().retire();
        Ok(())
    }

    fn clear(&mut self) -> std::io::Result<()> {
        self.state = None;
        self.pending_migration = None;
        let to_io = |e: SaveError| match e {
            SaveError::Io(e) => e,
            SaveError::Invalid(m) => std::io::Error::other(m),
        };
        self.write_manifest(ANY_VERSION, &[], None, CLEARED)
            .map_err(to_io)?;
        for number in self.numbers_on_disk(true)? {
            self.store(number).clear()?;
        }
        self.single().clear()?;
        self.stores.clear();
        self.manifest_store().clear()
    }
}
