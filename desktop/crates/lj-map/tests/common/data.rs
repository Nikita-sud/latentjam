// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Deterministic synthetic inputs for the tests and the CLI (shared by unit tests, integration
//! tests and examples/ljmap_cli.rs through `#[path]`).

#![allow(dead_code)]

/// splitmix64.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in [0, 1).
    pub fn uniform(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
    /// Standard normal (Box-Muller, one value per call; no transcendental drift matters here,
    /// the matrices are written to files and both sides read the same bytes).
    pub fn normal(&mut self) -> f64 {
        let u1 = self.uniform().max(1e-300);
        let u2 = self.uniform();
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }
}

/// Rows scaled to unit length (the app hands the core unit-normalised PCA rows).
pub fn unitize(rows: &mut [f32], dim: usize) {
    for row in rows.chunks_exact_mut(dim) {
        let norm = row.iter().map(|v| v * v).sum::<f32>().sqrt();
        if norm >= 1e-12 {
            for v in row.iter_mut() {
                *v /= norm;
            }
        }
    }
}

/// `c` Gaussian clusters (centres N(0, 3²), spread N(0, 0.6²)), unit rows.
pub fn clusters(n: usize, dim: usize, c: usize, seed: u64) -> Vec<f32> {
    let mut rng = Rng::new(seed);
    let centres: Vec<f64> = (0..c * dim).map(|_| rng.normal() * 3.0).collect();
    let mut rows = Vec::with_capacity(n * dim);
    for _ in 0..n {
        let k = rng.below(c);
        for d in 0..dim {
            rows.push((centres[k * dim + d] + rng.normal() * 0.6) as f32);
        }
    }
    unitize(&mut rows, dim);
    rows
}

/// Uniform on the unit sphere in `dim` dimensions.
pub fn sphere(n: usize, dim: usize, seed: u64) -> Vec<f32> {
    let mut rng = Rng::new(seed);
    let mut rows: Vec<f32> = (0..n * dim).map(|_| rng.normal() as f32).collect();
    unitize(&mut rows, dim);
    rows
}

/// Clusters where every fifth row repeats an earlier one, plus a block of 80 identical rows (more
/// copies than the 61 a query keeps, so some rows do not find themselves).
pub fn duplicates(n: usize, dim: usize, seed: u64) -> Vec<f32> {
    let mut rows = clusters(n, dim, 6, seed);
    let mut rng = Rng::new(seed ^ 0xD0D0);
    for i in 1..n {
        if i % 5 == 0 {
            let j = rng.below(i);
            let src: Vec<f32> = rows[j * dim..j * dim + dim].to_vec();
            rows[i * dim..i * dim + dim].copy_from_slice(&src);
        }
    }
    if n >= 200 {
        let src: Vec<f32> = rows[..dim].to_vec();
        for i in 100..180 {
            rows[i * dim..i * dim + dim].copy_from_slice(&src);
        }
    }
    rows
}

/// Integer lattice points in a small cube: a great many equal distances.
pub fn lattice(n: usize, dim: usize, seed: u64) -> Vec<f32> {
    let mut rng = Rng::new(seed);
    (0..n * dim).map(|_| rng.below(5) as f32).collect()
}

/// All rows the same.
pub fn identical(n: usize, dim: usize) -> Vec<f32> {
    (0..n * dim).map(|i| (i % dim) as f32 * 0.25).collect()
}

/// By name, for the CLI: clusters | sphere | duplicates | lattice | identical.
pub fn by_name(kind: &str, n: usize, dim: usize, seed: u64) -> Option<Vec<f32>> {
    Some(match kind {
        "clusters" => clusters(n, dim, 12, seed),
        "sphere" => sphere(n, dim, seed),
        "duplicates" => duplicates(n, dim, seed),
        "lattice" => lattice(n, dim, seed),
        "identical" => identical(n, dim),
        _ => return None,
    })
}

pub fn write_matrix(
    path: &std::path::Path,
    rows: &[f32],
    n: usize,
    dim: usize,
) -> std::io::Result<()> {
    let mut bytes = Vec::with_capacity(8 + rows.len() * 4);
    bytes.extend_from_slice(&(n as u32).to_le_bytes());
    bytes.extend_from_slice(&(dim as u32).to_le_bytes());
    for v in rows {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    std::fs::write(path, bytes)
}

pub fn read_matrix(path: &std::path::Path) -> std::io::Result<(Vec<f32>, usize, usize)> {
    let bytes = std::fs::read(path)?;
    let bad = || std::io::Error::new(std::io::ErrorKind::InvalidData, "short matrix file");
    if bytes.len() < 8 {
        return Err(bad());
    }
    let n = u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize;
    let dim = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    if bytes.len() != 8 + n * dim * 4 {
        return Err(bad());
    }
    let rows = bytes[8..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect();
    Ok((rows, n, dim))
}
