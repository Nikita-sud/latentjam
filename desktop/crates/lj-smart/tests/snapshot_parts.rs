// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! TypicalityTest.kt (its snapshot half), DescriptorWidthTest.kt, LibraryEnergyTest.kt,
//! SemanticZTest.kt (the live functions), ReanchorTest.kt, the snapshot half of EngineEnergyTest.kt,
//! and the engine's row, energy and kept-hub rules of `snapshotFor`.

#![allow(clippy::needless_range_loop)]

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lj_analysis::semantic::{energy, OUTPUT_SIZE};
use lj_smart::chain::rerank;
use lj_smart::chain::ChainSnapshot;
use lj_smart::snapshot::energy::{apply_library_energy, library_energy_ranks};
use lj_smart::snapshot::engine::{
    build_press_snapshot, hub_key_of, snapshot_rows, HubCache, PressInputs,
};
use lj_smart::snapshot::hub::{compute_hub_penalty, HUB_ANCHOR_SAMPLE};
use lj_smart::snapshot::reanchor::{
    fused_cos, is_close_continuation, reanchor_blend, reanchor_exhausted, NICHE_COS,
};
use lj_smart::snapshot::semantic_z::{combine, pool_z, MIN_VALID, STD_FLOOR, Z_CLIP};
use lj_smart::snapshot::{
    CentredRows, Portable, SmartSnapshot, SmartTrack, AUDIO_DIM, DESCRIPTOR_DIM,
};
use lj_smart::text::metadata::TrackMeta;

// ------------------------------------------------------------------------------- typicality

/// Eight tracks packed around one direction, plus two isolated outliers.
fn clustered_library() -> (Vec<String>, Vec<Vec<f32>>) {
    let ids = (0..10).map(|r| r.to_string()).collect();
    let audio = (0..10)
        .map(|row| {
            let mut audio = vec![0f32; AUDIO_DIM];
            if row < 8 {
                audio[0] = 1.0;
                audio[100 + row] = 0.3;
            } else {
                audio[500 + row] = 1.0;
            }
            let norm = audio.iter().fold(0f32, |acc, v| acc + v * v).sqrt();
            for v in audio.iter_mut() {
                *v /= norm;
            }
            audio
        })
        .collect();
    (ids, audio)
}

fn clustered_snapshot() -> SmartSnapshot {
    let (ids, audio) = clustered_library();
    let tracks: Vec<SmartTrack<'_>> = (0..10)
        .map(|i| SmartTrack::new(&ids[i], &audio[i]))
        .collect();
    SmartSnapshot::build(&tracks).unwrap()
}

#[test]
fn typicality_is_z_scored_across_the_library() {
    let snapshot = clustered_snapshot();
    let values = snapshot.typicality();
    assert_eq!(snapshot.size(), values.len());
    let mean = values.iter().sum::<f32>() / values.len() as f32;
    let sd = (values
        .iter()
        .fold(0f32, |acc, v| acc + (v - mean) * (v - mean))
        / values.len() as f32)
        .sqrt();
    assert!(mean.abs() < 1e-3, "expected zero mean, got {mean}");
    assert!((sd - 1.0).abs() < 1e-3, "expected unit deviation, got {sd}");
}

#[test]
fn tracks_inside_the_dense_cluster_are_more_typical_than_isolated_outliers() {
    let snapshot = clustered_snapshot();
    let t = snapshot.typicality();
    let clustered = t[..8].iter().copied().fold(f32::INFINITY, f32::min);
    let outliers = t[8..].iter().copied().fold(f32::NEG_INFINITY, f32::max);
    assert!(
        clustered > outliers,
        "cluster members {:?} must outrank outliers",
        &t[..8]
    );
}

// ------------------------------------------------------------------------- descriptor width

fn axis(audio_axis: usize) -> Vec<f32> {
    let mut v = vec![0f32; AUDIO_DIM];
    v[audio_axis] = 1.0;
    v
}

fn width_snapshot(descriptors: [Option<Vec<f32>>; 3]) -> SmartSnapshot {
    let ids = ["a", "b", "c"];
    let audio: Vec<Vec<f32>> = (0..3).map(axis).collect();
    let tracks: Vec<SmartTrack<'_>> = (0..3)
        .map(|i| SmartTrack {
            descriptor: descriptors[i].as_deref(),
            ..SmartTrack::new(ids[i], &audio[i])
        })
        .collect();
    SmartSnapshot::build(&tracks).unwrap()
}

#[test]
fn a_384_wide_descriptor_space_is_measured_at_its_own_width() {
    let snapshot = width_snapshot([
        Some((0..384).map(|i| if i == 0 { 1.0 } else { 0.0 }).collect()),
        Some((0..384).map(|i| if i < 2 { 1.0 } else { 0.0 }).collect()),
        Some((0..384).map(|i| if i == 5 { 1.0 } else { 0.0 }).collect()),
    ]);
    assert_eq!(384, snapshot.descriptor_dim());
    assert!(snapshot.descriptor_cosine(Some(0), Some(1)).is_some());
}

#[test]
fn rows_of_another_width_count_as_absent_rather_than_truncated() {
    let snapshot = width_snapshot([
        Some((0..384).map(|i| if i == 0 { 1.0 } else { 0.0 }).collect()),
        Some((0..384).map(|i| if i == 1 { 1.0 } else { 0.0 }).collect()),
        Some(vec![1.0; 768]),
    ]);
    assert_eq!(384, snapshot.descriptor_dim());
    assert!(snapshot.descriptor_cosine(Some(0), Some(2)).is_none());
}

#[test]
fn without_descriptors_the_width_stays_the_fixtures_default() {
    let ids = ["a", "b"];
    let audio: Vec<Vec<f32>> = (0..2).map(axis).collect();
    let tracks: Vec<SmartTrack<'_>> = (0..2).map(|i| SmartTrack::new(ids[i], &audio[i])).collect();
    let snapshot = SmartSnapshot::build(&tracks).unwrap();
    assert_eq!(DESCRIPTOR_DIM, snapshot.descriptor_dim());
    assert!(snapshot.descriptor_cosine(Some(0), Some(1)).is_none());
}

#[test]
fn degenerate_and_misshapen_audio_rows_are_dropped_and_nothing_usable_builds_nothing() {
    let zero = vec![0f32; AUDIO_DIM];
    let short = vec![1f32; 10];
    assert!(
        SmartSnapshot::build(&[SmartTrack::new("z", &zero), SmartTrack::new("s", &short)])
            .is_none()
    );
    assert!(SmartSnapshot::build(&[]).is_none());
    let good = axis(3);
    let snapshot =
        SmartSnapshot::build(&[SmartTrack::new("z", &zero), SmartTrack::new("g", &good)]).unwrap();
    assert_eq!(snapshot.size(), 1);
    assert_eq!(snapshot.row_of("g"), Some(0));
    assert_eq!(snapshot.row_of("z"), None);
    assert_eq!(snapshot.hub_penalty(), [0.0]);
    assert_eq!(snapshot.centered_cosine(None, Some(0)), 0.0);
    assert_eq!(snapshot.centered_cosine(Some(5), Some(0)), 0.0);
    assert_eq!(snapshot.centered_cosines(None), [0.0]);
    assert!(snapshot.text_cosine(Some(0), Some(0)).is_none());
}

// ---------------------------------------------------------------------------- library energy

#[test]
fn ranks_span_zero_to_one_in_score_order() {
    let ranks = library_energy_ranks(&[("a", 0.4), ("b", -0.2), ("c", 0.9)]);
    assert_eq!(ranks, map(&[("b", 0.0), ("a", 0.5), ("c", 1.0)]));
}

#[test]
fn equal_scores_are_ordered_by_track_id_rather_than_by_map_order() {
    let ranks = library_energy_ranks(&[("c", 0.3), ("b", 0.3), ("a", 0.3)]);
    assert_eq!(ranks, map(&[("a", 0.0), ("b", 0.5), ("c", 1.0)]));
}

#[test]
fn unknown_scores_stay_unknown_and_a_lone_track_ranks_at_zero() {
    assert!(library_energy_ranks(&[]).is_empty());
    assert_eq!(
        library_energy_ranks(&[("a", 0.3), ("b", f32::NAN)]),
        map(&[("a", 0.0)])
    );
}

#[test]
fn ties_order_by_utf16_and_minus_zero_below_zero() {
    // U+FF5E sorts above U+1F600 in UTF-16 (a surrogate pair starts with 0xD83D), unlike code points.
    let ranks = library_energy_ranks(&[("\u{ff5e}", 0.0), ("\u{1f600}", 0.0), ("m", -0.0)]);
    assert_eq!(
        ranks,
        map(&[("m", 0.0), ("\u{1f600}", 0.5), ("\u{ff5e}", 1.0)])
    );
}

#[test]
fn energy_score_is_the_high_energy_score_minus_the_low_energy_score() {
    let mut output = vec![0f32; OUTPUT_SIZE];
    output[6] = 0.8;
    output[5] = 0.3;
    assert!((energy(&output).unwrap() - 0.5).abs() <= 1e-6);
}

#[test]
fn rows_get_their_library_percentile_and_keep_a_known_energy_but_stay_unknown_without_semantics() {
    let audio = vec![0f32; 4];
    let mut rows = vec![
        SmartTrack::new("a", &audio),
        SmartTrack::new("b", &audio),
        SmartTrack {
            energy: 0.42,
            ..SmartTrack::new("c", &audio)
        },
        SmartTrack::new("d", &audio),
    ];
    let semantics = map(&[("a", 0.9 - 0.1), ("b", 0.2 - 0.6), ("c", 0.5 - 0.5)]);
    apply_library_energy(&mut rows, &semantics, &HashMap::new());
    assert_eq!(rows[0].energy, 1.0);
    assert_eq!(rows[1].energy, 0.0);
    assert_eq!(rows[2].energy, 0.42);
    assert!(rows[3].energy.is_nan());
}

#[test]
fn semantics_win_over_the_stored_score() {
    let audio = vec![0f32; 4];
    let mut rows = vec![SmartTrack::new("a", &audio), SmartTrack::new("b", &audio)];
    apply_library_energy(
        &mut rows,
        &map(&[("a", -1.0)]),
        &map(&[("a", 5.0), ("b", 0.0)]),
    );
    assert_eq!((rows[0].energy, rows[1].energy), (0.0, 1.0));
}

fn map(entries: &[(&str, f32)]) -> HashMap<String, f32> {
    entries.iter().map(|&(k, v)| (k.to_string(), v)).collect()
}

// ------------------------------------------------------------------------------- semantic z

#[test]
fn metadata_text_is_the_complete_production_semantic_signal() {
    let text = [-1.5f32, 0.0, 2.25];
    assert_eq!(text.to_vec(), combine(None, Some(&text), text.len()));
}

#[test]
fn missing_metadata_candidate_contributes_a_neutral_score() {
    let text = [1f32, f32::NAN, -1.0];
    assert_eq!(vec![1.0, 0.0, -1.0], combine(None, Some(&text), text.len()));
    assert_eq!(
        vec![0.5, 2.0],
        combine(Some(&[0.0, 2.0]), Some(&[1.0, f32::NAN]), 2)
    );
}

#[test]
fn pool_z_standardizes_the_pool_cosines_and_marks_rows_without_a_vector() {
    // One-wide rows: the cosine with the reference (1) is the row's value.
    let values: Vec<f32> = vec![
        1.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 0.95, 9.0, -0.4,
    ];
    let mut has = vec![true; values.len()];
    has[11] = false;
    let rows = CentredRows::matrix(values.clone(), 1, Some(has));
    let pool: Vec<usize> = (1..13).chain([99]).collect();
    let z = pool_z(Some(&rows), 0, &pool).unwrap();
    let valid: Vec<f32> = pool
        .iter()
        .filter(|&&r| r < 13 && r != 11)
        .map(|&r| values[r])
        .collect();
    let mut mean = 0f64;
    for &v in &valid {
        mean += f64::from(v);
    }
    mean /= valid.len() as f64;
    let mut var = 0f64;
    for &v in &valid {
        var += (f64::from(v) - mean) * (f64::from(v) - mean);
    }
    let std = ((var / valid.len() as f64).sqrt() as f32).max(STD_FLOOR);
    for (k, &r) in pool.iter().enumerate() {
        if r >= 13 || r == 11 {
            assert!(z[k].is_nan());
        } else {
            let expected = ((values[r] - mean as f32) / std).clamp(-Z_CLIP, Z_CLIP);
            assert_eq!(expected.to_bits(), z[k].to_bits(), "pool {k}");
        }
    }
    // Too few valid rows, no reference vector, no mask: nothing.
    assert!(pool_z(Some(&rows), 0, &pool[..MIN_VALID - 1]).is_none());
    assert!(pool_z(Some(&rows), 11, &pool).is_none());
    assert!(pool_z(Some(&CentredRows::matrix(values, 1, None)), 0, &pool).is_none());
    assert!(pool_z(None, 0, &pool).is_none());
}

// --------------------------------------------------------------------------------- reanchor

#[test]
fn fused_cos_blend_and_audio_fallback() {
    assert_eq!(0.6, fused_cos(0.6, None));
    assert!((0.4 - fused_cos(0.6, Some(0.2))).abs() <= 1e-6);
    assert!((-0.1 - fused_cos(0.3, Some(-0.5))).abs() <= 1e-6);
}

#[test]
fn reanchor_exhausted_below_min_triggers() {
    assert!(reanchor_exhausted(0));
    assert!(reanchor_exhausted(2));
    assert!(!reanchor_exhausted(3));
    assert!(!reanchor_exhausted(9));
}

#[test]
fn reanchor_blend_normalized_toward_centroid() {
    let seed = [1f32, 0.0];
    let centroid = [0f32, 1.0];
    let eff = reanchor_blend(&seed, &centroid, 0.4);
    let norm = (0.16f32 + 0.36).sqrt();
    assert!((0.4 / norm - eff[0]).abs() <= 1e-5);
    assert!((0.6 / norm - eff[1]).abs() <= 1e-5);
    assert!((1.0 - (eff[0] * eff[0] + eff[1] * eff[1]).sqrt()).abs() <= 1e-5);
    assert!(eff[1] > eff[0]);
    let same = reanchor_blend(&seed, &seed, 0.4);
    assert!((1.0 - same[0]).abs() <= 1e-6);
    assert!(same[1].abs() <= 1e-6);
}

#[test]
fn a_close_continuation_needs_sound_support_and_the_fused_ring() {
    assert!(!is_close_continuation(0.19, Some(1.0), 0.5, NICHE_COS));
    assert!(is_close_continuation(0.2, Some(0.6), 0.5, NICHE_COS));
    assert!(!is_close_continuation(0.2, Some(0.59), 0.5, NICHE_COS));
    assert!(is_close_continuation(0.4, None, 0.5, NICHE_COS));
    // Another descriptor weight: (1 − w)·audio + w·descriptor.
    assert!(is_close_continuation(0.3, Some(0.5), 0.75, NICHE_COS));
    assert!(!is_close_continuation(0.3, Some(0.5), 0.25, NICHE_COS));
}

// ----------------------------------------------------------------- engine: energy and rows

fn head_vector(high: f32, low: f32, axis: usize) -> Vec<f32> {
    let mut v = vec![0f32; AUDIO_DIM];
    v[0] = high;
    v[1] = low;
    v[2 + axis] = 0.5;
    v
}

/// The head's `e = high − low` over the stored (normalised) vector, as EngineEnergyTest's backend gives.
fn head_energy(v: &[f32]) -> f32 {
    let n = v.iter().map(|x| f64::from(x * x)).sum::<f64>().sqrt() as f32;
    v[0] / n - v[1] / n
}

fn press(rows: Vec<SmartTrack<'_>>, stored: &HashMap<String, f32>) -> SmartSnapshot {
    build_press_snapshot::<()>(
        rows,
        PressInputs {
            semantics: &HashMap::new(),
            stored_energies: stored,
            kernel: Arc::new(Portable),
            descriptor_key_of: None,
            descriptor_of: None,
            background_hub: false,
            audio_revision: 0,
            hub_cache: None,
            text_rows: None,
        },
    )
    .unwrap()
    .snapshot
}

#[test]
fn a_cold_process_plans_with_the_stored_energy_without_loading_the_head() {
    let vectors = [
        head_vector(0.9, 0.1, 0),
        head_vector(0.5, 0.5, 1),
        head_vector(0.1, 0.8, 2),
    ];
    let ids = ["seed", "near", "far"];
    let stored: HashMap<String, f32> = ids
        .iter()
        .zip(&vectors)
        .map(|(id, v)| (id.to_string(), head_energy(v)))
        .collect();
    let rows = (0..3)
        .map(|i| SmartTrack::new(ids[i], &vectors[i]))
        .collect();
    let snapshot = press(rows, &stored);
    let energy: HashMap<&str, f32> = snapshot
        .tracks()
        .iter()
        .map(|t| (t.id.as_str(), t.energy))
        .collect();
    assert!(
        energy.values().all(|e| !e.is_nan()),
        "the chain plans with energy: {energy:?}"
    );
    assert_eq!(0.0, energy["far"]);
    assert_eq!(1.0, energy["seed"]);
}

#[test]
fn the_energy_pass_reaches_a_snapshot_built_before_it() {
    let vectors = [
        head_vector(0.9, 0.1, 0),
        head_vector(0.5, 0.5, 1),
        head_vector(0.1, 0.8, 2),
    ];
    let ids = ["seed", "near", "far"];
    let rows = || {
        (0..3)
            .map(|i| SmartTrack::new(ids[i], &vectors[i]))
            .collect::<Vec<_>>()
    };
    let before = press(rows(), &HashMap::new());
    assert!(
        before.tracks().iter().all(|t| t.energy.is_nan()),
        "no energy before the pass"
    );
    let stored: HashMap<String, f32> = ids
        .iter()
        .zip(&vectors)
        .map(|(id, v)| (id.to_string(), head_energy(v)))
        .collect();
    let after = press(rows(), &stored);
    assert!(
        after.tracks().iter().all(|t| !t.energy.is_nan()),
        "the next press plans with energy"
    );
}

#[test]
fn the_rows_are_the_known_tracks_with_audio_then_unseen_history_tracks_in_history_order() {
    let a = axis(1);
    let c = axis(2);
    let x = axis(3);
    let y = axis(4);
    let descriptor = vec![1f32; 384];
    let known = vec![
        Some(SmartTrack::new("a", &a)),
        None, // "b": known, no audio row
        Some(SmartTrack::new("c", &c)),
    ];
    let history = ["x", "a", "x", "z", "b", "y", "q"];
    let not_shown: HashSet<&str> = ["z"].into_iter().collect();
    let rows = snapshot_rows(known, &history, &not_shown, |id| match id {
        "x" => Some(SmartTrack {
            energy: 0.3,
            descriptor: Some(&descriptor),
            ..SmartTrack::new("x", &x)
        }),
        "y" => Some(SmartTrack::new("y", &y)),
        "z" => Some(SmartTrack::new("z", &y)),
        _ => None,
    });
    let ids: Vec<&str> = rows.iter().map(|r| r.id).collect();
    assert_eq!(ids, ["a", "c", "x", "y"]);
    assert!(rows[2].energy.is_nan(), "a history-only row has no energy");
    assert!(rows[2].descriptor.is_none(), "nor a descriptor");
}

#[test]
fn the_hub_key_is_fnv_over_utf16_units_with_a_separator() {
    let empty = hub_key_of(3, &[]);
    assert_eq!(
        (empty.audio_revision, empty.rows, empty.digest),
        (3, 0, -0x340d631b7bdddcdb)
    );
    let ids = vec!["a\u{1f600}".to_string(), String::new()];
    let mut expected: i64 = -0x340d631b7bdddcdb;
    for unit in [0x61i64, 0xD83D, 0xDE00, 0x1F, 0x1F] {
        expected = (expected ^ unit).wrapping_mul(0x100000001b3);
    }
    assert_eq!(hub_key_of(3, &ids).digest, expected);
    assert_ne!(hub_key_of(3, &ids), hub_key_of(4, &ids));
}

#[test]
fn a_kept_hub_is_used_for_exactly_its_rows_and_a_computed_one_is_kept() {
    let (ids, audio) = clustered_library();
    let rows = || {
        (0..10)
            .map(|i| SmartTrack::new(&ids[i], &audio[i]))
            .collect::<Vec<_>>()
    };
    let inputs = |cache: Option<&'static HubCache>, background_hub: bool| PressInputs::<()> {
        semantics: Box::leak(Box::new(HashMap::new())),
        stored_energies: Box::leak(Box::new(HashMap::new())),
        kernel: Arc::new(Portable),
        descriptor_key_of: None,
        descriptor_of: None,
        background_hub,
        audio_revision: 7,
        hub_cache: cache,
        text_rows: None,
    };
    // Off: computed inline, nothing kept.
    let off = build_press_snapshot(rows(), inputs(None, false)).unwrap();
    assert!(off.new_hub_cache.is_none() && off.hub_key.is_none());
    let exact = compute_hub_penalty(off.snapshot.centered_audio(), HUB_ANCHOR_SAMPLE, &Portable);
    assert_eq!(off.snapshot.hub_penalty(), exact.as_slice());
    // On, cold: computed and kept for these rows.
    let cold = build_press_snapshot(rows(), inputs(None, true)).unwrap();
    let kept = cold.new_hub_cache.clone().unwrap();
    assert_eq!(kept.key, hub_key_of(7, &ids));
    assert_eq!(kept.penalty, exact);
    assert_eq!(kept.ids, ids);
    // On, warm: the kept penalty is read, not computed again.
    let marked: &'static HubCache = Box::leak(Box::new(HubCache {
        penalty: (0..10).map(|i| i as f32).collect(),
        ..kept.clone()
    }));
    let warm = build_press_snapshot(rows(), inputs(Some(marked), true)).unwrap();
    assert_eq!(warm.snapshot.hub_penalty(), marked.penalty.as_slice());
    assert!(warm.new_hub_cache.is_none());
    // A kept penalty of the wrong size is computed again; one for other rows is replaced.
    let short: &'static HubCache = Box::leak(Box::new(HubCache {
        penalty: vec![1.0],
        ..kept.clone()
    }));
    let resized = build_press_snapshot(rows(), inputs(Some(short), true)).unwrap();
    assert_eq!(resized.snapshot.hub_penalty(), exact.as_slice());
    assert!(resized.new_hub_cache.is_none());
    let other: &'static HubCache = Box::leak(Box::new(HubCache {
        key: hub_key_of(6, &ids),
        ..kept
    }));
    let replaced = build_press_snapshot(rows(), inputs(Some(other), true)).unwrap();
    assert_eq!(replaced.snapshot.hub_penalty(), exact.as_slice());
    assert_eq!(replaced.new_hub_cache.unwrap().key.audio_revision, 7);
}

#[test]
fn with_hub_penalty_replaces_only_the_penalty() {
    let snapshot = clustered_snapshot();
    assert!(snapshot.with_hub_penalty(vec![0.0; 3]).is_none());
    let other = snapshot.with_hub_penalty(vec![2.0; 10]).unwrap();
    assert_eq!(other.hub_penalty(), [2.0; 10]);
    assert_eq!(other.typicality(), snapshot.typicality());
    assert_eq!(
        other.centered_cosines(Some(1)),
        snapshot.centered_cosines(Some(1))
    );
}

// ----------------------------------------------------------------------------------- rerank

#[test]
fn rerank_features_read_the_snapshot_and_the_term_sums_in_order() {
    let ids = ["s", "p", "c", "r"];
    let audio: Vec<Vec<f32>> = (0..4).map(|i| axis(i * 3)).collect();
    let text: Vec<Vec<f32>> = (0..4)
        .map(|i| (0..384).map(|d| ((d * (i + 1)) % 7) as f32 - 3.0).collect())
        .collect();
    let descriptor: Vec<Vec<f32>> = (0..4)
        .map(|i| (0..384).map(|d| ((d + i) % 5) as f32).collect())
        .collect();
    let tracks: Vec<SmartTrack<'_>> = (0..4)
        .map(|i| SmartTrack {
            text: (i != 3).then(|| text[i].as_slice()),
            descriptor: (i != 1).then(|| descriptor[i].as_slice()),
            ..SmartTrack::new(ids[i], &audio[i])
        })
        .collect();
    let meta = vec![TrackMeta::basic(None, None, None, None, None); 4];
    let chain = ChainSnapshot::build::<()>(&tracks, meta, Default::default()).unwrap();
    let snapshot = chain.snapshot();
    let mut out = [9f32; rerank::FEATURES];
    rerank::features(&chain, &mut out, 2, 1, 3, 0, 0.25, -0.5, 0.75, true, false);
    assert_eq!(out[rerank::AUDIO_PREVIOUS], 0.25);
    assert_eq!(out[rerank::AUDIO_REFERENCE], -0.5);
    assert_eq!(
        out[rerank::AUDIO_SEED],
        snapshot.centered_cosine(Some(0), Some(2))
    );
    assert_eq!(
        out[rerank::STYLE_PREVIOUS],
        0.0,
        "the previous pick has no descriptor"
    );
    assert_eq!(
        out[rerank::STYLE_REFERENCE],
        snapshot.descriptor_cosine(Some(3), Some(2)).unwrap()
    );
    assert_eq!(
        out[rerank::STYLE_SEED],
        snapshot.descriptor_cosine(Some(0), Some(2)).unwrap()
    );
    assert_eq!(
        out[rerank::TEXT_PREVIOUS],
        snapshot.text_cosine(Some(1), Some(2)).unwrap()
    );
    assert_eq!(
        out[rerank::TEXT_SEED],
        snapshot.text_cosine(Some(0), Some(2)).unwrap()
    );
    assert_eq!(
        out[rerank::SCORER..],
        [0.75, 1.0, 1.0, 0.0],
        "scorer, same artist, style known, in neighbourhood"
    );
    let mut expected = 0f32;
    for k in 0..rerank::FEATURES {
        expected += rerank::JUDGED_WEIGHTS[k] * out[k];
    }
    assert_eq!(
        rerank::term(&rerank::JUDGED_WEIGHTS, &out).to_bits(),
        expected.to_bits()
    );
    assert_eq!(rerank::term(&[1.0], &out), 0.0);
}
