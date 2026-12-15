// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Loops index several parallel arrays in the Kotlin's order.
#![allow(clippy::needless_range_loop)]

//! `AverageLinkageClustering.kt` (`core/smart/.../smart/cluster`): average-linkage (UPGMA)
//! regions on centred unit directions, cut at cosine distance [`DISTANCE_CUT`], by a
//! nearest-neighbour chain over a triangular `f64` distance matrix. Above [`MAX_TRACKS`] usable
//! rows the hierarchy runs over micro-clusters seeded by a stable, id-hashed sample (see
//! `cluster_sampled`).
//!
//! The Gaussian projection of the sampled path takes `ln` from fdlibm (the JVM's) and `sin`/`cos`
//! from the platform; it only ranks candidate seeds, which are then compared exactly.

use std::f64::consts::PI;

use lj_map::kt::library_vector_fusion::LibraryVectorSpace;

use super::track_clustering::{self, check_active, Cancelled, TrackCluster};
use crate::kt::fdlibm;

/// `METADATA_WEIGHT`: the metadata share the regions re-weight a fused space to.
pub const METADATA_WEIGHT: f32 = 0.25;
/// `DISTANCE_CUT`.
pub const DISTANCE_CUT: f64 = 0.75;
const MIN_DIRECTION_NORM: f64 = 1e-12;
/// `MAX_TRACKS`: the exact hierarchy's limit (its triangular matrix stays under 36 MB).
pub const MAX_TRACKS: usize = 3_000;
/// `MAX_LIBRARY_TRACKS` (`LibraryLayout.MAX_TRACKS`).
pub const MAX_LIBRARY_TRACKS: usize = 10_000;
/// `PROJECTION_DIM`.
pub const PROJECTION_DIM: usize = 128;
/// `PROJECTION_CANDIDATES`.
pub const PROJECTION_CANDIDATES: usize = 32;
const PROJECTION_SEED: i64 = 0x5EED20261015;

/// `AverageLinkageClustering.cluster(space, minSize, isActive, exactLimit)`.
///
/// # Panics
/// When `min_size` is 0, `exact_limit` is outside `1..=MAX_TRACKS`, the space is larger than
/// [`MAX_LIBRARY_TRACKS`] or holds a non-finite value.
pub fn cluster(
    space: &mut LibraryVectorSpace,
    min_size: usize,
    is_active: &dyn Fn() -> bool,
    exact_limit: usize,
) -> Result<Vec<TrackCluster>, Cancelled> {
    assert!(min_size > 0, "Minimum cluster size must be positive");
    assert!(
        (1..=MAX_TRACKS).contains(&exact_limit),
        "Exact hierarchy limit must be within the memory limit"
    );
    assert!(
        space.size() <= MAX_LIBRARY_TRACKS,
        "Average linkage population exceeds memory limit"
    );
    if space.size() < min_size {
        return Ok(Vec::new());
    }
    check_active(is_active)?;
    let mut rows = space.take_rows_for_regions(METADATA_WEIGHT);
    assert!(
        rows.iter().all(|v| v.is_finite()),
        "Library vector space contains a non-finite row"
    );
    let (size, dim) = (space.size(), space.dim());
    track_clustering::center(&mut rows, size, dim, is_active)?;
    let mut usable = Vec::with_capacity(size);
    for row in 0..size {
        check_active(is_active)?;
        if direction_norm(&rows, row, dim) > MIN_DIRECTION_NORM {
            usable.push(row);
        }
    }
    if usable.len() < min_size {
        return Ok(Vec::new());
    }
    if usable.len() > exact_limit {
        return cluster_sampled(
            &mut rows,
            size,
            dim,
            &usable,
            space.track_ids(),
            exact_limit,
            min_size,
            is_active,
        );
    }
    let (matrix, ids): (Vec<f32>, Vec<String>) = if usable.len() == size {
        (rows, space.track_ids().to_vec())
    } else {
        let mut out = vec![0.0f32; usable.len() * dim];
        for (into, &from) in usable.iter().enumerate() {
            check_active(is_active)?;
            out[into * dim..(into + 1) * dim].copy_from_slice(&rows[from * dim..(from + 1) * dim]);
        }
        let ids = usable
            .iter()
            .map(|&r| space.track_ids()[r].clone())
            .collect();
        (out, ids)
    };
    let labels = assign(&matrix, ids.len(), dim, DISTANCE_CUT, is_active)?;
    check_active(is_active)?;
    track_clustering::collect_regions(&matrix, ids.len(), dim, &labels, &ids, min_size, is_active)
}

/// `clusterSampled`: average linkage over micro-clusters seeded by `sample_size` tracks chosen
/// by [`stable_key`]; a track farther than the cut from every seed stays alone.
#[allow(clippy::too_many_arguments)]
fn cluster_sampled(
    rows: &mut [f32],
    size: usize,
    dim: usize,
    usable: &[usize],
    track_ids: &[String],
    sample_size: usize,
    min_size: usize,
    is_active: &dyn Fn() -> bool,
) -> Result<Vec<TrackCluster>, Cancelled> {
    let n = usable.len();
    let keys: Vec<i64> = (0..n).map(|i| stable_key(&track_ids[usable[i]])).collect();
    let mut sampled = vec![false; n];
    let mut by_key: Vec<usize> = (0..n).collect();
    by_key.sort_by(|&a, &b| keys[a].cmp(&keys[b]).then(a.cmp(&b)));
    for &i in by_key.iter().take(sample_size) {
        sampled[i] = true;
    }
    let mut unusable = vec![true; size];
    for &row in usable {
        unusable[row] = false;
    }
    let mut order = Vec::with_capacity(size);
    order.extend((0..n).filter(|&p| sampled[p]).map(|p| usable[p]));
    order.extend((0..n).filter(|&p| !sampled[p]).map(|p| usable[p]));
    order.extend((0..size).filter(|&r| unusable[r]));
    permute_rows(rows, dim, &order, is_active)?;
    let ids: Vec<String> = (0..n).map(|i| track_ids[order[i]].clone()).collect();
    let m = sample_size;

    let projected = project(rows, n, dim, is_active)?;
    let mut micro: Vec<Option<usize>> = (0..n).map(|i| (i < m).then_some(i)).collect();
    let mut candidates = [0usize; PROJECTION_CANDIDATES];
    let mut candidate_scores = [0.0f32; PROJECTION_CANDIDATES];
    for row in m..n {
        check_active(is_active)?;
        let mut kept = 0usize;
        let p = row * PROJECTION_DIM;
        for seed in 0..m {
            let q = seed * PROJECTION_DIM;
            let mut score = 0.0f32;
            for d in 0..PROJECTION_DIM {
                score += projected[p + d] * projected[q + d];
            }
            if kept == PROJECTION_CANDIDATES && score <= candidate_scores[kept - 1] {
                continue;
            }
            let mut slot = if kept < PROJECTION_CANDIDATES {
                kept += 1;
                kept - 1
            } else {
                kept - 1
            };
            while slot > 0 && candidate_scores[slot - 1] < score {
                candidate_scores[slot] = candidate_scores[slot - 1];
                candidates[slot] = candidates[slot - 1];
                slot -= 1;
            }
            candidate_scores[slot] = score;
            candidates[slot] = seed;
        }
        let mut best: Option<usize> = None;
        let mut best_dot = f64::NEG_INFINITY;
        for &seed in &candidates[..kept] {
            let mut dot = 0.0f32;
            for d in 0..dim {
                dot += rows[row * dim + d] * rows[seed * dim + d];
            }
            let wins = f64::from(dot) > best_dot
                || (f64::from(dot) == best_dot && best.is_some_and(|b| seed < b));
            if wins {
                best_dot = f64::from(dot);
                best = Some(seed);
            }
        }
        micro[row] = match best {
            Some(seed) if 1.0 - best_dot <= DISTANCE_CUT => Some(seed),
            _ => None,
        };
    }

    let mut sums = vec![0.0f32; m * dim];
    let mut sizes = vec![0usize; m];
    for row in 0..n {
        let Some(group) = micro[row] else {
            continue;
        };
        sizes[group] += 1;
        let (target, source) = (group * dim, row * dim);
        for d in 0..dim {
            sums[target + d] += rows[source + d];
        }
    }
    let mut distances = Distances::new(m);
    for i in 1..m {
        check_active(is_active)?;
        let bi = i * dim;
        for j in 0..i {
            let bj = j * dim;
            let mut dot = 0.0f64;
            for d in 0..dim {
                dot += f64::from(sums[bi + d]) * f64::from(sums[bj + d]);
            }
            let value = (1.0 - dot / (sizes[i] as f64 * sizes[j] as f64)).clamp(0.0, 2.0);
            distances.set(i, j, value);
        }
    }
    let micro_labels = link(&mut distances, &mut sizes, m, DISTANCE_CUT, is_active)?;
    let mut alone = m;
    let labels: Vec<usize> = (0..n)
        .map(|i| match micro[i] {
            Some(group) => micro_labels[group],
            None => {
                alone += 1;
                alone - 1
            }
        })
        .collect();
    check_active(is_active)?;
    track_clustering::collect_regions(rows, n, dim, &labels, &ids, min_size, is_active)
}

/// `project`: a fixed Gaussian projection of each row to [`PROJECTION_DIM`] values.
fn project(
    rows: &[f32],
    n: usize,
    dim: usize,
    is_active: &dyn Fn() -> bool,
) -> Result<Vec<f32>, Cancelled> {
    let mut state = PROJECTION_SEED;
    let mut uniform = || {
        state ^= state << 13;
        state ^= ((state as u64) >> 7) as i64;
        state ^= state << 17;
        (((state as u64) >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    };
    let mut matrix = vec![0.0f32; dim * PROJECTION_DIM];
    let mut index = 0;
    while index < matrix.len() {
        let radius = (-2.0 * fdlibm::log(uniform())).sqrt();
        let angle = 2.0 * PI * uniform();
        matrix[index] = (radius * angle.cos()) as f32;
        index += 1;
        if index < matrix.len() {
            matrix[index] = (radius * angle.sin()) as f32;
            index += 1;
        }
    }
    let mut out = vec![0.0f32; n * PROJECTION_DIM];
    for row in 0..n {
        check_active(is_active)?;
        let source = row * dim;
        for p in 0..PROJECTION_DIM {
            let column = p * dim;
            let mut sum = 0.0f32;
            for d in 0..dim {
                sum += rows[source + d] * matrix[column + d];
            }
            out[row * PROJECTION_DIM + p] = sum;
        }
    }
    Ok(out)
}

/// `permuteRows`: moves row `order[i]` to row `i`, with one row of scratch.
fn permute_rows(
    rows: &mut [f32],
    dim: usize,
    order: &[usize],
    is_active: &dyn Fn() -> bool,
) -> Result<(), Cancelled> {
    let mut placed = vec![false; order.len()];
    let mut held = vec![0.0f32; dim];
    for start in 0..order.len() {
        if placed[start] || order[start] == start {
            continue;
        }
        check_active(is_active)?;
        held.copy_from_slice(&rows[start * dim..(start + 1) * dim]);
        let mut target = start;
        loop {
            placed[target] = true;
            let source = order[target];
            if source == start {
                rows[target * dim..(target + 1) * dim].copy_from_slice(&held);
                break;
            }
            rows.copy_within(source * dim..(source + 1) * dim, target * dim);
            target = source;
        }
    }
    Ok(())
}

/// `stableKey`: FNV-1a over the id's UTF-16 units, then a 64-bit finalizer.
pub fn stable_key(value: &str) -> i64 {
    let mut hash: i64 = -0x340d631b7bdddcdb;
    for unit in value.encode_utf16() {
        hash ^= i64::from(unit);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash = (hash ^ ((hash as u64) >> 33) as i64).wrapping_mul(-0xae502812aa7333);
    hash = (hash ^ ((hash as u64) >> 33) as i64).wrapping_mul(-0x3b314601e57a13ad);
    hash ^ ((hash as u64) >> 33) as i64
}

/// `assign`: nearest-neighbour chain UPGMA over the first `n` rows; one compact label per row
/// (labels numbered by first appearance of their root).
///
/// # Panics
/// On `n > MAX_TRACKS`, `dim == 0`, too few rows, a non-finite value, a cut outside `[0, 2]` or a
/// zero row.
pub fn assign(
    rows: &[f32],
    n: usize,
    dim: usize,
    distance_cut: f64,
    is_active: &dyn Fn() -> bool,
) -> Result<Vec<usize>, Cancelled> {
    assert!(n <= MAX_TRACKS && dim > 0 && rows.len() >= n * dim);
    assert!(distance_cut.is_finite() && (0.0..=2.0).contains(&distance_cut));
    assert!(rows[..n * dim].iter().all(|v| v.is_finite()));
    if n == 0 {
        return Ok(Vec::new());
    }
    let inv_norms: Vec<f64> = (0..n)
        .map(|row| {
            let norm = direction_norm(rows, row, dim);
            assert!(norm > MIN_DIRECTION_NORM, "A zero row has no direction");
            1.0 / norm
        })
        .collect();
    let mut distances = Distances::new(n);
    let dim4 = dim & !3;
    for i in 1..n {
        check_active(is_active)?;
        let bi = i * dim;
        let inv_i = inv_norms[i];
        let out_base = distances.offsets[i];
        for j in 0..i {
            let bj = j * dim;
            let (mut s0, mut s1, mut s2, mut s3) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            let mut d = 0;
            while d < dim4 {
                s0 += f64::from(rows[bi + d]) * f64::from(rows[bj + d]);
                s1 += f64::from(rows[bi + d + 1]) * f64::from(rows[bj + d + 1]);
                s2 += f64::from(rows[bi + d + 2]) * f64::from(rows[bj + d + 2]);
                s3 += f64::from(rows[bi + d + 3]) * f64::from(rows[bj + d + 3]);
                d += 4;
            }
            let mut dot = (s0 + s1) + (s2 + s3);
            while d < dim {
                dot += f64::from(rows[bi + d]) * f64::from(rows[bj + d]);
                d += 1;
            }
            distances.values[out_base + j] = (1.0 - dot * (inv_i * inv_norms[j])).clamp(0.0, 2.0);
        }
    }
    let mut sizes = vec![1usize; n];
    link(&mut distances, &mut sizes, n, distance_cut, is_active)
}

/// `link`: the nearest-neighbour chain over `n` initial clusters of `sizes` members whose
/// average pairwise distances are `distances`. Consumes both.
fn link(
    distances: &mut Distances,
    sizes: &mut [usize],
    n: usize,
    distance_cut: f64,
    is_active: &dyn Fn() -> bool,
) -> Result<Vec<usize>, Cancelled> {
    let mut parent: Vec<usize> = (0..n).collect();
    fn root(parent: &mut [usize], index: usize) -> usize {
        let mut r = index;
        while parent[r] != r {
            parent[r] = parent[parent[r]];
            r = parent[r];
        }
        r
    }
    let mut chain = vec![0usize; n];
    let mut length = 0usize;
    for _ in 0..n.saturating_sub(1) {
        check_active(is_active)?;
        if length == 0 {
            // `indexOfFirst { it > 0 }` (-1 when none, which the chain never reaches).
            chain[length] = sizes.iter().position(|&s| s > 0).unwrap_or(usize::MAX);
            length += 1;
        }
        let (a, b, separation) = loop {
            let a = chain[length - 1];
            let mut b: Option<usize> = (length > 1).then(|| chain[length - 2]);
            let mut separation = match b {
                Some(b) => distances.get(a, b),
                None => f64::INFINITY,
            };
            let a_off = distances.offsets[a];
            for j in 0..a {
                if sizes[j] == 0 {
                    continue;
                }
                let d = distances.values[a_off + j];
                if d < separation {
                    separation = d;
                    b = Some(j);
                }
            }
            for j in a + 1..n {
                if sizes[j] == 0 {
                    continue;
                }
                let d = distances.values[distances.offsets[j] + a];
                if d < separation {
                    separation = d;
                    b = Some(j);
                }
            }
            let b = b.expect("a chain always has a nearest neighbour");
            if length > 1 && b == chain[length - 2] {
                break (a, b, separation);
            }
            assert!(length < n, "Nearest-neighbor chain cycle");
            chain[length] = b;
            length += 1;
        };
        length -= 2;
        let keep = a.min(b);
        let drop = a.max(b);
        let keep_size = sizes[keep];
        let drop_size = sizes[drop];
        if separation <= distance_cut {
            let left = root(&mut parent, keep);
            let right = root(&mut parent, drop);
            parent[left.max(right)] = left.min(right);
        }
        let total_size = keep_size + drop_size;
        let (ks, ds, ts) = (keep_size as f64, drop_size as f64, total_size as f64);
        let keep_off = distances.offsets[keep];
        let drop_off = distances.offsets[drop];
        let values = &mut distances.values;
        for j in 0..keep {
            if sizes[j] == 0 {
                continue;
            }
            values[keep_off + j] = (ks * values[keep_off + j] + ds * values[drop_off + j]) / ts;
        }
        for j in keep + 1..drop {
            if sizes[j] == 0 {
                continue;
            }
            let j_off = distances.offsets[j];
            values[j_off + keep] = (ks * values[j_off + keep] + ds * values[drop_off + j]) / ts;
        }
        for j in drop + 1..n {
            if sizes[j] == 0 {
                continue;
            }
            let j_off = distances.offsets[j];
            values[j_off + keep] = (ks * values[j_off + keep] + ds * values[j_off + drop]) / ts;
        }
        sizes[keep] = total_size;
        sizes[drop] = 0;
    }
    // LinkedHashMap<root, label>: labels by first appearance.
    let mut compact = vec![usize::MAX; n];
    let mut next = 0;
    let mut labels = Vec::with_capacity(n);
    for i in 0..n {
        let r = root(&mut parent, i);
        if compact[r] == usize::MAX {
            compact[r] = next;
            next += 1;
        }
        labels.push(compact[r]);
    }
    Ok(labels)
}

fn direction_norm(rows: &[f32], row: usize, dim: usize) -> f64 {
    let mut sum = 0.0f64;
    for d in 0..dim {
        let value = f64::from(rows[row * dim + d]);
        sum += value * value;
    }
    sum.sqrt()
}

/// `Distances`: the strict lower triangle, row `a` at `offsets[a]`.
struct Distances {
    offsets: Vec<usize>,
    values: Vec<f64>,
}

impl Distances {
    fn new(n: usize) -> Distances {
        Distances {
            offsets: (0..n).map(|i| i * i.saturating_sub(1) / 2).collect(),
            values: vec![0.0; n * n.saturating_sub(1) / 2],
        }
    }

    fn index(&self, a: usize, b: usize) -> usize {
        if a > b {
            self.offsets[a] + b
        } else {
            self.offsets[b] + a
        }
    }

    fn get(&self, a: usize, b: usize) -> f64 {
        self.values[self.index(a, b)]
    }

    fn set(&mut self, a: usize, b: usize, value: f64) {
        let at = self.index(a, b);
        self.values[at] = value;
    }
}

#[cfg(test)]
#[path = "average_linkage_tests.rs"]
mod tests;
