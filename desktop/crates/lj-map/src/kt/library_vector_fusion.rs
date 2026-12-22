// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `LibraryVectorFusion.kt` (`core/smart/.../smart/cluster`): the library's mix space. Metadata
//! supplies intent (genre, artist, era), audio the sound the tags cannot express; when both
//! encoders cover most of the library the two unit blocks are joined, each scaled by the square
//! root of its weight, otherwise the better covered modality stands alone.
//!
//! [`LibraryVectorSpace`] owns the one row matrix clustering consumes in place;
//! [`LibraryVectorCoverage`] is the same selection without the rows. Both carry the content
//! fingerprint (FNV-1a 64 over the selected raw vectors, in a canonical id order), so a cache
//! keyed by it is the same on every platform and in the app.
//!
//! The Kotlin `VectorIndex` parameter is the [`VectorIndex`] trait here: one lookup of a stored
//! vector by track id. Floats are computed as the Kotlin computes them (`Float` is `f32`,
//! `Double` is `f64`, in the same order).

use std::collections::{HashMap, HashSet};

/// `LibraryVectorSource`: which modality a space or coverage was built from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LibraryVectorSource {
    Audio,
    Metadata,
    AudioAndMetadata,
}

impl LibraryVectorSource {
    /// Every constant, in the Kotlin declaration order (`entries`).
    pub const ENTRIES: [LibraryVectorSource; 3] = [
        LibraryVectorSource::Audio,
        LibraryVectorSource::Metadata,
        LibraryVectorSource::AudioAndMetadata,
    ];

    /// The Kotlin constant's name (`name`, also its `toString()`).
    pub fn name(self) -> &'static str {
        match self {
            LibraryVectorSource::Audio => "AUDIO",
            LibraryVectorSource::Metadata => "METADATA",
            LibraryVectorSource::AudioAndMetadata => "AUDIO_AND_METADATA",
        }
    }

    /// The constant of a Kotlin name (`valueOf`), or `None`.
    pub fn from_name(name: &str) -> Option<LibraryVectorSource> {
        Self::ENTRIES.into_iter().find(|s| s.name() == name)
    }
}

/// The Kotlin `VectorIndex.vector(id)`: a copy of one stored vector, or `None` when the track has
/// none. The app's audio index keeps its rows as halves and hands them out widened; a desktop
/// index must do the same for the spaces to agree.
pub trait VectorIndex {
    /// The vector stored for `id`.
    fn vector(&self, id: &str) -> Option<Vec<f32>>;
}

impl<F> VectorIndex for F
where
    F: Fn(&str) -> Option<Vec<f32>>,
{
    fn vector(&self, id: &str) -> Option<Vec<f32>> {
        self(id)
    }
}

impl VectorIndex for HashMap<String, Vec<f32>> {
    fn vector(&self, id: &str) -> Option<Vec<f32>> {
        self.get(id).cloned()
    }
}

/// An index with no rows (the Kotlin callers' `emptyMap()`, or a missing metadata index).
pub struct NoVectors;

impl VectorIndex for NoVectors {
    fn vector(&self, _id: &str) -> Option<Vec<f32>> {
        None
    }
}

/// `LibraryVectorSpace`: one owned, row-major vector matrix selected for discovering a library's
/// mixes. Clustering consumes the matrix in place ([`take_rows`](Self::take_rows)); the ids,
/// source and fingerprint stay readable afterwards.
#[derive(Debug, Clone)]
pub struct LibraryVectorSpace {
    track_ids: Vec<String>,
    owned_rows: Option<Vec<f32>>,
    dim: usize,
    source: LibraryVectorSource,
    fingerprint: i64,
    // Set only by the fusion builder; a hand-made space is already weighted by its caller.
    hybrid_audio_dim: usize,
    hybrid_metadata_weight: f32,
}

impl LibraryVectorSpace {
    /// The Kotlin (internal) constructor with its checks.
    ///
    /// # Panics
    /// When `dim` is 0 ("Embedding dimension must be positive") or `rows` is not
    /// `track_ids.len() * dim` long.
    pub fn new(
        track_ids: Vec<String>,
        rows: Vec<f32>,
        dim: usize,
        source: LibraryVectorSource,
        fingerprint: i64,
    ) -> LibraryVectorSpace {
        assert!(dim > 0, "Embedding dimension must be positive, got {dim}");
        assert!(
            rows.len() == track_ids.len() * dim,
            "Row matrix has {} values for {} × {dim}",
            rows.len(),
            track_ids.len()
        );
        LibraryVectorSpace {
            track_ids,
            owned_rows: Some(rows),
            dim,
            source,
            fingerprint,
            hybrid_audio_dim: 0,
            hybrid_metadata_weight: f32::NAN,
        }
    }

    /// `trackIds`: the ids the space covers, a filtered subset of the requested ids in their
    /// order (a track without a usable vector is dropped, not padded).
    pub fn track_ids(&self) -> &[String] {
        &self.track_ids
    }

    /// `dim`.
    pub fn dim(&self) -> usize {
        self.dim
    }

    /// `source`.
    pub fn source(&self) -> LibraryVectorSource {
        self.source
    }

    /// `fingerprint`: identity of the source, the ids and every raw selected vector.
    pub fn fingerprint(&self) -> i64 {
        self.fingerprint
    }

    /// `size`.
    pub fn size(&self) -> usize {
        self.track_ids.len()
    }

    /// `takeRows`: the one-shot handoff of the matrix to clustering.
    ///
    /// # Panics
    /// When the rows were already taken ("A library vector space can only be clustered once").
    pub fn take_rows(&mut self) -> Vec<f32> {
        self.owned_rows
            .take()
            .expect("A library vector space can only be clustered once")
    }

    /// `takeRowsForRegions`: [`take_rows`](Self::take_rows), with a fused matrix re-weighted from
    /// the weight it was built with to `metadata_weight` (a missing modality stays missing; the
    /// present block keeps its unit norm).
    pub fn take_rows_for_regions(&mut self, metadata_weight: f32) -> Vec<f32> {
        let mut values = self.take_rows();
        let width = self.hybrid_audio_dim;
        let original_weight = self.hybrid_metadata_weight;
        if self.source != LibraryVectorSource::AudioAndMetadata
            || width == 0
            || original_weight == metadata_weight
            || original_weight <= 0.0
            || original_weight >= 1.0
            || !original_weight.is_finite()
        {
            return values;
        }
        let audio_scale = ((1.0 - metadata_weight) / (1.0 - original_weight)).sqrt();
        let text_scale = (metadata_weight / original_weight).sqrt();
        let dim = self.dim;
        for row in 0..self.size() {
            let start = row * dim;
            let has_audio = values[start..start + width].iter().any(|&v| v != 0.0);
            let has_text = values[start + width..start + dim].iter().any(|&v| v != 0.0);
            if !has_audio || !has_text {
                continue;
            }
            for v in &mut values[start..start + width] {
                *v *= audio_scale;
            }
            for v in &mut values[start + width..start + dim] {
                *v *= text_scale;
            }
        }
        values
    }

    /// `peekRows`: read-only access before the clustering handoff.
    ///
    /// # Panics
    /// When the rows were already taken.
    pub fn peek_rows(&self) -> &[f32] {
        self.owned_rows
            .as_deref()
            .expect("The row matrix was already handed off to clustering")
    }

    /// `vector`: a copy of one track's row, `None` for an unknown id or a taken matrix.
    pub fn vector(&self, track_id: &str) -> Option<Vec<f32>> {
        let row = self.track_ids.iter().position(|t| t == track_id)?;
        let rows = self.owned_rows.as_ref()?;
        Some(rows[row * self.dim..(row + 1) * self.dim].to_vec())
    }

    /// The parts, for `LibraryVectorRows::of`.
    pub(crate) fn into_parts(self) -> (Vec<String>, Vec<f32>, usize, LibraryVectorSource, i64) {
        let rows = self
            .owned_rows
            .expect("The row matrix was already handed off to clustering");
        (
            self.track_ids,
            rows,
            self.dim,
            self.source,
            self.fingerprint,
        )
    }
}

/// `LibraryVectorCoverage`: the population a fused space would cover, without the space.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryVectorCoverage {
    track_ids: Vec<String>,
    source: LibraryVectorSource,
    fingerprint: i64,
}

impl LibraryVectorCoverage {
    /// `trackIds`: exactly the ids [`build`] would put in its space.
    pub fn track_ids(&self) -> &[String] {
        &self.track_ids
    }

    /// `source`.
    pub fn source(&self) -> LibraryVectorSource {
        self.source
    }

    /// `fingerprint`: the same content fingerprint [`build`] gives its space.
    pub fn fingerprint(&self) -> i64 {
        self.fingerprint
    }

    /// `size`.
    pub fn size(&self) -> usize {
        self.track_ids.len()
    }
}

/// `LibraryVectorFusion.METADATA_WEIGHT`: before centring, fused cosine is 75% metadata cosine
/// plus 25% audio cosine when both exist.
pub const METADATA_WEIGHT: f32 = 0.75;

/// `LibraryVectorFusion.MIN_HYBRID_COVERAGE`: the share of the requested tracks both encoders
/// must cover before the hybrid is chosen.
pub const MIN_HYBRID_COVERAGE: f32 = 0.8;

/// The weights of [`build_with`] (the Kotlin default arguments).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FusionParams {
    /// `metadataWeight`, within `[0, 1]`.
    pub metadata_weight: f32,
    /// `minHybridCoverage`, within `[0, 1]`.
    pub min_hybrid_coverage: f32,
}

impl Default for FusionParams {
    fn default() -> FusionParams {
        FusionParams {
            metadata_weight: METADATA_WEIGHT,
            min_hybrid_coverage: MIN_HYBRID_COVERAGE,
        }
    }
}

/// `LibraryVectorFusion.build` / `buildFromIndexes` with the default weights: the space of
/// `ids` (repeats dropped, order kept), or `None` when no requested track has a usable vector.
/// `metadata = None` is the Kotlin `metadata: VectorIndex? = null` (and `emptyMap()`).
///
/// # Panics
/// When a dimension is 0.
pub fn build(
    ids: &[String],
    audio: &dyn VectorIndex,
    metadata: Option<&dyn VectorIndex>,
    audio_dim: usize,
    metadata_dim: usize,
) -> Option<LibraryVectorSpace> {
    build_with(
        ids,
        audio,
        metadata,
        audio_dim,
        metadata_dim,
        FusionParams::default(),
    )
}

/// [`build`] with explicit weights.
///
/// # Panics
/// When a dimension is 0 or a weight is outside `[0, 1]`.
pub fn build_with(
    ids: &[String],
    audio: &dyn VectorIndex,
    metadata: Option<&dyn VectorIndex>,
    audio_dim: usize,
    metadata_dim: usize,
    params: FusionParams,
) -> Option<LibraryVectorSpace> {
    validate_parameters(
        audio_dim,
        metadata_dim,
        params.metadata_weight,
        params.min_hybrid_coverage,
    );
    let stable_ids = distinct(ids);
    if stable_ids.is_empty() {
        return None;
    }
    let metadata = metadata.unwrap_or(&NoVectors);
    let inventory = inventory(&stable_ids, audio, metadata, audio_dim, metadata_dim);
    build_selected(
        &stable_ids,
        &inventory,
        audio,
        metadata,
        audio_dim,
        metadata_dim,
        params,
    )
}

/// `LibraryVectorFusion.coverage` / `coverageFromIndexes` with the default coverage gate: which
/// tracks [`build`] would cover, from which modality, without the rows. Still reads every
/// candidate vector, since usability is a property of a row's contents.
pub fn coverage(
    ids: &[String],
    audio: &dyn VectorIndex,
    metadata: Option<&dyn VectorIndex>,
    audio_dim: usize,
    metadata_dim: usize,
) -> Option<LibraryVectorCoverage> {
    coverage_with(
        ids,
        audio,
        metadata,
        audio_dim,
        metadata_dim,
        MIN_HYBRID_COVERAGE,
    )
}

/// [`coverage`] with an explicit `minHybridCoverage`.
///
/// # Panics
/// When a dimension is 0 or the gate is outside `[0, 1]`.
pub fn coverage_with(
    ids: &[String],
    audio: &dyn VectorIndex,
    metadata: Option<&dyn VectorIndex>,
    audio_dim: usize,
    metadata_dim: usize,
    min_hybrid_coverage: f32,
) -> Option<LibraryVectorCoverage> {
    validate_parameters(
        audio_dim,
        metadata_dim,
        METADATA_WEIGHT,
        min_hybrid_coverage,
    );
    let stable_ids = distinct(ids);
    if stable_ids.is_empty() {
        return None;
    }
    let metadata = metadata.unwrap_or(&NoVectors);
    let inventory = inventory(&stable_ids, audio, metadata, audio_dim, metadata_dim);
    select(&stable_ids, &inventory, min_hybrid_coverage)
}

/// `FusedRowWriter` (LibraryVectorRows.kt), as `LibraryVectorFusion.rowWriter` makes it: writes
/// the row [`build`] would hold for one track of a coverage, reading the indexes afresh.
#[derive(Debug, Clone, Copy)]
pub struct FusedRowWriter {
    dim: usize,
    source: LibraryVectorSource,
    audio_dim: usize,
    metadata_dim: usize,
    audio_scale: f32,
    metadata_scale: f32,
}

impl FusedRowWriter {
    /// `dim`: the row width.
    pub fn dim(&self) -> usize {
        self.dim
    }

    /// `write`: overwrites `out[offset..offset + dim]`; an absent or unusable block stays zero (a
    /// vector that changed since the coverage was taken becomes zeros rather than a panic: the
    /// caller notices by comparing fingerprints afterwards).
    pub fn write(
        &self,
        id: &str,
        audio: &dyn VectorIndex,
        metadata: Option<&dyn VectorIndex>,
        out: &mut [f32],
        offset: usize,
    ) {
        out[offset..offset + self.dim].fill(0.0);
        let usable_audio = || {
            audio
                .vector(id)
                .filter(|v| is_usable(Some(v), self.audio_dim))
        };
        let usable_metadata = || {
            metadata
                .and_then(|m| m.vector(id))
                .filter(|v| is_usable(Some(v), self.metadata_dim))
        };
        match self.source {
            LibraryVectorSource::AudioAndMetadata => {
                let a = usable_audio();
                let m = usable_metadata();
                write_hybrid_row(
                    a.as_deref(),
                    m.as_deref(),
                    out,
                    offset,
                    self.audio_dim,
                    self.metadata_dim,
                    self.audio_scale,
                    self.metadata_scale,
                );
            }
            LibraryVectorSource::Metadata => {
                if let Some(v) = usable_metadata() {
                    copy_normalized(&v, out, offset, self.metadata_dim, 1.0);
                }
            }
            LibraryVectorSource::Audio => {
                if let Some(v) = usable_audio() {
                    copy_normalized(&v, out, offset, self.audio_dim, 1.0);
                }
            }
        }
    }
}

/// `LibraryVectorFusion.rowWriter`.
///
/// # Panics
/// When a dimension is 0 or the weight is outside `[0, 1]`.
pub fn row_writer(
    coverage: &LibraryVectorCoverage,
    audio_dim: usize,
    metadata_dim: usize,
    metadata_weight: f32,
) -> FusedRowWriter {
    validate_parameters(
        audio_dim,
        metadata_dim,
        metadata_weight,
        MIN_HYBRID_COVERAGE,
    );
    let dim = match coverage.source {
        LibraryVectorSource::AudioAndMetadata => audio_dim + metadata_dim,
        LibraryVectorSource::Metadata => metadata_dim,
        LibraryVectorSource::Audio => audio_dim,
    };
    FusedRowWriter {
        dim,
        source: coverage.source,
        audio_dim,
        metadata_dim,
        audio_scale: (1.0 - metadata_weight).sqrt(),
        metadata_scale: metadata_weight.sqrt(),
    }
}

/// `ids.distinct()`: first occurrences, in order.
fn distinct(ids: &[String]) -> Vec<String> {
    let mut seen: HashSet<&str> = HashSet::with_capacity(ids.len());
    ids.iter()
        .filter(|id| seen.insert(id.as_str()))
        .cloned()
        .collect()
}

/// Kotlin's `String.compareTo`: UTF-16 code units.
fn compare_utf16(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// `VectorInventory`.
struct VectorInventory {
    audio_ids: HashSet<String>,
    metadata_ids: HashSet<String>,
    audio_fingerprint: i64,
    metadata_fingerprint: i64,
}

/// `inventory`: scans each candidate once per modality, in one canonical (UTF-16 sorted) order.
fn inventory(
    stable_ids: &[String],
    audio: &dyn VectorIndex,
    metadata: &dyn VectorIndex,
    audio_dim: usize,
    metadata_dim: usize,
) -> VectorInventory {
    let mut canonical: Vec<&String> = stable_ids.iter().collect();
    canonical.sort_by(|a, b| compare_utf16(a, b));
    let scan = |label: &str, index: &dyn VectorIndex, dim: usize| {
        let mut ids = HashSet::new();
        let mut fp = Fingerprint64::new();
        fp.put_string(label);
        for &id in &canonical {
            if let Some(vector) = index.vector(id) {
                if is_usable(Some(&vector), dim) {
                    ids.insert(id.clone());
                    fp.put_string(id);
                    fp.put_vector(&vector);
                }
            }
        }
        (ids, fp.value)
    };
    let (audio_ids, audio_fingerprint) = scan("audio", audio, audio_dim);
    let (metadata_ids, metadata_fingerprint) = scan("metadata", metadata, metadata_dim);
    VectorInventory {
        audio_ids,
        metadata_ids,
        audio_fingerprint,
        metadata_fingerprint,
    }
}

/// `select`: the one place a space's population and modality are decided.
fn select(
    stable_ids: &[String],
    inventory: &VectorInventory,
    min_hybrid_coverage: f32,
) -> Option<LibraryVectorCoverage> {
    let audio_ids = &inventory.audio_ids;
    let metadata_ids = &inventory.metadata_ids;
    let shared_count = audio_ids
        .iter()
        .filter(|id| metadata_ids.contains(*id))
        .count();
    let shared_coverage = shared_count as f32 / stable_ids.len() as f32;
    let keep = |pick: &dyn Fn(&String) -> bool| -> Vec<String> {
        stable_ids.iter().filter(|id| pick(id)).cloned().collect()
    };
    if shared_count > 0 && shared_coverage >= min_hybrid_coverage {
        let ids = keep(&|id| audio_ids.contains(id) || metadata_ids.contains(id));
        return Some(coverage_of(
            ids,
            LibraryVectorSource::AudioAndMetadata,
            inventory,
        ));
    }
    if !metadata_ids.is_empty() && metadata_ids.len() >= audio_ids.len() {
        let ids = keep(&|id| metadata_ids.contains(id));
        Some(coverage_of(ids, LibraryVectorSource::Metadata, inventory))
    } else if !audio_ids.is_empty() {
        let ids = keep(&|id| audio_ids.contains(id));
        Some(coverage_of(ids, LibraryVectorSource::Audio, inventory))
    } else {
        None
    }
}

/// `coverage(trackIds, source, inventory)`: the content fingerprint of a selection.
fn coverage_of(
    track_ids: Vec<String>,
    source: LibraryVectorSource,
    inventory: &VectorInventory,
) -> LibraryVectorCoverage {
    let mut fp = Fingerprint64::new();
    fp.put_string("latentjam-library-vector-content-v1");
    fp.put_string(source.name());
    fp.put_int(track_ids.len() as i32);
    let mut sorted: Vec<&String> = track_ids.iter().collect();
    sorted.sort_by(|a, b| compare_utf16(a, b));
    for id in sorted {
        fp.put_string(id);
    }
    match source {
        LibraryVectorSource::Audio => fp.put_long(inventory.audio_fingerprint),
        LibraryVectorSource::Metadata => fp.put_long(inventory.metadata_fingerprint),
        LibraryVectorSource::AudioAndMetadata => {
            fp.put_long(inventory.audio_fingerprint);
            fp.put_long(inventory.metadata_fingerprint);
        }
    }
    LibraryVectorCoverage {
        track_ids,
        source,
        fingerprint: fp.value & i64::MAX,
    }
}

/// `buildSelected`.
fn build_selected(
    stable_ids: &[String],
    inventory: &VectorInventory,
    audio: &dyn VectorIndex,
    metadata: &dyn VectorIndex,
    audio_dim: usize,
    metadata_dim: usize,
    params: FusionParams,
) -> Option<LibraryVectorSpace> {
    let LibraryVectorCoverage {
        track_ids,
        source,
        fingerprint,
    } = select(stable_ids, inventory, params.min_hybrid_coverage)?;
    match source {
        LibraryVectorSource::AudioAndMetadata => {
            let dim = audio_dim + metadata_dim;
            let mut rows = vec![0.0f32; track_ids.len() * dim];
            let audio_scale = (1.0 - params.metadata_weight).sqrt();
            let metadata_scale = params.metadata_weight.sqrt();
            for (row, id) in track_ids.iter().enumerate() {
                // A row the inventory excluded (present but malformed) is never re-read.
                let audio_vector = if inventory.audio_ids.contains(id) {
                    audio.vector(id)
                } else {
                    None
                };
                let metadata_vector = if inventory.metadata_ids.contains(id) {
                    metadata.vector(id)
                } else {
                    None
                };
                write_hybrid_row(
                    audio_vector.as_deref(),
                    metadata_vector.as_deref(),
                    &mut rows,
                    row * dim,
                    audio_dim,
                    metadata_dim,
                    audio_scale,
                    metadata_scale,
                );
            }
            let mut space = LibraryVectorSpace::new(track_ids, rows, dim, source, fingerprint);
            space.hybrid_audio_dim = audio_dim;
            space.hybrid_metadata_weight = params.metadata_weight;
            Some(space)
        }
        LibraryVectorSource::Metadata => Some(single_space(
            track_ids,
            metadata,
            metadata_dim,
            source,
            fingerprint,
        )),
        LibraryVectorSource::Audio => Some(single_space(
            track_ids,
            audio,
            audio_dim,
            source,
            fingerprint,
        )),
    }
}

/// `singleSpace`.
fn single_space(
    ids: Vec<String>,
    vectors: &dyn VectorIndex,
    dim: usize,
    source: LibraryVectorSource,
    fingerprint: i64,
) -> LibraryVectorSpace {
    let mut rows = vec![0.0f32; ids.len() * dim];
    for (row, id) in ids.iter().enumerate() {
        let vector = vectors
            .vector(id)
            .expect("a selected vector vanished during the build");
        copy_normalized(&vector, &mut rows, row * dim, dim, 1.0);
    }
    LibraryVectorSpace::new(ids, rows, dim, source, fingerprint)
}

/// `writeHybridRow`: one hybrid row at `offset`; with one modality absent the present one keeps
/// the full unit norm.
#[allow(clippy::too_many_arguments)]
fn write_hybrid_row(
    audio_vector: Option<&[f32]>,
    metadata_vector: Option<&[f32]>,
    output: &mut [f32],
    offset: usize,
    audio_dim: usize,
    metadata_dim: usize,
    audio_scale: f32,
    metadata_scale: f32,
) {
    if let Some(a) = audio_vector {
        let scale = if metadata_vector.is_none() {
            1.0
        } else {
            audio_scale
        };
        copy_normalized(a, output, offset, audio_dim, scale);
    }
    if let Some(m) = metadata_vector {
        let scale = if audio_vector.is_none() {
            1.0
        } else {
            metadata_scale
        };
        copy_normalized(m, output, offset + audio_dim, metadata_dim, scale);
    }
}

/// `Fingerprint64`: a small, platform-independent FNV-1a encoder with explicit length framing.
struct Fingerprint64 {
    value: i64,
}

/// `FNV_OFFSET_BASIS`.
const FNV_OFFSET_BASIS: i64 = -3750763034362895579;
/// `FNV_PRIME`.
const FNV_PRIME: i64 = 1099511628211;

impl Fingerprint64 {
    fn new() -> Fingerprint64 {
        Fingerprint64 {
            value: FNV_OFFSET_BASIS,
        }
    }

    fn put_int(&mut self, input: i32) {
        for shift in [24, 16, 8, 0] {
            self.put_byte(((input as u32) >> shift) as i32);
        }
    }

    fn put_long(&mut self, input: i64) {
        for shift in [56, 48, 40, 32, 24, 16, 8, 0] {
            self.put_byte(((input as u64) >> shift) as i32);
        }
    }

    /// The UTF-8 bytes (`encodeToByteArray`), length first.
    fn put_string(&mut self, input: &str) {
        let bytes = input.as_bytes();
        self.put_int(bytes.len() as i32);
        for &b in bytes {
            self.put_byte(i32::from(b));
        }
    }

    fn put_vector(&mut self, input: &[f32]) {
        self.put_int(input.len() as i32);
        for v in input {
            self.put_int(v.to_bits() as i32);
        }
    }

    fn put_byte(&mut self, input: i32) {
        self.value = (self.value ^ i64::from(input & 0xff)).wrapping_mul(FNV_PRIME);
    }
}

/// `copyNormalized`.
fn copy_normalized(vector: &[f32], output: &mut [f32], offset: usize, dim: usize, scale: f32) {
    assert!(
        vector.len() == dim,
        "Stored vector has dimension {}, expected {dim}",
        vector.len()
    );
    let norm = (norm_squared(vector).sqrt() as f32).max(1e-12);
    for d in 0..dim {
        output[offset + d] = vector[d] / norm * scale;
    }
}

/// `isUsable`: the right width, finite, and not (all but) zero.
fn is_usable(vector: Option<&Vec<f32>>, dim: usize) -> bool {
    match vector {
        // One infinite or missing number makes the sum so; finite floats cannot overflow it.
        Some(v) => v.len() == dim && matches!(norm_squared(v), n if n.is_finite() && n > 1e-12),
        None => false,
    }
}

/// `normSquared`, in `f64`.
fn norm_squared(vector: &[f32]) -> f64 {
    let mut total = 0.0f64;
    for &value in vector {
        total += f64::from(value) * f64::from(value);
    }
    total
}

/// `validateParameters`.
fn validate_parameters(
    audio_dim: usize,
    metadata_dim: usize,
    metadata_weight: f32,
    min_hybrid_coverage: f32,
) {
    assert!(
        audio_dim > 0,
        "Audio dimension must be positive, got {audio_dim}"
    );
    assert!(
        metadata_dim > 0,
        "Metadata dimension must be positive, got {metadata_dim}"
    );
    assert!(
        (0.0..=1.0).contains(&metadata_weight),
        "Metadata weight must be within [0, 1], got {metadata_weight}"
    );
    assert!(
        (0.0..=1.0).contains(&min_hybrid_coverage),
        "Hybrid coverage must be within [0, 1], got {min_hybrid_coverage}"
    );
}

#[cfg(test)]
#[path = "library_vector_fusion_tests.rs"]
mod tests;
