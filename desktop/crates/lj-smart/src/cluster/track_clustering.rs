// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Loops index several parallel arrays in the Kotlin's order.
#![allow(clippy::needless_range_loop)]

//! `TrackClustering.kt` (`core/smart/.../smart/cluster`): spherical k-means over track
//! embeddings, with the corpus mean removed first (raw embedding cosines are dominated by one
//! shared direction) and a fixed k-means++ seed (a page that regroups the library on every visit
//! reads as broken). Pure functions over a flat row-major matrix.
//!
//! Floats as in the Kotlin: `f32` rows and dots (four sums), `f64` squared norms, Kotlin's XorWow
//! `Random(SEED)` for seeding. Several dots run side by side (`lj_smart_kernels`) and rows are
//! shared out to the [`Work`]'s threads; sums over rows are added up in row order. Cancellation (`CancellationException` in the Kotlin) is
//! [`Cancelled`].

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

use lj_map::kt::library_vector_fusion::LibraryVectorSpace;
use lj_playback::random::KotlinRandom;
use lj_smart_kernels::{add_assign, four_sum_dots_8, LANES};

use super::work::Work;

/// Region discovery was cancelled by its `is_active` callback (Kotlin's
/// `CancellationException("Region discovery cancelled")`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Region discovery cancelled")
    }
}

impl std::error::Error for Cancelled {}

/// `TrackClusterMembership`: how confidently one track belongs to its cluster. `assignment_margin`
/// is own-centroid cosine minus the closest other non-empty centroid's (2 with no rival).
#[derive(Clone, Debug, PartialEq)]
pub struct TrackClusterMembership {
    /// `trackId`.
    pub track_id: String,
    /// `centroidSimilarity`.
    pub centroid_similarity: f32,
    /// `assignmentMargin`.
    pub assignment_margin: f32,
}

/// `TrackCluster`: one discovered region, members ordered centre-outward (index 0 is the medoid).
#[derive(Clone, Debug, PartialEq)]
pub struct TrackCluster {
    /// `members`.
    pub members: Vec<String>,
    /// `memberships`: empty, or one per member in the same order.
    pub memberships: Vec<TrackClusterMembership>,
}

impl TrackCluster {
    /// The Kotlin constructor with its checks.
    ///
    /// # Panics
    /// When `members` is empty or `memberships` is neither empty nor aligned with `members`.
    pub fn new(members: Vec<String>, memberships: Vec<TrackClusterMembership>) -> TrackCluster {
        assert!(
            !members.is_empty(),
            "A cluster with no members is not a cluster"
        );
        assert!(
            memberships.is_empty()
                || (memberships.len() == members.len()
                    && memberships
                        .iter()
                        .zip(&members)
                        .all(|(m, id)| &m.track_id == id)),
            "Cluster memberships must be empty or align exactly with members"
        );
        TrackCluster {
            members,
            memberships,
        }
    }

    /// `medoid`: the most central member.
    pub fn medoid(&self) -> &str {
        &self.members[0]
    }

    /// `size`.
    pub fn size(&self) -> usize {
        self.members.len()
    }
}

/// `DEFAULT_K`.
pub const DEFAULT_K: usize = 8;
/// `DEFAULT_ITERATIONS`.
pub const DEFAULT_ITERATIONS: usize = 20;
/// `MIN_CLUSTER_SIZE`.
pub const MIN_CLUSTER_SIZE: usize = 4;
/// `SEED`: the fixed k-means++ seed (data, not a tunable: changing it regroups every library).
pub const SEED: i32 = 0x1A7E27;
/// `DEGENERATE_NORM_EPS`.
pub const DEGENERATE_NORM_EPS: f32 = 1e-3;

/// `TrackClustering.cluster(ids, vectors, dim, k, minSize, iterations)`: groups `ids` by their
/// embeddings; ids without a usable vector are excluded; repeats count once.
///
/// # Panics
/// When `dim`, `min_size` or `iterations` is 0.
pub fn cluster(
    ids: &[String],
    vectors: &HashMap<String, Vec<f32>>,
    dim: usize,
    k: usize,
    min_size: usize,
    iterations: usize,
) -> Vec<TrackCluster> {
    assert!(dim > 0, "Embedding dimension must be positive, got {dim}");
    assert!(
        min_size > 0,
        "Minimum cluster size must be positive, got {min_size}"
    );
    assert!(
        iterations > 0,
        "Iteration count must be positive, got {iterations}"
    );
    if k == 0 || ids.is_empty() {
        return Vec::new();
    }
    let mut usable: Vec<String> = Vec::with_capacity(ids.len());
    let mut seen: HashSet<&str> = HashSet::with_capacity(ids.len());
    for id in ids {
        let Some(vector) = vectors.get(id) else {
            continue;
        };
        if !is_usable_vector(vector, dim) {
            continue;
        }
        if seen.insert(id.as_str()) {
            usable.push(id.clone());
        }
    }
    let n = usable.len();
    if n < min_size {
        return Vec::new();
    }
    let mut rows = vec![0.0f32; n * dim];
    for i in 0..n {
        let vector = &vectors[&usable[i]];
        let scale = 1.0f32 / norm(vector).max(1e-12);
        for d in 0..dim {
            rows[i * dim + d] = vector[d] * scale;
        }
    }
    let always = || true;
    let work = Work::from(&always);
    center(&mut rows, n, dim, work).expect("never cancelled");
    let assignment = assign(&rows, n, dim, k.min(n), iterations, work).expect("never cancelled");
    collect_with_evidence(&rows, n, dim, &assignment, &usable, min_size, true, work)
        .expect("never cancelled")
}

/// `TrackClustering.cluster(space, k, minSize, iterations, isActive)`: clusters the space's
/// one-shot matrix in place.
///
/// # Panics
/// When `min_size` or `iterations` is 0, or the matrix holds a non-finite value.
pub fn cluster_space<'a>(
    space: &mut LibraryVectorSpace,
    k: usize,
    min_size: usize,
    iterations: usize,
    work: impl Into<Work<'a>>,
) -> Result<Vec<TrackCluster>, Cancelled> {
    let work = work.into();
    assert!(
        min_size > 0,
        "Minimum cluster size must be positive, got {min_size}"
    );
    assert!(
        iterations > 0,
        "Iteration count must be positive, got {iterations}"
    );
    if k == 0 || space.size() < min_size {
        return Ok(Vec::new());
    }
    work.check()?;
    let mut rows = space.take_rows();
    assert!(
        rows.iter().all(|v| v.is_finite()),
        "Library vector space contains a non-finite row"
    );
    let n = space.size();
    let dim = space.dim();
    center(&mut rows, n, dim, work)?;
    let assignment = assign(&rows, n, dim, k.min(n), iterations, work)?;
    collect_with_evidence(
        &rows,
        n,
        dim,
        &assignment,
        space.track_ids(),
        min_size,
        true,
        work,
    )
}

/// `center`: subtracts the corpus mean and renormalises, in place.
pub fn center<'a>(
    rows: &mut [f32],
    n: usize,
    dim: usize,
    work: impl Into<Work<'a>>,
) -> Result<(), Cancelled> {
    let work = work.into();
    if n == 0 {
        return Ok(());
    }
    let mut mean = vec![0.0f32; dim];
    for row in rows[..n * dim].chunks_exact(dim) {
        work.check()?;
        add_assign(&mut mean, row);
    }
    let count = n as f32;
    for m in &mut mean {
        *m /= count;
    }
    work.fill(&mut rows[..n * dim], dim, ROW_LOT, 1, |_, rows| {
        for row in rows.chunks_exact_mut(dim) {
            for (v, m) in row.iter_mut().zip(&mean) {
                *v -= m;
            }
            normalize(row);
        }
    })
}

/// Rows of one short task: a centring, a few dots.
const ROW_LOT: usize = 64;

/// Divides `row` by its length (summed in `f64`) unless that is under 1e-12.
fn normalize(row: &mut [f32]) {
    let mut sum_sq = 0.0f64;
    for &v in row.iter() {
        sum_sq += f64::from(v) * f64::from(v);
    }
    let length = sum_sq.sqrt() as f32;
    if length < 1e-12 {
        return;
    }
    for v in row {
        *v /= length;
    }
}

/// `assign`: Lloyd's algorithm on the unit sphere; the centroid index of each row.
fn assign(
    rows: &[f32],
    n: usize,
    dim: usize,
    k: usize,
    iterations: usize,
    work: Work<'_>,
) -> Result<Vec<usize>, Cancelled> {
    let mut centroids = seed_centroids(rows, n, dim, k, work)?;
    let mut assignment = vec![usize::MAX; n];
    let mut sums = vec![0.0f32; k * dim];
    let mut counts = vec![0usize; k];
    for _ in 0..iterations {
        let moved = AtomicBool::new(false);
        work.fill(&mut assignment, 1, 16, 1, |first, assignment| {
            for (i, assigned) in assignment.iter_mut().enumerate() {
                let row = row_of(rows, first + i, dim);
                let mut best = 0;
                let mut best_dot = f32::NEG_INFINITY;
                each_dot(row, &centroids, dim, |c, dot| {
                    if dot > best_dot {
                        best_dot = dot;
                        best = c;
                    }
                });
                if *assigned != best {
                    *assigned = best;
                    moved.store(true, Ordering::Relaxed);
                }
            }
        })?;
        if !moved.into_inner() {
            return Ok(assignment);
        }
        sums.fill(0.0);
        counts.fill(0);
        for i in 0..n {
            work.check()?;
            let c = assignment[i];
            counts[c] += 1;
            add_assign(&mut sums[c * dim..(c + 1) * dim], row_of(rows, i, dim));
        }
        let mut has_empty = false;
        for c in 0..k {
            if counts[c] == 0 {
                has_empty = true;
                continue;
            }
            let base = c * dim;
            let count = counts[c] as f32;
            let centroid = &mut centroids[base..base + dim];
            for (v, sum) in centroid.iter_mut().zip(&sums[base..]) {
                *v = sum / count;
            }
            normalize(centroid);
        }
        if has_empty {
            revive_empty_centroids(rows, n, dim, k, &assignment, &mut counts, &mut centroids);
        }
    }
    Ok(assignment)
}

/// `reviveEmptyCentroids`: re-seeds each emptied centroid to the furthest outlier of the largest
/// populated cluster.
pub fn revive_empty_centroids(
    rows: &[f32],
    n: usize,
    dim: usize,
    k: usize,
    assignment: &[usize],
    counts: &mut [usize],
    centroids: &mut [f32],
) {
    let mut picked = vec![false; n];
    for c in 0..k {
        if counts[c] != 0 {
            continue;
        }
        let mut donor: Option<usize> = None;
        let mut donor_count = 1;
        for d in 0..k {
            if counts[d] > donor_count {
                donor_count = counts[d];
                donor = Some(d);
            }
        }
        let Some(donor) = donor else {
            return;
        };
        let mut outlier: Option<usize> = None;
        let mut min_dot = f32::INFINITY;
        for i in 0..n {
            if picked[i] || assignment[i] != donor {
                continue;
            }
            let sim = dot(rows, i, centroids, donor, dim);
            if sim < min_dot {
                min_dot = sim;
                outlier = Some(i);
            }
        }
        match outlier {
            Some(outlier) if min_dot < 0.9999 => {
                picked[outlier] = true;
                counts[donor] -= 1;
                centroids[c * dim..(c + 1) * dim]
                    .copy_from_slice(&rows[outlier * dim..(outlier + 1) * dim]);
            }
            _ => counts[donor] = 1,
        }
    }
}

/// `seedCentroids`: k-means++.
fn seed_centroids(
    rows: &[f32],
    n: usize,
    dim: usize,
    k: usize,
    work: Work<'_>,
) -> Result<Vec<f32>, Cancelled> {
    work.check()?;
    let mut random = KotlinRandom::new(SEED);
    let mut centroids = vec![0.0f32; k * dim];
    let first = random.next_int_until(n as i32) as usize;
    centroids[..dim].copy_from_slice(&rows[first * dim..(first + 1) * dim]);
    let mut nearest = vec![0.0f32; n];
    work.fill(&mut nearest, 1, ROW_LOT, 1, |first, nearest| {
        let rows = &rows[first * dim..(first + nearest.len()) * dim];
        each_dot(&centroids[..dim], rows, dim, |i, dot| {
            nearest[i] = squared_distance(dot);
        });
    })?;
    for c in 1..k {
        let mut total = 0.0f64;
        for &d in &nearest {
            total += f64::from(d);
        }
        let pick = if total <= 0.0 {
            (first + c) % n
        } else {
            let mut target = random.next_double() * total;
            let mut chosen = n - 1;
            for i in 0..n {
                work.check()?;
                target -= f64::from(nearest[i]);
                if target <= 0.0 {
                    chosen = i;
                    break;
                }
            }
            chosen
        };
        centroids[c * dim..(c + 1) * dim].copy_from_slice(&rows[pick * dim..(pick + 1) * dim]);
        let centroid = row_of(&centroids, c, dim);
        work.fill(&mut nearest, 1, ROW_LOT, 1, |first, nearest| {
            let rows = &rows[first * dim..(first + nearest.len()) * dim];
            each_dot(centroid, rows, dim, |i, dot| {
                let distance = squared_distance(dot);
                if distance < nearest[i] {
                    nearest[i] = distance;
                }
            });
        })?;
    }
    Ok(centroids)
}

/// `collectRegions`: medoid ordering for hierarchy memberships, without boundary evidence.
#[allow(clippy::too_many_arguments)]
pub fn collect_regions(
    rows: &[f32],
    n: usize,
    dim: usize,
    assignment: &[usize],
    ids: &[String],
    min_size: usize,
    work: Work<'_>,
) -> Result<Vec<TrackCluster>, Cancelled> {
    collect_with_evidence(rows, n, dim, assignment, ids, min_size, false, work)
}

/// `collectWithEvidence`.
#[allow(clippy::too_many_arguments)]
fn collect_with_evidence(
    rows: &[f32],
    n: usize,
    dim: usize,
    assignment: &[usize],
    ids: &[String],
    min_size: usize,
    include_evidence: bool,
    work: Work<'_>,
) -> Result<Vec<TrackCluster>, Cancelled> {
    work.check()?;
    // LinkedHashMap<label, rows>: labels in first-seen order.
    let label_count = assignment[..n].iter().max().map_or(0, |&m| m + 1);
    let mut bucket_of = vec![usize::MAX; label_count];
    let mut buckets: Vec<Vec<usize>> = Vec::new();
    for i in 0..n {
        let label = assignment[i];
        if bucket_of[label] == usize::MAX {
            bucket_of[label] = buckets.len();
            buckets.push(Vec::new());
        }
        buckets[bucket_of[label]].push(i);
    }
    let mut slot: Vec<Option<usize>> = (0..label_count)
        .map(|label| include_evidence.then_some(label))
        .collect();
    let mut centroid_count = if include_evidence { label_count } else { 0 };
    if !include_evidence {
        for members in &buckets {
            if members.len() >= min_size {
                slot[assignment[members[0]]] = Some(centroid_count);
                centroid_count += 1;
            }
        }
    }
    let mut centroids = vec![0.0f32; centroid_count * dim];
    let mut counts = vec![0usize; centroid_count];
    for row in 0..n {
        work.check()?;
        let Some(cluster) = slot[assignment[row]] else {
            continue;
        };
        counts[cluster] += 1;
        add_assign(
            &mut centroids[cluster * dim..(cluster + 1) * dim],
            row_of(rows, row, dim),
        );
    }
    for cluster in 0..centroid_count {
        if counts[cluster] == 0 {
            continue;
        }
        let count = counts[cluster] as f32;
        let centroid = &mut centroids[cluster * dim..(cluster + 1) * dim];
        for v in centroid.iter_mut() {
            *v /= count;
        }
        normalize(centroid);
    }

    // Each kept row's (centroid similarity, assignment margin).
    let mut evidence = vec![(0.0f32, 0.0f32); n];
    let kept: Vec<bool> = buckets.iter().map(|b| b.len() >= min_size).collect();
    work.fill(&mut evidence, 1, ROW_LOT, 1, |first, evidence| {
        for (i, evidence) in evidence.iter_mut().enumerate() {
            let label = assignment[first + i];
            if !kept[bucket_of[label]] {
                continue;
            }
            let cluster = slot[label].expect("kept clusters have a slot");
            let row = row_of(rows, first + i, dim);
            let own_similarity = dot(row, 0, &centroids, cluster, dim);
            let mut rival_similarity = f32::NEG_INFINITY;
            if include_evidence {
                each_dot(row, &centroids, dim, |rival, dot| {
                    if rival != cluster && counts[rival] != 0 {
                        rival_similarity = kotlin_max(rival_similarity, dot);
                    }
                });
            }
            let margin = if rival_similarity == f32::NEG_INFINITY {
                2.0
            } else {
                own_similarity - rival_similarity
            };
            *evidence = (own_similarity, margin);
        }
    })?;

    let mut ranked_clusters: Vec<Vec<usize>> = Vec::new();
    for mut rows_in_cluster in buckets.into_iter().filter(|b| b.len() >= min_size) {
        // sortedByDescending (stable).
        rows_in_cluster.sort_by(|&a, &b| desc_float(evidence[a].0, evidence[b].0));
        ranked_clusters.push(rows_in_cluster);
    }
    ranked_clusters.sort_by(|a, b| b.len().cmp(&a.len()).then(a[0].cmp(&b[0])));
    Ok(ranked_clusters
        .into_iter()
        .map(|ranked| {
            let members: Vec<String> = ranked.iter().map(|&row| ids[row].clone()).collect();
            let memberships = if include_evidence {
                ranked
                    .iter()
                    .map(|&row| TrackClusterMembership {
                        track_id: ids[row].clone(),
                        centroid_similarity: evidence[row].0,
                        assignment_margin: evidence[row].1,
                    })
                    .collect()
            } else {
                Vec::new()
            };
            TrackCluster::new(members, memberships)
        })
        .collect())
}

/// Kotlin `compareByDescending` on a `Float` (boxed `compareTo`: total order, NaN largest).
pub(crate) fn desc_float(a: f32, b: f32) -> std::cmp::Ordering {
    kotlin_float_compare(b, a)
}

/// `Float.compareTo` (`java.lang.Float.compare`): -0 < +0, every NaN equal and above everything.
pub(crate) fn kotlin_float_compare(a: f32, b: f32) -> std::cmp::Ordering {
    match (a.is_nan(), b.is_nan()) {
        (true, true) => std::cmp::Ordering::Equal,
        (true, false) => std::cmp::Ordering::Greater,
        (false, true) => std::cmp::Ordering::Less,
        (false, false) => a.total_cmp(&b),
    }
}

/// Kotlin `maxOf(Float, Float)` (`Math.max`: NaN wins, +0 over -0).
pub(crate) fn kotlin_max(a: f32, b: f32) -> f32 {
    if a.is_nan() || b.is_nan() {
        return f32::NAN;
    }
    if a == b {
        // Only ±0 differ here.
        return if a.is_sign_negative() { b } else { a };
    }
    if a > b {
        a
    } else {
        b
    }
}

/// `dot`: four lanes, as the Kotlin.
pub(crate) fn dot(a: &[f32], row_a: usize, b: &[f32], row_b: usize, dim: usize) -> f32 {
    let base_a = row_a * dim;
    let base_b = row_b * dim;
    let dim4 = dim & !3;
    let (mut s0, mut s1, mut s2, mut s3) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    let mut d = 0;
    while d < dim4 {
        s0 += a[base_a + d] * b[base_b + d];
        s1 += a[base_a + d + 1] * b[base_b + d + 1];
        s2 += a[base_a + d + 2] * b[base_b + d + 2];
        s3 += a[base_a + d + 3] * b[base_b + d + 3];
        d += 4;
    }
    let mut sum = (s0 + s1) + (s2 + s3);
    while d < dim {
        sum += a[base_a + d] * b[base_b + d];
        d += 1;
    }
    sum
}

/// Row `i` of a row-major matrix.
fn row_of(rows: &[f32], i: usize, dim: usize) -> &[f32] {
    &rows[i * dim..(i + 1) * dim]
}

/// `each(i, dot(row, others[i]))` for every row of `others`, in order.
fn each_dot(row: &[f32], others: &[f32], dim: usize, mut each: impl FnMut(usize, f32)) {
    for (e, eight) in others.chunks(LANES * dim).enumerate() {
        let held = eight.len() / dim;
        // A short last group repeats its last row.
        let dots = four_sum_dots_8(
            row,
            std::array::from_fn(|i| row_of(eight, i.min(held - 1), dim)),
        );
        for (i, &dot) in dots[..held].iter().enumerate() {
            each(e * LANES + i, dot);
        }
    }
}

/// `squaredDistance`: `2 - 2·cos`, at least 0.
fn squared_distance(cos: f32) -> f32 {
    (2.0f32 - 2.0f32 * cos).max(0.0)
}

/// `norm`.
fn norm(vector: &[f32]) -> f32 {
    let mut sum_sq = 0.0f64;
    for &x in vector {
        sum_sq += f64::from(x) * f64::from(x);
    }
    sum_sq.sqrt() as f32
}

/// `isUsableVector`: right width, finite, norm at least [`DEGENERATE_NORM_EPS`].
pub fn is_usable_vector(vector: &[f32], dim: usize) -> bool {
    if vector.len() != dim || !vector.iter().all(|v| v.is_finite()) {
        return false;
    }
    let length = norm(vector);
    length.is_finite() && length >= DEGENERATE_NORM_EPS
}

#[cfg(test)]
#[path = "track_clustering_tests.rs"]
mod tests;
