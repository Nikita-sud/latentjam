// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The app's pure decision logic around the Map layout, without UI or platform calls:
//!
//! - `MapRebuild.kt` (`composeApp/.../app`): when the deferred full rebuild is owed, asked for,
//!   due as an in-app fallback, and how a run's outcome is settled ([`MapRebuildRequests`],
//!   [`pending_work`], [`rebuild_gate`]);
//! - `MapRefreshFlag.kt`: the refresh state's input identity ([`refresh_input_version`]);
//! - `MapWorkBudget.kt`: the free-memory reading with one collection ([`map_work_bytes`]);
//! - `MapPageCache.kt`'s `layout`: which layout the Map page shows without recomputing
//!   ([`MapLayoutCache`]);
//! - `AppMapPage.kt`: what a page build asks of the rebuild afterwards ([`after_page_layout`]).
//!
//! Persistence and scheduling are the caller's: they come in as closures, as the Kotlin's test
//! seams do.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::library_layout::{cache_version, covers_positions, StoredLibraryLayout, MAX_TRACKS};
use super::library_layout_refresh::{refreshable, MapLayoutResult};
use super::library_vector_fusion::LibraryVectorSource;

/// `MapRefreshFlag.DEFAULT`: the Map refreshes small library changes (on since 0.9.3).
pub const MAP_REFRESH_ENABLED: bool = true;

/// `MapRefreshFlag.inputVersion(source, dim)`: the identity of the inputs a stored refresh state
/// was built from; any difference rebuilds.
pub fn refresh_input_version(source: LibraryVectorSource, dim: usize) -> String {
    format!("{}|{}|{dim}|refresh-v2", cache_version(), source.name())
}

/// `MapRebuild.Outcome`. `Again`: the run finished, but a request arrived meanwhile that it may
/// not have seen; run once more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapRebuildOutcome {
    Done,
    NotNeeded,
    NotReady,
    Cancelled,
    Failed,
    Again,
}

/// `MapRebuild.FALLBACK_AFTER_MS`: a request this old runs in-app on external power.
pub const FALLBACK_AFTER_MS: i64 = 24 * 60 * 60 * 1000;

/// `MapRebuild.pendingWork`: whether the stored state still asks for a rebuild (changes since the
/// last full build, a stale map, or regions waiting for their identity).
pub fn pending_work(
    layout_changed_since_full: Option<usize>,
    layout_stale: Option<bool>,
    identity_pending: usize,
) -> bool {
    layout_changed_since_full.unwrap_or(0) > 0 || layout_stale == Some(true) || identity_pending > 0
}

/// The persisted request time (`AppSettings.read/writeMapRebuildRequestedAtMs`).
pub trait RequestTimeStore {
    /// The stored time in epoch ms, 0 when none (or unreadable).
    fn persisted(&mut self) -> i64;
    /// Stores `epoch_ms` (0 clears it); failures are ignored, as the Kotlin's `runCatching`.
    fn persist(&mut self, epoch_ms: i64);
}

/// `MapRebuild`'s process state: what is waiting, the stale marker, the revision the page caches
/// compare.
#[derive(Clone, Debug, Default)]
pub struct MapRebuildRequests {
    /// `requestedAtMs`: when a rebuild was first asked for and has not run since; 0 when none.
    requested_at_ms: i64,
    /// `requests`: bumped by every new request.
    requests: u64,
    /// `stale`: the Map shows a refreshed layout that should be rebuilt.
    stale: bool,
    /// `revision`: bumped after each completed rebuild.
    revision: u64,
    /// `fallbackRuns`.
    fallback_runs: u32,
}

impl MapRebuildRequests {
    /// `MapRebuild.stale`.
    pub fn stale(&self) -> bool {
        self.stale
    }

    /// `MapRebuild.revision`.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// `requestedAtMs` (0: nothing waiting).
    pub fn requested_at_ms(&self) -> i64 {
        self.requested_at_ms
    }

    /// `fallbackRuns`.
    pub fn fallback_runs(&self) -> u32 {
        self.fallback_runs
    }

    /// `MapRebuild.requested`: after a refresh that leaves work for the rebuild. `new_work` false
    /// is a re-read of what is already stored, which must not make a running rebuild run again.
    /// The first request time survives processes; a stored time in the future is a changed clock
    /// and restarts the day.
    pub fn requested(
        &mut self,
        stale: bool,
        now_ms: i64,
        schedule: &mut dyn FnMut(),
        store: &mut dyn RequestTimeStore,
        new_work: bool,
    ) {
        if new_work {
            self.requests += 1;
        }
        if stale {
            self.stale = true;
        }
        if self.requested_at_ms == 0 {
            let persisted = store.persisted();
            let earlier = (1..=now_ms).contains(&persisted).then_some(persisted);
            self.requested_at_ms = earlier.unwrap_or(now_ms);
            if earlier.is_none() {
                store.persist(now_ms);
            }
        }
        schedule();
    }

    fn nothing_waiting(&mut self, store: &mut dyn RequestTimeStore) {
        self.stale = false;
        self.requested_at_ms = 0;
        store.persist(0);
    }

    /// `MapRebuild.resumePending`: once per process start, a rebuild the stored state still asks
    /// for is enqueued again (queued work does not survive a reboot). `read_layout` gives the
    /// stored refresh state's `(changedSinceFull, stale)`; an error from either reader counts as
    /// nothing owed. Returns whether it asked.
    pub fn resume_pending<E>(
        &mut self,
        now_ms: i64,
        enabled: bool,
        read_layout: &mut dyn FnMut() -> Result<Option<(usize, bool)>, E>,
        read_identity_pending: &mut dyn FnMut() -> Result<usize, E>,
        schedule: &mut dyn FnMut(),
        store: &mut dyn RequestTimeStore,
    ) -> bool {
        if !enabled {
            return false;
        }
        let layout = read_layout().ok().flatten();
        let identity = read_identity_pending().unwrap_or(0);
        if !pending_work(layout.map(|l| l.0), layout.map(|l| l.1), identity) {
            return false;
        }
        let stale = layout.is_some_and(|l| l.1);
        self.requested(stale, now_ms, schedule, store, false);
        true
    }

    /// `MapRebuild.builtInPage`: after a full build in the page itself the layout owes nothing;
    /// regions still waiting for their identity keep the request (and the fallback's day).
    pub fn built_in_page<E>(
        &mut self,
        identity_pending: Result<usize, E>,
        store: &mut dyn RequestTimeStore,
    ) {
        if identity_pending.unwrap_or(0) > 0 {
            self.stale = false;
        } else {
            self.nothing_waiting(store);
        }
    }

    /// `MapRebuild.fallbackDue`: a request older than [`FALLBACK_AFTER_MS`], on external power.
    pub fn fallback_due(&self, now_ms: i64, on_external_power: bool) -> bool {
        self.requested_at_ms != 0
            && now_ms - self.requested_at_ms >= FALLBACK_AFTER_MS
            && on_external_power
    }

    /// `launchFallback`'s count: the trigger name of the next fallback run (`fallback#N`).
    pub fn next_fallback(&mut self) -> String {
        self.fallback_runs += 1;
        format!("fallback#{}", self.fallback_runs)
    }

    /// The request count a run starts from (`requestsAtStart`).
    pub fn run_started(&self) -> u64 {
        self.requests
    }

    /// `MapRebuild.run`'s settlement: a `Done` bumps the revision; a `Done` or `NotNeeded` clears
    /// what is waiting unless a request arrived while the run went (then `Again`).
    pub fn run_finished(
        &mut self,
        outcome: MapRebuildOutcome,
        requests_at_start: u64,
        store: &mut dyn RequestTimeStore,
    ) -> MapRebuildOutcome {
        if outcome == MapRebuildOutcome::Done {
            self.revision += 1;
        }
        if outcome == MapRebuildOutcome::Done || outcome == MapRebuildOutcome::NotNeeded {
            if self.requests == requests_at_start {
                self.nothing_waiting(store);
            } else {
                return MapRebuildOutcome::Again;
            }
        }
        outcome
    }
}

/// What `MapRebuild.rebuild` checks before it builds anything, in its order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RebuildInputs {
    /// `MapRefreshFlag.enabled`.
    pub refresh_enabled: bool,
    /// The master SMART switch.
    pub smart_enabled: bool,
    /// An analysis is running.
    pub indexing_running: bool,
    /// The engine initialized.
    pub engine_ready: bool,
    /// The stored refresh state's `(changedSinceFull, stale)`, `None` when absent/unreadable.
    pub layout: Option<(usize, bool)>,
    /// Regions waiting for their identity.
    pub identity_pending: usize,
    /// Tracks in the scan.
    pub scanned: usize,
    /// Scanned tracks (minus those the retry ledger holds back) still without an audio vector.
    pub missing_audio: usize,
    /// The library mix coverage's size, `None` when there is none.
    pub coverage: Option<usize>,
}

/// `MapRebuild.rebuild`'s gate: `Err(outcome)` when the run ends before building (`NotNeeded`
/// for nothing owed, an empty scan or a library above `MAX_TRACKS`; `NotReady` for SMART off, a
/// running analysis, an engine that did not start, missing audio or no coverage), `Ok` to build.
pub fn rebuild_gate(inputs: &RebuildInputs) -> Result<(), MapRebuildOutcome> {
    use MapRebuildOutcome::{NotNeeded, NotReady};
    if !inputs.refresh_enabled {
        return Err(NotNeeded);
    }
    if !inputs.smart_enabled || inputs.indexing_running || !inputs.engine_ready {
        return Err(NotReady);
    }
    let layout = inputs.layout;
    if !pending_work(
        layout.map(|l| l.0),
        layout.map(|l| l.1),
        inputs.identity_pending,
    ) {
        return Err(NotNeeded);
    }
    if inputs.scanned == 0 {
        return Err(NotNeeded);
    }
    if inputs.missing_audio > 0 {
        return Err(NotReady);
    }
    match inputs.coverage {
        None => Err(NotReady),
        Some(size) if size > MAX_TRACKS => Err(NotNeeded),
        Some(_) => Ok(()),
    }
}

/// What a page build asks of the rebuild afterwards (`AppMapPage.kt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageFollowUp {
    /// A full build: `MapRebuild.builtInPage()`.
    BuiltInPage,
    /// A refresh that left work: `MapRebuild.requested(stale, now)`.
    Requested { stale: bool },
    /// Nothing.
    None,
}

/// `AppMapPage.kt`'s handling of a refresh-path result.
pub fn after_page_layout(result: &MapLayoutResult) -> PageFollowUp {
    if !result.refreshed {
        PageFollowUp::BuiltInPage
    } else if result.stale || result.changed_since_full > 0 {
        PageFollowUp::Requested {
            stale: result.stale,
        }
    } else {
        PageFollowUp::None
    }
}

/// `mapWorkBytes`: the free map work bytes, read again after one collection when the first
/// reading falls short of `required`.
pub fn map_work_bytes(
    required: i64,
    available: &mut dyn FnMut() -> i64,
    collect: &mut dyn FnMut(),
) -> i64 {
    let first = available();
    if first >= required {
        return first;
    }
    collect();
    available()
}

/// `mapWorkFits`.
pub fn map_work_fits(
    required: i64,
    available: &mut dyn FnMut() -> i64,
    collect: &mut dyn FnMut(),
) -> bool {
    map_work_bytes(required, available, collect) >= required
}

/// `MapPageCache`'s layout half: one library layout in memory, so a warm return reads neither
/// disk nor recomputes. Layouts are shared (`Arc`), so a caller can tell a reused one.
pub struct MapLayoutCache {
    clock: Box<dyn Fn() -> Duration + Send>,
    stored: Option<Arc<StoredLibraryLayout>>,
    /// When `stored` was computed here, and from which vectors; `None` when it came from disk.
    computed_at: Option<Duration>,
    computed_source: Option<String>,
    /// The rebuild revision `stored` belongs to.
    stored_revision: u64,
}

impl Default for MapLayoutCache {
    fn default() -> MapLayoutCache {
        let origin = Instant::now();
        MapLayoutCache::with_clock(Box::new(move || origin.elapsed()))
    }
}

impl MapLayoutCache {
    /// A cache reading the monotonic time from `clock` (`TimeSource`).
    pub fn with_clock(clock: Box<dyn Fn() -> Duration + Send>) -> MapLayoutCache {
        MapLayoutCache {
            clock,
            stored: None,
            computed_at: None,
            computed_source: None,
            stored_revision: 0,
        }
    }

    /// `MapPageCache.layout`: the layout to draw for `track_ids` and `fingerprint`, from memory,
    /// then `load` (disk), then `compute(warm start)`. A computed layout is kept only when it
    /// matches; `Ok(None)` when it does not (or `compute` gave none); `Err` passes a failure or a
    /// cancellation through without touching the cache.
    ///
    /// `reuse_recent_for`: a layout computed here less than this long ago for the same tracks and
    /// `source` is shown again although the vectors moved (while an analysis runs). `revision`:
    /// `MapRebuild.revision`; a newer one means disk holds a newer layout.
    #[allow(clippy::too_many_arguments)]
    pub fn layout<E>(
        &mut self,
        track_ids: &[String],
        fingerprint: i64,
        load: &mut dyn FnMut() -> Result<StoredLibraryLayout, E>,
        compute: &mut dyn FnMut(&StoredLibraryLayout) -> Result<Option<StoredLibraryLayout>, E>,
        reuse_recent_for: Duration,
        source: Option<&str>,
        revision: u64,
    ) -> Result<Option<Arc<StoredLibraryLayout>>, E> {
        let matches = |layout: &StoredLibraryLayout| {
            layout.fingerprint == Some(fingerprint)
                && covers_positions(&layout.positions, track_ids)
        };
        let current = self.stored_revision == revision;
        if let Some(stored) = &self.stored {
            if current && matches(stored) {
                return Ok(Some(Arc::clone(stored)));
            }
        }
        let now = (self.clock)();
        let recent = current
            && self
                .computed_at
                .is_some_and(|at| now.saturating_sub(at) < reuse_recent_for)
            && self.computed_source.as_deref() == source;
        if let Some(stored) = &self.stored {
            if recent
                && stored.positions.len() == track_ids.len()
                && covers_positions(&stored.positions, track_ids)
            {
                return Ok(Some(Arc::clone(stored)));
            }
        }
        let disk = load()?;
        if matches(&disk) {
            let disk = Arc::new(disk);
            self.stored = Some(Arc::clone(&disk));
            self.stored_revision = revision;
            self.computed_at = None;
            return Ok(Some(disk));
        }
        // Prefer the last valid in-memory coordinates as the warm start (a disk save may have
        // failed). After a background rebuild memory is the older of the two, and the refresh
        // state on disk belongs to the rebuilt layout: started from memory, a refresh put the old
        // picture back and left songs the rebuild had placed at the centre. Only a library that
        // can be refreshed has such a state. Never cache a partial or mismatched layout.
        let rebuilt = !current && !disk.positions.is_empty() && refreshable(track_ids.len());
        let warm = match self.stored.as_deref() {
            Some(stored) if !rebuilt => stored,
            _ => &disk,
        };
        let Some(built) = compute(warm)? else {
            return Ok(None);
        };
        if !matches(&built) {
            return Ok(None);
        }
        let built = Arc::new(built);
        self.stored = Some(Arc::clone(&built));
        self.stored_revision = revision;
        self.computed_at = Some((self.clock)());
        self.computed_source = source.map(str::to_string);
        Ok(Some(built))
    }
}

/// A [`StoredLibraryLayout`] from computed points, as the page files it under the coverage
/// fingerprint.
pub fn stored_from_points(
    points: &[super::library_layout::LayoutPoint],
    fingerprint: i64,
) -> StoredLibraryLayout {
    let positions: HashMap<String, [f32; 2]> = points
        .iter()
        .map(|p| (p.track_id.clone(), [p.x, p.y]))
        .collect();
    StoredLibraryLayout {
        positions,
        fingerprint: Some(fingerprint),
    }
}

#[cfg(test)]
#[path = "map_rebuild_tests.rs"]
mod tests;
