// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `Tsne.kt` (`core/smart/.../smart/cluster`): exact t-distributed stochastic neighbour embedding,
//! the map's backend up to `LibraryLayout.EXACT_MAX_TRACKS` tracks.
//!
//! Exact `O(n²)` pair forces. The Kotlin evaluates a symmetric pair once, for both points; here
//! every point evaluates its own, [`PANEL`] points side by side, which leaves each point's sums in
//! the Kotlin's order and makes the points independent of each other. Every value is made by the
//! Kotlin's `f32` operations in their order; `exp`/`ln` are the JVM's (fdlibm).

use std::array::from_fn;
use std::sync::{PoisonError, RwLock};

use super::fdlibm::{exp_f32, ln_f32};
use super::lanes::{F4, U4};
use super::layout_progress::{no_progress, Control, LayoutStage};
use super::row_lanes::RowLanes;
use super::workers::{by_rows, lots, own, team};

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

    let p = dense_affinities(rows, n, dim, control);
    let mut y = initial_positions(n, seed, initial);

    let mut gains = vec![1.0f32; n * 2];
    let mut velocity = vec![0.0f32; n * 2];
    let mut grad = vec![0.0f32; n * 2];
    let mut row_sums = vec![f32::NAN; n];

    let workers = control.workers();
    let frame = RwLock::new(Frame {
        x: vec![0.0; n],
        y: vec![0.0; n],
        tops: vec![0.0; n],
        inv_sum: 0.0,
        scale: 0.0,
    });
    let row_sums = lots(&mut row_sums, SUMMED_PER_TASK);
    let grad_lots = lots(&mut grad, PANEL * 2);
    let work = |round: Round, task: usize| {
        let frame = frame.read().unwrap_or_else(PoisonError::into_inner);
        match round {
            Round::Sum => {
                let first = task * SUMMED_PER_TASK;
                for (slot, sum) in own(&row_sums[task]).iter_mut().enumerate() {
                    *sum = rounded_row(&frame, first + slot, frame.tops[first + slot]);
                }
            }
            Round::Push => push(&frame, &p, task, &mut own(&grad_lots[task])),
        }
    };
    team(&workers, work, |team| {
        let mut step = vec![0.0f32; n * 2];
        for iteration in 0..ITERATIONS {
            if !control.is_active() {
                break;
            }
            let threads = workers.allowed().min(1 + n / ROWS_PER_THREAD);
            {
                let mut frame = frame.write().unwrap_or_else(PoisonError::into_inner);
                for (i, at) in y.as_chunks::<2>().0.iter().enumerate() {
                    frame.x[i] = at[0];
                    frame.y[i] = at[1];
                }
                frame.scale = if iteration < EXAGGERATION_ITERATIONS {
                    EXAGGERATION
                } else {
                    1.0
                };
            }
            // The normalizer of the Student-t affinities in the embedding.
            team.all(Round::Sum, row_sums.len(), threads);
            {
                let mut frame = frame.write().unwrap_or_else(PoisonError::into_inner);
                let mut sum = 0.0f32;
                for (lot, first) in row_sums.iter().zip((0..n).step_by(SUMMED_PER_TASK)) {
                    for (slot, &rounded) in own(lot).iter().enumerate() {
                        sum = add_row(&mut frame, first + slot, rounded, sum);
                    }
                }
                frame.inv_sum = if sum <= 0.0 { 1e12f32 } else { 1.0 / sum };
            }
            team.all(Round::Push, grad_lots.len(), threads);
            for (lot, into) in grad_lots.iter().zip(step.chunks_mut(PANEL * 2)) {
                into.copy_from_slice(&own(lot));
            }
            update(&mut y, n, &step, &mut gains, &mut velocity, iteration);
            control.report(LayoutStage::Optimize, iteration + 1, ITERATIONS);
        }
    });
    y
}

/// Points whose forces are computed side by side.
const PANEL: usize = 16;
/// Rows of pairs one task adds up.
const SUMMED_PER_TASK: usize = 32;
/// One more thread for so many points: below that an iteration is over before a thread wakes.
const ROWS_PER_THREAD: usize = 100;

/// The two rounds of an iteration.
#[derive(Clone, Copy)]
enum Round {
    Sum,
    Push,
}

/// What an iteration's tasks read.
struct Frame {
    x: Vec<f32>,
    y: Vec<f32>,
    /// The power of two at or below the normalizer before each row, as of the last iteration.
    tops: Vec<f32>,
    inv_sum: f32,
    scale: f32,
}

/// The normalizer is one running `f32` sum over all pairs, `sum += 2 q` in row order, and its
/// rounding is part of the map. This adds up row `i`'s pairs (`j > i`) without knowing the sum,
/// only the power of two `top` at or below it: while the sum stays below `2 top` it is a multiple
/// of its last place `u = top / 2^23`, so adding a term to it rounds the term to a multiple of
/// `u`, whatever the sum is. Those multiples add up exactly, in any order.
///
/// Two cases need the sum itself, and get NaN: a term halfway between two multiples (which way it
/// goes depends on the sum), and a `top` so low that a term, at most 2, could pass it.
/// [`add_row`] checks that the sum did stay below `2 top`.
fn rounded_row(frame: &Frame, i: usize, top: f32) -> f32 {
    if !(8.0..=(1u32 << 30) as f32).contains(&top) {
        return f32::NAN;
    }
    // At this size the last place of a sum is `u`: adding and subtracting it rounds to that.
    let rounder = F4::splat(1.5 * top);
    let half = top / (1u32 << 24) as f32;
    let halfway = F4::splat(half * half);
    let (one, two) = (F4::splat(1.0), F4::splat(2.0));
    let (ix, iy) = (F4::splat(frame.x[i]), F4::splat(frame.y[i]));
    let yes = U4::splat(u32::MAX);
    let mut unsure = U4::splat(0);
    let mut sums = [F4::splat(0.0); PANEL / 4];
    let mut add = |xs: &[f32; PANEL], ys: &[f32; PANEL]| {
        let (xs, ys) = (xs.as_chunks::<4>().0, ys.as_chunks::<4>().0);
        for ((sum, &x), &y) in sums.iter_mut().zip(xs).zip(ys) {
            let dx = ix - F4::new(x);
            let dy = iy - F4::new(y);
            let term = two * (one / (one + dx * dx + dy * dy));
            let rounded = (rounder + term) - rounder;
            let off = term - rounded;
            unsure = unsure.or(yes.without((off * off).less(halfway)));
            *sum = *sum + rounded;
        }
    };
    let (xs, last_x) = frame.x[i + 1..].as_chunks::<PANEL>();
    let (ys, last_y) = frame.y[i + 1..].as_chunks::<PANEL>();
    for (xs, ys) in xs.iter().zip(ys) {
        add(xs, ys);
    }
    // A point infinitely far adds nothing.
    let mut padded = [[f32::INFINITY; PANEL]; 2];
    padded[0][..last_x.len()].copy_from_slice(last_x);
    padded[1][..last_y.len()].copy_from_slice(last_y);
    add(&padded[0], &padded[1]);
    if unsure.any() {
        return f32::NAN;
    }
    // Below `2 top` every partial sum is exact; at or above it `add_row` takes none of it.
    let total: f64 = sums.iter().flat_map(|sum| sum.array()).map(f64::from).sum();
    total as f32
}

/// The normalizer after row `i`, `sum` before it, `rounded` being [`rounded_row`] for the row's
/// `top` in `frame`: the bits of adding the row's terms one by one.
fn add_row(frame: &mut Frame, i: usize, mut rounded: f32, sum: f32) -> f32 {
    // The largest power of two not above `sum` (its exponent alone).
    let top = f32::from_bits(sum.to_bits() & 0x7F80_0000);
    if top != frame.tops[i] {
        frame.tops[i] = top;
        rounded = rounded_row(frame, i, top);
    }
    let after = f64::from(sum) + f64::from(rounded);
    if after < 2.0 * f64::from(top) {
        return after as f32;
    }
    let mut sum = sum;
    for j in i + 1..frame.x.len() {
        let dx = frame.x[i] - frame.x[j];
        let dy = frame.y[i] - frame.y[j];
        sum += 2.0 * (1.0 / (1.0 + dx * dx + dy * dy));
    }
    sum
}

/// The gradient of the points of panel `panel` into `out`: each adds up its pairs by ascending
/// partner, as one sweep over the pairs in row order does. The pair with itself adds a zero.
fn push(frame: &Frame, p: &[f32], panel: usize, out: &mut [f32]) {
    let n = frame.x.len();
    let first = panel * PANEL;
    let lanes = |of: &[f32]| -> [F4; PANEL / 4] {
        from_fn(|g| F4::new(from_fn(|l| *of.get(first + g * 4 + l).unwrap_or(&0.0))))
    };
    let (ix, iy) = (lanes(&frame.x), lanes(&frame.y));
    let (one, four) = (F4::splat(1.0), F4::splat(4.0));
    let (scale, inv_sum) = (F4::splat(frame.scale), F4::splat(frame.inv_sum));
    let mut gx = [F4::splat(0.0); PANEL / 4];
    let mut gy = [F4::splat(0.0); PANEL / 4];
    let (p, _) = p[first * n..first * n + PANEL * n].as_chunks::<PANEL>();
    for ((p, &x), &y) in p.iter().zip(&frame.x).zip(&frame.y) {
        let (x, y) = (F4::splat(x), F4::splat(y));
        let (p, _) = p.as_chunks::<4>();
        for g in 0..PANEL / 4 {
            let dx = ix[g] - x;
            let dy = iy[g] - y;
            let q = one / (one + dx * dx + dy * dy);
            let force = four * ((scale * F4::new(p[g]) - q * inv_sum) * q);
            gx[g] = gx[g] + force * dx;
            gy[g] = gy[g] + force * dy;
        }
    }
    for (slot, out) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        out[0] = gx[slot / 4].array()[slot % 4];
        out[1] = gy[slot / 4].array()[slot % 4];
    }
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

/// `Tsne.affinities`: [`dense_affinities`] packed as the Kotlin keeps them, `i < j` in row order.
pub fn affinities_with(rows: &[f32], n: usize, dim: usize, control: &mut Control) -> Vec<f32> {
    let p = dense_affinities(rows, n, dim, control);
    let mut out = Vec::with_capacity(n * (n - 1) / 2);
    for i in 0..n {
        out.extend((i + 1..n).map(|j| p[place(n, i, j)]));
    }
    out
}

/// Where [`dense_affinities`] keeps row `i`'s affinity to `j`.
#[inline(always)]
fn place(n: usize, i: usize, j: usize) -> usize {
    (i / PANEL * n + j) * PANEL + i % PANEL
}

/// The symmetric joint probabilities, both halves, [`PANEL`] rows side by side (the last panel
/// filled up with zeros), one bandwidth per point for the target perplexity (clamped to what
/// `n - 1` neighbours can express). `is_active` is polled before each distance row and before its
/// bandwidth search; a cancelled call returns all zeros.
fn dense_affinities(rows: &[f32], n: usize, dim: usize, control: &mut Control) -> Vec<f32> {
    let mut p = vec![0.0f32; n.next_multiple_of(PANEL) * n];
    let target = ln_f32(PERPLEXITY.min(2.0f32.max((n - 1) as f32 / 3.0)));
    let workers = control.workers();
    let lanes = RowLanes::new(rows, n, dim);
    let alive = {
        let panels = lots(&mut p, PANEL * n);
        let work = |(), panel: usize| {
            let mut out = own(&panels[panel]);
            let (out, _) = out.as_chunks_mut::<PANEL>();
            let mut distances = vec![0.0f32; n];
            let mut row = vec![0.0f32; n];
            let first = panel * PANEL;
            for i in first..n.min(first + PANEL) {
                lanes.distances(&rows[i * dim..(i + 1) * dim], |start, values| {
                    distances[start..start + values.len()].copy_from_slice(values);
                });
                let sum = conditional(i, &distances, target, &mut row);
                for (out, &value) in out.iter_mut().zip(&row) {
                    out[i - first] = value / sum;
                }
            }
        };
        by_rows(
            &workers,
            LayoutStage::Affinities,
            n,
            PANEL,
            2,
            control,
            work,
        )
    };
    if !alive {
        p.fill(0.0);
        return p;
    }
    // Both halves become the mean of the two, tile by tile.
    for a in (0..n).step_by(PANEL) {
        for b in (a..n).step_by(PANEL) {
            for i in a..n.min(a + PANEL) {
                for j in b.max(i + 1)..n.min(b + PANEL) {
                    let (one, other) = (place(n, i, j), place(n, j, i));
                    let joint = at_least((p[one] + p[other]) / (2.0 * n as f32), 1e-12);
                    p[one] = joint;
                    p[other] = joint;
                }
            }
        }
    }
    p
}

/// Row `i`'s unnormalized affinities to the others at the bandwidth whose entropy is `target`,
/// into `row` (0 for itself); returns their sum.
fn conditional(i: usize, distances: &[f32], target: f32, row: &mut [f32]) -> f32 {
    let n = row.len();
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
    row_sum
}

#[cfg(test)]
#[path = "tsne_tests.rs"]
mod tests;
