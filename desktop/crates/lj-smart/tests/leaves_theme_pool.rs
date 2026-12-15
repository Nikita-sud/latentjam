// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `ThemePoolTest.kt` over the stand-in snapshot.
//!
//! The track facts the Kotlin test gets from `TrackMeta` (genre families from `Genres.families`,
//! the script language of title and artist, the era) are written out directly, since `TrackMeta`
//! is ported with the text code: "Russian Pop" is the family set {pop}, "Metal" {metal}, "Jazz"
//! {jazz}; Cyrillic titles are one language and Latin ones another. The two cases that build a
//! `SmartChain` ("the theme channel brings far-sounding kin into the pool and the queue", "no
//! theme changes nothing") wait for the chain's port.

use lj_smart::chain::reference_space::{ReferenceSpace, ReferenceTrack};
use lj_smart::chain::theme_pool::{self, ThemePool, FEATURES, FEATURE_NAMES};
use lj_smart::chain::ChainSpace;

fn unit(parts: &[(usize, f32)]) -> Vec<f32> {
    let mut v = vec![0f32; 960];
    for &(axis, value) in parts {
        v[axis] += value;
    }
    let norm = v.iter().map(|x| (x * x) as f64).sum::<f64>().sqrt() as f32;
    for x in v.iter_mut() {
        *x /= norm;
    }
    v
}

fn track(id: usize, audio: Vec<f32>, family: &str, language: &str, year: i32) -> ReferenceTrack {
    let mut t = ReferenceTrack::new(id.to_string(), audio);
    t.artists = vec![format!("artist {id}")];
    t.genre_families = vec![family.to_string()];
    t.language = Some(language.to_string());
    t.era_year = Some(year);
    t
}

/// Row 0 the seed (Russian pop, 2005); rows 1-30 sound like it (other genre, era, script); rows
/// 31-36 sound far but share its genre, era and language; rows 37+ filler.
fn library() -> ReferenceSpace {
    let mut tracks = vec![track(0, unit(&[(0, 1.0)]), "pop", "cyrillic", 2005)];
    for i in 1..=30 {
        tracks.push(track(
            i,
            unit(&[(0, 1.0), (10 + i, 0.3)]),
            "metal",
            "latin",
            1985,
        ));
    }
    for j in 31..=36 {
        tracks.push(track(
            j,
            unit(&[(0, 0.1), (100 + j, 1.0)]),
            "pop",
            "cyrillic",
            2007,
        ));
    }
    for k in 37..=140 {
        tracks.push(track(
            k,
            unit(&[(0, -1.0), (200 + k, 1.0)]),
            "jazz",
            "latin",
            1950,
        ));
    }
    ReferenceSpace::build(tracks).expect("usable rows")
}

const METADATA_THEME: [f32; 8] = [0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0];

#[test]
fn the_feature_order_is_the_one_the_apps_weights_are_written_in() {
    assert_eq!(
        [
            "audio_z",
            "descriptor_z",
            "family_jaccard",
            "family_any",
            "same_language",
            "same_era",
            "same_artist",
            "energy_gap"
        ],
        FEATURE_NAMES
    );
}

#[test]
fn features_describe_each_row_against_the_reference() {
    let space = library();
    let f = theme_pool::features(&space, 0);
    let k = FEATURES;
    let close = space.row_of("1").expect("row");
    let kin = space.row_of("31").expect("row");
    assert!(
        f[close * k] > f[kin * k],
        "audio z: the sound neighbour is closer"
    );
    assert_eq!(1.0, f[kin * k + 3], "shared genre family");
    assert_eq!(0.0, f[close * k + 3], "no shared genre family");
    assert_eq!(1.0, f[kin * k + 4], "same script language");
    assert_eq!(1.0, f[kin * k + 5], "within ten years");
    assert_eq!(0.0, f[close * k + 5], "twenty years apart");
    assert_eq!(0.3, f[kin * k + 7], "unknown energy is neutral");
}

#[test]
fn the_ranking_follows_the_weights() {
    let space = library();
    let eligible = vec![true; space.size()];
    let ranking = ThemePool::with_weights(METADATA_THEME).ranking(&space, 0, &eligible, None);
    let mut top: Vec<usize> = ranking[..6]
        .iter()
        .map(|&r| space.tracks()[r].id.parse().expect("number"))
        .collect();
    top.sort();
    assert_eq!((31..=36).collect::<Vec<usize>>(), top);
}

// Beyond the Kotlin file.

#[test]
fn a_pool_needs_exactly_eight_weights() {
    assert!(ThemePool::new(&[1.0; 7], 25, 0.0).is_err());
    let pool = ThemePool::new(&[1.0; 8], 10, 3.0).expect("eight weights");
    assert_eq!(pool.slots, 10);
    let b = pool.without_energy_gap();
    assert_eq!(b.weights[7], 0.0);
    assert_eq!(b.weights[6], 1.0);
    assert_eq!(pool.weights[7], 1.0);
}

#[test]
fn z_scores_skip_masked_rows_and_flat_inputs() {
    let z = theme_pool::z_scores(&[1.0, 2.0, 3.0, 100.0], Some(&[true, true, true, false]));
    assert_eq!(z[3], 0.0);
    assert_eq!(z[1], 0.0);
    // (1 - 2) / sqrt(2/3) in Double, then to Float.
    assert_eq!(z[0], (-1.0f64 / (2.0f64 / 3.0).sqrt()) as f32);
    assert_eq!(theme_pool::z_scores(&[5.0, 5.0], None), vec![0.0, 0.0]);
    assert_eq!(theme_pool::z_scores(&[5.0], None), vec![0.0]);
}

#[test]
fn ties_in_the_ranking_keep_row_order() {
    let space = library();
    let eligible = vec![true; space.size()];
    // All-zero weights: every score ties, so the ranking is the eligible rows in order.
    let ranking = ThemePool::with_weights([0.0; 8]).ranking(&space, 5, &eligible, None);
    let expected: Vec<usize> = (0..space.size()).filter(|&r| r != 5).collect();
    assert_eq!(ranking, expected);
}
