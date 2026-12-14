// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `TrackColorSeed.kt`: the platform-neutral HSL seed used by the player UI and the system
//! media artwork, from an audio embedding or from a track id.

use crate::kt;

/// Hue in degrees and saturation of a track's colour.
///
/// Equality is Kotlin's data-class equality, which compares `Float` fields with `Float.compare`:
/// NaN equals NaN and `0.0` differs from `-0.0`.
#[derive(Clone, Copy, Debug)]
pub struct TrackColorSeed {
    pub hue_degrees: f32,
    pub saturation: f32,
}

impl PartialEq for TrackColorSeed {
    fn eq(&self, other: &TrackColorSeed) -> bool {
        kt::float_equals(self.hue_degrees, other.hue_degrees)
            && kt::float_equals(self.saturation, other.saturation)
    }
}

impl TrackColorSeed {
    pub fn new(hue_degrees: f32, saturation: f32) -> TrackColorSeed {
        TrackColorSeed {
            hue_degrees,
            saturation,
        }
    }

    /// Converts the seed to an opaque Android-compatible ARGB integer (Kotlin's default lightness is
    /// 0.5). A seed assembled by hand may hold a non-finite part, and `roundToInt` throws on NaN, so
    /// each non-finite part falls back to the neutral value: a colour is never worth a crash.
    pub fn to_argb(&self, lightness: f32) -> i32 {
        let hue_in = if self.hue_degrees.is_finite() {
            self.hue_degrees
        } else {
            0.0
        };
        let hue = (hue_in % 360.0 + 360.0) % 360.0;
        let sat_in = if self.saturation.is_finite() {
            self.saturation
        } else {
            0.0
        };
        let sat = kt::coerce_in_f32(sat_in, 0.0, 1.0);
        let light_in = if lightness.is_finite() {
            lightness
        } else {
            0.5
        };
        let light = kt::coerce_in_f32(light_in, 0.0, 1.0);
        let chroma = (1.0 - (2.0 * light - 1.0).abs()) * sat;
        let section = hue / 60.0;
        let secondary = chroma * (1.0 - (section % 2.0 - 1.0).abs());
        let (red_prime, green_prime, blue_prime) = match section as i32 {
            0 => (chroma, secondary, 0.0),
            1 => (secondary, chroma, 0.0),
            2 => (0.0, chroma, secondary),
            3 => (0.0, secondary, chroma),
            4 => (secondary, 0.0, chroma),
            _ => (chroma, 0.0, secondary),
        };
        let matched = light - chroma / 2.0;
        let red = kt::round_f32_to_i32((red_prime + matched) * 255.0).clamp(0, 255);
        let green = kt::round_f32_to_i32((green_prime + matched) * 255.0).clamp(0, 255);
        let blue = kt::round_f32_to_i32((blue_prime + matched) * 255.0).clamp(0, 255);
        (0xFF << 24) | (red << 16) | (green << 8) | blue
    }
}

/// The lightness Kotlin's `toArgb()` uses when none is given.
pub const DEFAULT_LIGHTNESS: f32 = 0.5;

/// Maps an embedding direction to a stable colour.
///
/// Magnitudes are ignored (the audio vectors are L2-normalised): the signed sums of three slices
/// keep the direction, so acoustically nearby tracks get nearby hues. A vector that is not a
/// direction (a NaN or an infinity anywhere) gets the neutral seed, as one shorter than three does;
/// otherwise the poison would spread through `atan2` into a seed no renderer can draw.
pub fn latent_track_color_seed(embedding: &[f32]) -> TrackColorSeed {
    if embedding.len() < 3 {
        return TrackColorSeed::new(0.0, 0.0);
    }
    let slice = embedding.len() / 3;
    let signed_sum = |from: usize, to: usize| -> f32 {
        let mut sum = 0.0f32;
        for &value in &embedding[from..to] {
            sum += value;
        }
        sum
    };
    let x = signed_sum(0, slice);
    let y = signed_sum(slice, slice * 2);
    let z = signed_sum(slice * 2, embedding.len());
    // A non-finite component always poisons the sum of its slice, so three checks cover the array.
    if !x.is_finite() || !y.is_finite() || !z.is_finite() {
        return TrackColorSeed::new(0.0, 0.0);
    }
    let pi = std::f64::consts::PI as f32;
    let hue = ((kt::atan2_f32(y, x) / (2.0 * pi) + 1.0) % 1.0) * 360.0;
    let saturation = kt::coerce_in_f32(
        0.45 + 0.3 * (z.abs() / (x.abs() + y.abs() + z.abs() + 1e-6)),
        0.35,
        0.8,
    );
    TrackColorSeed::new(hue, saturation)
}

/// Stable identity colour used before an embedding exists: the id's Java `String.hashCode`, mod 360.
pub fn identity_track_color_seed(id: &str) -> TrackColorSeed {
    let hash = kt::java_string_hash(id);
    let hue = ((hash % 360) + 360) % 360;
    TrackColorSeed::new(hue as f32, 0.42)
}

#[cfg(test)]
mod tests;
