// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `TrackColorSeedTest.kt`.

use super::*;

const EMBEDDING: [f32; 6] = [1.0, -0.5, 0.25, 0.75, -1.0, 0.4];

#[test]
fn identity_colour_is_stable_and_track_specific() {
    assert_eq!(
        identity_track_color_seed("track-a"),
        identity_track_color_seed("track-a")
    );
    assert_ne!(
        identity_track_color_seed("track-a"),
        identity_track_color_seed("track-b")
    );
}

#[test]
fn latent_colour_is_stable_and_bounded() {
    let seed = latent_track_color_seed(&EMBEDDING);
    assert_eq!(seed, latent_track_color_seed(&EMBEDDING));
    assert!((0.0..=360.0).contains(&seed.hue_degrees));
    assert!((0.35..=0.8).contains(&seed.saturation));
}

#[test]
fn a_non_finite_embedding_falls_back_to_the_neutral_seed() {
    let neutral = TrackColorSeed::new(0.0, 0.0);
    // A non-finite value anywhere poisons its whole slice sum, so this covers every component of
    // the vector, and the call must return, not panic.
    for index in 0..EMBEDDING.len() {
        let mut poisoned = EMBEDDING;
        poisoned[index] = f32::NAN;
        assert_eq!(
            neutral,
            latent_track_color_seed(&poisoned),
            "NaN at {index}"
        );
        poisoned[index] = f32::INFINITY;
        assert_eq!(
            neutral,
            latent_track_color_seed(&poisoned),
            "+infinity at {index}"
        );
        poisoned[index] = f32::NEG_INFINITY;
        assert_eq!(
            neutral,
            latent_track_color_seed(&poisoned),
            "-infinity at {index}"
        );
    }
}

#[test]
fn a_finite_embedding_keeps_the_colour_it_had_before_the_guard() {
    let seed = latent_track_color_seed(&EMBEDDING);
    // Slice sums are x = 0.5, y = 1.0 and z = -0.6, hence the hue atan2(1, 0.5) and the
    // saturation 0.45 + 0.3 * 0.6 / 2.1. The non-finite guard must not move them.
    assert!((seed.hue_degrees - 63.43495).abs() <= 1e-3);
    assert!((seed.saturation - 0.5357143).abs() <= 1e-3);
}

#[test]
fn non_finite_hsl_parts_convert_to_the_neutral_colour_instead_of_throwing() {
    let neutral = TrackColorSeed::new(0.0, 0.0).to_argb(DEFAULT_LIGHTNESS);
    assert_eq!(0xFF808080u32 as i32, neutral);
    // Each part falls back on its own: a NaN hue can arrive beside a finite saturation,
    // lightness is a caller-supplied argument, and roundToInt() throws on any of them.
    assert_eq!(
        neutral,
        TrackColorSeed::new(f32::NAN, f32::NAN).to_argb(DEFAULT_LIGHTNESS)
    );
    assert_eq!(
        neutral,
        TrackColorSeed::new(f32::INFINITY, f32::NEG_INFINITY).to_argb(DEFAULT_LIGHTNESS)
    );
    assert_eq!(
        neutral,
        TrackColorSeed::new(f32::NAN, 0.0).to_argb(f32::NAN)
    );
    assert_eq!(
        neutral,
        TrackColorSeed::new(0.0, f32::NAN).to_argb(f32::NEG_INFINITY)
    );
    assert_eq!(
        neutral,
        TrackColorSeed::new(f32::NAN, f32::NAN).to_argb(f32::INFINITY)
    );
}

#[test]
fn hsl_primaries_convert_to_opaque_argb() {
    assert_eq!(
        0xFFFF0000u32 as i32,
        TrackColorSeed::new(0.0, 1.0).to_argb(DEFAULT_LIGHTNESS)
    );
    assert_eq!(
        0xFF00FF00u32 as i32,
        TrackColorSeed::new(120.0, 1.0).to_argb(DEFAULT_LIGHTNESS)
    );
    assert_eq!(
        0xFF0000FFu32 as i32,
        TrackColorSeed::new(240.0, 1.0).to_argb(DEFAULT_LIGHTNESS)
    );
}

// Extra: the identity hue is the Java hash mod 360, never negative.
#[test]
fn identity_hue_is_the_java_hash_mod_360() {
    // "track-a".hashCode() on the JVM.
    let hash = crate::kt::java_string_hash("track-a");
    assert_eq!(
        ((hash % 360) + 360) % 360,
        identity_track_color_seed("track-a").hue_degrees as i32
    );
    assert_eq!(
        TrackColorSeed::new(0.0, 0.42),
        identity_track_color_seed("")
    );
}
