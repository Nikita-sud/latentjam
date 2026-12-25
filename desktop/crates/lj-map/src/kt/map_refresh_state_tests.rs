// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `MapRefreshStateTest.kt` (`core/smart/src/androidHostTest/.../cluster`), test for test.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::super::test_support::KotlinRandom;
use super::map_refresh_state_codec as codec;
use super::*;

fn snapshot(n: usize, dim: usize, k: usize, kk: usize, seed: i32) -> MapRefreshSnapshot {
    let mut random = KotlinRandom::new(seed);
    // The Kotlin evaluates the named arguments in their written order.
    let fingerprint = random.next_long();
    let mean: Vec<f32> = (0..dim).map(|_| random.next_float()).collect();
    let basis: Vec<f32> = (0..dim * k).map(|_| random.next_float() - 0.5).collect();
    let reduced: Vec<f32> = (0..n * k).map(|_| random.next_float()).collect();
    let neighbour_ids: Vec<i32> = (0..n * kk)
        .map(|_| random.next_int_until(n as i32))
        .collect();
    let hashes: Vec<i64> = (0..n).map(|_| random.next_long()).collect();
    MapRefreshSnapshot::new(
        "layout-v|audio-v|text-v".into(),
        LibraryVectorSource::AudioAndMetadata,
        fingerprint,
        (0..n).map(|i| format!("track-{i}-ü")).collect(),
        dim,
        k,
        kk,
        47.5,
        mean,
        basis,
        reduced,
        neighbour_ids,
        hashes,
        0,
        false,
    )
    .unwrap()
}

fn default_snapshot() -> MapRefreshSnapshot {
    snapshot(40, 12, 5, 7, 1)
}

fn assert_same(expected: &MapRefreshSnapshot, actual: &MapRefreshState) {
    assert_eq!(expected.input_version, actual.input_version);
    assert_eq!(expected.source, actual.source);
    assert_eq!(expected.layout_fingerprint, actual.layout_fingerprint);
    assert_eq!(expected.ids, actual.ids);
    assert_eq!(expected.raw_spread, actual.raw_spread);
    assert_eq!(expected.mean, actual.mean);
    assert_eq!(expected.basis, actual.basis);
    let k = expected.components;
    let mut row = vec![0.0f32; k];
    for i in 0..expected.ids.len() {
        actual.reduced_row(i, &mut row, 0);
        assert_eq!(&expected.reduced[i * k..(i + 1) * k], &row[..]);
        for s in 0..expected.neighbours {
            assert_eq!(
                expected.neighbour_ids[i * expected.neighbours + s],
                actual.neighbour(i, s)
            );
        }
        assert_eq!(expected.hashes[i], actual.hash(i));
    }
}

#[test]
fn codec_round_trip_keeps_every_field() {
    let s = default_snapshot();
    assert_same(&s, &codec::read(codec::encode(&s).unwrap()).unwrap());
}

#[test]
fn any_flipped_byte_or_truncation_is_rejected() {
    let bytes = codec::encode(&default_snapshot()).unwrap();
    let size = bytes.len();
    for at in [0, 9, 40, size / 2, size - 9, size - 1] {
        let mut damaged = bytes.clone();
        damaged[at] ^= 0x10;
        assert!(codec::read(damaged).is_none(), "flip at {at}");
    }
    for cut in [0, 8, 15, size / 3, size - 1] {
        assert!(codec::read(bytes[..cut].to_vec()).is_none(), "cut at {cut}");
    }
}

#[test]
fn out_of_range_neighbour_ids_are_rejected() {
    let mut s = default_snapshot();
    s.neighbour_ids[3] = s.ids.len() as i32;
    assert!(codec::read(codec::encode(&s).unwrap()).is_none());
}

#[test]
fn invalid_snapshots_cannot_be_built() {
    let s = default_snapshot();
    let result = MapRefreshSnapshot::new(
        s.input_version.clone(),
        s.source,
        0,
        s.ids.clone(),
        s.dim,
        s.components,
        s.neighbours,
        0.0,
        s.mean.clone(),
        s.basis.clone(),
        s.reduced.clone(),
        s.neighbour_ids.clone(),
        s.hashes.clone(),
        0,
        false,
    );
    assert_eq!(Err("Raw spread must be positive".to_string()), result);
}

/// A fresh directory under the system temp folder (no crates: a name from the process and a
/// counter).
fn temp_dir() -> std::path::PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "map-refresh-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn file_store_maps_a_saved_state_and_survives_a_failed_write() {
    let dir = temp_dir();
    let store = FileMapRefreshStateStore::new(&dir);
    assert!(store.load().is_none());
    let first = snapshot(40, 12, 5, 7, 1);
    store.save(&first).unwrap();
    assert_same(&first, &store.load().unwrap());
    let partial = codec::encode(&snapshot(40, 12, 5, 7, 2)).unwrap();
    fs::write(
        dir.join(format!("{}.tmp", FileMapRefreshStateStore::FILE_NAME)),
        &partial[..100],
    )
    .unwrap();
    assert_same(&first, &store.load().unwrap());
    let second = snapshot(60, 12, 5, 7, 3);
    store.save(&second).unwrap();
    assert_same(&second, &store.load().unwrap());
    fs::write(dir.join(FileMapRefreshStateStore::FILE_NAME), [0u8; 64]).unwrap();
    assert!(store.load().is_none());
    store.clear().unwrap();
    assert!(store.load().is_none());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_id_too_long_for_the_format_is_an_error_and_the_saved_state_stays() {
    let dir = temp_dir();
    let store = FileMapRefreshStateStore::new(&dir);
    let mut s = default_snapshot();
    s.ids[7] = "x".repeat(4_096);
    store.save(&s).unwrap();
    assert_same(&s, &store.load().unwrap());
    let mut long = s.clone();
    long.ids[7].push('x');
    let mut out = Vec::new();
    let error = codec::write(&long, &mut out).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(out.is_empty());
    assert!(store.save(&long).is_err());
    assert_same(&s, &store.load().unwrap());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn no_store_keeps_nothing() {
    // `NoMapRefreshStateStore`.
    NoMapRefreshStateStore.save(&default_snapshot()).unwrap();
    assert!(NoMapRefreshStateStore.load().is_none());
    NoMapRefreshStateStore.clear().unwrap();
}
