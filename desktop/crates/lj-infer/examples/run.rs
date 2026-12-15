// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Loads a model, runs it and prints timings.
//!
//! ```text
//! cargo run --release -p lj-infer --example run -- MODEL.onnx [--case GOLDEN_CASE_DIR] [--threads N] [--iters N] [--profile] [--gcc]
//! ```
//!
//! `--gcc` loads the model with [`Contraction::Gcc`], the arithmetic of the Linux ONNX Runtime the
//! golden cases come from; the default is the phone's ([`Contraction::Clang`]).
//!
//! Without `--case` the inputs are synthetic: a 440 Hz sine for float waveforms, token ids
//! `[CLS] 100.. [SEP]` (seq 48) for the text encoder, unit vectors for the head.

#[path = "../tests/common/mod.rs"]
mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use lj_infer::{Contraction, DType, Dim, Model, Options, Session, Tensor, TensorView};

fn view(t: &Tensor) -> TensorView<'_> {
    match &t.data {
        lj_infer::Data::F32(v) => TensorView::f32(&t.shape, v),
        lj_infer::Data::I64(v) => TensorView::i64(&t.shape, v),
        lj_infer::Data::I32(v) => TensorView::i32(&t.shape, v),
        lj_infer::Data::U8(v) => TensorView::u8(&t.shape, v),
        lj_infer::Data::I8(v) => TensorView::i8(&t.shape, v),
        lj_infer::Data::Bool(v) => TensorView::bool(&t.shape, v),
        lj_infer::Data::F16(_) => panic!("float16 input"),
    }
}

fn synthetic(model: &Model) -> Vec<(String, Tensor)> {
    model
        .inputs()
        .into_iter()
        .map(|i| {
            let dims = i.shape.clone().unwrap_or_default();
            let dyn_dim = |k: usize| match &dims[k] {
                Dim::Fixed(f) => *f,
                Dim::Dynamic(_) => {
                    if k == 0 {
                        1
                    } else {
                        48
                    }
                }
            };
            let shape: Vec<usize> = (0..dims.len()).map(dyn_dim).collect();
            let n: usize = shape.iter().product();
            let t = match i.dtype {
                Some(DType::F32) if n > 100_000 => Tensor::from_f32(
                    shape,
                    (0..n)
                        .map(|k| (k as f32 * 440.0 * std::f32::consts::TAU / 32000.0).sin() * 0.5)
                        .collect(),
                ),
                Some(DType::F32) => {
                    let v: Vec<f32> = (0..n)
                        .map(|k| ((k * 7919 % 1000) as f32 / 1000.0) - 0.5)
                        .collect();
                    Tensor::from_f32(shape, v)
                }
                Some(DType::I64) if i.name == "input_ids" => {
                    let s = *shape.last().unwrap_or(&1);
                    let v: Vec<i64> = (0..n)
                        .map(|k| {
                            if k % s == 0 {
                                2
                            } else if k % s == s - 1 {
                                3
                            } else {
                                100 + (k as i64 * 37) % 11000
                            }
                        })
                        .collect();
                    Tensor::from_i64(shape, v)
                }
                Some(DType::I64) if i.name == "attention_mask" => {
                    Tensor::from_i64(shape, vec![1; n])
                }
                Some(DType::I64) => Tensor::from_i64(shape, vec![0; n]),
                d => panic!("no synthetic input for {:?} {d:?}", i.name),
            }
            .expect("input");
            (i.name, t)
        })
        .collect()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut model_path = None;
    let mut case = None;
    let mut threads = 1usize;
    let mut iters = 20usize;
    let mut profile = false;
    let mut nodes = false;
    let mut contraction = Contraction::Clang;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--case" => case = it.next().map(PathBuf::from),
            "--threads" => threads = it.next().and_then(|s| s.parse().ok()).expect("--threads N"),
            "--iters" => iters = it.next().and_then(|s| s.parse().ok()).expect("--iters N"),
            "--profile" => profile = true,
            "--nodes" => nodes = true,
            "--gcc" => contraction = Contraction::Gcc,
            p => model_path = Some(PathBuf::from(p)),
        }
    }
    let model_path = model_path.expect(
        "usage: run MODEL.onnx [--case DIR] [--threads N] [--iters N] [--profile] [--nodes] [--gcc]",
    );
    let t0 = Instant::now();
    let model = Model::load_with(&model_path, contraction)
        .unwrap_or_else(|e| panic!("{}: {e}", model_path.display()));
    let load_ms = t0.elapsed().as_secs_f64() * 1e3;
    let (left, before) = model.node_counts();
    println!("model {}: load {load_ms:.1} ms, {before} nodes -> {left} after folding and fusion, constants {:.2} MB", model_path.display(), model.constant_bytes() as f64 / 1e6);
    println!("cpu features: {:?}", lj_infer::features());
    if nodes {
        for l in model.describe_nodes() {
            println!("  {l}");
        }
    }
    let inputs: Vec<(String, Tensor)> = match &case {
        Some(dir) => {
            let idx = std::fs::read_to_string(dir.join("index.tsv")).expect("index.tsv");
            idx.lines()
                .filter(|l| l.starts_with("input\t"))
                .map(|l| {
                    let f: Vec<&str> = l.split('\t').collect();
                    (f[1].to_string(), common::read_npy(&dir.join(f[2])))
                })
                .collect()
        }
        None => synthetic(&model),
    };
    for (n, t) in &inputs {
        println!("input {n}: {:?} {:?}", t.dtype(), t.shape);
    }
    let views: Vec<(&str, TensorView)> =
        inputs.iter().map(|(n, t)| (n.as_str(), view(t))).collect();
    let mut s = Session::new(&model, Options { threads });
    let t1 = Instant::now();
    let out = s.run(&views).expect("run");
    println!("first run {:.3} ms", t1.elapsed().as_secs_f64() * 1e3);
    let mut times = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t = Instant::now();
        let o = s.run(&views).expect("run");
        times.push(t.elapsed().as_secs_f64() * 1e3);
        std::hint::black_box(o);
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    if !times.is_empty() {
        println!(
            "threads {threads}: median {:.3} ms, min {:.3} ms, max {:.3} ms over {iters} runs",
            times[times.len() / 2],
            times[0],
            times[times.len() - 1]
        );
    }
    for (n, t) in &out {
        let head: Vec<String> = match &t.data {
            lj_infer::Data::F32(v) => v.iter().take(4).map(|x| format!("{x:.6}")).collect(),
            _ => vec![],
        };
        println!(
            "output {n}: {:?} {:?} first {}",
            t.dtype(),
            t.shape,
            head.join(" ")
        );
    }
    if let Some(dir) = &case {
        let idx = std::fs::read_to_string(dir.join("index.tsv")).expect("index.tsv");
        for l in idx.lines().filter(|l| l.starts_with("output\t")) {
            let f: Vec<&str> = l.split('\t').collect();
            let want = common::read_npy(&dir.join(f[2]));
            if let Some((_, got)) = out.iter().find(|(n, _)| n == f[1]) {
                let d = common::diff(got, &want);
                println!(
                    "vs golden {}: max abs {:.3e}, rms {:.3e}, cosine {:.9}, {} of {} differ",
                    f[1], d.max_abs, d.rms, d.cosine, d.differing, d.n
                );
            }
        }
    }
    if profile {
        let mut per_op: BTreeMap<&'static str, (f64, usize)> = BTreeMap::new();
        let n = iters.max(1);
        for _ in 0..n {
            s.run_traced(&views, &mut |e| {
                let x = per_op.entry(e.op).or_default();
                x.0 += e.micros;
                x.1 += 1;
            })
            .expect("run");
        }
        let mut per_node: Vec<(String, &'static str, Vec<usize>, f64)> = Vec::new();
        s.run_traced(&views, &mut |e| {
            per_node.push((
                e.node.to_string(),
                e.op,
                e.outputs
                    .first()
                    .map(|o| o.1.shape.clone())
                    .unwrap_or_default(),
                e.micros,
            ));
        })
        .expect("run");
        per_node.sort_by(|a, b| b.3.partial_cmp(&a.3).unwrap());
        println!("slowest nodes (one run):");
        for (n, op, shape, us) in per_node.iter().take(25) {
            println!("  {:>9.3} ms {op:<28} {shape:?} {n}", us / 1e3);
        }
        let mut v: Vec<_> = per_op.into_iter().collect();
        v.sort_by(|a, b| b.1 .0.partial_cmp(&a.1 .0).unwrap());
        println!("per operator (ms per run, calls per run):");
        for (op, (us, calls)) in v {
            println!("  {op:<32} {:>9.3} {:>5}", us / 1e3 / n as f64, calls / n);
        }
    }
}
