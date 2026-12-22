// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The int8 matrix kernels for x86-64 processors with AVX2 but without VNNI against each other,
//! on the weights of a model, one thread, in one process:
//!
//! ```text
//! cargo run --release -p lj-infer --features kernel-bench --example kernels -- \
//!     text_encoder.onnx [--rounds N] [--rows 16,48]
//! ```
//!
//! Matrices of one shape are taken together: one sample is the product of `rows` rows with each
//! of them. The kernels take turns, sample by sample, in an order that shifts every round, so a
//! change of the machine's load or clock hits all alike. All results are compared with the first
//! kernel's. Packing the rows is not timed: it is the same work for every kernel. On processors
//! with more than AVX2 the same AVX2 code is measured (the app would use VNNI there).

use std::hint::black_box;
use std::time::Instant;

use lj_infer::kernel_bench::{kernel, matrices, Kernel, Matrix, NAMES};
use lj_infer::Model;

/// The processor's name.
#[cfg(target_arch = "x86_64")]
fn processor() -> String {
    use std::arch::x86_64::__cpuid;
    let mut name = Vec::new();
    #[allow(unused_unsafe)] // `__cpuid` is a safe function in newer toolchains
    // SAFETY: every x86-64 processor has `cpuid`; the leaves are read only where the first says
    // that they exist.
    unsafe {
        if __cpuid(0x8000_0000).eax >= 0x8000_0004 {
            for leaf in 0x8000_0002..=0x8000_0004u32 {
                let r = __cpuid(leaf);
                for x in [r.eax, r.ebx, r.ecx, r.edx] {
                    name.extend(x.to_le_bytes());
                }
            }
        }
    }
    let name = String::from_utf8_lossy(&name);
    name.trim_matches(['\0', ' ']).to_string()
}

#[cfg(not(target_arch = "x86_64"))]
fn processor() -> String {
    format!(
        "{} (portable code, not the x86 kernels)",
        std::env::consts::ARCH
    )
}

/// Every matrix of one shape packed for one kernel, with the rows packed for each.
struct Contender {
    name: &'static str,
    parts: Vec<(Kernel, Vec<i8>)>,
    /// Milliseconds to pack the matrices.
    pack: f64,
    ms: Vec<f64>,
}

fn main() {
    let mut path = None;
    let (mut rounds, mut rows) = (200usize, vec![16usize, 48]);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--rounds" => {
                rounds = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .expect("--rounds N")
            }
            "--rows" => {
                rows = args
                    .next()
                    .and_then(|v| v.split(',').map(|r| r.parse().ok()).collect())
                    .expect("--rows 16,48");
            }
            _ => path = Some(a),
        }
    }
    let path = path.expect("usage: kernels MODEL.onnx [--rounds N] [--rows 16,48]");
    let model = Model::load(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let all = matrices(&model);
    let mut shapes: Vec<(usize, usize)> = all.iter().map(|m| (m.k, m.n)).collect();
    shapes.sort_unstable();
    shapes.dedup();
    println!("## The int8 kernels for AVX2 without VNNI\n");
    println!("Processor: {}  ", processor());
    println!("{:?}  ", lj_infer::features());
    println!("{rounds} rounds, 1 thread; `x` is the median against `vpmaddwd`'s.\n");
    println!("| K x N (matrices) | rows | kernel | best ms | median ms | x | 10^9 products/s | extra vectors | KiB | load ms |");
    println!("|---|---|---|---|---|---|---|---|---|---|");
    for (k, n) in shapes {
        let group: Vec<&Matrix> = all.iter().filter(|m| (m.k, m.n) == (k, n)).collect();
        for &rows in &rows {
            measure(&group, k, n, rows, rounds);
        }
    }
}

fn measure(group: &[&Matrix], k: usize, n: usize, rows: usize, rounds: usize) {
    let mut s = 1u32;
    let x: Vec<u8> = (0..rows * k)
        .map(|_| {
            s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (s >> 16) as u8
        })
        .collect();
    let zero = 121;
    let mut all: Vec<Contender> = NAMES
        .into_iter()
        .filter_map(|name| {
            let t = Instant::now();
            let kernels: Option<Vec<_>> = group.iter().map(|m| kernel(name, m)).collect();
            let pack = t.elapsed().as_secs_f64() * 1e3;
            let parts = kernels?.into_iter().map(|kernel| {
                let packed = kernel.pack(&x);
                (kernel, packed)
            });
            Some(Contender {
                name,
                parts: parts.collect(),
                pack,
                ms: Vec::with_capacity(rounds),
            })
        })
        .collect();
    let mut out = vec![0i32; rows * n];
    // the results, and a warm-up
    let mut want: Vec<Vec<i32>> = Vec::new();
    for c in &all {
        for (i, (kernel, packed)) in c.parts.iter().enumerate() {
            out.fill(-1);
            kernel.multiply(packed, zero, &mut out);
            if want.len() == i {
                want.push(out.clone());
            }
            assert!(want[i] == out, "{} differs on matrix {i}", kernel.name);
        }
    }
    let count = all.len();
    for round in 0..rounds {
        for i in 0..count {
            let c = &mut all[(round + i) % count];
            let t = Instant::now();
            for (kernel, packed) in &c.parts {
                kernel.multiply(black_box(packed), zero, &mut out);
                black_box(&mut out);
            }
            c.ms.push(t.elapsed().as_secs_f64() * 1e3);
        }
    }
    let mut base = 0.0;
    for c in &mut all {
        c.ms.sort_by(f64::total_cmp);
        let (best, median) = (c.ms[0], c.ms[c.ms.len() / 2]);
        if c.name == "vpmaddwd" {
            base = median;
        }
        let products = (k * n * rows * group.len()) as f64;
        let sizes: Vec<_> = c.parts.iter().filter_map(|(k, _)| k.size()).collect();
        let sum = |f: fn(&(usize, usize, usize)) -> usize| sizes.iter().map(f).sum::<usize>();
        let (extra, kib) = if sizes.is_empty() {
            (String::new(), k * n * group.len() / 1024)
        } else {
            let share = 100.0 * sum(|s| s.0) as f64 / sum(|s| s.1) as f64;
            (format!("{share:.1} %"), sum(|s| s.2) / 1024)
        };
        println!(
            "| {k} x {n} ({}) | {rows} | {} | {best:.4} | {median:.4} | {:.2} | {:.1} | {extra} | {kib} | {:.2} |",
            group.len(),
            c.name,
            median / base,
            products / median / 1e6,
            c.pack,
        );
    }
}
