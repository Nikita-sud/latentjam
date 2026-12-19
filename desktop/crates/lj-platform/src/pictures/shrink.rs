// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A picture made smaller, for the media controls ([`super::media_artwork`]): every new pixel
//! the average of the source area it covers (a box filter over exact, fractional areas, the
//! classic "area" reduction), so nothing is skipped and nothing aliases. The averaging is done
//! in linear light (sRGB decoded, then encoded again), so fine light and dark detail keeps its
//! brightness instead of turning darker as averaging the stored values does, and with alpha
//! premultiplied, so the colour of a transparent pixel never bleeds into its neighbours.
//!
//! The picture is read one source row at a time, each row made narrow once, and added into the
//! one or two new rows it covers: besides the new picture, only a few rows of numbers are held.

use super::Picture;

/// `picture` with its longer side at most `edge`: as it is when it is no larger, else scaled
/// down keeping its proportions (each side rounded, never below one pixel). `None` for pixels
/// that do not match the picture's size, or an `edge` of 0.
pub fn within(picture: Picture, edge: u32) -> Option<Picture> {
    let (w, h) = (picture.width, picture.height);
    if edge == 0 || w == 0 || h == 0 || picture.rgba.len() as u64 != u64::from(w) * u64::from(h) * 4
    {
        return None;
    }
    let (nw, nh) = size_within(w, h, edge);
    if (nw, nh) == (w, h) {
        return Some(picture);
    }
    Some(shrink(&picture, nw, nh))
}

/// The size `width` × `height` takes with its longer side at most `edge` (never scaled up).
pub fn size_within(width: u32, height: u32, edge: u32) -> (u32, u32) {
    let long = u64::from(width.max(height));
    let edge = u64::from(edge);
    if long <= edge {
        return (width, height);
    }
    let side = |s: u32| ((u64::from(s) * edge + long / 2) / long).clamp(1, edge) as u32;
    (side(width), side(height))
}

/// For one axis: each new pixel's first source pixel and the share of every source pixel from
/// there on (shares of one new pixel add up to 1).
struct Spans {
    starts: Vec<usize>,
    weights: Vec<Vec<f32>>,
}

fn spans(from: u32, to: u32) -> Spans {
    let scale = f64::from(from) / f64::from(to);
    let mut starts = Vec::with_capacity(to as usize);
    let mut weights = Vec::with_capacity(to as usize);
    for i in 0..to {
        let (a, b) = (f64::from(i) * scale, f64::from(i + 1) * scale);
        // A hair inside the ends, so that rounding never adds a source pixel of no share (and
        // a source row never seems to cover more than the two new rows it can).
        let first = (a + 1e-9).floor() as usize;
        let last = ((b - 1e-9).ceil() as usize).clamp(first + 1, from as usize);
        let w: Vec<f32> = (first..last)
            .map(|s| {
                let (lo, hi) = (a.max(s as f64), b.min(s as f64 + 1.0));
                ((hi - lo).max(0.0) / scale) as f32
            })
            .collect();
        starts.push(first);
        weights.push(w);
    }
    Spans { starts, weights }
}

/// sRGB's stored values in linear light (IEC 61966-2-1).
fn linear_table() -> [f32; 256] {
    let mut t = [0f32; 256];
    for (i, v) in t.iter_mut().enumerate() {
        let c = i as f64 / 255.0;
        *v = if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        } as f32;
    }
    t
}

fn encode_srgb(linear: f32) -> u8 {
    let l = f64::from(linear.clamp(0.0, 1.0));
    let c = if l <= 0.003_130_8 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    };
    (c * 255.0).round().clamp(0.0, 255.0) as u8
}

fn shrink(picture: &Picture, nw: u32, nh: u32) -> Picture {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let (nw_, nh_) = (nw as usize, nh as usize);
    let linear = linear_table();
    let across = spans(picture.width, nw);
    let down = spans(picture.height, nh);
    // A source row made narrow (premultiplied linear RGBA), and the new rows being summed.
    let mut narrow = vec![0f32; nw_ * 4];
    let mut sums = vec![vec![0f32; nw_ * 4]; 2];
    // Which new row each of `sums` holds.
    let mut held = [0usize, 1];
    let mut rgba = vec![0u8; nw_ * nh_ * 4];
    let mut next_out = 0usize;
    for y in 0..h {
        let row = &picture.rgba[y * w * 4..(y + 1) * w * 4];
        for (x, out) in narrow.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let mut acc = [0f32; 4];
            let start = across.starts[x];
            for (k, &share) in across.weights[x].iter().enumerate() {
                let p = &row[(start + k) * 4..(start + k) * 4 + 4];
                let a = f32::from(p[3]) / 255.0 * share;
                acc[0] += linear[usize::from(p[0])] * a;
                acc[1] += linear[usize::from(p[1])] * a;
                acc[2] += linear[usize::from(p[2])] * a;
                acc[3] += a;
            }
            *out = acc;
        }
        // Add the row into every new row it covers (one or two: the scale is at least 1).
        let mut oy = next_out;
        while oy < nh_ && down.starts[oy] <= y {
            let k = y - down.starts[oy];
            if let Some(&share) = down.weights[oy].get(k) {
                let slot = if held[0] == oy { 0 } else { 1 };
                for (s, n) in sums[slot].iter_mut().zip(&narrow) {
                    *s += n * share;
                }
            }
            oy += 1;
        }
        // A new row whose last source row this was is done: written out, its slot reused.
        while next_out < nh_ && down.starts[next_out] + down.weights[next_out].len() <= y + 1 {
            let slot = if held[0] == next_out { 0 } else { 1 };
            let out = &mut rgba[next_out * nw_ * 4..(next_out + 1) * nw_ * 4];
            for (o, s) in out
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(sums[slot].as_chunks::<4>().0)
            {
                let a = s[3];
                if a <= 0.0 {
                    *o = [0; 4];
                    continue;
                }
                *o = [
                    encode_srgb(s[0] / a),
                    encode_srgb(s[1] / a),
                    encode_srgb(s[2] / a),
                    (a * 255.0).round().clamp(0.0, 255.0) as u8,
                ];
            }
            sums[slot].iter_mut().for_each(|v| *v = 0.0);
            held[slot] = next_out + 2;
            next_out += 1;
        }
    }
    Picture {
        width: nw,
        height: nh,
        rgba,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, p: [u8; 4]) -> Picture {
        Picture {
            width: w,
            height: h,
            rgba: p.repeat((w * h) as usize),
        }
    }

    #[test]
    fn the_size_keeps_the_proportions() {
        assert_eq!(size_within(200, 100, 512), (200, 100));
        assert_eq!(size_within(512, 512, 512), (512, 512));
        assert_eq!(size_within(2048, 2048, 512), (512, 512));
        assert_eq!(size_within(1000, 600, 512), (512, 307));
        assert_eq!(size_within(300, 900, 512), (171, 512));
        assert_eq!(size_within(2048, 1, 512), (512, 1));
        assert_eq!(size_within(5000, 3, 512), (512, 1));
    }

    #[test]
    fn one_colour_stays_that_colour() {
        for (w, h, nw, nh) in [(1000, 600, 512, 307), (7, 3, 2, 1), (513, 512, 512, 511)] {
            let got = within(solid(w, h, [200, 30, 90, 255]), nw.max(nh)).unwrap();
            assert_eq!((got.width, got.height), (nw, nh));
            for p in got.rgba.as_chunks::<4>().0 {
                assert_eq!(*p, [200, 30, 90, 255]);
            }
        }
    }

    #[test]
    fn every_new_pixel_is_made_at_any_ratio() {
        // A new row or column left out would stay transparent; one counted twice would not stay
        // the one colour.
        for w in 1..40 {
            for h in [1, 2, 3, 7, 19, 40] {
                for edge in 1..w.max(h) {
                    let got = within(solid(w, h, [90, 160, 30, 200]), edge).unwrap();
                    assert_eq!((got.width, got.height), size_within(w, h, edge));
                    for p in got.rgba.as_chunks::<4>().0 {
                        assert_eq!(*p, [90, 160, 30, 200], "{w} x {h} to {edge}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_small_picture_is_left_as_it_is() {
        let p = solid(3, 2, [1, 2, 3, 4]);
        assert_eq!(within(p.clone(), 3), Some(p));
        let mut bad = solid(3, 2, [1, 2, 3, 4]);
        bad.rgba.pop();
        assert_eq!(within(bad, 1), None);
        assert_eq!(within(solid(3, 2, [0; 4]), 0), None);
    }

    #[test]
    fn black_and_white_average_in_linear_light() {
        // A 2 x 2 checker made one pixel: half the light, which sRGB stores as 188, not 128.
        let mut rgba = Vec::new();
        for v in [0u8, 255, 255, 0] {
            rgba.extend_from_slice(&[v, v, v, 255]);
        }
        let got = within(
            Picture {
                width: 2,
                height: 2,
                rgba,
            },
            1,
        )
        .unwrap();
        assert_eq!(got.rgba, [188, 188, 188, 255]);
    }

    #[test]
    fn a_transparent_pixel_lends_no_colour() {
        // Opaque red beside transparent green: half-covered red, no green at all.
        let got = within(
            Picture {
                width: 2,
                height: 1,
                rgba: vec![255, 0, 0, 255, 0, 255, 0, 0],
            },
            1,
        )
        .unwrap();
        assert_eq!(got.rgba, [255, 0, 0, 128]);
        // Wholly transparent stays transparent.
        let clear = within(solid(4, 4, [9, 9, 9, 0]), 2).unwrap();
        assert!(clear.rgba.iter().all(|&v| v == 0));
    }

    #[test]
    fn every_source_pixel_counts_by_its_area() {
        // Three columns to two: each new pixel is one whole column and half the middle one.
        let rgba = [0u8, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255].to_vec();
        let got = within(
            Picture {
                width: 3,
                height: 1,
                rgba,
            },
            2,
        )
        .unwrap();
        // A third of the light (two thirds black, one third white).
        let third = encode_srgb(1.0 / 3.0);
        assert_eq!(
            got.rgba,
            [third, third, third, 255, third, third, third, 255]
        );
        // Rows too: a picture 1 x 5 to 1 x 2, a white row in the middle, shared evenly.
        let mut tall = Vec::new();
        for v in [0u8, 0, 255, 0, 0] {
            tall.extend_from_slice(&[v, v, v, 255]);
        }
        let got = within(
            Picture {
                width: 1,
                height: 5,
                rgba: tall,
            },
            2,
        )
        .unwrap();
        let fifth = encode_srgb(0.5 / 2.5);
        assert_eq!(
            got.rgba,
            [fifth, fifth, fifth, 255, fifth, fifth, fifth, 255]
        );
    }
}
