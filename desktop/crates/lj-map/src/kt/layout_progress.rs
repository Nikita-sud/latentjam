// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Progress of the Kotlin map layout (`LibraryLayout.kt` and the files it drives). The Kotlin has
//! no progress callback, only `isActive` polls; this port reports at exactly those poll points
//! (without polling), so a caller sees every stage move at the same granularity the layout can be
//! cancelled at. Reporting never changes a result.

use super::workers::Workers;

/// Which part of the layout is running.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LayoutStage {
    /// `SampledTsne.reduce`: the mean pass, the four subspace passes and the projection pass over
    /// the rows (`done` counts rows over all six passes, `total` is `6 n`).
    Reduce,
    /// `Tsne.affinities`: one row of distances and its bandwidth search.
    Affinities,
    /// `BarnesHutTsne.nearestNeighbours`: one row's exact neighbours.
    Neighbours,
    /// `BarnesHutTsne.jointProbabilities`: one row's bandwidth search.
    Bandwidths,
    /// One optimizer iteration (exact or Barnes-Hut).
    Optimize,
    /// `LibraryLayoutRefresh.refresh`: hashing and projecting the rows, then patching the lists.
    Refresh,
}

/// One progress report: `done` of `total` units of `stage`, and the whole layout's share done.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutProgress {
    pub stage: LayoutStage,
    pub done: usize,
    pub total: usize,
    /// The whole computation's share done, 0..=1: each stage's own fraction weighted by its
    /// measured share of the wall time (see `library_layout::stage_weights`).
    pub fraction: f32,
}

/// The two callbacks every long computation takes: the Kotlin `isActive` (polled exactly where the
/// Kotlin polls) and a progress sink (called at the same points, never polled).
pub struct Control<'a> {
    is_active: &'a mut dyn FnMut() -> bool,
    progress: &'a mut dyn FnMut(LayoutProgress),
    /// `(start, width)` of each stage in the overall fraction, set by the entry point.
    weights: &'static [(LayoutStage, f32, f32)],
    workers: Workers<'a>,
}

impl<'a> Control<'a> {
    /// A control over `is_active` and `progress`.
    pub fn new(
        is_active: &'a mut dyn FnMut() -> bool,
        progress: &'a mut dyn FnMut(LayoutProgress),
    ) -> Control<'a> {
        Control {
            is_active,
            progress,
            weights: &[],
            workers: Workers::ONE,
        }
    }

    /// Lets the layout use `workers` ([`Control::new`] keeps it on the calling thread). The
    /// result is the same bit for bit; `is_active` and the progress sink are still called on the
    /// calling thread only, less often when others take rows as well.
    pub fn with_workers(self, workers: Workers<'a>) -> Control<'a> {
        Control { workers, ..self }
    }

    /// The threads the layout may use.
    pub(crate) fn workers(&self) -> Workers<'a> {
        self.workers
    }

    /// The Kotlin `isActive()`.
    #[inline]
    pub fn is_active(&mut self) -> bool {
        (self.is_active)()
    }

    /// Reports `done` of `total` in `stage`.
    pub fn report(&mut self, stage: LayoutStage, done: usize, total: usize) {
        let own = if total == 0 {
            1.0
        } else {
            done as f32 / total as f32
        };
        let fraction = self
            .weights
            .iter()
            .find(|(s, _, _)| *s == stage)
            .map_or(own, |&(_, start, width)| start + width * own);
        (self.progress)(LayoutProgress {
            stage,
            done,
            total,
            fraction: fraction.clamp(0.0, 1.0),
        });
    }

    /// Sets the stage weights the overall fraction is computed from.
    pub(crate) fn set_weights(&mut self, weights: &'static [(LayoutStage, f32, f32)]) {
        self.weights = weights;
    }
}

/// A progress sink that ignores every report.
pub fn no_progress(_: LayoutProgress) {}
