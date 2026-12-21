// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `LibraryLayout.kt` (`core/smart/.../smart/cluster`): the library's 2-D shape, one stable
//! position per track in a normalized 0..1 box. Pure and deterministic: the same rows (and the
//! same previous layout) give the same points, bit for bit, on every platform.
//!
//! The pipeline: rows centered and unit-normalized, randomized PCA to [`COMPONENTS`] dimensions,
//! unit-normalized again; t-SNE ([`tsne`] up to [`EXACT_MAX_TRACKS`] tracks, the Kotlin
//! [`barnes_hut_tsne`] above it, refused above [`MAX_TRACKS`]); warm-started from the previous
//! layout and Procrustes-aligned to it; fitted into the box with one uniform scale.
//!
//! [`compute`] is the app's entry point (streamed rows: the `n x dim` input is never held);
//! [`compute_space`] the held-matrix one. Cancellation (`kotlinx.coroutines.CancellationException`
//! in the Kotlin) is [`LayoutError::Cancelled`]; a refused computation is
//! [`LayoutError::Unavailable`]; a library above the cap is [`LayoutError::TooLarge`] (the Kotlin
//! `require`). The storage codec of the same file is in
//! [`library_layout_store`](super::library_layout_store).
//!
//! [`tsne`]: super::tsne
//! [`barnes_hut_tsne`]: super::barnes_hut_tsne

use std::collections::HashMap;
use std::fmt;

use super::barnes_hut_tsne::{java_max, java_min};
use super::layout_anchor;
use super::layout_progress::{Control, LayoutStage};
use super::library_layout_refresh::{map_refresh_rows, ReductionCapture};
use super::library_vector_fusion::LibraryVectorSpace;
use super::library_vector_rows::{LibraryVectorRows, SharedRead};
use super::map_embedding_backend::{
    map_memory_budget, MapComputationUnavailable, MapEmbeddingBackend, MapEmbeddingResult,
    BARNES_HUT_VERSION, SEED,
};
use super::pca;
use super::sampled_tsne::{self, RowReader};

/// `LayoutPoint`: where one track sits on the Map, in a normalized 0..1 box.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutPoint {
    pub track_id: String,
    pub x: f32,
    pub y: f32,
}

/// `StoredLibraryLayout`: persisted positions plus the vector content identity they were
/// computed from. The positions are always a safe warm start, even when the fingerprint is stale
/// or absent (`None` for a missing, legacy or malformed entry).
///
/// The Kotlin keeps `FloatArray` positions; here they are pairs (a decoded layout only ever holds
/// usable two-float positions).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StoredLibraryLayout {
    pub positions: HashMap<String, [f32; 2]>,
    pub fingerprint: Option<i64>,
}

/// `isUsableLayoutPosition`: two finite floats.
#[inline]
pub fn is_usable_layout_position(position: &[f32; 2]) -> bool {
    position[0].is_finite() && position[1].is_finite()
}

/// `LibraryLayout.VERSION`: the layout identity, part of the cache key.
pub const VERSION: &str = "tsne-p20-pca50-v2";
/// `LibraryLayout.experimentalBackend` (`MapBuildFlags.EXPERIMENTAL`, the Gradle property
/// `latentjam.experimentalMap`): false in every shipped build.
pub const EXPERIMENTAL_BACKEND: bool = false;
/// `LibraryLayout.COMPONENTS`: the pre-reduction width.
pub const COMPONENTS: usize = 50;
/// `LibraryLayout.MAX_TRACKS`: the largest library laid out (measured on a 256 MB heap); above
/// it the caller shows an explicit limit.
pub const MAX_TRACKS: usize = 10_000;
/// `LibraryLayout.EXACT_MAX_TRACKS`: the largest library laid out with exact t-SNE.
pub const EXACT_MAX_TRACKS: usize = 2000;
/// `LibraryLayout.MIN_ALIGNMENT_OVERLAP`: correspondence points before [`align_to_previous`] fits.
const MIN_ALIGNMENT_OVERLAP: usize = 3;

/// `LibraryLayout.cacheVersion`: the IndexStore version the layout is filed under.
pub fn cache_version() -> &'static str {
    if EXPERIMENTAL_BACKEND {
        BARNES_HUT_VERSION
    } else {
        VERSION
    }
}

/// Why a layout produced no points.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LayoutError {
    /// `kotlinx.coroutines.CancellationException` with the Kotlin's message.
    Cancelled(&'static str),
    /// `MapComputationUnavailable`: refused before an unsafe allocation, or a backend failed.
    Unavailable(MapComputationUnavailable),
    /// The Kotlin `require(n <= MAX_TRACKS)` (`IllegalArgumentException`): the caller must check
    /// the size first and show an honest limit.
    TooLarge { tracks: usize },
}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LayoutError::Cancelled(message) => f.write_str(message),
            LayoutError::Unavailable(unavailable) => unavailable.fmt(f),
            LayoutError::TooLarge { tracks } => write!(
                f,
                "Library has {tracks} laid-out tracks, above MAX_TRACKS ({MAX_TRACKS}); the caller must \
                 check this before calling compute() and show an honest state instead of hitting this"
            ),
        }
    }
}

impl std::error::Error for LayoutError {}

impl From<MapComputationUnavailable> for LayoutError {
    fn from(value: MapComputationUnavailable) -> LayoutError {
        LayoutError::Unavailable(value)
    }
}

/// The rows a streamed layout reads: `LayoutRowSource` (`SampledTsne.kt`) plus the
/// `keepsPopulation` check `computeStreamed` takes beside it.
pub trait LayoutRowSource {
    /// Copies row `row` into `out[..dim]`.
    fn read(&mut self, row: usize, out: &mut [f32]);
    /// Whether the population is still the one read (runs once, after the last read).
    fn keeps_population(&mut self) -> bool {
        true
    }
    /// [`read`](Self::read) for several threads at once, when the rows allow it.
    fn shared(&self) -> Option<SharedRead<'_>> {
        None
    }
}

impl LayoutRowSource for LibraryVectorRows<'_> {
    fn read(&mut self, row: usize, out: &mut [f32]) {
        LibraryVectorRows::read(self, row, out);
    }

    fn keeps_population(&mut self) -> bool {
        LibraryVectorRows::keeps_population(self)
    }

    fn shared(&self) -> Option<SharedRead<'_>> {
        LibraryVectorRows::shared(self)
    }
}

/// A held row-major matrix as a [`LayoutRowSource`] (tests and tools).
pub struct MatrixRows<'a> {
    pub rows: &'a [f32],
    pub dim: usize,
}

impl LayoutRowSource for MatrixRows<'_> {
    fn read(&mut self, row: usize, out: &mut [f32]) {
        out[..self.dim].copy_from_slice(&self.rows[row * self.dim..(row + 1) * self.dim]);
    }
}

/// The share of wall time each stage takes, measured on the stand (see the module tests'
/// `stage_weights_are_measured`): `(stage, start, width)`.
static EXACT_WEIGHTS: [(LayoutStage, f32, f32); 3] = [
    (LayoutStage::Reduce, 0.0, 0.05),
    (LayoutStage::Affinities, 0.05, 0.10),
    (LayoutStage::Optimize, 0.15, 0.85),
];
static APPROXIMATE_WEIGHTS: [(LayoutStage, f32, f32); 4] = [
    (LayoutStage::Reduce, 0.0, 0.06),
    (LayoutStage::Neighbours, 0.06, 0.06),
    (LayoutStage::Bandwidths, 0.12, 0.01),
    (LayoutStage::Optimize, 0.13, 0.87),
];

/// The stage weights of `backend`'s layout, for [`LayoutProgress::fraction`].
///
/// [`LayoutProgress::fraction`]: super::layout_progress::LayoutProgress::fraction
pub fn stage_weights(backend: MapEmbeddingBackend) -> &'static [(LayoutStage, f32, f32)] {
    match backend {
        MapEmbeddingBackend::Approximate => &APPROXIMATE_WEIGHTS,
        _ => &EXACT_WEIGHTS,
    }
}

fn centers(ids: &[String]) -> Vec<LayoutPoint> {
    ids.iter()
        .map(|id| LayoutPoint {
            track_id: id.clone(),
            x: 0.5,
            y: 0.5,
        })
        .collect()
}

/// `LibraryLayout.compute(space, previous, isActive, workBudgetBytes)`: the held-matrix layout.
/// Consumes the space's rows (not for `n < 3`, nor when refused before PCA).
///
/// `work_budget_bytes`: free memory measured while `space` already holds its input; compared with
/// `projectionWorkBytes`.
pub fn compute_space(
    space: &mut LibraryVectorSpace,
    previous: &HashMap<String, [f32; 2]>,
    control: &mut Control,
    work_budget_bytes: i64,
) -> Result<Vec<LayoutPoint>, LayoutError> {
    let n = space.size();
    if n == 0 {
        return Ok(Vec::new());
    }
    if n < 3 {
        return Ok(centers(space.track_ids()));
    }
    if n > MAX_TRACKS {
        return Err(LayoutError::TooLarge { tracks: n });
    }
    compute_with(space, previous, control, work_budget_bytes, backend_for(n))
}

/// `LibraryLayout.computeWith`: [`compute_space`] with an explicit backend.
pub fn compute_with(
    space: &mut LibraryVectorSpace,
    previous: &HashMap<String, [f32; 2]>,
    control: &mut Control,
    work_budget_bytes: i64,
    backend: MapEmbeddingBackend,
) -> Result<Vec<LayoutPoint>, LayoutError> {
    let n = space.size();
    let dim = space.dim();
    if map_memory_budget::projection_work_bytes(n, dim, EXPERIMENTAL_BACKEND) > work_budget_bytes {
        return Err(MapComputationUnavailable::insufficient_memory().into());
    }
    if !control.is_active() {
        return Err(LayoutError::Cancelled("Map cancelled before PCA"));
    }
    control.set_weights(stage_weights(backend));
    let mut rows = space.take_rows();
    let ids = space.track_ids();

    let reduced = reduce_for_embedding_with(&mut rows, n, dim, control);
    drop(rows);
    let reduced_dim = reduced.len() / n;

    let warm = warm_start(ids, previous, n);
    let mut embedded = match backend.embed(&reduced, n, reduced_dim, warm.as_deref(), control) {
        MapEmbeddingResult::Complete { coordinates, .. } => coordinates,
        MapEmbeddingResult::Cancelled => return Err(LayoutError::Cancelled("Map cancelled")),
        MapEmbeddingResult::Failed(reason) => {
            return Err(MapComputationUnavailable::new(reason).into())
        }
    };
    if warm.is_some() {
        embedded = align_to_previous(ids, &embedded, previous, n);
    }
    Ok(normalize(ids, &embedded, n))
}

/// `LibraryLayout.compute(rows, previous, isActive, workBudgetBytes)`: the app's entry point,
/// reading `rows` on demand ([`compute_streamed`]). Only the `n x COMPONENTS` reduction and one
/// `CHUNK_ROWS` buffer are held.
///
/// `work_budget_bytes`: free memory measured before the call (the page measures once, before the
/// rows allocate their chunk); compared with `projectionStreamedBytes`.
///
/// `Ok(None)` when the population changed while the rows were read (a track gained or lost its
/// last vector, or the space changed modality). Vectors replaced meanwhile do not discard the
/// result: the caller files it under `rows.fingerprint()`, which then no longer matches the
/// coverage, so the next visit redraws it.
pub fn compute(
    rows: &mut LibraryVectorRows,
    previous: &HashMap<String, [f32; 2]>,
    control: &mut Control,
    work_budget_bytes: i64,
) -> Result<Option<Vec<LayoutPoint>>, LayoutError> {
    let ids = rows.shared_track_ids();
    let n = ids.len();
    if n == 0 {
        return Ok(Some(Vec::new()));
    }
    if n < 3 {
        return Ok(Some(centers(&ids)));
    }
    if n > MAX_TRACKS {
        return Err(LayoutError::TooLarge { tracks: n });
    }
    if map_memory_budget::projection_streamed_bytes(n, rows.dim(), EXPERIMENTAL_BACKEND)
        > work_budget_bytes
    {
        return Err(MapComputationUnavailable::insufficient_memory().into());
    }
    let dim = rows.dim();
    compute_streamed(&ids, rows, dim, previous, control, backend_for(n), None)
}

/// `LibraryLayout.computeStreamed`: the streamed layout over any [`LayoutRowSource`] (also the
/// device-test entry point). `keeps_population` runs once, after the last row is read and before
/// the embedding; `capture` collects what the Map's refresh state needs.
pub fn compute_streamed(
    ids: &[String],
    source: &mut dyn LayoutRowSource,
    dim: usize,
    previous: &HashMap<String, [f32; 2]>,
    control: &mut Control,
    backend: MapEmbeddingBackend,
    mut capture: Option<&mut ReductionCapture>,
) -> Result<Option<Vec<LayoutPoint>>, LayoutError> {
    let n = ids.len();
    if n < 3 {
        return Ok(Some(centers(ids)));
    }
    if !control.is_active() {
        return Err(LayoutError::Cancelled("Map cancelled before PCA"));
    }
    control.set_weights(stage_weights(backend));
    let reduced = {
        let mut read;
        let reader = if source.shared().is_some() {
            RowReader::Shared(source.shared().expect("checked"))
        } else {
            read = |row: usize, out: &mut [f32]| source.read(row, out);
            RowReader::InTurn(&mut read)
        };
        sampled_tsne::reduce_rows(
            reader,
            n,
            dim,
            COMPONENTS,
            SEED,
            capture.as_deref_mut(),
            control,
        )
    }
    .ok_or(LayoutError::Cancelled("Map cancelled during PCA"))?;
    if !source.keeps_population() {
        return Ok(None);
    }
    let warm = warm_start(ids, previous, n);
    let mut embedded = match backend.embed(&reduced, n, reduced.len() / n, warm.as_deref(), control)
    {
        MapEmbeddingResult::Complete {
            coordinates,
            neighbours,
        } => {
            if let Some(capture) = capture {
                capture.raw_spread = map_refresh_rows::spread(&coordinates);
                capture.reduced = Some(reduced);
                capture.neighbours = neighbours;
            }
            coordinates
        }
        MapEmbeddingResult::Cancelled => return Err(LayoutError::Cancelled("Map cancelled")),
        MapEmbeddingResult::Failed(reason) => {
            return Err(MapComputationUnavailable::new(reason).into())
        }
    };
    if warm.is_some() {
        embedded = align_to_previous(ids, &embedded, previous, n);
    }
    Ok(Some(normalize(ids, &embedded, n)))
}

/// `LibraryLayout.backendFor(n)`.
pub fn backend_for(n: usize) -> MapEmbeddingBackend {
    if EXPERIMENTAL_BACKEND && n >= 61 {
        MapEmbeddingBackend::BarnesHut
    } else if n > EXACT_MAX_TRACKS {
        MapEmbeddingBackend::Approximate
    } else {
        MapEmbeddingBackend::Exact
    }
}

/// `LibraryLayout.covers(stored, trackIds)`: whether `stored` is the layout for exactly
/// `track_ids` (set equality, not order) with usable positions.
pub fn covers_positions(stored: &HashMap<String, [f32; 2]>, track_ids: &[String]) -> bool {
    stored.len() == track_ids.len()
        && track_ids.iter().all(|id| stored.contains_key(id))
        && stored.values().all(is_usable_layout_position)
}

/// `LibraryLayout.covers(stored, trackIds, fingerprint)`: drawable as-is for both the population
/// and its raw vector content. False leaves the positions a warm start.
pub fn covers(stored: &StoredLibraryLayout, track_ids: &[String], fingerprint: i64) -> bool {
    stored.fingerprint == Some(fingerprint) && covers_positions(&stored.positions, track_ids)
}

/// `LibraryLayout.alignToPrevious`: [`apply_transform`] over the overlap with `previous`, or
/// `embedded` untouched below three correspondence points.
pub fn align_to_previous(
    ids: &[String],
    embedded: &[f32],
    previous: &HashMap<String, [f32; 2]>,
    n: usize,
) -> Vec<f32> {
    let overlap: Vec<(usize, [f32; 2])> = ids
        .iter()
        .enumerate()
        .filter_map(|(row, id)| {
            previous
                .get(id)
                .filter(|p| is_usable_layout_position(p))
                .map(|p| (row, *p))
        })
        .collect();
    if overlap.len() < MIN_ALIGNMENT_OVERLAP {
        return embedded.to_vec();
    }
    let mut candidate = vec![0.0f32; overlap.len() * 2];
    let mut reference = vec![0.0f32; overlap.len() * 2];
    for (slot, (row, stored)) in overlap.iter().enumerate() {
        candidate[slot * 2] = embedded[row * 2];
        candidate[slot * 2 + 1] = embedded[row * 2 + 1];
        reference[slot * 2] = stored[0];
        reference[slot * 2 + 1] = stored[1];
    }
    apply_transform(embedded, &candidate, &reference, overlap.len(), n)
}

/// `LibraryLayout.reduceForEmbedding`: center, unit-normalize, PCA to [`COMPONENTS`],
/// unit-normalize again. Mutates `rows`.
pub fn reduce_for_embedding(rows: &mut [f32], n: usize, dim: usize) -> Vec<f32> {
    let mut active = || true;
    let mut progress = super::layout_progress::no_progress;
    let mut control = Control::new(&mut active, &mut progress);
    reduce_for_embedding_with(rows, n, dim, &mut control)
}

/// [`reduce_for_embedding`] with a [`Control`].
pub fn reduce_for_embedding_with(
    rows: &mut [f32],
    n: usize,
    dim: usize,
    control: &mut Control,
) -> Vec<f32> {
    prepare_for_pca(rows, n, dim);
    let mut reduced = pca::reduce_with(rows, n, dim, COMPONENTS, SEED, control);
    let reduced_dim = reduced.len() / n;
    unitize(&mut reduced, n, reduced_dim);
    reduced
}

/// `LibraryLayout.prepareForPca`: centers the rows, then unit-normalizes each.
pub fn prepare_for_pca(rows: &mut [f32], n: usize, dim: usize) {
    center(rows, n, dim);
    unitize(rows, n, dim);
}

/// `LibraryLayout.warmStart`: the previous positions, newcomers at the covered tracks' centroid;
/// `None` below two covered tracks.
pub(crate) fn warm_start(
    ids: &[String],
    previous: &HashMap<String, [f32; 2]>,
    n: usize,
) -> Option<Vec<f32>> {
    if previous.is_empty() {
        return None;
    }
    let mut covered = 0usize;
    let mut cx = 0.0f32;
    let mut cy = 0.0f32;
    for id in ids {
        let Some(stored) = previous.get(id) else {
            continue;
        };
        if !is_usable_layout_position(stored) {
            continue;
        }
        covered += 1;
        cx += stored[0];
        cy += stored[1];
    }
    if covered < 2 {
        return None;
    }
    cx /= covered as f32;
    cy /= covered as f32;
    let mut out = vec![0.0f32; n * 2];
    for (row, id) in ids.iter().enumerate() {
        match previous.get(id) {
            Some(stored) if is_usable_layout_position(stored) => {
                out[row * 2] = stored[0];
                out[row * 2 + 1] = stored[1];
            }
            _ => {
                out[row * 2] = cx;
                out[row * 2 + 1] = cy;
            }
        }
    }
    Some(out)
}

/// `LibraryLayout.applyTransform`: recovers the similarity transform [`layout_anchor::align`]
/// applied to the overlap (direct or x-mirrored, whichever reconstructs it) and applies it to
/// every row.
pub fn apply_transform(
    embedded: &[f32],
    candidate: &[f32],
    reference: &[f32],
    overlap: usize,
    n: usize,
) -> Vec<f32> {
    let aligned_overlap = layout_anchor::align(candidate, reference, overlap);

    let mut cx = 0.0f32;
    let mut cy = 0.0f32;
    let mut ax = 0.0f32;
    let mut ay = 0.0f32;
    for i in 0..overlap {
        cx += candidate[i * 2];
        cy += candidate[i * 2 + 1];
        ax += aligned_overlap[i * 2];
        ay += aligned_overlap[i * 2 + 1];
    }
    let count = overlap as f32;
    cx /= count;
    cy /= count;
    ax /= count;
    ay /= count;

    let direct = fit_similarity(candidate, &aligned_overlap, overlap, cx, cy, ax, ay, false);
    let mirrored = fit_similarity(candidate, &aligned_overlap, overlap, cx, cy, ax, ay, true);
    let use_mirror = mirrored.residual < direct.residual;
    let chosen = if use_mirror { mirrored } else { direct };
    if chosen.denominator < 1e-12 {
        return embedded.to_vec();
    }

    let mut out = vec![0.0f32; n * 2];
    for i in 0..n {
        let mut dx = embedded[i * 2] - cx;
        let dy = embedded[i * 2 + 1] - cy;
        if use_mirror {
            dx = -dx;
        }
        out[i * 2] = ax + dx * chosen.cos_scale - dy * chosen.sin_scale;
        out[i * 2 + 1] = ay + dx * chosen.sin_scale + dy * chosen.cos_scale;
    }
    out
}

#[derive(Clone, Copy)]
struct SimilarityFit {
    cos_scale: f32,
    sin_scale: f32,
    denominator: f32,
    residual: f32,
}

/// `LibraryLayout.fitSimilarity`: least-squares `target ≈ z * source` (or of the x-mirrored
/// source), both centered; `residual` is the summed squared reconstruction error.
#[allow(clippy::too_many_arguments)]
fn fit_similarity(
    source: &[f32],
    target: &[f32],
    overlap: usize,
    source_cx: f32,
    source_cy: f32,
    target_cx: f32,
    target_cy: f32,
    mirror: bool,
) -> SimilarityFit {
    let mut scale_numerator = 0.0f32;
    let mut sin_numerator = 0.0f32;
    let mut denominator = 0.0f32;
    for i in 0..overlap {
        let mut dx = source[i * 2] - source_cx;
        let dy = source[i * 2 + 1] - source_cy;
        if mirror {
            dx = -dx;
        }
        let ex = target[i * 2] - target_cx;
        let ey = target[i * 2 + 1] - target_cy;
        scale_numerator += dx * ex + dy * ey;
        sin_numerator += dx * ey - dy * ex;
        denominator += dx * dx + dy * dy;
    }
    if denominator < 1e-12 {
        return SimilarityFit {
            cos_scale: 0.0,
            sin_scale: 0.0,
            denominator,
            residual: f32::MAX,
        };
    }
    let cos_scale = scale_numerator / denominator;
    let sin_scale = sin_numerator / denominator;

    let mut residual = 0.0f32;
    for i in 0..overlap {
        let mut dx = source[i * 2] - source_cx;
        let dy = source[i * 2 + 1] - source_cy;
        if mirror {
            dx = -dx;
        }
        let ex = target[i * 2] - target_cx;
        let ey = target[i * 2 + 1] - target_cy;
        let px = dx * cos_scale - dy * sin_scale;
        let py = dx * sin_scale + dy * cos_scale;
        let rx = px - ex;
        let ry = py - ey;
        residual += rx * rx + ry * ry;
    }
    SimilarityFit {
        cos_scale,
        sin_scale,
        denominator,
        residual,
    }
}

/// Kotlin's `coerceIn(0f, 1f)`.
#[inline]
fn unit_interval(value: f32) -> f32 {
    // `clamp` keeps NaN, as `coerceIn` does.
    value.clamp(0.0, 1.0)
}

/// `LibraryLayout.normalize`: fits `embedded` into the 0..1 box with one uniform scale; the
/// longer axis fills it, the shorter is centered.
pub fn normalize(ids: &[String], embedded: &[f32], n: usize) -> Vec<LayoutPoint> {
    let mut min_x = f32::MAX;
    let mut max_x = -f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_y = -f32::MAX;
    for i in 0..n {
        min_x = java_min(min_x, embedded[i * 2]);
        max_x = java_max(max_x, embedded[i * 2]);
        min_y = java_min(min_y, embedded[i * 2 + 1]);
        max_y = java_max(max_y, embedded[i * 2 + 1]);
    }
    let span_x = max_x - min_x;
    let span_y = max_y - min_y;
    let longer = java_max(span_x, span_y);
    let scale = if longer > 1e-6 { longer } else { 1.0 };
    let offset_x = (scale - span_x) / 2.0;
    let offset_y = (scale - span_y) / 2.0;
    ids.iter()
        .enumerate()
        .map(|(row, id)| LayoutPoint {
            track_id: id.clone(),
            x: unit_interval((embedded[row * 2] - min_x + offset_x) / scale),
            y: unit_interval((embedded[row * 2 + 1] - min_y + offset_y) / scale),
        })
        .collect()
}

fn center(rows: &mut [f32], n: usize, dim: usize) {
    for d in 0..dim {
        let mut mean = 0.0f32;
        for i in 0..n {
            mean += rows[i * dim + d];
        }
        mean /= n as f32;
        for i in 0..n {
            rows[i * dim + d] -= mean;
        }
    }
}

fn unitize(rows: &mut [f32], n: usize, dim: usize) {
    for i in 0..n {
        let mut norm = 0.0f32;
        for d in 0..dim {
            let value = rows[i * dim + d];
            norm += value * value;
        }
        norm = norm.sqrt();
        if norm < 1e-12 {
            continue;
        }
        for d in 0..dim {
            rows[i * dim + d] /= norm;
        }
    }
}

#[cfg(test)]
#[path = "library_layout_tests.rs"]
mod tests;
