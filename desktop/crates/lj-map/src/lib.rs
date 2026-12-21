// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// A Rust port of the app's library-map core, core/map-native/src/main/cpp/ljmap.cc (own code,
// Apache-2.0), and of the parts of the vendored libraries it runs: qdtsne (MIT, with
// SPTree/Status BSD-4-Clause, Delft University of Technology), knncolle (MIT), subpar (MIT),
// and libc++'s nth_element (Apache-2.0 WITH LLVM-exception). Each derived module names its
// source and licence at the top; the full notices are in README.md.

//! The library map's 2-D layout: every track's embedding row goes in, an `(x, y)` comes out,
//! close rows close together. The same computation as the app's native core: 60 nearest
//! neighbours from knncolle's VP-tree, then qdtsne's Barnes-Hut t-SNE (perplexity 20, theta
//! 0.5, 1000 iterations, learning rate 800, early exaggeration 12 for 250 iterations), from
//! the same xorshift start, with the same `f32`/`f64` arithmetic in the same order: for the
//! same input it gives the C++ core's coordinates bit for bit (see the README for the evidence
//! and for what can still differ between machines).
//!
//! * [`ljmap_embed`] is `LjMapEmbed` itself: same limits (61..=3000 rows, 1..=50 columns),
//!   status codes, cancellation points; output written only on success.
//! * [`embed`] is the same computation without the app's size cap, with the parameters, the
//!   thread count and a progress/cancel callback chosen by the caller. The thread count never
//!   changes the result.
//!
//! Memory is linear in the number of rows; see [`working_bytes`].

// Allowed only around the vector instructions in `kt::lanes`.
#![deny(unsafe_code)]
// The ports keep the C++ index loops so that the order of every floating-point operation can be
// checked line by line against the original.
#![allow(clippy::needless_range_loop)]

pub mod knn;
pub mod kt;
pub mod math;
pub mod mt19937;
pub mod nth_element;
pub mod parallel;
pub mod tsne;

#[cfg(test)]
mod tests;

use std::fmt;

/// The parameters. [`MapParams::default`] is exactly what `ljmap.cc` uses.
#[derive(Clone, Debug, PartialEq)]
pub struct MapParams {
    /// Neighbours per row (`K`). The perplexity is `K / 3`, as qdtsne infers it.
    pub neighbors: usize,
    /// Barnes-Hut accuracy (qdtsne's theta, compared with the node's half width).
    pub theta: f64,
    pub iterations: usize,
    /// Learning rate.
    pub eta: f64,
    pub early_exaggeration_iterations: usize,
    pub exaggeration_factor: f64,
    pub momentum_switch_iterations: usize,
    pub start_momentum: f64,
    pub final_momentum: f64,
    /// Depth limit of the quadtree.
    pub max_depth: usize,
    /// Worker threads (0 and 1 both mean: the calling thread only). Never changes the result.
    pub threads: usize,
    /// Start state of the xorshift that jitters the start positions (`| 1` is applied, so it is
    /// never zero).
    pub seed: u64,
}

impl Default for MapParams {
    fn default() -> Self {
        Self {
            neighbors: 60,
            theta: 0.5,
            iterations: 1000,
            eta: 800.0,
            early_exaggeration_iterations: 250,
            exaggeration_factor: 12.0,
            momentum_switch_iterations: 250,
            start_momentum: 0.5,
            final_momentum: 0.8,
            max_depth: 20,
            threads: 1,
            seed: 0x1A7E27,
        }
    }
}

/// Why no layout came out. [`MapError::status`] gives `LjMapEmbed`'s code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MapError {
    /// Bad shape, out-of-range size or parameter, or a non-finite input value.
    InvalidInput(&'static str),
    /// The callback asked to stop.
    Cancelled,
    /// The optimisation produced a non-finite coordinate.
    NonFinite,
    /// A large buffer could not be allocated.
    OutOfMemory,
}

impl MapError {
    /// `LjMapEmbed`'s status: 1 cancelled, 2 invalid input, 3 failed.
    pub fn status(&self) -> i32 {
        match self {
            MapError::Cancelled => 1,
            MapError::InvalidInput(_) => 2,
            MapError::NonFinite | MapError::OutOfMemory => 3,
        }
    }
}

impl fmt::Display for MapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MapError::InvalidInput(why) => write!(f, "invalid map input: {why}"),
            MapError::Cancelled => f.write_str("map cancelled"),
            MapError::NonFinite => f.write_str("map produced non-finite coordinates"),
            MapError::OutOfMemory => f.write_str("not enough memory for the map"),
        }
    }
}

impl std::error::Error for MapError {}

/// Where the computation is when the callback runs. The callback is called at exactly the
/// points where `LjMapEmbed` calls its `is_active` (so a call count means the same thing).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Before any work (after the size checks, before the finiteness checks).
    Start,
    /// Before the neighbour query of row `done` (of `total`).
    Neighbors,
    /// All neighbours found, the VP-tree freed; affinities next.
    NeighborsDone,
    /// Before iteration `done + 1` (of `total`).
    Iteration,
    /// All iterations done; the finiteness check and the copy are next.
    Done,
}

/// The callback's argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub stage: Stage,
    pub done: usize,
    pub total: usize,
}

fn stop(cancelled: bool) -> Result<(), MapError> {
    if cancelled {
        Err(MapError::Cancelled)
    } else {
        Ok(())
    }
}

/// `ljmap.cc`'s start positions: an xorshift64 stream (13, 7, 17) from `seed | 1`, each value
/// mapped to `[-1, 1)`, scaled by 1e-2, or by 1e-3 and added to `initial` when warm starting.
pub fn start_positions(n: usize, initial: Option<&[f32]>, seed: u64) -> Vec<f32> {
    let mut state = seed | 1;
    let mut y = vec![0f32; n * 2];
    for (i, out) in y.iter_mut().enumerate() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let random = ((state >> 11) as f64 / (1u64 << 53) as f64) as f32 * 2.0f32 - 1.0f32;
        *out = match initial {
            Some(warm) => warm[i] + random * 1e-3f32,
            None => random * 1e-2f32,
        };
    }
    y
}

fn options(params: &MapParams) -> tsne::TsneOptions {
    tsne::TsneOptions {
        theta: params.theta,
        max_iterations: params.iterations,
        early_exaggeration_iterations: params.early_exaggeration_iterations,
        exaggeration_factor: params.exaggeration_factor,
        momentum_switch_iterations: params.momentum_switch_iterations,
        start_momentum: params.start_momentum,
        final_momentum: params.final_momentum,
        eta: params.eta,
        max_depth: params.max_depth,
        num_threads: params.threads.max(1),
    }
}

fn check_shape(
    rows: &[f32],
    n: usize,
    dim: usize,
    initial: Option<&[f32]>,
    params: &MapParams,
) -> Result<(), MapError> {
    if dim == 0 {
        return Err(MapError::InvalidInput("dim must be at least 1"));
    }
    if n.checked_mul(dim) != Some(rows.len()) {
        return Err(MapError::InvalidInput("rows must hold n * dim values"));
    }
    if initial.is_some_and(|w| Some(w.len()) != n.checked_mul(2)) {
        return Err(MapError::InvalidInput("initial must hold n * 2 values"));
    }
    if params.neighbors == 0 || params.neighbors >= n {
        // knncolle requires 0 < k < n (it asserts; without asserts the C++ would return fewer
        // neighbours for some rows and qdtsne would then infer the perplexity from row 0 only).
        return Err(MapError::InvalidInput(
            "need more rows than neighbours, and at least one neighbour",
        ));
    }
    if n > u32::MAX as usize / 2 {
        return Err(MapError::InvalidInput("too many rows"));
    }
    if params.max_depth == 0 || params.max_depth > 64 {
        return Err(MapError::InvalidInput("max_depth must be 1..=64"));
    }
    if !(params.theta.is_finite()
        && params.eta.is_finite()
        && params.exaggeration_factor.is_finite())
        || !(params.start_momentum.is_finite() && params.final_momentum.is_finite())
    {
        return Err(MapError::InvalidInput("parameters must be finite"));
    }
    Ok(())
}

fn check_finite(rows: &[f32], initial: Option<&[f32]>) -> Result<(), MapError> {
    if !rows.iter().all(|v| v.is_finite()) {
        return Err(MapError::InvalidInput("rows contain NaN or infinity"));
    }
    if initial.is_some_and(|w| !w.iter().all(|v| v.is_finite())) {
        return Err(MapError::InvalidInput("initial contains NaN or infinity"));
    }
    Ok(())
}

/// The neighbours of every row (the VP-tree step alone), `params.threads` workers.
pub fn nearest_neighbors(
    rows: &[f32],
    n: usize,
    dim: usize,
    k: usize,
    threads: usize,
) -> Result<knn::NeighborList, MapError> {
    if dim == 0 || n.checked_mul(dim) != Some(rows.len()) || k == 0 || k >= n {
        return Err(MapError::InvalidInput(
            "need rows.len() == n * dim and 0 < k < n",
        ));
    }
    check_finite(rows, None)?;
    knn::neighbors(rows, n, dim, k, threads.max(1), &mut |_| true).map_err(|e| match e {
        knn::KnnStop::Cancelled => MapError::Cancelled,
        knn::KnnStop::Alloc => MapError::OutOfMemory,
    })
}

/// Neighbours and affinities: the optimiser ready for its first iteration (for callers that
/// want to watch it, like the tests that compare the state after every iteration).
pub fn prepare(
    rows: &[f32],
    n: usize,
    dim: usize,
    params: &MapParams,
) -> Result<tsne::Tsne, MapError> {
    check_shape(rows, n, dim, None, params)?;
    let lists = nearest_neighbors(rows, n, dim, params.neighbors, params.threads)?;
    tsne::initialize(lists, options(params)).map_err(|_| MapError::OutOfMemory)
}

/// The layout: `n * 2` values, `x0, y0, x1, y1, ...` (centred on the origin, not normalised).
///
/// `rows`: `n * dim` row-major. `initial`: optional warm start, `n * 2`. `control` runs on the
/// calling thread at every [`Stage`] point and returns `false` to cancel (checked before every
/// neighbour query and every iteration; between the last neighbour and the first iteration the
/// affinities are computed without a check, as in the C++).
pub fn embed(
    rows: &[f32],
    n: usize,
    dim: usize,
    initial: Option<&[f32]>,
    params: &MapParams,
    control: &mut dyn FnMut(Progress) -> bool,
) -> Result<Vec<f32>, MapError> {
    check_shape(rows, n, dim, initial, params)?;
    stop(!control(Progress {
        stage: Stage::Start,
        done: 0,
        total: 0,
    }))?;
    check_finite(rows, initial)?;
    let threads = params.threads.max(1);
    let lists =
        knn::neighbors(rows, n, dim, params.neighbors, threads, control).map_err(|e| match e {
            knn::KnnStop::Cancelled => MapError::Cancelled,
            knn::KnnStop::Alloc => MapError::OutOfMemory,
        })?;
    stop(!control(Progress {
        stage: Stage::NeighborsDone,
        done: n,
        total: n,
    }))?;
    let mut status = tsne::initialize(lists, options(params)).map_err(|_| MapError::OutOfMemory)?;
    let mut y = start_positions(n, initial, params.seed);
    for iteration in 1..=params.iterations {
        stop(!control(Progress {
            stage: Stage::Iteration,
            done: iteration - 1,
            total: params.iterations,
        }))?;
        status.run(&mut y, iteration);
    }
    stop(!control(Progress {
        stage: Stage::Done,
        done: params.iterations,
        total: params.iterations,
    }))?;
    if !y.iter().all(|v| v.is_finite()) {
        return Err(MapError::NonFinite);
    }
    Ok(y)
}

/// The fewest rows [`ljmap_embed`] takes (`ljmap.cc:12`). The app gives smaller libraries to its
/// exact layout instead (`MapEmbeddingBackend.kt`, `BarnesHutMapEmbedding.embed`).
pub const MIN_TRACKS: i32 = 61;

/// The most rows [`ljmap_embed`] takes (`ljmap.cc:12`; `BarnesHutMapEmbedding.MAX_TRACKS` in
/// `MapEmbeddingBackend.kt`). The app sends only `MIN_TRACKS..=MAX_TRACKS` rows to the native core
/// (`LibraryLayout.backendFor`); larger libraries keep the ordinary layout instead of no map.
pub const MAX_TRACKS: i32 = 3000;

/// `LjMapEmbed(rows, n, dim, initial, output, is_active, context)`: the app's entry point with
/// its exact contract. Returns 0 complete, 1 cancelled, 2 invalid input, 3 failed; `output` is
/// written only on 0. `rows` must hold at least `n * dim` values, `output` at least `n * 2`,
/// `initial` (if given) at least `n * 2`; only those prefixes are read or written.
pub fn ljmap_embed(
    rows: &[f32],
    n: i32,
    dim: i32,
    initial: Option<&[f32]>,
    output: &mut [f32],
    is_active: Option<&mut dyn FnMut() -> bool>,
) -> i32 {
    if !(MIN_TRACKS..=MAX_TRACKS).contains(&n) || !(1..=50).contains(&dim) {
        return 2;
    }
    let (n, dim) = (n as usize, dim as usize);
    if rows.len() < n * dim || output.len() < n * 2 || initial.is_some_and(|w| w.len() < n * 2) {
        return 2;
    }
    let mut is_active = is_active;
    let mut control = |_: Progress| is_active.as_mut().is_none_or(|f| f());
    let initial = initial.map(|w| &w[..n * 2]);
    match embed(
        &rows[..n * dim],
        n,
        dim,
        initial,
        &MapParams::default(),
        &mut control,
    ) {
        Ok(y) => {
            output[..n * 2].copy_from_slice(&y);
            0
        }
        Err(e) => e.status(),
    }
}

/// Peak heap estimate in bytes for [`embed`] with `n` rows of `dim` values and `k` neighbours
/// (`threads` adds one `f32` per row). Linear in `n`: the VP-tree phase holds a copy of the rows
/// (`4·n·dim`) plus `8·n` items and `16·n` nodes; the optimiser phase holds the neighbour lists
/// (after symmetrization between `k` and `2k` entries of 8 bytes, capacity up to twice that),
/// five `2·n` `f32` vectors and the quadtree (`2·n` nodes reserved; budgeted as `3·n`, as
/// crowded points add internal nodes). Measured peak RSS of the whole CLI process (input matrix
/// included) was 18.6 MB at 10k rows and 88.7 MB at 50k rows (dim 50); this estimate gives
/// 13 MB and 65 MB for the crate's own working set.
pub fn working_bytes(n: usize, dim: usize, k: usize, threads: usize) -> usize {
    let lists = n * (24 + 2 * k * 8);
    let knn = 4 * n * dim + 8 * n + 16 * n + 4 * n + lists / 2;
    let optimiser = lists
        + 5 * 8 * n
        + 3 * n * tsne::sptree::NODE_BYTES
        + 3 * 8 * n
        + 4 * n * usize::from(threads > 1);
    knn.max(optimiser) + 8 * n
}
