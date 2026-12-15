// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `LayoutRoundTripTest.kt` (`core/smart/src/commonTest/.../cluster`), test for test. Its
//! `MemoryStore` is a version and its entries, dropping non-finite rows on load as iOS does.

use super::super::library_layout::{covers, LayoutPoint};
use super::*;

#[derive(Default)]
struct MemoryStore {
    version: Option<String>,
    entries: Vec<(String, [f32; 2])>,
}

impl MemoryStore {
    fn save_layout(&mut self, points: &[LayoutPoint], fingerprint: Option<i64>) {
        self.entries = layout_entries(points, fingerprint).unwrap();
        self.version = Some(cache_version().to_string());
    }

    fn load_stored_layout(&self) -> StoredLibraryLayout {
        load_stored_layout(&mut |version| {
            (self.version.as_deref() == Some(version)).then(|| {
                self.entries
                    .iter()
                    .filter(|(_, v)| v.iter().all(|x| x.is_finite()))
                    .map(|(k, v)| (k.clone(), v.to_vec()))
                    .collect()
            })
        })
    }
}

fn ids() -> Vec<String> {
    ["a", "b", "c"].iter().map(|s| s.to_string()).collect()
}

fn points() -> Vec<LayoutPoint> {
    [("a", 0.1, 0.2), ("b", 0.3, 0.4), ("c", 0.5, 0.6)]
        .iter()
        .map(|&(id, x, y)| LayoutPoint {
            track_id: id.to_string(),
            x,
            y,
        })
        .collect()
}

#[test]
fn a_saved_layout_round_trips() {
    let mut store = MemoryStore::default();
    let fingerprint = 0x0123_4567_89ab_cdef;
    store.save_layout(&points(), Some(fingerprint));
    let loaded = store.load_stored_layout();
    assert_eq!(3, loaded.positions.len());
    assert_eq!([0.3, 0.4], loaded.positions["b"]);
    assert_eq!(Some(fingerprint), loaded.fingerprint);
    assert!(covers(&loaded, &ids(), fingerprint));
}

#[test]
fn a_changed_library_still_loads_but_does_not_cover() {
    let mut store = MemoryStore::default();
    store.save_layout(&points(), Some(17));
    let loaded = store.load_stored_layout();
    assert_eq!(3, loaded.positions.len());
    let mut more = ids();
    more.push("d".to_string());
    assert!(!covers(&loaded, &more, 17));
}

#[test]
fn a_stale_fingerprint_is_a_cache_miss_but_preserves_warm_start_positions() {
    let mut store = MemoryStore::default();
    store.save_layout(&points(), Some(17));
    let loaded = store.load_stored_layout();
    assert!(!covers(&loaded, &ids(), 18));
    let mut keys: Vec<&String> = loaded.positions.keys().collect();
    keys.sort();
    assert_eq!(ids().iter().collect::<Vec<_>>(), keys);
    assert_eq!(0.5, loaded.positions["c"][0]);
}

#[test]
fn reserved_looking_ids_and_the_largest_fingerprint_round_trip_through_finite_pairs() {
    let tricky: Vec<LayoutPoint> = [
        ("\u{0}lj-layout-meta:fingerprint", 0.1, 0.2),
        ("12:a:b:c|d", 0.3, 0.4),
        ("", 0.5, 0.6),
    ]
    .iter()
    .map(|&(id, x, y)| LayoutPoint {
        track_id: id.to_string(),
        x,
        y,
    })
    .collect();
    let mut store = MemoryStore::default();
    store.save_layout(&tricky, Some(i64::MAX));
    let loaded = store.load_stored_layout();
    let mut keys: Vec<&str> = loaded.positions.keys().map(String::as_str).collect();
    keys.sort();
    let mut expected: Vec<&str> = tricky.iter().map(|p| p.track_id.as_str()).collect();
    expected.sort();
    assert_eq!(expected, keys);
    assert_eq!(Some(i64::MAX), loaded.fingerprint);
    assert!(store
        .entries
        .iter()
        .all(|(_, v)| v.iter().all(|x| x.is_finite())));
}

#[test]
fn legacy_save_has_positions_but_no_cache_fingerprint() {
    let mut store = MemoryStore::default();
    store.save_layout(&points(), None);
    let loaded = store.load_stored_layout();
    assert_eq!(3, loaded.positions.len());
    assert_eq!(None, loaded.fingerprint);
    assert!(!covers(&loaded, &ids(), 1));
}

#[test]
fn an_empty_store_loads_empty_rather_than_failing() {
    let loaded = MemoryStore::default().load_stored_layout();
    assert!(loaded.positions.is_empty());
    assert_eq!(None, loaded.fingerprint);
}

#[test]
fn a_track_key_counts_utf16_units_like_kotlin() {
    // Not in the Kotlin test: the key's length is `String.length`, UTF-16 code units.
    assert_eq!(
        "\u{0}lj-layout-track:2:\u{1F3B5}",
        stored_track_key("\u{1F3B5}")
    );
    assert_eq!(
        Some("\u{1F3B5}"),
        real_track_id("\u{0}lj-layout-track:2:\u{1F3B5}")
    );
    assert_eq!(None, real_track_id("\u{0}lj-layout-track:4:\u{1F3B5}"));
    assert!(layout_entries(
        &[LayoutPoint {
            track_id: "x".into(),
            x: f32::NAN,
            y: 0.0
        }],
        None
    )
    .is_err());
}
