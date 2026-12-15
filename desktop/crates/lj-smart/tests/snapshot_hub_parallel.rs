// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The parallel hub pass gives the reference pass's penalties bit for bit, on rows built to
//! expose any change of summation or top-k order (ties, zero rows, duplicated rows) and on stored
//! halves. It runs on every target CI builds, with the vector kernels this target has.

use std::sync::Arc;

use lj_analysis::half;
use lj_smart::snapshot::hub::{
    compute_hub_penalty, compute_hub_penalty_reference, HUB_ANCHOR_SAMPLE,
};
use lj_smart::snapshot::{CentredRows, Portable, ScaledRows};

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
