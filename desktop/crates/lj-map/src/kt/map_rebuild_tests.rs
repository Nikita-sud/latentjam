// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `MapRebuildResumeTest.kt`, `MapWorkBudgetTest.kt` and the layout half of `MapPageCacheTest.kt`
//! (`composeApp/src/commonTest/.../app`). The page half of `MapPageCacheTest` (dots, statistics,
//! labels, region membership: `MapPageCache.page`) is presentation and is not ported.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use super::super::library_layout::EXACT_MAX_TRACKS;
use super::*;

// ------------------------------------------------------------------ MapRebuildResumeTest.kt

/// The settings' persisted request time.
struct Persisted {
    stored: i64,
    writes: usize,
}

impl RequestTimeStore for Persisted {
    fn persisted(&mut self) -> i64 {
        self.stored
    }
    fn persist(&mut self, epoch_ms: i64) {
        self.stored = epoch_ms;
        self.writes += 1;
    }
}

fn no_settings() -> Persisted {
    Persisted {
        stored: 0,
        writes: 0,
    }
}

fn resume(
    rebuild: &mut MapRebuildRequests,
    layout: Option<(usize, bool)>,
    identity_pending: usize,
    enabled: bool,
) -> usize {
    let mut scheduled = 0;
    rebuild.resume_pending::<()>(
        1_000,
        enabled,
        &mut || Ok(layout),
        &mut || Ok(identity_pending),
        &mut || scheduled += 1,
        &mut no_settings(),
    );
    scheduled
}

#[test]
fn a_refreshed_map_owed_a_rebuild_is_enqueued_again_at_start() {
    let mut rebuild = MapRebuildRequests::default();
    assert_eq!(1, resume(&mut rebuild, Some((120, false)), 0, true));
}

#[test]
fn a_stale_map_is_enqueued_again_and_keeps_its_marker() {
    let mut rebuild = MapRebuildRequests::default();
    assert_eq!(1, resume(&mut rebuild, Some((0, true)), 0, true));
    assert!(rebuild.stale());
    rebuild.built_in_page::<()>(Ok(0), &mut no_settings());
    assert!(!rebuild.stale());
}

#[test]
fn regions_alone_with_pending_tracks_are_enqueued_again() {
    let mut rebuild = MapRebuildRequests::default();
    assert_eq!(1, resume(&mut rebuild, None, 7, true));
}

#[test]
fn nothing_owed_or_the_flag_off_enqueues_nothing() {
    let mut rebuild = MapRebuildRequests::default();
    assert_eq!(0, resume(&mut rebuild, Some((0, false)), 0, true));
    assert_eq!(0, resume(&mut rebuild, None, 0, true));
    assert_eq!(0, resume(&mut rebuild, Some((120, true)), 3, false));
}

#[test]
fn an_unreadable_state_is_treated_as_nothing_owed() {
    let mut rebuild = MapRebuildRequests::default();
    let mut scheduled = 0;
    let asked = rebuild.resume_pending(
        1_000,
        true,
        &mut || Err("corrupt"),
        &mut || Err("corrupt"),
        &mut || scheduled += 1,
        &mut no_settings(),
    );
    assert!(!asked);
    assert_eq!(0, scheduled);
}

#[test]
fn the_first_request_time_is_kept_across_processes_and_a_future_one_restarts_the_day() {
    let mut rebuild = MapRebuildRequests::default();
    let mut settings = Persisted {
        stored: 1_000,
        writes: 0,
    };
    rebuild.requested(false, 90_000_000, &mut || {}, &mut settings, true);
    assert_eq!(1_000, settings.stored);
    assert_eq!(0, settings.writes);
    assert_eq!(1_000, rebuild.requested_at_ms());
    let mut quiet = no_settings();
    rebuild.built_in_page::<()>(Ok(0), &mut quiet);
    settings.stored = 5_000_000_000_000;
    rebuild.requested(false, 90_000_000, &mut || {}, &mut settings, true);
    assert_eq!(90_000_000, settings.stored);
    assert_eq!(1, settings.writes);
}

#[test]
fn a_run_with_a_request_meanwhile_runs_again_and_a_done_bumps_the_revision() {
    // Not a Kotlin test: `MapRebuild.run`'s settlement and the fallback's condition.
    let mut rebuild = MapRebuildRequests::default();
    let mut settings = no_settings();
    rebuild.requested(true, 1_000, &mut || {}, &mut settings, true);
    let start = rebuild.run_started();
    rebuild.requested(false, 2_000, &mut || {}, &mut settings, true);
    assert_eq!(
        MapRebuildOutcome::Again,
        rebuild.run_finished(MapRebuildOutcome::Done, start, &mut settings)
    );
    assert_eq!(1, rebuild.revision());
    assert!(rebuild.stale());
    assert!(!rebuild.fallback_due(1_000 + FALLBACK_AFTER_MS - 1, true));
    assert!(!rebuild.fallback_due(1_000 + FALLBACK_AFTER_MS, false));
    assert!(rebuild.fallback_due(1_000 + FALLBACK_AFTER_MS, true));
    assert_eq!("fallback#1", rebuild.next_fallback());
    let start = rebuild.run_started();
    assert_eq!(
        MapRebuildOutcome::Done,
        rebuild.run_finished(MapRebuildOutcome::Done, start, &mut settings)
    );
    assert_eq!(2, rebuild.revision());
    assert!(!rebuild.stale());
    assert_eq!(0, rebuild.requested_at_ms());
    assert_eq!(
        MapRebuildOutcome::NotReady,
        rebuild.run_finished(MapRebuildOutcome::NotReady, start, &mut settings)
    );
}

#[test]
fn the_rebuild_gate_follows_the_kotlin_order() {
    // Not a Kotlin test (the Kotlin `rebuild` reads the app graph): the same checks, in order.
    let ready = RebuildInputs {
        refresh_enabled: true,
        smart_enabled: true,
        engine_ready: true,
        layout: Some((3, false)),
        scanned: 10,
        coverage: Some(10),
        ..RebuildInputs::default()
    };
    assert_eq!(Ok(()), rebuild_gate(&ready));
    use MapRebuildOutcome::{NotNeeded, NotReady};
    let gate = |change: &dyn Fn(&mut RebuildInputs)| {
        let mut inputs = ready;
        change(&mut inputs);
        rebuild_gate(&inputs)
    };
    assert_eq!(Err(NotNeeded), gate(&|i| i.refresh_enabled = false));
    assert_eq!(Err(NotReady), gate(&|i| i.smart_enabled = false));
    assert_eq!(Err(NotReady), gate(&|i| i.indexing_running = true));
    assert_eq!(Err(NotReady), gate(&|i| i.engine_ready = false));
    assert_eq!(Err(NotNeeded), gate(&|i| i.layout = Some((0, false))));
    assert_eq!(
        Ok(()),
        gate(&|i| {
            i.layout = None;
            i.identity_pending = 2
        })
    );
    assert_eq!(Err(NotNeeded), gate(&|i| i.scanned = 0));
    assert_eq!(Err(NotReady), gate(&|i| i.missing_audio = 1));
    assert_eq!(Err(NotReady), gate(&|i| i.coverage = None));
    assert_eq!(Err(NotNeeded), gate(&|i| i.coverage = Some(MAX_TRACKS + 1)));
    assert_eq!(
        "tsne-p20-pca50-v2|AUDIO_AND_METADATA|1344|refresh-v2",
        refresh_input_version(LibraryVectorSource::AudioAndMetadata, 1344)
    );
}

// ------------------------------------------------------------------ MapWorkBudgetTest.kt

#[test]
fn a_reading_that_fits_is_returned_without_a_collection() {
    let mut collections = 0;
    let bytes = map_work_bytes(100, &mut || 150, &mut || collections += 1);
    assert_eq!(150, bytes);
    assert_eq!(0, collections);
}

#[test]
fn a_short_reading_is_taken_again_after_one_collection() {
    let mut readings = std::collections::VecDeque::from([80i64, 120]);
    let mut collections = 0;
    let bytes = map_work_bytes(100, &mut || readings.pop_front().unwrap(), &mut || {
        collections += 1
    });
    assert_eq!(120, bytes);
    assert_eq!(1, collections);
    assert!(readings.is_empty());
}

// ------------------------------------------------------------------ MapPageCacheTest.kt (layout)

fn ab() -> Vec<String> {
    vec!["a".to_string(), "b".to_string()]
}

fn stored(fingerprint: i64, ids: &[String]) -> StoredLibraryLayout {
    StoredLibraryLayout {
        positions: ids.iter().map(|id| (id.clone(), [0.2, 0.4])).collect(),
        fingerprint: Some(fingerprint),
    }
}

fn missing() -> StoredLibraryLayout {
    StoredLibraryLayout::default()
}

type Got = Result<Option<Arc<StoredLibraryLayout>>, &'static str>;

fn layout(
    cache: &mut MapLayoutCache,
    ids: &[String],
    fingerprint: i64,
    mut load: impl FnMut() -> Result<StoredLibraryLayout, &'static str>,
    mut compute: impl FnMut(&StoredLibraryLayout) -> Result<Option<StoredLibraryLayout>, &'static str>,
) -> Got {
    cache.layout(
        ids,
        fingerprint,
        &mut load,
        &mut compute,
        Duration::ZERO,
        None,
        0,
    )
}

fn no_recompute(_: &StoredLibraryLayout) -> Result<Option<StoredLibraryLayout>, &'static str> {
    Err("No recompute")
}

#[test]
fn warm_return_reads_neither_disk_nor_history_and_retains_render_caches() {
    let mut cache = MapLayoutCache::default();
    let mut loads = 0;
    let mut first: Option<Arc<StoredLibraryLayout>> = None;
    for _ in 0..3 {
        let geometry = layout(
            &mut cache,
            &ab(),
            10,
            || {
                loads += 1;
                Ok(stored(10, &ab()))
            },
            no_recompute,
        )
        .unwrap()
        .unwrap();
        if let Some(first) = &first {
            assert!(Arc::ptr_eq(first, &geometry));
        }
        first = Some(geometry);
    }
    assert_eq!(1, loads);
}

#[test]
fn same_ids_with_changed_vectors_recompute_and_then_reuse_new_layout() {
    let mut cache = MapLayoutCache::default();
    let old = layout(
        &mut cache,
        &ab(),
        10,
        || Ok(stored(10, &ab())),
        no_recompute,
    )
    .unwrap()
    .unwrap();
    let mut builds = 0;
    let new = layout(
        &mut cache,
        &ab(),
        11,
        || Ok((*old).clone()),
        |previous| {
            assert!(std::ptr::eq(&*old, previous));
            builds += 1;
            Ok(Some(stored(11, &ab())))
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(Some(11), new.fingerprint);
    let again = layout(&mut cache, &ab(), 11, || Err("No read"), no_recompute)
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(&new, &again));
    assert_eq!(1, builds);
}

#[test]
fn deleted_tracks_do_not_survive_in_cached_positions() {
    let mut cache = MapLayoutCache::default();
    let old = layout(
        &mut cache,
        &ab(),
        10,
        || Ok(stored(10, &ab())),
        no_recompute,
    )
    .unwrap()
    .unwrap();
    let only_a = vec!["a".to_string()];
    let new = layout(
        &mut cache,
        &only_a,
        12,
        || Ok((*old).clone()),
        |_| Ok(Some(stored(12, &only_a))),
    )
    .unwrap()
    .unwrap();
    assert_eq!(1, new.positions.len());
    assert!(new.positions.contains_key("a"));
}

#[test]
fn failed_disk_save_still_permits_a_warm_in_memory_return() {
    let mut cache = MapLayoutCache::default();
    let computed = layout(
        &mut cache,
        &ab(),
        10,
        || Ok(missing()),
        |_| Ok(Some(stored(10, &ab()))),
    )
    .unwrap()
    .unwrap();
    let again = layout(
        &mut cache,
        &ab(),
        10,
        || Err("Disk remains empty"),
        no_recompute,
    )
    .unwrap()
    .unwrap();
    assert!(Arc::ptr_eq(&computed, &again));
}

#[test]
fn cancelled_or_mismatched_builds_never_poison_the_cache() {
    let mut cache = MapLayoutCache::default();
    assert_eq!(
        Err("cancelled"),
        layout(
            &mut cache,
            &ab(),
            10,
            || Ok(missing()),
            |_| Err("cancelled")
        )
        .map(|_| ())
    );
    assert!(layout(
        &mut cache,
        &ab(),
        10,
        || Ok(missing()),
        |_| Ok(Some(stored(11, &ab())))
    )
    .unwrap()
    .is_none());
    let built = layout(
        &mut cache,
        &ab(),
        10,
        || Ok(missing()),
        |_| Ok(Some(stored(10, &ab()))),
    )
    .unwrap()
    .unwrap();
    assert_eq!(Some(10), built.fingerprint);
}

#[test]
fn a_recently_computed_layout_is_shown_again_while_the_vectors_move() {
    let clock = Rc::new(Cell::new(Duration::ZERO));
    let shared = Arc::new(Mutex::new(Duration::ZERO));
    let reader = Arc::clone(&shared);
    let mut cache = MapLayoutCache::with_clock(Box::new(move || *reader.lock().unwrap()));
    let advance = |by: Duration| {
        clock.set(clock.get() + by);
        *shared.lock().unwrap() = clock.get();
    };
    let window = Duration::from_secs(5 * 60);
    let minute = Duration::from_secs(60);
    let mut computes = 0i64;
    let get = |cache: &mut MapLayoutCache,
               ids: &[String],
               fingerprint: i64,
               result: Option<i64>,
               source: Option<&str>,
               computes: &mut i64| {
        cache
            .layout::<&'static str>(
                ids,
                fingerprint,
                &mut || Ok(missing()),
                &mut |_| {
                    *computes += 1;
                    Ok(result.map(|f| stored(f, ids)))
                },
                window,
                source,
                0,
            )
            .unwrap()
    };
    let first = get(&mut cache, &ab(), 11, Some(11), None, &mut computes).unwrap();
    advance(minute);
    let shown = get(&mut cache, &ab(), 99, Some(99), None, &mut computes).unwrap();
    assert!(Arc::ptr_eq(&first, &shown));
    assert_eq!(1, computes);
    advance(window);
    get(&mut cache, &ab(), 12, Some(12), None, &mut computes);
    assert_eq!(2, computes);
    assert!(get(
        &mut cache,
        &["a".to_string()],
        13,
        None,
        None,
        &mut computes
    )
    .is_none());
    assert_eq!(3, computes);
    let metadata = get(
        &mut cache,
        &ab(),
        14,
        Some(14),
        Some("metadata"),
        &mut computes,
    )
    .unwrap();
    advance(minute);
    let again = get(
        &mut cache,
        &ab(),
        15,
        Some(15),
        Some("metadata"),
        &mut computes,
    )
    .unwrap();
    assert!(Arc::ptr_eq(&metadata, &again));
    let before = computes;
    get(
        &mut cache,
        &ab(),
        16,
        Some(16),
        Some("fused"),
        &mut computes,
    );
    assert_eq!(before + 1, computes);
}

#[test]
fn a_background_rebuild_revision_reloads_the_layout_from_disk() {
    let mut cache = MapLayoutCache::default();
    let warm = layout(
        &mut cache,
        &ab(),
        20,
        || Ok(stored(20, &ab())),
        no_recompute,
    )
    .unwrap()
    .unwrap();
    let again = layout(&mut cache, &ab(), 20, || Err("No read"), no_recompute)
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(&warm, &again));
    let rebuilt = StoredLibraryLayout {
        positions: ab().into_iter().map(|id| (id, [0.7, 0.1])).collect(),
        fingerprint: Some(20),
    };
    let swapped = cache
        .layout(
            &ab(),
            20,
            &mut || Ok(rebuilt.clone()),
            &mut no_recompute,
            Duration::ZERO,
            None,
            1,
        )
        .unwrap()
        .unwrap();
    assert_eq!(rebuilt, *swapped);
    let kept = cache
        .layout(
            &ab(),
            20,
            &mut || Err("No read"),
            &mut no_recompute,
            Duration::ZERO,
            None,
            1,
        )
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(&swapped, &kept));
}

/// The layout a recompute starts from: one shown at revision 0, `disk` stored since, then the
/// library changed.
fn warm_start(ids: &[String], disk: &StoredLibraryLayout, revision: u64) -> StoredLibraryLayout {
    let mut cache = MapLayoutCache::default();
    layout(&mut cache, ids, 10, || Ok(stored(10, ids)), no_recompute)
        .unwrap()
        .unwrap();
    let mut start: Option<StoredLibraryLayout> = None;
    let mut load = || -> Result<StoredLibraryLayout, &'static str> { Ok(disk.clone()) };
    cache
        .layout(
            ids,
            30,
            &mut load,
            &mut |previous: &StoredLibraryLayout| {
                start = Some(previous.clone());
                Ok(Some(stored(30, ids)))
            },
            Duration::ZERO,
            None,
            revision,
        )
        .unwrap()
        .unwrap();
    start.expect("a recompute")
}

/// A library one track past the exact layout, and the layout a rebuild stored for it.
fn rebuilt_library() -> (Vec<String>, StoredLibraryLayout) {
    let ids: Vec<String> = (0..=EXACT_MAX_TRACKS).map(|i| format!("t{i}")).collect();
    let rebuilt = StoredLibraryLayout {
        positions: ids.iter().map(|id| (id.clone(), [0.7, 0.1])).collect(),
        fingerprint: Some(20),
    };
    (ids, rebuilt)
}

#[test]
fn a_library_changed_after_a_background_rebuild_starts_from_the_rebuilt_layout() {
    let (ids, rebuilt) = rebuilt_library();
    assert!(warm_start(&ids, &rebuilt, 1) == rebuilt);
}

#[test]
fn without_a_rebuilt_layout_to_start_from_the_one_in_memory_is_kept() {
    let (ids, other) = rebuilt_library();
    // No rebuild ran: the disk may only be behind, after a failed save.
    assert_eq!(Some(10), warm_start(&ids, &other, 0).fingerprint);
    // A rebuild ran, and its layout cannot be read.
    assert_eq!(Some(10), warm_start(&ids, &missing(), 1).fingerprint);
    // A library small enough for the exact layout has no refresh state its start would have to
    // match.
    assert_eq!(
        Some(10),
        warm_start(&ab(), &stored(20, &ab()), 1).fingerprint
    );
}

#[test]
fn the_page_follow_up_matches_the_app() {
    // Not a Kotlin test: AppMapPage's handling of a refresh-path result.
    let result = |refreshed, changed, stale| MapLayoutResult {
        points: Vec::new(),
        snapshot: None,
        refreshed,
        changed_since_full: changed,
        stale,
    };
    assert_eq!(
        PageFollowUp::BuiltInPage,
        after_page_layout(&result(false, 0, false))
    );
    assert_eq!(
        PageFollowUp::None,
        after_page_layout(&result(true, 0, false))
    );
    assert_eq!(
        PageFollowUp::Requested { stale: false },
        after_page_layout(&result(true, 3, false))
    );
    assert_eq!(
        PageFollowUp::Requested { stale: true },
        after_page_layout(&result(true, 0, true))
    );
    let stored = stored_from_points(
        &[super::super::library_layout::LayoutPoint {
            track_id: "a".into(),
            x: 0.1,
            y: 0.2,
        }],
        5,
    );
    assert_eq!(Some(5), stored.fingerprint);
}
