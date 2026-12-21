// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The desktop's parallel and vector forms of SMART's scans give the plain loops' floats bit for
//! bit: the hub pass on rows built to expose any change of summation or top-k order (ties, zero
//! rows, duplicated rows) and on stored halves, and the centred scans (rows centred by the vector
//! kernels, spread over the workers) against the plain formula summed one row at a time. They run
//! on every target CI builds, with the vector kernels this target has.

#![allow(clippy::needless_range_loop)]

use std::sync::Arc;

use lj_analysis::half;
use lj_smart::snapshot::hub::{
    compute_hub_penalty, compute_hub_penalty_reference, HUB_ANCHOR_SAMPLE,
};
use lj_smart::snapshot::{AudioRow, CentredRows, Portable, ScaledRows, AUDIO_DIM, TEXT_DIM};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
    }
}

fn bits(v: &[f32]) -> Vec<u32> {
    v.iter().map(|x| x.to_bits()).collect()
}

fn rows_of(rng: &mut Rng, n: usize, dim: usize) -> Vec<f32> {
    (0..n * dim).map(|_| rng.unit()).collect()
}

/// Centred-looking rows: unit rows, some duplicated (ties), some zero.
fn centred_matrix(rng: &mut Rng, n: usize, dim: usize) -> Vec<f32> {
    let mut m = rows_of(rng, n, dim);
    for r in 0..n {
        let row = &mut m[r * dim..(r + 1) * dim];
        if r % 17 == 5 {
            row.fill(0.0);
            continue;
        }
        let norm = row.iter().map(|x| x * x).sum::<f32>().sqrt();
        row.iter_mut().for_each(|x| *x /= norm);
    }
    for r in (3..n).step_by(11) {
        let (a, b) = m.split_at_mut(r * dim);
        b[..dim].copy_from_slice(&a[(r - 3) * dim..(r - 2) * dim]);
    }
    m
}

#[test]
fn the_parallel_hub_pass_gives_the_reference_penalties() {
    let mut rng = Rng(0x40b);
    for &(n, dim, limit) in &[
        (1usize, 8usize, HUB_ANCHOR_SAMPLE),
        (2, 8, HUB_ANCHOR_SAMPLE),
        (5, 3, HUB_ANCHOR_SAMPLE),
        (11, 16, HUB_ANCHOR_SAMPLE),
        (129, 33, HUB_ANCHOR_SAMPLE),
        (300, 24, 37),
        (300, 24, 1),
        (300, 24, 2),
        (1_500, 96, HUB_ANCHOR_SAMPLE),
    ] {
        let rows = CentredRows::matrix(centred_matrix(&mut rng, n, dim), dim, None);
        let expected = compute_hub_penalty_reference(&rows, limit, &Portable);
        let actual = compute_hub_penalty(&rows, limit, &Portable);
        assert_eq!(
            bits(&expected),
            bits(&actual),
            "n {n} dim {dim} limit {limit}"
        );
    }
    // Rows recomputed from halves (the snapshot's audio space), a sampled library.
    let (n, dim) = (1_100, 960);
    let raw: Vec<Vec<f32>> = (0..n)
        .map(|_| (0..dim).map(|_| half::round(rng.unit())).collect())
        .collect();
    let refs: Vec<Option<&[f32]>> = raw.iter().map(|r| Some(r.as_slice())).collect();
    let scales: Vec<f32> = raw
        .iter()
        .map(|r| 1.0 / r.iter().map(|x| x * x).sum::<f32>().sqrt())
        .collect();
    let scaled = Arc::new(ScaledRows::new(&refs, &scales, dim));
    let mean: Vec<f32> = (0..dim).map(|_| rng.unit() * 0.01).collect();
    let centred_scales: Vec<f32> = (0..n).map(|_| 1.0 + rng.unit() * 0.1).collect();
    let rows = CentredRows::recomputed(scaled, mean, centred_scales, None);
    let expected = compute_hub_penalty_reference(&rows, HUB_ANCHOR_SAMPLE, &Portable);
    let actual = compute_hub_penalty(&rows, HUB_ANCHOR_SAMPLE, &Portable);
    assert_eq!(bits(&expected), bits(&actual), "recomputed halves");
}

/// Stored rows recomputed from halves (the snapshot's audio space): `n` rows, a few absent.
fn recomputed_halves(rng: &mut Rng, n: usize, dim: usize) -> (CentredRows, Vec<Vec<f32>>) {
    let raw: Vec<Vec<f32>> = (0..n)
        .map(|_| (0..dim).map(|_| half::round(rng.unit())).collect())
        .collect();
    let refs: Vec<Option<&[f32]>> = raw
        .iter()
        .enumerate()
        .map(|(r, v)| (r % 97 != 3).then_some(v.as_slice()))
        .collect();
    let scales: Vec<f32> = raw
        .iter()
        .map(|r| 1.0 / r.iter().map(|x| x * x).sum::<f32>().sqrt())
        .collect();
    let scaled = Arc::new(ScaledRows::new(&refs, &scales, dim));
    let mean: Vec<f32> = (0..dim).map(|_| rng.unit() * 0.01).collect();
    let centred_scales: Vec<f32> = (0..n).map(|_| 1.0 + rng.unit() * 0.1).collect();
    let rows = CentredRows::recomputed(scaled, mean, centred_scales, None);
    (rows, raw)
}

#[test]
fn every_half_widens_as_smart_widens_it() {
    for h in 0..=u16::MAX {
        assert_eq!(
            lj_smart_kernels::plain::half_to_float(h).to_bits(),
            half::to_float(h).to_bits(),
            "half {h:#06x}"
        );
    }
}

#[test]
fn centred_scans_over_the_workers_give_the_plain_sums() {
    let mut rng = Rng(0x5ca7);
    let (n, dim) = (5_000, 960);
    let (rows, _) = recomputed_halves(&mut rng, n, dim);
    for reference in [0usize, 3, 4_999] {
        let order: Vec<usize> = (0..n).rev().collect();
        let mut got = vec![f32::NAN; n];
        rows.dots(reference, &order, n, &mut got, Some(&Portable));
        let query = rows.row(reference);
        for r in 0..n {
            // `CentredRows.dot`'s sum, one row at a time: d ascending from +0.0.
            let row = rows.row(r);
            let mut sum = 0f32;
            for d in 0..dim {
                sum += row[d] * query[d];
            }
            assert_eq!(
                sum.to_bits(),
                got[r].to_bits(),
                "reference {reference} row {r}"
            );
        }
    }
}

#[test]
fn centred_rows_from_halves_are_the_plain_formula() {
    let mut rng = Rng(0xa11);
    let (n, dim) = (300, 37);
    let raw: Vec<Vec<f32>> = (0..n)
        .map(|_| (0..dim).map(|_| half::round(rng.unit() * 3.0)).collect())
        .collect();
    let refs: Vec<Option<&[f32]>> = raw
        .iter()
        .enumerate()
        .map(|(r, v)| (r % 7 != 2).then_some(v.as_slice()))
        .collect();
    let scales: Vec<f32> = (0..n).map(|_| rng.unit()).collect();
    let scaled = Arc::new(ScaledRows::new(&refs, &scales, dim));
    let mean: Vec<f32> = (0..dim).map(|_| rng.unit()).collect();
    let centred_scales: Vec<f32> = (0..n).map(|_| rng.unit() * 4.0).collect();
    let rows = CentredRows::recomputed(scaled.clone(), mean.clone(), centred_scales.clone(), None);
    for r in 0..n {
        let got = rows.row(r);
        for d in 0..dim {
            // `copy_into` (zeros for an absent row, else value × scale), then centred.
            let stored = if refs[r].is_some() {
                raw[r][d] * scales[r]
            } else {
                0.0
            };
            let want = (stored - mean[d]) * centred_scales[r];
            assert_eq!(want.to_bits(), got[d].to_bits(), "row {r} d {d}");
        }
    }
}

#[test]
fn every_finite_half_comes_back_from_a_round_trip_as_itself() {
    for h in 0..=u16::MAX {
        let finite = h & 0x7c00 != 0x7c00;
        if finite {
            assert_eq!(half::to_half(half::to_float(h)), h, "half {h:#06x}");
        }
    }
}

#[test]
fn rows_handed_over_as_halves_are_stored_as_their_floats_would_be() {
    let mut rng = Rng(0x4a1f);
    let dim = 24;
    // Random halves and the awkward ones: zeros, subnormals, the largest, infinities, NaNs.
    let special: [u16; 9] = [0, 0x8000, 1, 0x83ff, 0x7bff, 0x7c00, 0xfc00, 0x7e01, 0xfd55];
    for with_specials in [false, true] {
        let rows: Vec<Vec<u16>> = (0..9)
            .map(|r| {
                (0..dim)
                    .map(|d| {
                        let s = special[(r + d) % special.len()];
                        let finite = s & 0x7c00 != 0x7c00;
                        if (d % 3 == 0) && (with_specials || finite) {
                            s
                        } else {
                            half::to_half(rng.unit())
                        }
                    })
                    .collect()
            })
            .collect();
        let floats: Vec<Vec<f32>> = rows
            .iter()
            .map(|r| r.iter().map(|&h| half::to_float(h)).collect())
            .collect();
        let scales: Vec<f32> = (0..rows.len()).map(|_| rng.unit()).collect();
        let by_floats: Vec<Option<&[f32]>> = floats.iter().map(|v| Some(v.as_slice())).collect();
        let by_halves: Vec<AudioRow<'_>> = rows.iter().map(|v| AudioRow::Halves(v)).collect();
        let expected = ScaledRows::new(&by_floats, &scales, dim);
        let actual = ScaledRows::from_audio_rows(&by_halves, &scales, dim);
        assert_eq!(
            format!("{expected:?}"),
            format!("{actual:?}"),
            "with infinities and NaNs {with_specials}"
        );
        // And mixed with float rows.
        let mixed: Vec<AudioRow<'_>> = (0..rows.len())
            .map(|r| {
                if r % 2 == 0 {
                    AudioRow::Halves(&rows[r])
                } else {
                    AudioRow::Floats(&floats[r])
                }
            })
            .collect();
        let mixed = ScaledRows::from_audio_rows(&mixed, &scales, dim);
        assert_eq!(format!("{expected:?}"), format!("{mixed:?}"));
    }
}

#[test]
fn rows_read_in_place_from_a_shared_buffer_are_the_rows_a_copy_holds() {
    // The sound's rows and Engine B's.
    for dim in [AUDIO_DIM, TEXT_DIM] {
        shared_rows_are_the_copied_ones(dim);
    }
}

fn shared_rows_are_the_copied_ones(dim: usize) {
    let mut rng = Rng(0x5eed);
    let slots = 7;
    let buffer: Arc<Vec<u16>> = Arc::new(
        (0..slots * dim)
            .map(|i| {
                if i % 11 == 0 {
                    1
                } else {
                    half::to_half(rng.unit())
                }
            })
            .collect(),
    );
    // Rows in another order than the buffer's, one absent (too short).
    let order = [4usize, 0, 6, 2, 5];
    let short = [0f32; 3];
    let mut rows: Vec<AudioRow<'_>> = order
        .iter()
        .map(|&s| AudioRow::Shared {
            buffer: &buffer,
            start: s * dim,
            len: dim,
        })
        .collect();
    rows.insert(2, AudioRow::Floats(&short));
    let floats: Vec<Option<Vec<f32>>> = rows
        .iter()
        .map(|r| {
            r.halves()
                .map(|h| h.iter().map(|&b| half::to_float(b)).collect())
        })
        .collect();
    let by_floats: Vec<Option<&[f32]>> = floats
        .iter()
        .map(|v| v.as_deref().or(Some(&short[..])))
        .collect();
    let scales: Vec<f32> = (0..rows.len()).map(|_| rng.unit()).collect();
    let expected = ScaledRows::new(&by_floats, &scales, dim);
    let actual = ScaledRows::from_audio_rows(&rows, &scales, dim);
    assert!(actual.shares_rows());
    assert_eq!(actual.value_bytes(), 0);
    let mean: Vec<f32> = (0..dim).map(|_| rng.unit()).collect();
    for r in 0..rows.len() {
        assert_eq!(actual.present(r), expected.present(r));
        let bits = |v: Vec<f32>| v.into_iter().map(f32::to_bits).collect::<Vec<_>>();
        assert_eq!(bits(actual.row(r)), bits(expected.row(r)), "row {r}");
        for d in 0..dim {
            assert_eq!(actual.get(r, d).to_bits(), expected.get(r, d).to_bits());
        }
        let (mut a, mut e) = (vec![0f32; dim], vec![0f32; dim]);
        actual.centre_into(r, &mean, 0.7, &mut a);
        expected.centre_into(r, &mean, 0.7, &mut e);
        assert_eq!(bits(a), bits(e), "centred row {r}");
    }
    // Rows from two buffers, or an infinite half, are copied as before.
    let other = Arc::new(buffer.as_ref().clone());
    let two = [
        AudioRow::Shared {
            buffer: &buffer,
            start: 0,
            len: dim,
        },
        AudioRow::Shared {
            buffer: &other,
            start: dim,
            len: dim,
        },
    ];
    assert!(!ScaledRows::from_audio_rows(&two, &scales, dim).shares_rows());
    let mut infinite = buffer.as_ref().clone();
    infinite[3] = 0x7c00;
    let infinite = Arc::new(infinite);
    let one = [AudioRow::Shared {
        buffer: &infinite,
        start: 0,
        len: dim,
    }];
    assert!(!ScaledRows::from_audio_rows(&one, &scales, dim).shares_rows());
}
