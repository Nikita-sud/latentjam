// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: composeApp/src/androidMain/.../app/TrackAccent.android.kt (sampleArtworkAccentArgb).

//! The cover's accent colour, as the phone picks it: on a copy at most 192 px a side, near-black,
//! near-white and grey pixels are skipped; the rest fall into 32 × 32 × 32 buckets; the bucket
//! with the most pixels, weighted up by how saturated its average is, wins, and its average is
//! the colour.

use std::collections::HashMap;

/// The side the phone samples at (`ARTWORK_SAMPLE_SIDE` × 2).
pub const SAMPLE_SIDE: u32 = 192;

/// The accent of tightly packed RGBA pixels, or `None` when every pixel is dark, light or grey.
pub fn accent(rgba: &[u8]) -> Option<[u8; 3]> {
    #[derive(Default)]
    struct Bucket {
        count: u32,
        r: u64,
        g: u64,
        b: u64,
    }
    let mut buckets: HashMap<u32, Bucket> = HashMap::new();
    for px in rgba.as_chunks::<4>().0 {
        let (r, g, b) = (px[0] as i32, px[1] as i32, px[2] as i32);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        if max < 24 || min > 236 || max - min < 24 {
            continue;
        }
        let key = (((r >> 3) << 10) | ((g >> 3) << 5) | (b >> 3)) as u32;
        let e = buckets.entry(key).or_default();
        e.count += 1;
        e.r += r as u64;
        e.g += g as u64;
        e.b += b as u64;
    }
    let mut best: Option<(f32, [u8; 3])> = None;
    // Ties go to the smaller key, so the choice does not depend on hash order.
    let mut keys: Vec<&u32> = buckets.keys().collect();
    keys.sort();
    for k in keys {
        let b = &buckets[k];
        let n = b.count as u64;
        let avg = [(b.r / n) as u8, (b.g / n) as u8, (b.b / n) as u8];
        let sat = (avg.iter().max().unwrap() - avg.iter().min().unwrap()) as f32;
        let score = b.count as f32 * (1.0 + sat / 255.0);
        if best.is_none_or(|(s, _)| score > s) {
            best = Some((score, avg));
        }
    }
    best.map(|(_, c)| c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(c: [u8; 3], n: usize) -> Vec<u8> {
        std::iter::repeat_n([c[0], c[1], c[2], 255], n)
            .flatten()
            .collect()
    }

    #[test]
    fn greys_and_extremes_have_no_accent() {
        let mut img = px([0, 0, 0], 50);
        img.extend(px([250, 250, 250], 50));
        img.extend(px([120, 122, 125], 50));
        assert_eq!(accent(&img), None);
    }

    #[test]
    fn the_biggest_colour_wins() {
        let mut img = px([216, 52, 63], 60);
        img.extend(px([30, 144, 255], 40));
        img.extend(px([10, 10, 10], 400));
        assert_eq!(accent(&img), Some([216, 52, 63]));
    }

    #[test]
    fn saturation_outweighs_a_slightly_bigger_dull_colour() {
        // 100 dull (sat 30) vs 70 vivid (sat 200): 100 × 1.12 = 112 < 70 × 1.78 = 125.
        let mut img = px([110, 100, 80], 100);
        img.extend(px([220, 40, 20], 70));
        assert_eq!(accent(&img), Some([220, 40, 20]));
    }

    #[test]
    fn bucket_average_is_integer_like_kotlin() {
        // Two shades in one bucket: their integer average.
        let mut img = px([200, 40, 40], 1);
        img.extend(px([203, 43, 41], 1));
        assert_eq!(accent(&img), Some([201, 41, 40]));
    }
}
