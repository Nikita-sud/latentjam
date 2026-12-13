// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Compares two `embed` outputs (snapshot files of ljmap_cli / ljmap_ref) of the same input:
//! per snapshot the coordinate difference, both KL divergences and the overlap of the 10 nearest
//! neighbours; for the last snapshot the trustworthiness of each layout against the input.
//!
//!   ljmap_eval compare IN A B [--k 10]
//!   ljmap_eval libm                       how often expf/logf differ from f64-then-round

#[path = "../tests/common/data.rs"]
mod data;

use std::path::Path;

struct Snap {
    iteration: u32,
    kl: f32,
    y: Vec<f32>,
}

fn snaps(path: &str, n: usize) -> Vec<Snap> {
    let bytes = std::fs::read(path).expect("read snapshots");
    bytes
        .chunks_exact(8 + n * 8)
        .map(|c| Snap {
            iteration: u32::from_le_bytes(c[0..4].try_into().unwrap()),
            kl: f32::from_le_bytes(c[4..8].try_into().unwrap()),
            y: c[8..]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|v| f32::from_le_bytes(*v))
                .collect(),
        })
        .collect()
}

/// Indices of the `k` nearest rows to row `i` (squared distance in f64, ties by index).
fn nearest(rows: &[f32], dim: usize, n: usize, i: usize, k: usize) -> Vec<usize> {
    ranks(rows, dim, n, i).into_iter().take(k).collect()
}

/// All other rows ordered by distance from row `i`.
fn ranks(rows: &[f32], dim: usize, n: usize, i: usize) -> Vec<usize> {
    let me = &rows[i * dim..i * dim + dim];
    let mut d: Vec<(f64, usize)> = (0..n)
        .filter(|&j| j != i)
        .map(|j| {
            let other = &rows[j * dim..j * dim + dim];
            (
                me.iter()
                    .zip(other)
                    .map(|(a, b)| ((a - b) as f64).powi(2))
                    .sum::<f64>(),
                j,
            )
        })
        .collect();
    d.sort_by(|a, b| a.partial_cmp(b).unwrap());
    d.into_iter().map(|x| x.1).collect()
}

fn overlap(a: &[f32], b: &[f32], n: usize, k: usize) -> f64 {
    let mut hit = 0;
    for i in 0..n {
        let na = nearest(a, 2, n, i, k);
        let nb = nearest(b, 2, n, i, k);
        hit += na.iter().filter(|j| nb.contains(j)).count();
    }
    hit as f64 / (n * k) as f64
}

/// Venna & Kaski trustworthiness T(k) of layout `y` for input `rows`.
fn trustworthiness(rows: &[f32], dim: usize, y: &[f32], n: usize, k: usize) -> f64 {
    let mut penalty = 0f64;
    let mut rank_of = vec![0usize; n];
    for i in 0..n {
        for (r, j) in ranks(rows, dim, n, i).into_iter().enumerate() {
            rank_of[j] = r + 1;
        }
        for j in nearest(y, 2, n, i, k) {
            if rank_of[j] > k {
                penalty += (rank_of[j] - k) as f64;
            }
        }
    }
    let (n, k) = (n as f64, k as f64);
    1.0 - 2.0 / (n * k * (2.0 * n - 3.0 * k - 1.0)) * penalty
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("compare") if args.len() >= 5 => {
            let (rows, n, dim) = data::read_matrix(Path::new(&args[2])).expect("read input");
            let k = if args.get(5).map(String::as_str) == Some("--k") {
                args[6].parse().unwrap()
            } else {
                10
            };
            let a = snaps(&args[3], n);
            let b = snaps(&args[4], n);
            for (x, y) in a.iter().zip(&b) {
                let differing =
                    x.y.iter()
                        .zip(&y.y)
                        .filter(|(p, q)| p.to_bits() != q.to_bits())
                        .count();
                let max =
                    x.y.iter()
                        .zip(&y.y)
                        .map(|(p, q)| (p - q).abs())
                        .fold(0f32, f32::max);
                let spread = x.y.iter().map(|v| v.abs()).fold(0f32, f32::max);
                let ov = if differing == 0 {
                    1.0
                } else {
                    overlap(&x.y, &y.y, n, k)
                };
                println!(
                    "iteration {:4}: {differing:6} of {} coordinates differ, max |diff| {max:.3e} (layout half-width {spread:.3e}), KL {} vs {}, {k}-NN overlap {ov:.4}",
                    x.iteration,
                    x.y.len(),
                    x.kl,
                    y.kl
                );
            }
            if let (Some(x), Some(y)) = (a.last(), b.last()) {
                println!(
                    "trustworthiness T({k}): A {:.4}  B {:.4}",
                    trustworthiness(&rows, dim, &x.y, n, k),
                    trustworthiness(&rows, dim, &y.y, n, k)
                );
            }
        }
        Some("libm") => {
            let mut s = 42u64;
            let (mut de, mut dl) = (0, 0);
            let count = 10_000_000;
            for _ in 0..count {
                s = s
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let u = ((s >> 40) as f64 / 16_777_216.0) as f32;
                let xe = -120.0 * u;
                let xl = 1.0 + 80.0 * u;
                de += usize::from(xe.exp().to_bits() != ((xe as f64).exp() as f32).to_bits());
                dl += usize::from(xl.ln().to_bits() != ((xl as f64).ln() as f32).to_bits());
            }
            println!("of {count} arguments: expf differs from f64-rounded in {de}, logf in {dl}");
        }
        _ => {
            eprintln!("usage: ljmap_eval compare IN A B [--k K] | ljmap_eval libm");
            std::process::exit(8);
        }
    }
}
