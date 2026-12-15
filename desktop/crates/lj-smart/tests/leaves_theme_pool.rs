// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `ThemePoolTest.kt` over the chain snapshot, with the Kotlin test's `TrackMeta`s, its two
//! `SmartChain` cases included.

use lj_smart::chain::snapshot_space::ChainSnapshot;
use lj_smart::chain::theme_pool::{self, ThemePool, FEATURES, FEATURE_NAMES};
use lj_smart::chain::{ChainSpace, ChainTuning, SmartChain};
use lj_smart::snapshot::{BuildOptions, SmartTrack};
use lj_smart::text::metadata::TrackMeta;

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

struct Row {
    id: String,
    audio: Vec<f32>,
    meta: TrackMeta,
}

fn track(id: usize, audio: Vec<f32>, title: &str, artist: &str, genre: &str, year: i32) -> Row {
    Row {
        id: id.to_string(),
        audio,
        meta: TrackMeta::basic(Some(title), Some(artist), None, Some(genre), Some(year)),
    }
}

fn build(rows: &[Row]) -> ChainSnapshot {
    let tracks: Vec<SmartTrack<'_>> = rows
        .iter()
        .map(|r| SmartTrack::new(&r.id, &r.audio))
        .collect();
    let meta = rows.iter().map(|r| r.meta.clone()).collect();
    ChainSnapshot::build::<()>(&tracks, meta, BuildOptions::default()).expect("usable rows")
}

/// Row 0 the seed (Russian pop, 2005); rows 1-30 sound like it (other genre, era, script); rows
/// 31-36 sound far but share its genre, era and language; rows 37+ filler.
fn library() -> ChainSnapshot {
    let mut tracks = vec![track(
        0,
        unit(&[(0, 1.0)]),
        "Звезда",
        "Певица",
        "Russian Pop",
        2005,
    )];
    for i in 1..=30 {
        tracks.push(track(
            i,
            unit(&[(0, 1.0), (10 + i, 0.3)]),
            &format!("Song {i}"),
            &format!("Band {i}"),
            "Metal",
            1985,
        ));
    }
    for j in 31..=36 {
        tracks.push(track(
            j,
            unit(&[(0, 0.1), (100 + j, 1.0)]),
            &format!("Песня {j}"),
            &format!("Артист {j}"),
            "Russian Pop",
            2007,
        ));
    }
    for k in 37..=140 {
        tracks.push(track(
            k,
            unit(&[(0, -1.0), (200 + k, 1.0)]),
            &format!("Filler {k}"),
            &format!("F{k}"),
            "Jazz",
            1950,
        ));
    }
    build(&tracks)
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
        .map(|&r| space.id(r).expect("row").parse().expect("number"))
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

fn queue(space: &ChainSnapshot, theme: Option<ThemePool>) -> Vec<usize> {
    let tuning = ChainTuning {
        continue_after_exhaustion: true,
        theme,
        ..ChainTuning::default()
    };
    SmartChain::new(space, None, 0.0, &[], tuning)
        .build("0", 12, &[], None, None)
        .rows
        .iter()
        .map(|&r| {
            space
                .id(r)
                .and_then(|id| id.parse().ok())
                .unwrap_or(usize::MAX)
        })
        .collect()
}

#[test]
fn the_theme_channel_brings_far_sounding_kin_into_the_pool_and_the_queue() {
    let space = library();
    let metadata_theme = [0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0];
    let plain = queue(&space, None);
    let themed = queue(
        &space,
        Some(ThemePool::new(&metadata_theme, 10, 3.0).expect("eight weights")),
    );
    assert!(
        !plain.iter().any(|r| (31..=36).contains(r)),
        "sound alone never reaches the kin: {plain:?}"
    );
    assert!(
        themed.iter().filter(|r| (31..=36).contains(*r)).count() >= 3,
        "the theme brings them in: {themed:?}"
    );
}

#[test]
fn no_theme_changes_nothing() {
    let space = library();
    let build = || {
        SmartChain::new(
            &space,
            None,
            0.0,
            &[],
            ChainTuning {
                continue_after_exhaustion: true,
                ..ChainTuning::default()
            },
        )
        .build("0", 12, &[], None, None)
    };
    assert_eq!(build(), build());
}
