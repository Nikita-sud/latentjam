// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `MapEmbeddingBackendTest.kt` (`core/smart/src/commonTest/.../cluster`). Its three region tests
//! (`lowMemoryRegionsUseExistingBoundedFallback`, `fallbackRegionsHonorCancellationBeforeConsumingRows`,
//! `fallbackRegionsCanCancelAfterWorkHasStarted`) exercise `LibraryWorlds.discover`, which lives
//! in lj-smart; they are not ported here.

use super::super::library_layout::{self, backend_for, EXACT_MAX_TRACKS, MAX_TRACKS};
use super::super::library_vector_rows::CHUNK_ROWS;
use super::super::test_support::{with_active, with_control};
use super::map_memory_budget as budget;
use super::*;

/// `AverageLinkageClustering.MAX_TRACKS` and `MAX_LIBRARY_TRACKS` (lj-smart).
const AVERAGE_LINKAGE_MAX_TRACKS: usize = 3000;
const AVERAGE_LINKAGE_MAX_LIBRARY_TRACKS: usize = 10_000;

fn coordinates(result: MapEmbeddingResult) -> Vec<f32> {
    match result {
        MapEmbeddingResult::Complete { coordinates, .. } => coordinates,
        other => panic!("expected Complete, was {other:?}"),
    }
}

#[test]
fn small_libraries_use_exact_even_without_native_library() {
    let rows: Vec<f32> = (0..12 * 3).map(|i| (i % 7) as f32).collect();
    let exact =
        with_control(|c| coordinates(MapEmbeddingBackend::Exact.embed(&rows, 12, 3, None, c)));
    let fallback =
        with_control(|c| coordinates(MapEmbeddingBackend::BarnesHut.embed(&rows, 12, 3, None, c)));
    assert_eq!(exact, fallback);
}

#[test]
fn cancellation_has_no_coordinates_to_persist() {
    let cancelled = |backend: MapEmbeddingBackend, n: usize| {
        with_active(&mut || false, |c| {
            backend.embed(&vec![0.0; n * 3], n, 3, None, c)
        })
    };
    assert_eq!(
        MapEmbeddingResult::Cancelled,
        cancelled(MapEmbeddingBackend::Exact, 10)
    );
    assert_eq!(
        MapEmbeddingResult::Cancelled,
        cancelled(MapEmbeddingBackend::BarnesHut, 61)
    );
    assert_eq!(
        MapEmbeddingResult::Cancelled,
        cancelled(MapEmbeddingBackend::Approximate, 61)
    );
}

#[test]
fn budgets_include_optimizer_and_region_quadratic_buffers() {
    let exact = EXACT_MAX_TRACKS as i64;
    assert!(
        budget::projection_bytes(EXACT_MAX_TRACKS, 1344, false)
            > 4 * exact * (exact - 1) + 4 * exact * 1344
    );
    let n = AVERAGE_LINKAGE_MAX_TRACKS as i64;
    let row_matrices = 2 * 4 * n * 1344;
    let linkage_matrix = 8 * n * (n - 1) / 2;
    assert!(budget::region_bytes(AVERAGE_LINKAGE_MAX_TRACKS, 1344) > row_matrices + linkage_matrix);
    assert_eq!(2000, EXACT_MAX_TRACKS);
}

#[test]
fn large_library_limits_are_pinned_to_the_measured_size() {
    assert_eq!(10_000, MAX_TRACKS);
    assert_eq!(MAX_TRACKS, AVERAGE_LINKAGE_MAX_LIBRARY_TRACKS);
    assert_eq!(MapEmbeddingBackend::Exact, backend_for(EXACT_MAX_TRACKS));
    assert_eq!(
        MapEmbeddingBackend::Approximate,
        backend_for(EXACT_MAX_TRACKS + 1)
    );
    assert_eq!(MapEmbeddingBackend::Approximate, backend_for(MAX_TRACKS));
    let mib = 1024 * 1024;
    assert!((81 * mib..=100 * mib).contains(&budget::projection_bytes(10_000, 1344, false)));
    assert!((112 * mib..=140 * mib).contains(&budget::region_bytes(10_000, 1344)));
    let input = 4 * 10_000 * 1344;
    assert_eq!(
        budget::projection_bytes(10_000, 1344, false) - input,
        budget::projection_work_bytes(10_000, 1344, false)
    );
    assert_eq!(
        budget::region_bytes(10_000, 1344) - input,
        budget::region_work_bytes(10_000, 1344)
    );
    assert_eq!(93_672_704, budget::projection_bytes(10_000, 1344, false));
    assert_eq!(
        41_288_960,
        budget::projection_streamed_bytes(10_000, 1344, false)
    );
    assert_eq!(
        budget::projection_bytes(10_000, 1344, false) - input + 4 * CHUNK_ROWS as i64 * 1344,
        budget::projection_streamed_bytes(10_000, 1344, false)
    );
    assert_eq!(
        budget::projection_bytes(100, 1344, false) - 4 * 100 * 1344 + 4 * 100 * 1344,
        budget::projection_streamed_bytes(100, 1344, false)
    );
    let boundary = EXACT_MAX_TRACKS;
    assert!(
        budget::projection_bytes(boundary + 1, 1344, false)
            < budget::projection_bytes(boundary, 1344, false)
    );
    assert!(budget::region_bytes(3001, 1344) < budget::region_bytes(3000, 1344) + 40 * mib);
    let _ = library_layout::cache_version();
}
