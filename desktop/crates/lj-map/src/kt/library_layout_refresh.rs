// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `LibraryLayoutRefresh.kt` (`core/smart/.../smart/cluster`): the Map refresh. A small library
//! change since the last full build (Barnes-Hut sizes only) is laid out by projecting the changed
//! rows with the stored mean and basis, patching the stored 60-NN lists, placing each changed
//! track at its nearest unchanged neighbours and running [`REFRESH_ITERATIONS`] iterations without
//! exaggeration from the stored map at its raw scale. Anything it cannot handle returns `None` and
//! the caller runs the full build ([`build`]).

use std::collections::{HashMap, HashSet};

use super::barnes_hut_tsne::{self, Neighbours, NEIGHBORS};
use super::layout_progress::{Control, LayoutStage};
use super::library_layout::{
    self, compute, compute_streamed, LayoutError, LayoutPoint, EXACT_MAX_TRACKS,
    EXPERIMENTAL_BACKEND, MAX_TRACKS,
};
use super::library_vector_rows::LibraryVectorRows;
use super::map_embedding_backend::{map_memory_budget, MapComputationUnavailable};
use super::map_refresh_state::{MapRefreshSnapshot, MapRefreshState};
use super::{pca, sampled_tsne, tsne};

/// `ReductionCapture`: what `SampledTsne.reduce` and `LibraryLayout.computeStreamed` collect for a
/// [`MapRefreshSnapshot`].
#[derive(Clone, Debug, Default)]
pub struct ReductionCapture {
    pub mean: Option<Vec<f32>>,
    pub basis: Option<Vec<f32>>,
    pub hashes: Option<Vec<i64>>,
    pub reduced: Option<Vec<f32>>,
    pub neighbours: Option<Neighbours>,
    pub raw_spread: f32,
}

/// `MapRefreshRows`.
pub mod map_refresh_rows {
    /// `hash`: FNV-1a 64 over a raw fused row's float bits (equal rows, equal hash).
    pub fn hash(row: &[f32], dim: usize) -> i64 {
        let mut h: i64 = -0x340d_631b_7bdd_dcdb;
        for &value in &row[..dim] {
            h ^= i64::from(value.to_bits());
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    }

    /// `spread`: the RMS distance from the centroid of row-major `n x 2` coordinates.
    pub fn spread(y: &[f32]) -> f32 {
        let n = y.len() / 2;
        let mut cx = 0.0f64;
        let mut cy = 0.0f64;
        for i in 0..n {
            cx += f64::from(y[i * 2]);
            cy += f64::from(y[i * 2 + 1]);
        }
        cx /= n as f64;
        cy /= n as f64;
        let mut sum = 0.0f64;
        for i in 0..n {
            let dx = f64::from(y[i * 2]) - cx;
            let dy = f64::from(y[i * 2 + 1]) - cy;
            sum += dx * dx + dy * dy;
        }
        (sum / n as f64).sqrt() as f32
    }
}

/// `MapLayoutResult`: a Map layout plus the refresh state to store with it.
#[derive(Clone, Debug)]
pub struct MapLayoutResult {
    pub points: Vec<LayoutPoint>,
    /// `None` when this layout cannot be refreshed (the caller clears the stored state).
    pub snapshot: Option<MapRefreshSnapshot>,
    /// True when `points` came from a refresh rather than a full build.
    pub refreshed: bool,
    /// Tracks added, changed or removed since the last full build, this change included.
    pub changed_since_full: usize,
    /// True when the map should get a deferred full rebuild.
    pub stale: bool,
}

/// `LibraryLayoutRefresh.MAX_SHARE`: above this share changed since the last full build, a
/// refresh is not tried.
pub const MAX_SHARE: f64 = 0.25;
/// `STALE_SHARE`: above this share the map is refreshed but marked stale.
pub const STALE_SHARE: f64 = 0.02;
/// `REFRESH_ITERATIONS`.
pub const REFRESH_ITERATIONS: usize = 150;
/// `PLACE_NEIGHBOURS`.
pub const PLACE_NEIGHBOURS: usize = 5;
/// `NOVEL_SHARE`: geometry hint, share of changed rows that form a new, separate group.
pub const NOVEL_SHARE: f64 = 0.10;
const SEED: i32 = 0x1A_7E27;

/// `refreshable(n)`: whether a library of `n` tracks lays out on the backend whose lists a
/// refresh can reuse.
pub fn refreshable(n: usize) -> bool {
    n > EXACT_MAX_TRACKS && !EXPERIMENTAL_BACKEND && n <= MAX_TRACKS
}

/// `LibraryLayoutRefresh.build`: the full build ([`library_layout::compute`] over `rows`,
/// identical points), also returning the refresh state when the library is [`refreshable`].
/// `Ok(None)`: the population changed while the rows were read.
pub fn build(
    rows: &mut LibraryVectorRows,
    previous: &HashMap<String, [f32; 2]>,
    input_version: &str,
    control: &mut Control,
    work_budget_bytes: i64,
) -> Result<Option<MapLayoutResult>, LayoutError> {
    let ids = rows.shared_track_ids();
    let n = ids.len();
    if !refreshable(n) {
        let Some(points) = compute(rows, previous, control, work_budget_bytes)? else {
            return Ok(None);
        };
        return Ok(Some(MapLayoutResult {
            points,
            snapshot: None,
            refreshed: false,
            changed_since_full: 0,
            stale: false,
        }));
    }
    let dim = rows.dim();
    if map_memory_budget::projection_streamed_bytes(n, dim, EXPERIMENTAL_BACKEND)
        > work_budget_bytes
    {
        return Err(MapComputationUnavailable::insufficient_memory().into());
    }
    let mut capture = ReductionCapture::default();
    let Some(points) = compute_streamed(
        &ids,
        rows,
        dim,
        previous,
        control,
        library_layout::backend_for(n),
        Some(&mut capture),
    )?
    else {
        return Ok(None);
    };
    let snapshot = match (capture.neighbours, capture.reduced) {
        (Some(neighbours), Some(reduced))
            if capture.raw_spread > 0.0 && capture.raw_spread.is_finite() =>
        {
            let components = reduced.len() / n;
            let kk = neighbours.index.len() / n;
            Some(
                MapRefreshSnapshot::new(
                    input_version.to_string(),
                    rows.source(),
                    rows.fingerprint(),
                    ids.to_vec(),
                    dim,
                    components,
                    kk,
                    capture.raw_spread,
                    capture.mean.expect("the reduction captured its mean"),
                    capture.basis.expect("the reduction captured its basis"),
                    reduced,
                    neighbours.index,
                    capture.hashes.expect("the reduction captured its hashes"),
                    0,
                    false,
                )
                .expect("a full build's refresh state is well-formed"),
            )
        }
        _ => None,
    };
    Ok(Some(MapLayoutResult {
        points,
        snapshot,
        refreshed: false,
        changed_since_full: 0,
        stale: false,
    }))
}

/// The unseen-artists hint's input: a track's artist (`artistOf`).
pub type ArtistOf<'a> = &'a dyn Fn(&str) -> Option<String>;

/// `LibraryLayoutRefresh.refresh`: refreshes `state`'s map for `rows`, or `Ok(None)` when a full
/// build is required (another input version or modality, a library outside [`refreshable`], more
/// than [`MAX_SHARE`] changed since the last full build, a population change while the rows were
/// read, or a degenerate placement).
///
/// `previous` is the stored layout's normalized positions; `extra_hint` an outside stale hint;
/// `artist_of` feeds the unseen-artists hint. Cancellation is `Err(Cancelled)`.
#[allow(clippy::too_many_arguments)]
pub fn refresh(
    rows: &mut LibraryVectorRows,
    previous: &HashMap<String, [f32; 2]>,
    state: &MapRefreshState,
    input_version: &str,
    control: &mut Control,
    extra_hint: bool,
    artist_of: Option<ArtistOf>,
) -> Result<Option<MapLayoutResult>, LayoutError> {
    let ids = rows.shared_track_ids();
    let n = ids.len();
    let dim = rows.dim();
    if !refreshable(n) || !refreshable(state.size()) {
        return Ok(None);
    }
    if state.input_version != input_version || state.source != rows.source() || state.dim != dim {
        return Ok(None);
    }
    let k = state.components;
    let kk = NEIGHBORS.min(n - 1);
    if state.neighbours != NEIGHBORS.min(state.size() - 1) {
        return Ok(None);
    }
    const CANCELLED: LayoutError = LayoutError::Cancelled("Map refresh cancelled");
    let poll = |control: &mut Control| {
        if control.is_active() {
            Ok(())
        } else {
            Err(CANCELLED)
        }
    };

    // 1. Flags by raw-row hash, and the changed rows projected with the stored mean and basis.
    let stored_row: HashMap<&str, usize> = state
        .ids
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect();
    let mut reduced = vec![0.0f32; n * k];
    let mut hashes = vec![0i64; n];
    let mut flagged = vec![false; n];
    let mut state_of = vec![-1i32; n];
    let mut row = vec![0.0f32; dim];
    let mut flagged_count = 0usize;
    for i in 0..n {
        if i % 64 == 0 {
            poll(control)?;
            control.report(LayoutStage::Refresh, i, 2 * n);
        }
        rows.read(i, &mut row);
        let h = map_refresh_rows::hash(&row, dim);
        hashes[i] = h;
        match stored_row.get(ids[i].as_str()) {
            Some(&s) if state.hash(s) == h => {
                state_of[i] = s as i32;
                state.reduced_row(s, &mut reduced, i * k);
            }
            _ => {
                flagged[i] = true;
                flagged_count += 1;
                sampled_tsne::center_and_unitize(&mut row, &state.mean, dim);
                pca::project(&row, dim, &state.basis, k, &mut reduced, i * k);
                sampled_tsne::unitize(&mut reduced, i * k, k);
            }
        }
    }
    if !rows.keeps_population() {
        return Ok(None);
    }
    let present: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let removed = state
        .ids
        .iter()
        .filter(|id| !present.contains(id.as_str()))
        .count();
    let changed = state.changed_since_full + flagged_count + removed;
    if changed as f64 > MAX_SHARE * n as f64 {
        return Ok(None);
    }

    // 2. Exact 60-NN over the current reduced rows, patched from the stored lists.
    let mut current_of = vec![-1i32; state.size()];
    for i in 0..n {
        if state_of[i] >= 0 {
            current_of[state_of[i] as usize] = i as i32;
        }
    }
    let mut patch_poll = |done: usize| {
        if done.is_multiple_of(64) {
            control.report(LayoutStage::Refresh, n + done, 2 * n);
        }
        poll(control)
    };
    let neighbours = patch_neighbours(
        &reduced,
        n,
        k,
        kk,
        &flagged,
        &state_of,
        &current_of,
        state,
        &mut patch_poll,
    )?;

    // 3. Hints (latency only) and the stale mark.
    let novel = group_novel(&neighbours, n, kk, &flagged, &mut |_| poll(control))?;
    let geometry_hint = flagged_count > 0 && novel as f64 > NOVEL_SHARE * flagged_count as f64;
    let artist_hint = match artist_of {
        Some(artist_of) if flagged_count > 0 => {
            let mut known = HashSet::new();
            for i in 0..n {
                if !flagged[i] {
                    if let Some(artist) = artist_of(&ids[i]) {
                        known.insert(artist.to_lowercase());
                    }
                }
            }
            let changed_artists: Vec<String> = (0..n)
                .filter(|&i| flagged[i])
                .filter_map(|i| artist_of(&ids[i]).map(|a| a.to_lowercase()))
                .collect();
            !changed_artists.is_empty()
                && changed_artists
                    .iter()
                    .filter(|a| !known.contains(*a))
                    .count()
                    * 2
                    > changed_artists.len()
        }
        _ => false,
    };
    let stale = state.stale
        || changed as f64 > STALE_SHARE * n as f64
        || geometry_hint
        || artist_hint
        || extra_hint;

    // 4. Placement at the raw scale, then the refresh iterations.
    let usable = |p: &[f32; 2]| p[0].is_finite() && p[1].is_finite();
    let mut y = vec![0.0f32; n * 2];
    let mut cx = 0.0f32;
    let mut cy = 0.0f32;
    let mut c = 0usize;
    for id in ids.iter() {
        if let Some(p) = previous.get(id) {
            if usable(p) {
                cx += p[0];
                cy += p[1];
                c += 1;
            }
        }
    }
    if c < 3 {
        return Ok(None);
    }
    cx /= c as f32;
    cy /= c as f32;
    for i in 0..n {
        match previous.get(&ids[i]) {
            Some(p) if !flagged[i] && usable(p) => {
                y[i * 2] = p[0];
                y[i * 2 + 1] = p[1];
            }
            _ => {
                y[i * 2] = cx;
                y[i * 2 + 1] = cy;
            }
        }
    }
    let factor = state.raw_spread / map_refresh_rows::spread(&y);
    if !factor.is_finite() || factor <= 0.0 {
        return Ok(None);
    }
    for value in y.iter_mut() {
        *value *= factor;
    }
    let start = y.clone();
    for i in 0..n {
        if !flagged[i] {
            continue;
        }
        if i % 64 == 0 {
            poll(control)?;
        }
        let mut x = 0.0f32;
        let mut z = 0.0f32;
        let mut taken = 0usize;
        for slot in 0..kk {
            let j = neighbours.index[i * kk + slot] as usize;
            if flagged[j] {
                continue;
            }
            x += start[j * 2];
            z += start[j * 2 + 1];
            taken += 1;
            if taken == PLACE_NEIGHBOURS {
                break;
            }
        }
        if taken > 0 {
            y[i * 2] = x / taken as f32;
            y[i * 2 + 1] = z / taken as f32;
        }
    }
    let p =
        barnes_hut_tsne::joint_probabilities_with(&neighbours, n, kk, control).ok_or(CANCELLED)?;
    let mut embedded = tsne::initial_positions(n, SEED, Some(&y));
    barnes_hut_tsne::optimize(
        &p,
        n,
        &mut embedded,
        control,
        REFRESH_ITERATIONS,
        0,
        tsne::EXAGGERATION_ITERATIONS,
    );
    poll(control)?;
    if !embedded.iter().all(|v| v.is_finite()) {
        return Ok(None);
    }
    let raw_spread = map_refresh_rows::spread(&embedded);
    let aligned = library_layout::align_to_previous(&ids, &embedded, previous, n);
    let points = library_layout::normalize(&ids, &aligned, n);
    let snapshot = MapRefreshSnapshot::new(
        input_version.to_string(),
        rows.source(),
        rows.fingerprint(),
        ids.to_vec(),
        dim,
        k,
        kk,
        raw_spread,
        state.mean.clone(),
        state.basis.clone(),
        reduced,
        neighbours.index,
        hashes,
        changed,
        stale,
    )
    .map_err(|_| MapComputationUnavailable::new("Non-finite coordinates"))?;
    Ok(Some(MapLayoutResult {
        points,
        snapshot: Some(snapshot),
        refreshed: true,
        changed_since_full: changed,
        stale,
    }))
}

/// `pack`: non-negative float bits sort as the floats; the low word breaks ties by the lower row.
#[inline]
fn pack(distance: f32, index: usize) -> i64 {
    (i64::from(distance.to_bits() as i32) << 32) | index as i64
}

/// `LibraryLayoutRefresh.patchNeighbours`: the exact 60-NN of `reduced` (as
/// [`barnes_hut_tsne::nearest_neighbours`] would return it), built from the stored lists: an
/// unchanged row whose stored list holds only unchanged, present tracks keeps it and is offered
/// every changed row; any other row is searched in full. `poll` is the Kotlin `poll()` (called
/// with the row about to be patched).
#[allow(clippy::too_many_arguments)]
pub fn patch_neighbours<E>(
    reduced: &[f32],
    n: usize,
    k: usize,
    kk: usize,
    flagged: &[bool],
    state_of: &[i32],
    current_of: &[i32],
    state: &MapRefreshState,
    poll: &mut dyn FnMut(usize) -> Result<(), E>,
) -> Result<Neighbours, E> {
    let mut index = vec![0i32; n * kk];
    let mut distance = vec![0.0f32; n * kk];
    let flagged_rows: Vec<usize> = (0..n).filter(|&i| flagged[i]).collect();
    let dist = |a: usize, b: usize| {
        let lo = a.min(b) * k;
        let hi = a.max(b) * k;
        let mut sum = 0.0f32;
        for d in 0..k {
            let delta = reduced[lo + d] - reduced[hi + d];
            sum += delta * delta;
        }
        sum
    };
    let mut full = vec![0i64; n];
    let mut merge = vec![0i64; kk + flagged_rows.len()];
    for i in 0..n {
        if i % 64 == 0 {
            poll(i)?;
        }
        let s = state_of[i];
        let mut clean = s >= 0 && state.neighbours == kk;
        if clean {
            for slot in 0..kk {
                let j = current_of[state.neighbour(s as usize, slot) as usize];
                if j < 0 || flagged[j as usize] {
                    clean = false;
                    break;
                }
            }
        }
        let sorted: &[i64] = if clean {
            let mut m = 0usize;
            for slot in 0..kk {
                let j = current_of[state.neighbour(s as usize, slot) as usize] as usize;
                merge[m] = pack(dist(i, j), j);
                m += 1;
            }
            for &f in &flagged_rows {
                merge[m] = pack(dist(i, f), f);
                m += 1;
            }
            merge[..m].sort_unstable();
            &merge[..m]
        } else {
            poll(i)?;
            let mut m = 0usize;
            for j in 0..n {
                if j != i {
                    full[m] = pack(dist(i, j), j);
                    m += 1;
                }
            }
            full[..m].sort_unstable();
            &full[..m]
        };
        for slot in 0..kk {
            index[i * kk + slot] = (sorted[slot] & 0xFFFF_FFFF) as i32;
            distance[i * kk + slot] = f32::from_bits(((sorted[slot] as u64) >> 32) as u32);
        }
    }
    Ok(Neighbours { index, distance })
}

/// `groupNovel` (round 2's G): a changed row is novel when at least 3 of its 5 nearest rows are
/// changed and its nearest unchanged row is farther than twice the library's median 5th-neighbour
/// distance (or not among its 60 at all).
fn group_novel<E>(
    nb: &Neighbours,
    n: usize,
    kk: usize,
    flagged: &[bool],
    poll: &mut dyn FnMut(usize) -> Result<(), E>,
) -> Result<usize, E> {
    if kk < 5 {
        return Ok(0);
    }
    let mut fifth: Vec<f32> = (0..n).map(|i| nb.distance[i * kk + 4]).collect();
    fifth.sort_unstable_by(f32::total_cmp);
    let median = f64::from(fifth[n / 2]).sqrt();
    let mut novel = 0usize;
    for i in 0..n {
        if !flagged[i] {
            continue;
        }
        if i % 64 == 0 {
            poll(i)?;
        }
        let group = (0..5)
            .filter(|&slot| flagged[nb.index[i * kk + slot] as usize])
            .count();
        if group < 3 {
            continue;
        }
        let mut nearest = f64::INFINITY;
        for slot in 0..kk {
            if !flagged[nb.index[i * kk + slot] as usize] {
                nearest = f64::from(nb.distance[i * kk + slot]).sqrt();
                break;
            }
        }
        if nearest > 2.0 * median {
            novel += 1;
        }
    }
    Ok(novel)
}

#[cfg(test)]
#[path = "library_layout_refresh_tests.rs"]
mod tests;
