// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `SearchAffinityTest.kt` (composeApp commonTest).

use lj_search::affinity::affinity;

const NOW: i64 = 1_000 * 24 * 60 * 60 * 1000;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[test]
fn affinity_is_zero_for_unplayed() {
    assert_eq!(affinity(0, NOW, NOW), 0.0);
    assert!(affinity(1, NOW, NOW) > 0.0);
}

#[test]
fn affinity_grows_with_plays() {
    assert!(affinity(50, NOW, NOW) > affinity(1, NOW, NOW));
}

#[test]
fn recency_decay_favors_recent_plays() {
    assert!(affinity(10, NOW, NOW) > affinity(10, NOW - 365 * DAY_MS, NOW));
}

#[test]
fn half_life_halves_at_thirty_days() {
    let today = affinity(10, NOW, NOW);
    let thirty_days_old = affinity(10, NOW - 30 * DAY_MS, NOW);
    assert!((thirty_days_old - today / 2.0).abs() < 1e-9);
}
