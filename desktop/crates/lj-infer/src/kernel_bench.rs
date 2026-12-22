// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The int8 kernels for AVX2 one by one, for `examples/kernels.rs` (feature `kernel-bench`): the
//! products of a model's own weights with today's choice of packing and with the others.

use crate::model::Model;
use crate::ops::igemm::{self, Layout, PackedB};
use crate::ops::maddubs::Shape;
use crate::ops::matmul::IntB;
use crate::ops::Op;

/// A constant int8 matrix of a model, `k` rows by `n` columns, zero point taken off.
pub struct Matrix {
    /// The node that multiplies by it.
    pub node: String,
    pub k: usize,
    pub n: usize,
    /// Column after column.
    weights: Vec<i8>,
}

/// The matrices of the model's `MatMulInteger` nodes.
pub fn matrices(model: &Model) -> Vec<Matrix> {
    let mut out = Vec::new();
    for node in &model.nodes {
        let (Op::MatMulInteger { prepared } | Op::MatMulIntegerToFloat { prepared, .. }) = &node.op
        else {
            continue;
        };
        if let Some(b) = prepared {
            let (k, n) = (b.k(), b.n());
            out.push(Matrix {
                node: node.name.clone(),
                k,
                n,
                weights: (0..n * k).map(|i| b.packed().get(i / k, i % k)).collect(),
            });
        }
    }
    out
}

/// One matrix packed for one kernel.
pub struct Kernel {
    pub name: String,
    b: IntB,
}

/// The names [`kernel`] knows: `vpmaddwd`, `auto`, and `sSbB`: strips of S panels, blocks of B K
/// groups (`b*`: the cheapest for each strip).
pub const NAMES: [&str; 10] = [
    "vpmaddwd", "auto", "s2b1", "s2b2", "s2b3", "s2b4", "s2b6", "s2b8", "s2b16", "s3b*",
];

/// Packs `m` for the named kernel; `None` when the matrix does not suit it.
pub fn kernel(name: &str, m: &Matrix) -> Option<Kernel> {
    let get = |j: usize, kk: usize| m.weights[j * m.k + kk];
    let pb = match name {
        "vpmaddwd" => PackedB::with_layout(Layout::Dot4, m.n, m.k, get),
        "auto" => PackedB::with_layout(Layout::Blocks, m.n, m.k, get),
        _ => {
            let (strip, block) = name.strip_prefix('s')?.split_once('b')?;
            let shape = Shape {
                strip: strip.parse().ok()?,
                block: block.parse().ok(),
                any: true,
            };
            PackedB::with_blocks(shape, m.n, m.k, get)?
        }
    };
    Some(Kernel {
        name: name.to_string(),
        b: IntB::from_packed(pb, m.weights.chunks(m.k.max(1))),
    })
}

impl Kernel {
    /// (extra vectors, vectors of B, bytes), where the kernel has extra vectors.
    pub fn size(&self) -> Option<(usize, usize, usize)> {
        self.b.packed().blocks_size()
    }

    /// The rows of uint8 values as the kernel wants them.
    pub fn pack(&self, x: &[u8]) -> Vec<i8> {
        let r = x.len() / self.b.k();
        let mut packed = vec![0i8; igemm::a_len(r, self.b.packed_k())];
        self.b.pack_rows(x, r, &mut packed);
        packed
    }

    /// `out = (x - zero) * B` for the packed rows of `x`, as the operators call it.
    pub fn multiply(&self, packed: &[i8], zero: u8, out: &mut [i32]) {
        let r = out.len() / self.b.n();
        self.b.multiply_rows(packed, r, 128 - i32::from(zero), out);
    }
}
