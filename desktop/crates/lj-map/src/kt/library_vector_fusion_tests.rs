// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Ports of `LibraryVectorFusionTest.kt`, `LibraryVectorCoverageTest.kt` and
//! `RegionVectorWeightTest.kt` (`core/smart/src/commonTest/.../smart/cluster`).

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};

use super::*;

fn ids(count: usize) -> Vec<String> {
    (1..=count).map(|i| i.to_string()).collect()
}

fn each(ids: &[String], v: &[f32]) -> HashMap<String, Vec<f32>> {
    ids.iter().map(|id| (id.clone(), v.to_vec())).collect()
}

fn build_maps(
    ids: &[String],
    audio: &HashMap<String, Vec<f32>>,
    metadata: &HashMap<String, Vec<f32>>,
    audio_dim: usize,
    metadata_dim: usize,
) -> Option<LibraryVectorSpace> {
    build(ids, audio, Some(metadata), audio_dim, metadata_dim)
}

fn coverage_maps(
    ids: &[String],
    audio: &HashMap<String, Vec<f32>>,
    metadata: &HashMap<String, Vec<f32>>,
    audio_dim: usize,
    metadata_dim: usize,
) -> Option<LibraryVectorCoverage> {
    coverage(ids, audio, Some(metadata), audio_dim, metadata_dim)
}

// ---- LibraryVectorFusionTest

#[test]
fn fusion_preserves_the_configured_share_of_each_cosine_space() {
    let ids = ids(5);
    let audio: HashMap<String, Vec<f32>> = ids
        .iter()
        .map(|id| {
            let v = if id == "1" {
                vec![3.0, 4.0]
            } else {
                vec![1.0, 0.0]
            };
            (id.clone(), v)
        })
        .collect();
    let metadata: HashMap<String, Vec<f32>> = ids
        .iter()
        .map(|id| {
            let v = if id == "1" {
                vec![0.0, 2.0]
            } else {
                vec![0.0, 1.0]
            };
            (id.clone(), v)
        })
        .collect();
    let result = build_maps(&ids, &audio, &metadata, 2, 2).unwrap();
    assert_eq!(LibraryVectorSource::AudioAndMetadata, result.source());
    assert_eq!(4, result.dim());
    let fused = result.vector(&ids[0]).unwrap();
    assert!((fused[0] - 0.3).abs() < 1e-6);
    assert!((fused[1] - 0.4).abs() < 1e-6);
    assert_eq!(0.0, fused[2]);
    assert!((fused[3] - 0.75f32.sqrt()).abs() < 1e-6);
}

#[test]
fn metadata_covers_a_cold_audio_index() {
    let ids = ids(10);
    let metadata = each(&ids, &[1.0, 0.0, 0.0]);
    let result = build_maps(&ids, &HashMap::new(), &metadata, 2, 3).unwrap();
    assert_eq!(LibraryVectorSource::Metadata, result.source());
    assert_eq!(3, result.dim());
    assert_eq!(ids, result.track_ids());
}

#[test]
fn hybrid_waits_for_eighty_percent_shared_coverage() {
    let ids = ids(10);
    let metadata = each(&ids, &[1.0, 0.0]);
    let seven = each(&ids[..7], &[0.0, 1.0]);
    let eight = each(&ids[..8], &[0.0, 1.0]);
    let cold = build_maps(&ids, &seven, &metadata, 2, 2).unwrap();
    let ready = build_maps(&ids, &eight, &metadata, 2, 2).unwrap();
    assert_eq!(LibraryVectorSource::Metadata, cold.source());
    assert_eq!(LibraryVectorSource::AudioAndMetadata, ready.source());
    assert_eq!(
        10,
        ready.size(),
        "metadata-only tail tracks must remain in My Mixes"
    );
    assert_eq!(
        vec![0.0, 0.0, 1.0, 0.0],
        ready.vector(ids.last().unwrap()).unwrap()
    );
}

#[test]
fn audio_carries_metadata_poor_libraries_after_analysis() {
    let ids = ids(10);
    let audio = each(&ids, &[1.0, 0.0]);
    let metadata = each(&ids[..2], &[0.0, 1.0, 0.0]);
    let result = build_maps(&ids, &audio, &metadata, 2, 3).unwrap();
    assert_eq!(LibraryVectorSource::Audio, result.source());
    assert_eq!(ids, result.track_ids());
}

#[test]
fn invalid_rows_do_not_create_a_fake_space() {
    let id = vec!["bad".to_string()];
    let audio = each(&id, &[f32::NAN, 1.0]);
    let metadata = each(&id, &[0.0, 0.0]);
    assert!(build_maps(&id, &audio, &metadata, 2, 2).is_none());
}

// ---- LibraryVectorCoverageTest

#[test]
fn coverage_matches_a_hybrid_build() {
    let ids = ids(10);
    let audio = each(&ids, &[0.0, 1.0]);
    let metadata = each(&ids, &[1.0, 0.0]);
    let built = build_maps(&ids, &audio, &metadata, 2, 2).unwrap();
    let covered = coverage_maps(&ids, &audio, &metadata, 2, 2).unwrap();
    assert_eq!(built.track_ids(), covered.track_ids());
    assert_eq!(built.source(), covered.source());
    assert_eq!(built.fingerprint(), covered.fingerprint());
    assert_eq!(LibraryVectorSource::AudioAndMetadata, covered.source());
}

#[test]
fn coverage_matches_a_build_that_falls_back_to_metadata_below_the_hybrid_threshold() {
    let ids = ids(10);
    let metadata = each(&ids, &[1.0, 0.0]);
    let audio = each(&ids[..7], &[0.0, 1.0]);
    let built = build_maps(&ids, &audio, &metadata, 2, 2).unwrap();
    let covered = coverage_maps(&ids, &audio, &metadata, 2, 2).unwrap();
    assert_eq!(
        LibraryVectorSource::Metadata,
        built.source(),
        "fixture must exercise the fallback"
    );
    assert_eq!(built.track_ids(), covered.track_ids());
    assert_eq!(built.source(), covered.source());
    assert_eq!(built.fingerprint(), covered.fingerprint());
}

#[test]
fn coverage_matches_a_build_carried_by_audio_alone() {
    let ids = ids(10);
    let audio = each(&ids, &[0.0, 1.0]);
    let none = HashMap::new();
    let built = build_maps(&ids, &audio, &none, 2, 2).unwrap();
    let covered = coverage_maps(&ids, &audio, &none, 2, 2).unwrap();
    assert_eq!(
        LibraryVectorSource::Audio,
        built.source(),
        "fixture must exercise the audio path"
    );
    assert_eq!(built.track_ids(), covered.track_ids());
    assert_eq!(built.source(), covered.source());
    assert_eq!(built.fingerprint(), covered.fingerprint());
}

#[test]
fn a_malformed_row_is_dropped_by_coverage_exactly_as_the_build_drops_it() {
    let ids = ids(5);
    let audio: HashMap<String, Vec<f32>> = [
        (ids[0].clone(), vec![0.0, 1.0]),
        (ids[1].clone(), vec![0.0, 1.0]),
        (ids[2].clone(), vec![0.0, 1.0, 5.0]),
        (ids[3].clone(), vec![0.0, 0.0]),
        (ids[4].clone(), vec![1.0, 0.0]),
    ]
    .into_iter()
    .collect();
    let none = HashMap::new();
    let built = build_maps(&ids, &audio, &none, 2, 2).unwrap();
    let covered = coverage_maps(&ids, &audio, &none, 2, 2).unwrap();
    assert_eq!(built.track_ids(), covered.track_ids());
    assert_eq!(built.fingerprint(), covered.fingerprint());
    assert_eq!(
        3,
        covered.track_ids().len(),
        "two unusable rows must be gone"
    );
}

#[test]
fn coverage_is_null_exactly_when_there_is_nothing_to_build() {
    let none = HashMap::new();
    assert!(coverage_maps(&[], &none, &none, 2, 2).is_none());
    assert!(build_maps(&[], &none, &none, 2, 2).is_none());
    let ids = ids(3);
    assert!(coverage_maps(&ids, &none, &none, 2, 2).is_none());
    assert!(build_maps(&ids, &none, &none, 2, 2).is_none());
}

#[test]
fn the_index_backed_path_agrees_with_the_index_backed_build() {
    let ids = ids(6);
    let audio_index = each(&ids, &[0.0, 1.0]);
    let metadata_index = each(&ids[..5], &[1.0, 0.0]);
    let audio = |id: &str| audio_index.get(id).cloned();
    let metadata = |id: &str| metadata_index.get(id).cloned();
    let built = build(&ids, &audio, Some(&metadata), 2, 2).unwrap();
    let covered = coverage(&ids, &audio, Some(&metadata), 2, 2).unwrap();
    assert_eq!(built.track_ids(), covered.track_ids());
    assert_eq!(built.source(), covered.source());
    assert_eq!(built.fingerprint(), covered.fingerprint());
}

#[test]
fn hybrid_materialization_ignores_malformed_modalities_excluded_by_coverage() {
    let ids = ids(10);
    let audio = each(&ids, &[0.0, 1.0]);
    let mut metadata = each(&ids[..8], &[1.0, 0.0]);
    metadata.insert(ids[8].clone(), vec![1.0, 0.0, 3.0]);
    metadata.insert(ids[9].clone(), vec![f32::NAN, 1.0]);
    let built = build_maps(&ids, &audio, &metadata, 2, 2).unwrap();
    let covered = coverage_maps(&ids, &audio, &metadata, 2, 2).unwrap();
    assert_eq!(LibraryVectorSource::AudioAndMetadata, built.source());
    assert_eq!(built.fingerprint(), covered.fingerprint());
    assert_eq!(vec![0.0, 1.0, 0.0, 0.0], built.vector(&ids[8]).unwrap());
    assert!(built.vector(&ids[9]).unwrap().iter().all(|v| v.is_finite()));
}

#[test]
fn raw_vector_changes_invalidate_the_fingerprint_even_when_normalization_is_unchanged() {
    let ids = ids(4);
    let first_audio = each(&ids, &[0.0, 1.0]);
    let mut second_audio = first_audio.clone();
    second_audio.insert(ids[0].clone(), vec![0.0, 2.0]);
    let none = HashMap::new();
    let first = coverage_maps(&ids, &first_audio, &none, 2, 2).unwrap();
    let second = coverage_maps(&ids, &second_audio, &none, 2, 2).unwrap();
    assert_eq!(first.track_ids(), second.track_ids());
    assert_eq!(first.source(), second.source());
    assert_ne!(first.fingerprint(), second.fingerprint());
}

#[test]
fn library_scan_order_does_not_change_the_content_fingerprint() {
    let ids = ids(5);
    let audio: HashMap<String, Vec<f32>> = ids
        .iter()
        .map(|id| (id.clone(), vec![id.parse::<f32>().unwrap(), 1.0]))
        .collect();
    let none = HashMap::new();
    let first = coverage_maps(&ids, &audio, &none, 2, 2).unwrap();
    let reversed: Vec<String> = ids.iter().rev().cloned().collect();
    let reordered = coverage_maps(&reversed, &audio, &none, 2, 2).unwrap();
    let mut back: Vec<String> = first.track_ids().to_vec();
    back.reverse();
    assert_eq!(back, reordered.track_ids());
    assert_eq!(first.fingerprint(), reordered.fingerprint());
}

#[test]
fn selected_source_is_part_of_the_fingerprint() {
    let ids = ids(10);
    let audio = each(&ids, &[0.0, 1.0]);
    let metadata = each(&ids[..8], &[1.0, 0.0]);
    let hybrid = coverage_with(&ids, &audio, Some(&metadata), 2, 2, 0.8).unwrap();
    let audio_only = coverage_with(&ids, &audio, Some(&metadata), 2, 2, 0.9).unwrap();
    assert_eq!(hybrid.track_ids(), audio_only.track_ids());
    assert_ne!(hybrid.source(), audio_only.source());
    assert_ne!(hybrid.fingerprint(), audio_only.fingerprint());
}

#[test]
fn coverage_can_be_asked_repeatedly_unlike_the_one_shot_space() {
    let ids = ids(4);
    let audio = each(&ids, &[0.0, 1.0]);
    let none = HashMap::new();
    let first = coverage_maps(&ids, &audio, &none, 2, 2).unwrap();
    let second = coverage_maps(&ids, &audio, &none, 2, 2).unwrap();
    assert_eq!(first.track_ids(), second.track_ids());
    assert_eq!(first.source(), second.source());
}

// ---- RegionVectorWeightTest

#[test]
fn region_reweighting_agrees_with_direct_fusion_including_missing_modalities() {
    let ids: Vec<String> = (0..=9).map(|i| i.to_string()).collect();
    let audio = each(&ids[..9], &[3.0, 4.0]);
    let text = each(&ids[1..], &[0.0, 2.0, 1.0]);
    let weighted = |w: f32| {
        build_with(
            &ids,
            &audio,
            Some(&text),
            2,
            3,
            FusionParams {
                metadata_weight: w,
                ..FusionParams::default()
            },
        )
        .unwrap()
    };
    let mut original = weighted(0.75);
    let expected = weighted(0.25);
    let before = original.peek_rows().to_vec();
    let fingerprint = original.fingerprint();
    // Layout and journeys see the original vectors until the clustering handoff.
    assert!((before[5] - 0.3).abs() < 1e-6);
    let adjusted = original.take_rows_for_regions(0.25);
    let direct = expected.peek_rows();
    for i in 0..adjusted.len() {
        assert!((adjusted[i] - direct[i]).abs() < 1e-6, "component {i}");
    }
    assert_eq!(before[0..5], adjusted[0..5]);
    assert_eq!(before[45..50], adjusted[45..50]);
    assert_eq!(fingerprint, original.fingerprint());
    let again = catch_unwind(AssertUnwindSafe(|| original.take_rows_for_regions(0.25)));
    assert!(again.is_err());
}

#[test]
fn single_modality_and_explicitly_weighted_legacy_matrices_retain_their_directions() {
    for source in LibraryVectorSource::ENTRIES {
        let values = vec![0.6f32, 0.8];
        let mut space = LibraryVectorSpace::new(vec!["x".into()], values.clone(), 2, source, 0);
        assert_eq!(values, space.take_rows_for_regions(0.25));
    }
}

// ---- the port's own checks

#[test]
fn the_fingerprint_is_the_kotlin_fnv_framing() {
    // Pinned by hand from the Kotlin encoder's definition: FNV-1a 64 over "audio" framed by its
    // big-endian length, then each usable id and vector, masked to a non-negative Long.
    let mut fp = Fingerprint64::new();
    fp.put_string("audio");
    let mut expected = FNV_OFFSET_BASIS;
    for b in [0u8, 0, 0, 5, b'a', b'u', b'd', b'i', b'o'] {
        expected = (expected ^ i64::from(b)).wrapping_mul(FNV_PRIME);
    }
    assert_eq!(expected, fp.value);
}

#[test]
fn ids_sort_by_utf16_units_as_kotlin_strings_do() {
    // By code point U+10000 sorts after U+FF5E; by UTF-16 unit (0xD800 < 0xFF5E) before it.
    assert!("\u{10000}" > "\u{FF5E}");
    assert_eq!(
        std::cmp::Ordering::Less,
        compare_utf16("\u{10000}", "\u{FF5E}")
    );
}
