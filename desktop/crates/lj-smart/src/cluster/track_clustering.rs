// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Loops index several parallel arrays in the Kotlin's order.
#![allow(clippy::needless_range_loop)]

//! `TrackClustering.kt` (`core/smart/.../smart/cluster`): spherical k-means over track
//! embeddings, with the corpus mean removed first (raw embedding cosines are dominated by one
//! shared direction) and a fixed k-means++ seed (a page that regroups the library on every visit
//! reads as broken). Pure functions over a flat row-major matrix.
//!
//! Floats as in the Kotlin: `f32` rows and dots (four lanes), `f64` squared norms, Kotlin's XorWow
//! `Random(SEED)` for seeding. Cancellation (`CancellationException` in the Kotlin) is
//! [`Cancelled`].

use std::collections::{HashMap, HashSet};

use lj_map::kt::library_vector_fusion::LibraryVectorSpace;
use lj_playback::random::KotlinRandom;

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

/// `checkActive`.
pub(crate) fn check_active(is_active: &dyn Fn() -> bool) -> Result<(), Cancelled> {
    if is_active() {
        Ok(())
    } else {
        Err(Cancelled)
    }
}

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
    center(&mut rows, n, dim, &always).expect("never cancelled");
    let assignment = assign(&rows, n, dim, k.min(n), iterations, &always).expect("never cancelled");
    collect_with_evidence(&rows, n, dim, &assignment, &usable, min_size, true, &always)
        .expect("never cancelled")
}

/// `TrackClustering.cluster(space, k, minSize, iterations, isActive)`: clusters the space's
/// one-shot matrix in place.
///
/// # Panics
/// When `min_size` or `iterations` is 0, or the matrix holds a non-finite value.
pub fn cluster_space(
    space: &mut LibraryVectorSpace,
    k: usize,
    min_size: usize,
    iterations: usize,
    is_active: &dyn Fn() -> bool,
) -> Result<Vec<TrackCluster>, Cancelled> {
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
    check_active(is_active)?;
    let mut rows = space.take_rows();
    assert!(
        rows.iter().all(|v| v.is_finite()),
        "Library vector space contains a non-finite row"
    );
    let n = space.size();
    let dim = space.dim();
    center(&mut rows, n, dim, is_active)?;
    let assignment = assign(&rows, n, dim, k.min(n), iterations, is_active)?;
    collect_with_evidence(
        &rows,
        n,
        dim,
        &assignment,
        space.track_ids(),
        min_size,
        true,
        is_active,
    )
}

/// `center`: subtracts the corpus mean and renormalises, in place.
pub fn center(
    rows: &mut [f32],
    n: usize,
    dim: usize,
    is_active: &dyn Fn() -> bool,
) -> Result<(), Cancelled> {
    if n == 0 {
        return Ok(());
    }
    let mut mean = vec![0.0f32; dim];
    for i in 0..n {
        check_active(is_active)?;
        let base = i * dim;
        for d in 0..dim {
            mean[d] += rows[base + d];
        }
    }
    let count = n as f32;
    for m in &mut mean {
        *m /= count;
    }
    for i in 0..n {
        check_active(is_active)?;
        let base = i * dim;
        let mut sum_sq = 0.0f64;
        for d in 0..dim {
            let v = rows[base + d] - mean[d];
            rows[base + d] = v;
            sum_sq += f64::from(v) * f64::from(v);
        }
        let length = sum_sq.sqrt() as f32;
        if length < 1e-12 {
            continue;
        }
        for d in 0..dim {
            rows[base + d] /= length;
        }
    }
    Ok(())
}

/// `assign`: Lloyd's algorithm on the unit sphere; the centroid index of each row.
fn assign(
    rows: &[f32],
    n: usize,
    dim: usize,
    k: usize,
    iterations: usize,
    is_active: &dyn Fn() -> bool,
) -> Result<Vec<usize>, Cancelled> {
    let mut centroids = seed_centroids(rows, n, dim, k, is_active)?;
    let mut assignment = vec![usize::MAX; n];
    let mut sums = vec![0.0f32; k * dim];
    let mut counts = vec![0usize; k];
    for _ in 0..iterations {
        let mut moved = false;
        for i in 0..n {
            check_active(is_active)?;
            let mut best = 0;
            let mut best_dot = f32::NEG_INFINITY;
            for c in 0..k {
                let dot = dot(rows, i, &centroids, c, dim);
                if dot > best_dot {
                    best_dot = dot;
                    best = c;
                }
            }
            if assignment[i] != best {
                assignment[i] = best;
                moved = true;
            }
        }
        if !moved {
            return Ok(assignment);
        }
        sums.fill(0.0);
        counts.fill(0);
        for i in 0..n {
            check_active(is_active)?;
            let c = assignment[i];
            counts[c] += 1;
            let (from, into) = (i * dim, c * dim);
            for d in 0..dim {
                sums[into + d] += rows[from + d];
            }
        }
        let mut has_empty = false;
        for c in 0..k {
            if counts[c] == 0 {
                has_empty = true;
                continue;
            }
            let base = c * dim;
            let count = counts[c] as f32;
            let mut sum_sq = 0.0f64;
            for d in 0..dim {
                let v = sums[base + d] / count;
                centroids[base + d] = v;
                sum_sq += f64::from(v) * f64::from(v);
            }
            let length = sum_sq.sqrt() as f32;
            if length < 1e-12 {
                continue;
            }
            for d in 0..dim {
                centroids[base + d] /= length;
            }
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
    is_active: &dyn Fn() -> bool,
) -> Result<Vec<f32>, Cancelled> {
    check_active(is_active)?;
    let mut random = KotlinRandom::new(SEED);
    let mut centroids = vec![0.0f32; k * dim];
    let first = random.next_int_until(n as i32) as usize;
    centroids[..dim].copy_from_slice(&rows[first * dim..(first + 1) * dim]);
    let mut nearest = Vec::with_capacity(n);
    for i in 0..n {
        check_active(is_active)?;
        nearest.push(squared_distance(rows, i, &centroids, 0, dim));
    }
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
                check_active(is_active)?;
                target -= f64::from(nearest[i]);
                if target <= 0.0 {
                    chosen = i;
                    break;
                }
            }
            chosen
        };
        centroids[c * dim..(c + 1) * dim].copy_from_slice(&rows[pick * dim..(pick + 1) * dim]);
        for i in 0..n {
            check_active(is_active)?;
            let distance = squared_distance(rows, i, &centroids, c, dim);
            if distance < nearest[i] {
                nearest[i] = distance;
            }
        }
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
    is_active: &dyn Fn() -> bool,
) -> Result<Vec<TrackCluster>, Cancelled> {
    collect_with_evidence(rows, n, dim, assignment, ids, min_size, false, is_active)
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
    is_active: &dyn Fn() -> bool,
) -> Result<Vec<TrackCluster>, Cancelled> {
    check_active(is_active)?;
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
        check_active(is_active)?;
        let Some(cluster) = slot[assignment[row]] else {
            continue;
        };
        counts[cluster] += 1;
        let (source, target) = (row * dim, cluster * dim);
        for d in 0..dim {
            centroids[target + d] += rows[source + d];
        }
    }
    for cluster in 0..centroid_count {
        if counts[cluster] == 0 {
            continue;
        }
        let base = cluster * dim;
        let count = counts[cluster] as f32;
        let mut sum_sq = 0.0f64;
        for d in 0..dim {
            let value = centroids[base + d] / count;
            centroids[base + d] = value;
            sum_sq += f64::from(value) * f64::from(value);
        }
        let length = sum_sq.sqrt() as f32;
        if length < 1e-12 {
            continue;
        }
        for d in 0..dim {
            centroids[base + d] /= length;
        }
    }

    let mut ranked_clusters: Vec<Vec<(usize, TrackClusterMembership)>> = Vec::new();
    for rows_in_cluster in buckets.iter().filter(|b| b.len() >= min_size) {
        let cluster = slot[assignment[rows_in_cluster[0]]].expect("kept clusters have a slot");
        let mut ranked = Vec::with_capacity(rows_in_cluster.len());
        for &row in rows_in_cluster {
            check_active(is_active)?;
            let own_similarity = dot(rows, row, &centroids, cluster, dim);
            let mut rival_similarity = f32::NEG_INFINITY;
            if include_evidence {
                for rival in 0..centroid_count {
                    if rival == cluster || counts[rival] == 0 {
                        continue;
                    }
                    rival_similarity =
                        kotlin_max(rival_similarity, dot(rows, row, &centroids, rival, dim));
                }
            }
            let margin = if rival_similarity == f32::NEG_INFINITY {
                2.0
            } else {
                own_similarity - rival_similarity
            };
            ranked.push((
                row,
                TrackClusterMembership {
                    track_id: ids[row].clone(),
                    centroid_similarity: own_similarity,
                    assignment_margin: margin,
                },
            ));
        }
        // sortedByDescending (stable).
        ranked.sort_by(|a, b| desc_float(a.1.centroid_similarity, b.1.centroid_similarity));
        ranked_clusters.push(ranked);
    }
    ranked_clusters.sort_by(|a, b| b.len().cmp(&a.len()).then(a[0].0.cmp(&b[0].0)));
    Ok(ranked_clusters
        .into_iter()
        .map(|ranked| {
            let members = ranked.iter().map(|(_, m)| m.track_id.clone()).collect();
            let memberships = if include_evidence {
                ranked.into_iter().map(|(_, m)| m).collect()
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

/// `squaredDistance`: `2 - 2·cos`, at least 0.
fn squared_distance(a: &[f32], row_a: usize, b: &[f32], row_b: usize, dim: usize) -> f32 {
    (2.0f32 - 2.0f32 * dot(a, row_a, b, row_b, dim)).max(0.0)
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
