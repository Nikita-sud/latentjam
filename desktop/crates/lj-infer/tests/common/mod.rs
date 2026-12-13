// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Shared by the golden tests and the example: a NumPy `.npy` reader, the golden index, and
//! difference statistics. The golden data comes from `desktop/tools/infer-golden` (env
//! `LJ_INFER_GOLDEN`); the models from `LJ_INFER_MODELS` or the repository's assets folder.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use lj_infer::{Data, Tensor};

/// The golden root, or `None` (with a note on stderr) when `LJ_INFER_GOLDEN` is unset.
pub fn golden_root(test: &str) -> Option<PathBuf> {
    match std::env::var_os("LJ_INFER_GOLDEN") {
        Some(p) if !p.is_empty() => Some(PathBuf::from(p)),
        _ => {
            eprintln!(
                "note: {test} skipped: set LJ_INFER_GOLDEN to the infer-golden output folder"
            );
            None
        }
    }
}

/// The folder holding the three `.onnx` files.
pub fn models_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("LJ_INFER_MODELS") {
        return PathBuf::from(p);
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../androidApp/src/main/assets/ml")
}

/// Reads one `.npy` file (format 1.0/2.0, little-endian, C order).
pub fn read_npy(path: &Path) -> Tensor {
    let b = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert!(
        b.len() >= 10 && &b[..6] == b"\x93NUMPY",
        "{}: not an npy file",
        path.display()
    );
    let (hlen, start) = if b[6] == 1 {
        (u16::from_le_bytes([b[8], b[9]]) as usize, 10)
    } else {
        (u32::from_le_bytes([b[8], b[9], b[10], b[11]]) as usize, 12)
    };
    let header = std::str::from_utf8(&b[start..start + hlen]).expect("npy header");
    assert!(
        header.contains("'fortran_order': False"),
        "{}: fortran order",
        path.display()
    );
    let descr = header
        .split("'descr':")
        .nth(1)
        .and_then(|s| s.split('\'').nth(1))
        .expect("descr");
    let shape_s = header
        .split("'shape':")
        .nth(1)
        .and_then(|s| s.split('(').nth(1))
        .and_then(|s| s.split(')').next())
        .expect("shape");
    let shape: Vec<usize> = shape_s
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().expect("dim"))
        .collect();
    let raw = &b[start + hlen..];
    let data = match descr {
        "<f4" => Data::F32(
            raw.as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes(*c))
                .collect(),
        ),
        "<i8" => Data::I64(
            raw.as_chunks::<8>()
                .0
                .iter()
                .map(|c| i64::from_le_bytes(*c))
                .collect(),
        ),
        "<i4" => Data::I32(
            raw.as_chunks::<4>()
                .0
                .iter()
                .map(|c| i32::from_le_bytes(*c))
                .collect(),
        ),
        "|u1" => Data::U8(raw.to_vec()),
        "|i1" => Data::I8(raw.iter().map(|&x| x as i8).collect()),
        "|b1" => Data::Bool(raw.iter().map(|&x| x != 0).collect()),
        d => panic!("{}: dtype {d}", path.display()),
    };
    Tensor::new(shape, data).expect("npy size")
}

/// One line of a case's `index.tsv`.
#[derive(Debug, Clone)]
pub struct Entry {
    pub kind: String,
    pub name: String,
    pub file: PathBuf,
}

/// A golden case: its folder and index.
#[derive(Debug, Clone)]
pub struct Case {
    pub name: String,
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
}

impl Case {
    pub fn of_kind(&self, kind: &str) -> Vec<&Entry> {
        self.entries.iter().filter(|e| e.kind == kind).collect()
    }
}

/// All cases of one model under `root` (`<root>/<model>/cases.tsv`).
pub fn cases(root: &Path, model: &str) -> Vec<Case> {
    let dir = root.join(model);
    let list = std::fs::read_to_string(dir.join("cases.tsv"))
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    let mut out = Vec::new();
    for line in list.lines().filter(|l| !l.trim().is_empty()) {
        let name = line.split('\t').next().unwrap().to_string();
        let cdir = dir.join(&name);
        let idx = std::fs::read_to_string(cdir.join("index.tsv"))
            .unwrap_or_else(|e| panic!("{}: {e}", cdir.display()));
        let entries = idx
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                Entry {
                    kind: f[0].to_string(),
                    name: f[1].to_string(),
                    file: cdir.join(f[2]),
                }
            })
            .collect();
        out.push(Case {
            name,
            dir: cdir,
            entries,
        });
    }
    out
}

/// Differences between a result and its reference.
#[derive(Debug, Clone, Copy, Default)]
pub struct Diff {
    pub n: usize,
    pub max_abs: f64,
    pub rms: f64,
    pub cosine: f64,
    /// Elements whose bits differ (NaN equals NaN).
    pub differing: usize,
    pub shape_ok: bool,
}

impl Diff {
    pub fn bitwise(&self) -> bool {
        self.shape_ok && self.differing == 0
    }
}

fn as_f64(t: &Tensor) -> Vec<f64> {
    match &t.data {
        Data::F32(v) => v.iter().map(|&x| f64::from(x)).collect(),
        Data::I64(v) => v.iter().map(|&x| x as f64).collect(),
        Data::I32(v) => v.iter().map(|&x| f64::from(x)).collect(),
        Data::U8(v) => v.iter().map(|&x| f64::from(x)).collect(),
        Data::I8(v) => v.iter().map(|&x| f64::from(x)).collect(),
        Data::Bool(v) => v.iter().map(|&x| f64::from(u8::from(x))).collect(),
        Data::F16(v) => v
            .iter()
            .map(|&x| f64::from(lj_infer::f16_to_f32(x)))
            .collect(),
    }
}

fn same_bits(a: &Tensor, b: &Tensor) -> Vec<bool> {
    match (&a.data, &b.data) {
        (Data::F32(x), Data::F32(y)) => x
            .iter()
            .zip(y)
            .map(|(p, q)| p.to_bits() == q.to_bits() || (p.is_nan() && q.is_nan()))
            .collect(),
        _ => as_f64(a)
            .iter()
            .zip(as_f64(b))
            .map(|(p, q)| *p == q)
            .collect(),
    }
}

/// Compares `got` with `want`.
pub fn diff(got: &Tensor, want: &Tensor) -> Diff {
    let shape_ok = got.shape == want.shape && got.dtype() == want.dtype();
    if got.len() != want.len() {
        return Diff {
            n: want.len(),
            max_abs: f64::INFINITY,
            rms: f64::INFINITY,
            cosine: 0.0,
            differing: want.len(),
            shape_ok: false,
        };
    }
    let g = as_f64(got);
    let w = as_f64(want);
    let same = same_bits(got, want);
    let (mut max_abs, mut sq, mut dot, mut ng, mut nw) = (0f64, 0f64, 0f64, 0f64, 0f64);
    for i in 0..g.len() {
        if !same[i] {
            let d = (g[i] - w[i]).abs();
            let d = if d.is_nan() { f64::INFINITY } else { d };
            max_abs = max_abs.max(d);
            sq += if d.is_finite() { d * d } else { 0.0 };
        }
        if g[i].is_finite() && w[i].is_finite() {
            dot += g[i] * w[i];
            ng += g[i] * g[i];
            nw += w[i] * w[i];
        }
    }
    let cosine = if ng == 0.0 && nw == 0.0 {
        1.0
    } else {
        dot / (ng.sqrt() * nw.sqrt())
    };
    Diff {
        n: g.len(),
        max_abs,
        rms: (sq / g.len().max(1) as f64).sqrt(),
        cosine,
        differing: same.iter().filter(|s| !**s).count(),
        shape_ok,
    }
}
