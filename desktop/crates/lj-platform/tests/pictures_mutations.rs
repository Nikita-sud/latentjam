// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Damaged pictures never panic, loop or allocate past the bound: our own BMP and GIF decoders
//! (and the walk that tells a cut picture, `pictures::whole`) on seeded mutations of the
//! synthetic pictures (bit flips, random bytes, runs, truncation, stretches duplicated or
//! deleted, size fields made huge; see lj-codecs'
//! `tests/support/mutate.rs`), and on this system [`pictures::decode`] (the system's decoder on
//! macOS and Windows) over fewer of them. The allocation bound is the decoded size the module
//! allows ([`pictures::MAX_DECODED_BYTES`]) plus a small multiple of the input: a damaged header
//! may honestly ask for a large picture, never for more.

#[allow(dead_code)]
#[path = "../../lj-codecs/tests/support/mutate.rs"]
mod mutate;
#[path = "pictures_support/mod.rs"]
mod support;

use std::time::Duration;

use lj_platform::pictures::{self, bmp, gif};
use support::{BmpPixels, GifImage};

fn cap(input: usize) -> i64 {
    pictures::MAX_DECODED_BYTES as i64 + input as i64 * 64 + (1 << 20)
}

fn seeds() -> Vec<(String, Vec<u8>)> {
    let rgba = support::pattern(9, 6, 7);
    let table: Vec<[u8; 3]> = (0..16).map(|i| [i * 16, 255 - i * 16, i * 3]).collect();
    let idx: Vec<u8> = (0..9 * 6).map(|i| (i * 7 % 16) as u8).collect();
    let mut out = vec![
        (
            "bmp 24".to_string(),
            support::bmp(9, 6, BmpPixels::Rgb24(&rgba), false),
        ),
        (
            "bmp 32 v5".to_string(),
            support::bmp(9, 6, BmpPixels::Rgba32(&rgba), true),
        ),
        (
            "bmp 4".to_string(),
            support::bmp(
                9,
                6,
                BmpPixels::Indexed {
                    bits: 4,
                    palette: &table,
                    indices: &idx,
                },
                false,
            ),
        ),
        (
            "bmp 565".to_string(),
            support::bmp(9, 6, BmpPixels::Rgb565(&rgba), false),
        ),
    ];
    let noise: Vec<u8> = {
        let mut r = support::Rng(99);
        (0..40 * 30).map(|_| r.next() as u8 % 16).collect()
    };
    let image = |indices: &'static [u8], w, h, interlaced, transparent| GifImage {
        left: 1,
        top: 1,
        w,
        h,
        indices,
        local: None,
        interlaced,
        transparent,
    };
    let noise: &'static [u8] = noise.leak();
    let idx: &'static [u8] = idx.leak();
    out.push((
        "gif noise".to_string(),
        support::gif((42, 32), Some(&table), &[image(noise, 40, 30, false, None)]),
    ));
    out.push((
        "gif interlaced".to_string(),
        support::gif(
            (11, 8),
            Some(&table),
            &[
                image(idx, 9, 6, true, Some(3)),
                image(idx, 9, 6, false, None),
            ],
        ),
    ));
    out.push((
        "webp".to_string(),
        support::webp_solid(7, 4, [9, 99, 199, 255]),
    ));
    out
}

#[test]
fn damaged_bmps_and_gifs_never_break_our_decoders() {
    mutate::run(
        "own decoders",
        seeds(),
        4000,
        400,
        cap,
        Duration::from_secs(20),
        |input| {
            let _ = bmp::decode(input);
            let _ = gif::decode(input);
            let _ = pictures::whole::cut_short(input);
            if let Some(layout) = gif::layout(input) {
                let (w, h) = (layout.image_width, layout.image_height);
                // Small enough that the image built here and the picture stay under the bound.
                let small = |a: u32, b: u32| u64::from(a) * u64::from(b) <= 1 << 22;
                if small(w, h) && small(layout.width, layout.height) {
                    let image = vec![7u8; w as usize * h as usize * 4];
                    let _ = gif::place(&layout, &image);
                }
            }
        },
    );
}

#[test]
fn damaged_pictures_never_break_this_systems_decoder() {
    mutate::run(
        "system decoder",
        seeds(),
        300,
        60,
        cap,
        Duration::from_secs(20),
        |input| {
            if let Some(p) = pictures::decode(input, 16 << 20) {
                assert_eq!(p.rgba.len(), p.width as usize * p.height as usize * 4);
            }
        },
    );
}
