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
//!
//! The Kotlin's sums run several pairs side by side here (`lj_smart_kernels`), each sum in its own
//! order, and tracks and tiles of the distance matrix are shared out to the [`Work`]'s threads.

use std::f64::consts::PI;
use std::sync::Mutex;

use lj_map::kt::library_vector_fusion::LibraryVectorSpace;
use lj_smart_kernels::{
    add_assign, anchor_dots_4, interleave_4, none_above, row_dots_8, wide_dots, Order, LANES,
};

use super::track_clustering::{self, Cancelled, TrackCluster};
use super::work::{own, Work};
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
/// Rows of one short task: a norm, a centring.
const ROW_LOT: usize = 64;

/// `AverageLinkageClustering.cluster(space, minSize, isActive, exactLimit)`.
///
/// # Panics
/// When `min_size` is 0, `exact_limit` is outside `1..=MAX_TRACKS`, the space is larger than
/// [`MAX_LIBRARY_TRACKS`] or holds a non-finite value.
pub fn cluster<'a>(
    space: &mut LibraryVectorSpace,
    min_size: usize,
    work: impl Into<Work<'a>>,
    exact_limit: usize,
) -> Result<Vec<TrackCluster>, Cancelled> {
    let work = work.into();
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
    work.check()?;
    let mut rows = space.take_rows_for_regions(METADATA_WEIGHT);
    assert!(
        rows.iter().all(|v| v.is_finite()),
        "Library vector space contains a non-finite row"
    );
    let (size, dim) = (space.size(), space.dim());
    track_clustering::center(&mut rows, size, dim, work)?;
    let mut norms = vec![0.0f64; size];
    work.fill(&mut norms, 1, ROW_LOT, 1, |first, norms| {
        for (i, norm) in norms.iter_mut().enumerate() {
            *norm = direction_norm(&rows, first + i, dim);
        }
    })?;
    let usable: Vec<usize> = (0..size)
        .filter(|&row| norms[row] > MIN_DIRECTION_NORM)
        .collect();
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
            work,
        );
    }
    let (matrix, ids): (Vec<f32>, Vec<String>) = if usable.len() == size {
        (rows, space.track_ids().to_vec())
    } else {
        let mut out = vec![0.0f32; usable.len() * dim];
        for (into, &from) in usable.iter().enumerate() {
            work.check()?;
            out[into * dim..(into + 1) * dim].copy_from_slice(&rows[from * dim..(from + 1) * dim]);
        }
        let ids = usable
            .iter()
            .map(|&r| space.track_ids()[r].clone())
            .collect();
        (out, ids)
    };
    let labels = assign(&matrix, ids.len(), dim, DISTANCE_CUT, work)?;
    work.check()?;
    track_clustering::collect_regions(&matrix, ids.len(), dim, &labels, &ids, min_size, work)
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
    work: Work<'_>,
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
    permute_rows(rows, dim, &order, work)?;
    let ids: Vec<String> = (0..n).map(|i| track_ids[order[i]].clone()).collect();
    let m = sample_size;

    let mut micro: Vec<Option<usize>> = (0..n).map(|i| (i < m).then_some(i)).collect();
    nearest_seeds(rows, dim, m, &mut micro[m..], work)?;

    let mut sums = vec![0.0f32; m * dim];
    let mut sizes = vec![0usize; m];
    for (row, group) in micro.iter().enumerate() {
        let Some(group) = *group else {
            continue;
        };
        sizes[group] += 1;
        add_assign(
            &mut sums[group * dim..(group + 1) * dim],
            &rows[row * dim..(row + 1) * dim],
        );
    }
    let mut distances = Distances::between(
        &sums,
        m,
        dim,
        Order::Ascending,
        |i, j, dot| 1.0 - dot / (sizes[i] as f64 * sizes[j] as f64),
        work,
    )?;
    drop(sums);
    let micro_labels = link(&mut distances, &mut sizes, m, DISTANCE_CUT, work)?;
    drop(distances);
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
    work.check()?;
    track_clustering::collect_regions(rows, n, dim, &labels, &ids, min_size, work)
}

/// The micro-cluster of every row after the first `m`: its nearest seed among the first `m` rows,
/// by the exact dot over the [`PROJECTION_CANDIDATES`] seeds nearest in the projection, unless
/// even that one is beyond the cut.
fn nearest_seeds(
    rows: &[f32],
    dim: usize,
    m: usize,
    micro: &mut [Option<usize>],
    work: Work<'_>,
) -> Result<(), Cancelled> {
    let row = |i: usize| &rows[i * dim..(i + 1) * dim];
    let matrix = projection(dim);
    // Rows are projected and compared four at a time; a short lot repeats its last row.
    let project = |four: [usize; 4]| {
        let mut out = [[0.0f32; PROJECTION_DIM]; 4];
        let four = four.map(row);
        for (g, group) in matrix.chunks_exact(dim * LANES).enumerate() {
            for (out, dots) in out.iter_mut().zip(anchor_dots_4(four, group, dim)) {
                out[g * LANES..(g + 1) * LANES].copy_from_slice(&dots);
            }
        }
        out
    };
    // The projected seeds in groups of `LANES`, side by side.
    let width = LANES * PROJECTION_DIM;
    let mut seeds = vec![0.0f32; m.div_ceil(LANES) * width];
    work.fill(&mut seeds, width, 2, LANES, |first, groups| {
        for (g, group) in groups.chunks_exact_mut(width).enumerate() {
            let start = (first + g) * LANES;
            for half in [0, 4] {
                let of = |i: usize| start + half + i;
                let projected = project(std::array::from_fn(|i| of(i).min(m - 1)));
                for (i, projected) in projected.iter().enumerate().filter(|(i, _)| of(*i) < m) {
                    for (p, &v) in projected.iter().enumerate() {
                        group[p * LANES + half + i] = v;
                    }
                }
            }
        }
    })?;
    work.fill(micro, 1, 16, 2, |first, micro| {
        for (q, micro) in micro.chunks_mut(4).enumerate() {
            let start = m + first + q * 4;
            let four = std::array::from_fn(|i| start + i.min(micro.len() - 1));
            let projected = project(four);
            let mut nearest = [Nearest::default(); 4];
            for (g, group) in seeds.chunks_exact(width).enumerate() {
                let scores = anchor_dots_4(
                    std::array::from_fn(|i| &projected[i][..]),
                    group,
                    PROJECTION_DIM,
                );
                let held = LANES.min(m - g * LANES);
                for (nearest, scores) in nearest[..micro.len()].iter_mut().zip(&scores) {
                    if nearest.kept == PROJECTION_CANDIDATES
                        && none_above(scores, nearest.scores[PROJECTION_CANDIDATES - 1])
                    {
                        continue;
                    }
                    for (i, &score) in scores[..held].iter().enumerate() {
                        nearest.offer(g * LANES + i, score);
                    }
                }
            }
            for ((micro, nearest), at) in micro.iter_mut().zip(&nearest).zip(four) {
                *micro = nearest.exact(row(at), row);
            }
        }
    })
}

/// A row's best projected scores, best first, equal ones in the order they came.
#[derive(Clone, Copy)]
struct Nearest {
    seeds: [usize; PROJECTION_CANDIDATES],
    scores: [f32; PROJECTION_CANDIDATES],
    kept: usize,
}

impl Default for Nearest {
    fn default() -> Nearest {
        Nearest {
            seeds: [0; PROJECTION_CANDIDATES],
            scores: [0.0; PROJECTION_CANDIDATES],
            kept: 0,
        }
    }
}

impl Nearest {
    #[inline]
    fn offer(&mut self, seed: usize, score: f32) {
        if self.kept == PROJECTION_CANDIDATES && score <= self.scores[PROJECTION_CANDIDATES - 1] {
            return;
        }
        if self.kept < PROJECTION_CANDIDATES {
            self.kept += 1;
        }
        let mut slot = self.kept - 1;
        while slot > 0 && self.scores[slot - 1] < score {
            self.scores[slot] = self.scores[slot - 1];
            self.seeds[slot] = self.seeds[slot - 1];
            slot -= 1;
        }
        self.scores[slot] = score;
        self.seeds[slot] = seed;
    }

    /// The kept seed with the largest exact dot (the lower one of equals) within the cut.
    fn exact<'r>(&self, row: &[f32], row_of: impl Fn(usize) -> &'r [f32]) -> Option<usize> {
        let mut best: Option<usize> = None;
        let mut best_dot = f64::NEG_INFINITY;
        for seeds in self.seeds[..self.kept].chunks(LANES) {
            let others = std::array::from_fn(|i| row_of(seeds[i.min(seeds.len() - 1)]));
            for (&seed, dot) in seeds.iter().zip(row_dots_8(row, others)) {
                let dot = f64::from(dot);
                if dot > best_dot || (dot == best_dot && best.is_some_and(|b| seed < b)) {
                    best_dot = dot;
                    best = Some(seed);
                }
            }
        }
        best.filter(|_| 1.0 - best_dot <= DISTANCE_CUT)
    }
}

/// The matrix of `project`, a fixed Gaussian projection of a row to [`PROJECTION_DIM`] values, its
/// columns in groups of [`LANES`] side by side.
fn projection(dim: usize) -> Vec<f32> {
    let mut state = PROJECTION_SEED;
    let mut uniform = || {
        state ^= state << 13;
        state ^= ((state as u64) >> 7) as i64;
        state ^= state << 17;
        (((state as u64) >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    };
    let mut matrix = vec![0.0f32; dim * PROJECTION_DIM];
    // Drawn column by column.
    let place = |index: usize| {
        let (column, d) = (index / dim, index % dim);
        (column / LANES * dim + d) * LANES + column % LANES
    };
    let mut index = 0;
    while index < matrix.len() {
        let radius = (-2.0 * fdlibm::log(uniform())).sqrt();
        let angle = 2.0 * PI * uniform();
        matrix[place(index)] = (radius * angle.cos()) as f32;
        index += 1;
        if index < matrix.len() {
            matrix[place(index)] = (radius * angle.sin()) as f32;
            index += 1;
        }
    }
    matrix
}

/// `permuteRows`: moves row `order[i]` to row `i`, with one row of scratch.
fn permute_rows(
    rows: &mut [f32],
    dim: usize,
    order: &[usize],
    work: Work<'_>,
) -> Result<(), Cancelled> {
    let mut placed = vec![false; order.len()];
    let mut held = vec![0.0f32; dim];
    for start in 0..order.len() {
        if placed[start] || order[start] == start {
            continue;
        }
        work.check()?;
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
pub fn assign<'a>(
    rows: &[f32],
    n: usize,
    dim: usize,
    distance_cut: f64,
    work: impl Into<Work<'a>>,
) -> Result<Vec<usize>, Cancelled> {
    let work = work.into();
    assert!(n <= MAX_TRACKS && dim > 0 && rows.len() >= n * dim);
    assert!(distance_cut.is_finite() && (0.0..=2.0).contains(&distance_cut));
    assert!(rows[..n * dim].iter().all(|v| v.is_finite()));
    if n == 0 {
        return Ok(Vec::new());
    }
    let mut inv_norms = vec![0.0f64; n];
    work.fill(&mut inv_norms, 1, ROW_LOT, 0, |first, norms| {
        for (i, inv) in norms.iter_mut().enumerate() {
            let norm = direction_norm(rows, first + i, dim);
            assert!(norm > MIN_DIRECTION_NORM, "A zero row has no direction");
            *inv = 1.0 / norm;
        }
    })?;
    // The Kotlin's four sums, one for each `d % 4`, and a tail.
    let mut distances = Distances::between(
        rows,
        n,
        dim,
        Order::ByFours,
        |i, j, dot| 1.0 - dot * (inv_norms[i] * inv_norms[j]),
        work,
    )?;
    let mut sizes = vec![1usize; n];
    link(&mut distances, &mut sizes, n, distance_cut, work)
}

/// `link`: the nearest-neighbour chain over `n` initial clusters of `sizes` members whose
/// average pairwise distances are `distances`. Consumes both.
///
/// Merged-away clusters are squeezed out of the matrix once they are a quarter of it: the scans
/// then read less memory. The others keep their order, which decides every tie.
fn link(
    distances: &mut Distances,
    sizes: &mut [usize],
    n: usize,
    distance_cut: f64,
    work: Work<'_>,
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
    // The initial cluster each row of the matrix began as.
    let mut origin: Vec<usize> = (0..n).collect();
    let initial = n;
    let (mut n, mut alive) = (n, n);
    for _ in 0..initial.saturating_sub(1) {
        work.check()?;
        // Rounded averages can, by a hair, lead a chain back to a cluster it already holds, and so
        // leave a merged-away one in it. That one is still read: the matrix then stays as it is.
        if alive < n && alive <= n - n / 4 && chain[..length].iter().all(|&c| sizes[c] > 0) {
            distances.squeeze(sizes, &mut origin, &mut chain[..length], n);
            n = alive;
        }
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
            assert!(length < initial, "Nearest-neighbor chain cycle");
            chain[length] = b;
            length += 1;
        };
        length -= 2;
        let keep = a.min(b);
        let drop = a.max(b);
        let keep_size = sizes[keep];
        let drop_size = sizes[drop];
        if separation <= distance_cut {
            let left = root(&mut parent, origin[keep]);
            let right = root(&mut parent, origin[drop]);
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
        alive -= usize::from(keep_size > 0 && drop_size > 0);
        sizes[keep] = total_size;
        sizes[drop] = 0;
    }
    // LinkedHashMap<root, label>: labels by first appearance.
    let mut compact = vec![usize::MAX; initial];
    let mut next = 0;
    let mut labels = Vec::with_capacity(initial);
    for i in 0..initial {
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

/// Rows and columns of one task's tile of distances (about a millisecond at 1,344 dimensions).
const TILE_ROWS: usize = 32;
const TILE_COLUMNS: usize = 512;

impl Distances {
    /// The distances between the first `n` rows: `distance(i, j, dot)` of each pair's `f64` dot
    /// (`i > j`), within `0..=2`. The products are added in `order`: one sum, or four and a tail.
    fn between(
        rows: &[f32],
        n: usize,
        dim: usize,
        order: Order,
        distance: impl Fn(usize, usize, f64) -> f64 + Sync,
        work: Work<'_>,
    ) -> Result<Distances, Cancelled> {
        let mut out = Distances {
            offsets: (0..n).map(|i| i * i.saturating_sub(1) / 2).collect(),
            values: vec![0.0; n * n.saturating_sub(1) / 2],
        };
        // Each tile owns its piece of each of its rows.
        let mut tiles: Vec<Tile> = Vec::new();
        let mut rest = &mut out.values[..];
        for first in (0..n).step_by(TILE_ROWS) {
            let base = tiles.len();
            let last = n.min(first + TILE_ROWS);
            tiles.extend((0..last).step_by(TILE_COLUMNS).map(|column| Tile {
                rows: first..last,
                column,
                pieces: Vec::with_capacity(last - first),
            }));
            for i in first..last {
                let (mut row, tail) = rest.split_at_mut(i);
                rest = tail;
                for tile in &mut tiles[base..] {
                    let (piece, right) = row.split_at_mut(row.len().min(TILE_COLUMNS));
                    tile.pieces.push(piece);
                    row = right;
                }
            }
        }
        let tiles: Vec<Mutex<Tile>> = tiles.into_iter().map(Mutex::new).collect();
        work.rows(tiles.len(), 1, 1, |t| {
            own(&tiles[t.start]).fill(rows, dim, order, &distance);
        })?;
        drop(tiles);
        Ok(out)
    }

    /// Drops the rows and columns of the empty clusters among the first `n`, the others moving up
    /// in their order, and renumbers `sizes`, `origin` and `chain` alike.
    fn squeeze(
        &mut self,
        sizes: &mut [usize],
        origin: &mut [usize],
        chain: &mut [usize],
        n: usize,
    ) {
        let kept: Vec<usize> = (0..n).filter(|&i| sizes[i] > 0).collect();
        let mut place = vec![0usize; n];
        // Every value moves towards the front, or stays, in the order they lie.
        for (to, &from) in kept.iter().enumerate() {
            place[from] = to;
            let (to_off, from_off) = (self.offsets[to], self.offsets[from]);
            for (j, &from_j) in kept[..to].iter().enumerate() {
                self.values[to_off + j] = self.values[from_off + from_j];
            }
            sizes[to] = sizes[from];
            origin[to] = origin[from];
        }
        sizes[kept.len()..n].fill(0);
        for c in chain {
            *c = place[*c];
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
}

/// A block of the distance matrix: some rows `i`, and of each the columns `j < i` from `column` on.
struct Tile<'a> {
    rows: std::ops::Range<usize>,
    column: usize,
    pieces: Vec<&'a mut [f64]>,
}

impl Tile<'_> {
    fn fill(
        &mut self,
        rows: &[f32],
        dim: usize,
        order: Order,
        distance: &impl Fn(usize, usize, f64) -> f64,
    ) {
        let row = |i: usize| &rows[i * dim..(i + 1) * dim];
        let last = self.rows.end - 1;
        // The tile's rows in groups of `LANES`, side by side; the last one fills up a short group.
        let width = dim * LANES;
        let mut groups = vec![0.0f32; self.rows.len().div_ceil(LANES) * width];
        for (g, group) in groups.chunks_exact_mut(width).enumerate() {
            for half in [0, 4] {
                let start = self.rows.start + g * LANES + half;
                let four = std::array::from_fn(|i| row((start + i).min(last)));
                interleave_4(four, order, group, LANES, half);
            }
        }
        // Where each of the sums ends.
        let fours = match order {
            Order::Ascending => 0,
            Order::ByFours => dim / 4,
        };
        let mut four = vec![0.0f32; dim * 4];
        let end = last.min(self.column + TILE_COLUMNS);
        for column in (self.column..end).step_by(4) {
            let columns: [usize; 4] = std::array::from_fn(|i| (column + i).min(end - 1));
            interleave_4(columns.map(row), order, &mut four, 4, 0);
            for (g, group) in groups.chunks_exact(width).enumerate() {
                let start = g * LANES;
                if self.rows.start + start + LANES <= column {
                    continue;
                }
                let mut dots = [[0.0f64; LANES]; 4];
                if fours > 0 {
                    let part = |s: usize| {
                        let mut sums = [[0.0f64; LANES]; 4];
                        let places = s * fours..(s + 1) * fours;
                        wide_dots(
                            &mut sums,
                            &four[places.start * 4..places.end * 4],
                            &group[places.start * LANES..places.end * LANES],
                        );
                        sums
                    };
                    let s = [part(0), part(1), part(2), part(3)];
                    for (c, dots) in dots.iter_mut().enumerate() {
                        for (r, dot) in dots.iter_mut().enumerate() {
                            *dot = (s[0][c][r] + s[1][c][r]) + (s[2][c][r] + s[3][c][r]);
                        }
                    }
                }
                let tail = fours * 4;
                wide_dots(&mut dots, &four[tail * 4..], &group[tail * LANES..]);
                for (r, piece) in self.pieces.iter_mut().skip(start).take(LANES).enumerate() {
                    let i = self.rows.start + start + r;
                    for (c, dots) in dots.iter().enumerate() {
                        let j = column + c;
                        if let Some(value) = piece.get_mut(j - self.column) {
                            *value = distance(i, j, dots[r]).clamp(0.0, 2.0);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "average_linkage_tests.rs"]
mod tests;
