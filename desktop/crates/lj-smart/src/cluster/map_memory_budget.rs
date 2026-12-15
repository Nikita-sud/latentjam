// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The region half of `MapMemoryBudget` (`MapEmbeddingBackend.kt`, `core/smart/.../smart/cluster`):
//! what average-linkage region discovery may allocate, which decides between it and k-means.
//! The map projection's budget belongs to the map's own port.

use super::average_linkage;
use super::track_clustering;

const RESERVE: i64 = 8 * 1024 * 1024;

/// `regionBytes(n, dim)`: the reserve, the owned rows and the hierarchy's work.
///
/// # Panics
/// When `dim` is 0.
pub fn region_bytes(n: usize, dim: usize) -> i64 {
    assert!(dim > 0);
    let (n, dim) = (n as i64, dim as i64);
    if n > average_linkage::MAX_TRACKS as i64 {
        let sample = average_linkage::MAX_TRACKS as i64;
        let width = average_linkage::PROJECTION_DIM as i64;
        let regions = n / track_clustering::MIN_CLUSTER_SIZE as i64;
        return RESERVE
            + 4 * n * dim
            + 4 * (n + dim) * width
            + 4 * sample * dim
            + 4 * sample * (sample - 1)
            + 4 * regions * dim
            + 160 * n;
    }
    RESERVE + 8 * n * dim + 4 * n * (n - 1) + 128 * n
}

/// `regionWorkBytes(n, dim)`: [`region_bytes`] without the fused input the caller already holds.
pub fn region_work_bytes(n: usize, dim: usize) -> i64 {
    region_bytes(n, dim) - 4 * n as i64 * dim as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ten_thousand_track_fused_library_is_budgeted_on_the_sampled_path() {
        // 8 MiB + 4·10⁴·1344 + 4·(10⁴+1344)·128 + 4·3000·1344 + 4·3000·2999 + 4·2500·1344 + 1.6 MB.
        let expected =
            8_388_608 + 53_760_000 + 5_808_128 + 16_128_000 + 35_988_000 + 13_440_000 + 1_600_000;
        assert_eq!(expected, region_bytes(10_000, 1344));
        assert_eq!(expected - 53_760_000, region_work_bytes(10_000, 1344));
    }

    #[test]
    fn the_exact_path_counts_its_triangle_twice_over() {
        assert_eq!(
            8_388_608 + 8 * 3000 * 1344 + 4 * 3000 * 2999 + 128 * 3000,
            region_bytes(3000, 1344)
        );
        assert_eq!(8_388_608, region_bytes(0, 1));
    }
}
