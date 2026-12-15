// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `TransitionFitTest.kt` and `LibraryEnergyTest.kt` (their pure cases), and the constants and
//! configuration of `ChainTuning.kt`, `Rerank.kt` and `SmartEngineConfig.kt`.
//!
//! Not ported: `aNeighbourFitsAndAnOppositeDoesNot` (needs the engine), and the two
//! `TrackSemantics` cases of `LibraryEnergyTest` (the semantic head's output type); the
//! `applyLibraryEnergy` case is kept with its energy scores worked out (`high - low` in Float).

use lj_smart::chain::engine_config::{
    sanitize_artist_variety, ARTIST_VARIETY_PENALTIES, AUDIO_MODEL_VERSION, SMART_THEME_WEIGHTS,
};
use lj_smart::chain::library_energy::{apply_library_energy, library_energy_ranks};
use lj_smart::chain::rerank::{self, COMPANION_POINTS, JUDGED_WEIGHTS, SOUND_FLOOR};
use lj_smart::chain::transition_fit::{
    closeness_percentile, energy_gap, interquartile_range, transition_cosine,
};
use lj_smart::chain::tuning::duration_sanity_multiplier;
use lj_smart::chain::{ChainTuning, SmartEngineConfig};

fn ranks(scores: &[(&str, f32)]) -> Vec<(String, f32)> {
    library_energy_ranks(scores)
}

fn sorted(mut v: Vec<(String, f32)>) -> Vec<(String, f32)> {
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

fn pairs(v: &[(&str, f32)]) -> Vec<(String, f32)> {
    v.iter().map(|(k, x)| (k.to_string(), *x)).collect()
}

#[test]
fn closeness_is_the_share_of_the_library_further_away() {
    let others: Vec<f32> = (0..20).map(|i| i as f32 / 20.0).collect();
    assert_eq!(Some(1.0), closeness_percentile(2.0, &others));
    assert_eq!(Some(0.0), closeness_percentile(-1.0, &others));
    let half = closeness_percentile(0.5, &others).expect("enough tracks");
    assert!((half - 0.5).abs() <= 0.03);
    // Too few tracks to place a pair in the library.
    assert_eq!(None, closeness_percentile(0.5, &[0.0; 5]));
}

#[test]
fn energy_gap_is_measured_in_the_librarys_own_spread() {
    assert_eq!(Some(0.0), energy_gap(Some(0.2), Some(0.2), Some(0.5)));
    assert!((energy_gap(Some(0.0), Some(0.5), Some(0.5)).expect("gap") - 0.5).abs() <= 1e-6);
    assert_eq!(Some(1.0), energy_gap(Some(-3.0), Some(3.0), Some(0.5)));
    assert_eq!(None, energy_gap(None, Some(0.2), Some(0.5)));
    assert_eq!(None, energy_gap(Some(0.1), Some(0.2), None));
    let four: Vec<f64> = (0..4).map(|i| i as f64).collect();
    assert_eq!(None, interquartile_range(&four));
    let hundred: Vec<f64> = (0..101).map(|i| i as f64).collect();
    assert!((interquartile_range(&hundred).expect("range") - 50.0).abs() <= 1e-9);
}

#[test]
fn transition_cosine_is_computed_in_double() {
    assert!(transition_cosine(&[], &[]).is_nan());
    assert!(transition_cosine(&[1.0], &[1.0, 2.0]).is_nan());
    assert!(transition_cosine(&[0.0, 0.0], &[1.0, 2.0]).is_nan());
    assert_eq!(transition_cosine(&[1.0, 0.0], &[2.0, 0.0]), 1.0);
    assert_eq!(
        transition_cosine(&[1.0, 2.0], &[3.0, 4.0]),
        (11.0f64 / (5.0f64 * 25.0).sqrt()) as f32
    );
}

#[test]
fn ranks_span_zero_to_one_in_score_order() {
    assert_eq!(
        pairs(&[("b", 0.0), ("a", 0.5), ("c", 1.0)]),
        ranks(&[("a", 0.4), ("b", -0.2), ("c", 0.9)])
    );
}

#[test]
fn equal_scores_are_ordered_by_track_id_rather_than_by_map_order() {
    assert_eq!(
        pairs(&[("a", 0.0), ("b", 0.5), ("c", 1.0)]),
        sorted(ranks(&[("c", 0.3), ("b", 0.3), ("a", 0.3)]))
    );
}

#[test]
fn unknown_scores_stay_unknown_and_a_lone_track_ranks_at_zero() {
    assert!(ranks(&[]).is_empty());
    assert_eq!(pairs(&[("a", 0.0)]), ranks(&[("a", 0.3), ("b", f32::NAN)]));
}

#[test]
fn rows_get_their_library_percentile_and_keep_a_known_energy_but_stay_unknown_without_semantics() {
    let rows = [
        ("a", f32::NAN, Some(0.9f32 - 0.1f32)),
        ("b", f32::NAN, Some(0.2f32 - 0.6f32)),
        ("c", 0.42, Some(0.5f32 - 0.5f32)),
        ("d", f32::NAN, None),
    ];
    let out = apply_library_energy(&rows);
    assert_eq!(1.0, out[0]); // the most energetic of a, b, c
    assert_eq!(0.0, out[1]);
    assert_eq!(0.42, out[2]); // an energy the caller supplied is never overwritten
    assert!(out[3].is_nan());
}

#[test]
fn chain_tuning_defaults_are_the_shipped_constants() {
    let t: ChainTuning = ChainTuning::default();
    assert!(!t.continue_after_exhaustion);
    assert_eq!(t.neighbourhood_bonus, f32::INFINITY);
    assert_eq!(t.semantic_weight, 1.0);
    assert_eq!(t.neighbourhood_descriptor_weight, 0.5);
    assert_eq!(t.ring_step, 0.0);
    assert_eq!(t.ring_floor, 0.20);
    assert_eq!(t.ring_seed_pull, 1.0);
    assert_eq!(t.style_gate, f32::NEG_INFINITY);
    assert_eq!(t.sound_floor, f32::NEG_INFINITY);
    assert_eq!(t.artist_run_penalty, 0.0);
    assert!(t.artist_queue_cap);
    assert!(t.queue_classes.is_none());
    assert_eq!(t.hygiene, 2.0);
    assert!(t.theme.is_none());
    assert!(t.rerank_weights.is_none());
    assert_eq!(t.companion_bonus, 0.5);
    assert!(t.companion_points.is_none());
    assert_eq!(t.quota_margin, f32::INFINITY);
    assert!(t.duration_sanity);
    assert_eq!(t.personal_weight, 0.0);
    assert!(!t.engine_b);
}

#[test]
fn durations_outside_a_song_are_damped() {
    assert_eq!(duration_sanity_multiplier(None), 1.0);
    assert_eq!(duration_sanity_multiplier(Some(0)), 1.0);
    assert_eq!(duration_sanity_multiplier(Some(-5)), 1.0);
    assert_eq!(duration_sanity_multiplier(Some(59_999)), 0.75);
    assert_eq!(duration_sanity_multiplier(Some(60_000)), 0.9);
    assert_eq!(duration_sanity_multiplier(Some(90_000)), 1.0);
    assert_eq!(duration_sanity_multiplier(Some(8 * 60_000)), 1.0);
    assert_eq!(duration_sanity_multiplier(Some(8 * 60_000 + 1)), 0.85);
    assert_eq!(duration_sanity_multiplier(Some(12 * 60_000 + 1)), 0.7);
}

#[test]
fn the_rerank_term_is_a_float_dot_product() {
    let features = [1.0f32; rerank::FEATURES];
    let mut expected = 0f32;
    for w in JUDGED_WEIGHTS {
        expected += w;
    }
    assert_eq!(rerank::term(&JUDGED_WEIGHTS, &features), expected);
    assert_eq!(SOUND_FLOOR, 0.2);
    assert_eq!(COMPANION_POINTS.together, 1.0);
    assert_eq!(COMPANION_POINTS.comeback, 1.0);
}

#[test]
fn the_production_config_follows_the_artist_variety_level() {
    for level in -3..8 {
        let config = SmartEngineConfig::production(level);
        assert_eq!(
            config.artist_run_penalty.to_bits(),
            ARTIST_VARIETY_PENALTIES[sanitize_artist_variety(level) as usize].to_bits()
        );
        assert_eq!(config.model_version, AUDIO_MODEL_VERSION);
        assert_eq!(
            config.theme_weights.as_deref(),
            Some(&SMART_THEME_WEIGHTS[..])
        );
        assert!(config.judged_scoring && config.continue_after_exhaustion && config.engine_b);
        assert!(!config.judged_correction);
    }
    assert_eq!(SmartEngineConfig::production(2).artist_run_penalty, 0.5);
    let defaults = SmartEngineConfig::default();
    assert_eq!(defaults.model_version, "unversioned");
    assert!(defaults.judged_correction);
    assert_eq!(defaults.theme_slots, 25);
}
