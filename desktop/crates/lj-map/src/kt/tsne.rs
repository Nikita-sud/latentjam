// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `Tsne.kt` (`core/smart/.../smart/cluster`): exact t-distributed stochastic neighbour embedding,
//! the map's backend up to `LibraryLayout.EXACT_MAX_TRACKS` tracks.
//!
//! Exact `O(n²)` pair forces; symmetric pairs are stored once (row order, `i < j`) and evaluated
//! once, with the same per-point accumulation order as a dense sweep. Every `f32` operation is the
//! Kotlin's, in its order; `exp`/`ln` are the JVM's (fdlibm).

// The Kotlin's packed-pair counters are kept as they are, so the order can be checked line by line.
#![allow(clippy::explicit_counter_loop)]

use super::fdlibm::{exp_f32, ln_f32};
use super::layout_progress::{no_progress, Control, LayoutStage};

/// `Tsne.PERPLEXITY`: validated on the real library; changing it re-shapes every map.
pub const PERPLEXITY: f32 = 20.0;
/// `Tsne.ITERATIONS`.
pub const ITERATIONS: usize = 1000;
/// `Tsne.EXAGGERATION_ITERATIONS`: iterations during which P is inflated.
pub const EXAGGERATION_ITERATIONS: usize = 250;
/// `Tsne.EXAGGERATION`.
pub const EXAGGERATION: f32 = 12.0;
const LEARNING_RATE: f32 = 200.0;
const EARLY_MOMENTUM: f32 = 0.5;
const LATE_MOMENTUM: f32 = 0.8;
const MOMENTUM_SWITCH: usize = 250;
/// `Tsne.PERPLEXITY_STEPS`: binary-search steps for each point's bandwidth.
pub const PERPLEXITY_STEPS: usize = 60;
/// `Tsne.PERPLEXITY_TOLERANCE`.
pub const PERPLEXITY_TOLERANCE: f32 = 1e-5;

/// Kotlin's `coerceAtLeast` on `Float`: NaN passes through.
#[inline]
pub(crate) fn at_least(value: f32, minimum: f32) -> f32 {
    if value < minimum {
        minimum
    } else {
        value
    }
}

/// `Tsne.embed` with a plain `isActive` (no progress).
///
/// # Panics
/// When `n` or `dim` is 0, or `rows.len() != n * dim` (the Kotlin `require`s).
pub fn embed(
    rows: &[f32],
    n: usize,
    dim: usize,
    seed: i32,
    initial: Option<&[f32]>,
    is_active: &mut dyn FnMut() -> bool,
) -> Vec<f32> {
    let mut progress = no_progress;
    let mut control = Control::new(is_active, &mut progress);
    embed_with(rows, n, dim, seed, initial, &mut control)
}

/// `Tsne.embed`: row-major `n x 2`. `rows` are unit rows (`n x dim`); `initial` an optional
/// `n x 2` warm start. A cancelled call returns whatever `y` holds (well-formed, under-converged);
/// the caller checks `is_active` again before using it.
///
/// # Panics
/// When `n` or `dim` is 0, or `rows.len() != n * dim`.
pub fn embed_with(
    rows: &[f32],
    n: usize,
    dim: usize,
    seed: i32,
    initial: Option<&[f32]>,
    control: &mut Control,
) -> Vec<f32> {
    assert!(n > 0 && dim > 0, "Cannot embed an empty matrix");
    assert!(
        rows.len() == n * dim,
        "rows.size was {}, expected n * dim = {} (n={n}, dim={dim})",
        rows.len(),
        n * dim
    );
    if n < 3 {
        return vec![0.0; n * 2];
    }

    let p = affinities_with(rows, n, dim, control);
    let mut y = initial_positions(n, seed, initial);

    let mut gains = vec![1.0f32; n * 2];
    let mut velocity = vec![0.0f32; n * 2];
    let mut grad = vec![0.0f32; n * 2];
    // P and Q store only i < j, in row order.
    let mut q = vec![0.0f32; n * (n - 1) / 2];

    for iteration in 0..ITERATIONS {
        if !control.is_active() {
            break;
        }
        let scale = if iteration < EXAGGERATION_ITERATIONS {
            EXAGGERATION
        } else {
            1.0
        };

        // Student-t affinities in the embedding, and their normalizer.
        let mut sum = 0.0f32;
        let mut pair = 0usize;
        for i in 0..n {
            let i2 = i * 2;
            let ix = y[i2];
            let iy = y[i2 + 1];
            for j in i + 1..n {
                let j2 = j * 2;
                let dx = ix - y[j2];
                let dy = iy - y[j2 + 1];
                let value = 1.0 / (1.0 + dx * dx + dy * dy);
                q[pair] = value;
                pair += 1;
                sum += 2.0 * value;
            }
        }
        let inv_sum = if sum <= 0.0 { 1e12f32 } else { 1.0 / sum };

        grad.fill(0.0);
        pair = 0;
        for i in 0..n {
            let i2 = i * 2;
            let ix = y[i2];
            let iy = y[i2 + 1];
            let mut gix = grad[i2];
            let mut giy = grad[i2 + 1];
            for j in i + 1..n {
                let j2 = j * 2;
                let qij = q[pair];
                let force = (scale * p[pair] - qij * inv_sum) * qij;
                pair += 1;
                let fx = 4.0 * force * (ix - y[j2]);
                let fy = 4.0 * force * (iy - y[j2 + 1]);
                gix += fx;
                giy += fy;
                grad[j2] -= fx;
                grad[j2 + 1] -= fy;
            }
            grad[i2] = gix;
            grad[i2 + 1] = giy;
        }

        update(&mut y, n, &grad, &mut gains, &mut velocity, iteration);
        control.report(LayoutStage::Optimize, iteration + 1, ITERATIONS);
    }
    y
}

/// The Kotlin xorshift both optimizers and `Pca` start from: `(seed as unsigned) | 1`.
pub(crate) struct XorShift {
    state: i64,
}

impl XorShift {
    pub(crate) fn new(seed: i32) -> XorShift {
        XorShift {
            state: (i64::from(seed) & 0xFFFF_FFFF) | 1,
        }
    }

    /// `next()`: a float in `[-1, 1)`.
    pub(crate) fn next(&mut self) -> f32 {
        let mut s = self.state;
        s ^= s.wrapping_shl(13);
        s ^= ((s as u64) >> 7) as i64;
        s ^= s.wrapping_shl(17);
        self.state = s;
        (((s as u64) >> 11) as f64 / (1u64 << 53) as f64) as f32 * 2.0 - 1.0
    }
}

/// `Tsne.initialPositions`: the cold or warm start shared by the exact and Barnes-Hut optimizers.
pub fn initial_positions(n: usize, seed: i32, initial: Option<&[f32]>) -> Vec<f32> {
    let mut random = XorShift::new(seed);
    let mut y = vec![0.0f32; n * 2];
    match initial {
        Some(warm) if warm.len() == n * 2 => {
            y.copy_from_slice(warm);
            // A warm start still needs a nudge, or coincident points never separate.
            for value in y.iter_mut() {
                *value += random.next() * 1e-3;
            }
        }
        _ => {
            for value in y.iter_mut() {
                *value = random.next() * 1e-2;
            }
        }
    }
    y
}

/// `Tsne.update`: one gradient-descent step (Jacobs' gains, momentum, recentering).
pub fn update(
    y: &mut [f32],
    n: usize,
    grad: &[f32],
    gains: &mut [f32],
    velocity: &mut [f32],
    iteration: usize,
) {
    let momentum = if iteration < MOMENTUM_SWITCH {
        EARLY_MOMENTUM
    } else {
        LATE_MOMENTUM
    };
    for i in 0..y.len() {
        gains[i] = if (grad[i] > 0.0) != (velocity[i] > 0.0) {
            gains[i] + 0.2
        } else {
            at_least(gains[i] * 0.8, 0.01)
        };
        velocity[i] = momentum * velocity[i] - LEARNING_RATE * gains[i] * grad[i];
        y[i] += velocity[i];
    }

    // Recenter every pass so the embedding cannot drift off toward infinity.
    let mut mx = 0.0f32;
    let mut my = 0.0f32;
    for i in 0..n {
        mx += y[i * 2];
        my += y[i * 2 + 1];
    }
    mx /= n as f32;
    my /= n as f32;
    for i in 0..n {
        y[i * 2] -= mx;
        y[i * 2 + 1] -= my;
    }
}

/// `Tsne.gradient`: the packed symmetric force pass, kept so the dense gradient can verify it.
pub fn gradient(y: &[f32], n: usize, p: &[f32], q: &[f32], sum: f32, scale: f32, grad: &mut [f32]) {
    grad.fill(0.0);
    let mut pair = 0usize;
    for i in 0..n {
        let ix = y[i * 2];
        let iy = y[i * 2 + 1];
        for j in i + 1..n {
            let qij = q[pair];
            let force = (scale * p[pair] - qij / sum) * qij;
            pair += 1;
            let fx = 4.0 * force * (ix - y[j * 2]);
            let fy = 4.0 * force * (iy - y[j * 2 + 1]);
            grad[i * 2] += fx;
            grad[i * 2 + 1] += fy;
            grad[j * 2] -= fx;
            grad[j * 2 + 1] -= fy;
        }
    }
}

/// `Tsne.affinities` with a plain `isActive`.
pub fn affinities(
    rows: &[f32],
    n: usize,
    dim: usize,
    is_active: &mut dyn FnMut() -> bool,
) -> Vec<f32> {
    let mut progress = no_progress;
    let mut control = Control::new(is_active, &mut progress);
    affinities_with(rows, n, dim, &mut control)
}

/// `Tsne.affinities`: symmetric joint probabilities, packed `i < j` in row order, one bandwidth
/// per point for the target perplexity (clamped to what `n - 1` neighbours can express).
/// `is_active` is polled before each distance row and before its bandwidth search; a cancelled
/// call returns all zeros.
pub fn affinities_with(rows: &[f32], n: usize, dim: usize, control: &mut Control) -> Vec<f32> {
    let pair_count = n * (n - 1) / 2;
    let mut out = vec![0.0f32; pair_count];
    let mut sq_dists = vec![0.0f32; pair_count];
    let mut distances = vec![0.0f32; n];
    let effective_perplexity = PERPLEXITY.min(2.0f32.max((n - 1) as f32 / 3.0));
    let target = ln_f32(effective_perplexity);
    let mut row = vec![0.0f32; n];
    for i in 0..n {
        if !control.is_active() {
            out.fill(0.0);
            return out;
        }
        for j in 0..i {
            distances[j] = sq_dists[j * (2 * n - j - 1) / 2 + i - j - 1];
        }
        distances[i] = 0.0;
        let a = i * dim;
        let mut pair_out = i * (2 * n - i - 1) / 2;
        for j in i + 1..n {
            let mut sum = 0.0f32;
            let b = j * dim;
            for d in 0..dim {
                let delta = rows[a + d] - rows[b + d];
                sum += delta * delta;
            }
            sq_dists[pair_out] = sum;
            pair_out += 1;
            distances[j] = sum;
        }
        if !control.is_active() {
            out.fill(0.0);
            return out;
        }
        let mut low = 0.0f32;
        let mut high = f32::MAX;
        let mut beta = 1.0f32;
        let mut row_sum = 1.0f32;
        row[i] = 0.0;
        for _ in 0..PERPLEXITY_STEPS {
            let mut sum = 0.0f32;
            let mut entropy_sum = 0.0f32;
            for j in (0..i).chain(i + 1..n) {
                let dist = distances[j];
                let value = exp_f32(-dist * beta);
                row[j] = value;
                sum += value;
                entropy_sum += dist * value;
            }
            if sum <= 0.0 {
                sum = 1e-12;
            }
            row_sum = sum;
            let entropy = ln_f32(sum) + beta * entropy_sum / sum;
            let error = entropy - target;
            if error > 0.0 {
                low = beta;
                beta = if high == f32::MAX {
                    beta * 2.0
                } else {
                    (beta + high) / 2.0
                };
            } else {
                high = beta;
                beta = (beta + low) / 2.0;
            }
            if error < PERPLEXITY_TOLERANCE && error > -PERPLEXITY_TOLERANCE {
                break;
            }
        }
        for j in 0..i {
            let pair = j * (2 * n - j - 1) / 2 + i - j - 1;
            out[pair] = at_least((out[pair] + row[j] / row_sum) / (2.0 * n as f32), 1e-12);
        }
        let mut pair = i * (2 * n - i - 1) / 2;
        for j in i + 1..n {
            out[pair] = row[j] / row_sum;
            pair += 1;
        }
        control.report(LayoutStage::Affinities, i + 1, n);
    }
    out
}

#[cfg(test)]
#[path = "tsne_tests.rs"]
mod tests;
